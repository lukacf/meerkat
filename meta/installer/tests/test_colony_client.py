"""Exercise the private planner, detached host and control pipes with real child processes."""
import asyncio
from dataclasses import replace
import hashlib
import json
import os
from pathlib import Path
import sys
from uuid import uuid4

import pytest

from launchkit import colony_client as client
from launchkit.local_team import SelectedTeam
from launchkit.meta_host_startup import ExactFile


CONTENT = json.dumps({"definition_toml": '[profiles.writer]\nprovider = "openai"'}).encode()
TEAM = SelectedTeam("guide", 3, "briefing", hashlib.sha256(CONTENT).hexdigest(), CONTENT)
INSTANCE = str(uuid4())
LAUNCH = str(uuid4())
CATALOG = {"anthropic": ["claude-opus-5-5", "claude-haiku-4-5"],
           "openai": ["gpt-6.1-sol"], "gemini": ["gemini-3.1-pro-preview"]}


def operator(tmp_path, source):
    path = tmp_path.resolve() / "meerkat-colony"
    path.write_text(f"""#!{sys.executable}
import json, os, sys, time
from pathlib import Path
action = sys.argv[1]
if action != "browser-models":
    home = Path(os.environ["HOME"])
args = dict(zip(sys.argv[2::2], sys.argv[3::2], strict=True))

def reply(value):
    print(json.dumps(value), flush=True)

{source}
""")
    path.chmod(0o700)
    return ExactFile(path, hashlib.sha256(path.read_bytes()).hexdigest())


def make_client(tmp_path, source):
    return client.ColonyClient(tmp_path, operator(tmp_path, source), None, colony_env={"HOME": str(tmp_path)})


async def test_guide_models_preserves_native_defaults_and_excludes_host_inputs(tmp_path, monkeypatch):
    monkeypatch.setenv("ANTHROPIC_API_KEY", "guide-private")
    pin = operator(tmp_path, f"""
assert sys.argv[1:] == ["browser-models"] and sys.stdin.read() == ""
assert set(os.environ) <= {{"RKAT_WORKER_THREADS", "LC_CTYPE"}}
reply({CATALOG!r})
""")
    native = client.ColonyClient(tmp_path, pin, tmp_path / "config.toml", colony_env={
        "HOME": str(tmp_path), "OPENAI_API_KEY": "destination-private", "OTHER": "private"})
    assert await native.guide_models() == CATALOG
    assert list(tmp_path.iterdir()) == [pin.path]
    with pin.path.open("a") as output:
        output.write("# changed")
    with pytest.raises(client.ColonyError):
        await native.guide_models()


@pytest.mark.parametrize("source", [
    "sys.exit(2)", "reply({'error': 'private'})", "reply({'openai': ['gpt-5']})",
    "reply(catalog | {'private': []})", "reply(catalog); sys.exit(1)",
    "reply(catalog); print('private')", "print(json.dumps(catalog), end='')",
    "print('{\"openai\": [],' + json.dumps(catalog)[1:])",
    f"print(' ' * {client.CATALOG_LIMIT} + json.dumps(catalog))",
    *(f"reply(dict(catalog, openai={models!r}))" for models in [
        [], "gpt-5", [None], ["gpt-5", "gpt-5"], ["claude-opus-5-5"], ["gpt-" + "x" * 97],
        ["gpt-5\n"], ["gpt-5 private"], ["gpt-5", {"key": "private"}],
    ]),
])
async def test_guide_models_rejects_invalid_response_without_native_diagnostics(tmp_path, source):
    native = make_client(tmp_path, f'catalog = {CATALOG!r}\nprint("private", file=sys.stderr)\n' + source)
    with pytest.raises(client.ColonyError, match="Guide models") as failure:
        await native.guide_models()
    assert "private" not in str(failure.value)


@pytest.mark.parametrize("cancel", [True, False])
async def test_guide_models_reaps_stalled_child(tmp_path, monkeypatch, cancel):
    started = tmp_path / "started"
    native = make_client(tmp_path, f"""
Path({str(started)!r}).write_text(str(os.getpid()))
reply({CATALOG!r})
time.sleep(30)
""")
    monkeypatch.setattr(client, "CATALOG_TIMEOUT", 5 if cancel else .5)
    task = asyncio.create_task(native.guide_models())
    if cancel:
        async with asyncio.timeout(2):
            while not started.exists():
                await asyncio.sleep(.01)
        task.cancel()
    with pytest.raises(asyncio.CancelledError if cancel else client.ColonyError):
        await task
    with pytest.raises(ProcessLookupError):
        os.kill(int(started.read_text()), 0)


async def test_live_plan_preserves_host_inputs_and_retries_native_refusals(tmp_path, monkeypatch):
    config = tmp_path / "settings file"
    env = {"HOME": str(tmp_path), "MODEL_API_KEY": "original"}
    pin = operator(tmp_path, """
assert os.environ.get("MODEL_API_KEY") == "original"
assert "original" not in sys.argv
digest = args["--approved-sha256"]
assert args["--state-dir"] == str(home / ".local/state/meerkat/portable-teams" / digest)
assert args["--meerkat-config"] == str(home / "settings file")
assert args["--project"] == "briefing" and action == "browser-plan"
import hashlib
assert hashlib.sha256(Path(args["--team"]).read_bytes()).hexdigest() == digest
reply({"services":{"ready": False}})
for line in sys.stdin:
    request = json.loads(line)
    if request["action"] == "deploy":
        reply({"error":"Review service access first."})
    else:
        assert request == {"action":"setup","command":{"action":"review","selection":"☀"}}
        reply({"services":{"ready":True}, "result":{"review_id":"local"}})
""")
    native = client.ColonyClient(tmp_path, pin, config, colony_env=env)
    env["MODEL_API_KEY"] = "changed"
    monkeypatch.setenv("MODEL_API_KEY", "guide")
    plan = await native.plan(TEAM)
    try:
        assert plan.services == {"ready": False}
        with pytest.raises(client.ColonyError, match="Review service access first"):
            await plan.deploy(LAUNCH)
        assert not plan.closed
        reply = await plan.setup({"action": "review", "selection": "☀"})
        assert reply == {"services": {"ready": True}, "result": {"review_id": "local"}}
        assert plan.services == reply["services"]
    finally:
        await plan.close()
    assert plan.closed
    assert not (tmp_path / ".local").exists()


async def test_detached_host_receives_just_one_private_receipt_and_outlives_launcher(tmp_path):
    pin = operator(tmp_path, """
if action == "browser-plan":
    (home / "args").write_text(json.dumps(args))
    reply({"services":{}})
    request = json.loads(sys.stdin.readline())
    assert request == {"action":"deploy","launch":os.environ["LAUNCH"]}
    reply({"receipt":{"token":"private" * 20000}})
elif action == "browser-host":
    assert json.loads((home / "args").read_text()) == args
    assert (home / "launch-recorded").exists()
    assert os.getsid(0) == os.getpid()
    assert "private" not in " ".join(sys.argv)
    assert json.loads(sys.stdin.readline()) == {"token":"private" * 20000}
    assert sys.stdin.read() == ""
    for _ in range(500):
        if (home / "launcher-exited").exists():
            (home / "done").touch()
            break
        time.sleep(.01)
""")
    launcher = await asyncio.create_subprocess_exec(sys.executable, "-c", f"""
import asyncio
from pathlib import Path
from launchkit.colony_client import ColonyClient, ExactFile, SelectedTeam
async def launch():
    native = ColonyClient(Path({str(tmp_path)!r}), ExactFile(Path({str(pin.path)!r}), {pin.sha256!r}), None,
                          colony_env={{"HOME":{str(tmp_path)!r},"LAUNCH":{LAUNCH!r}}})
    plan = await native.plan({TEAM!r})
    async def record():
        assert plan.closed
        (Path({str(tmp_path)!r}) / "launch-recorded").touch()
    exited = await plan.deploy({LAUNCH!r}, before_launch=record)
    assert not exited.is_set() and plan.closed
asyncio.run(launch())
""", cwd=Path(__file__).resolve().parents[1], stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE)
    stdout, stderr = await asyncio.wait_for(launcher.communicate(), 10)
    assert launcher.returncode == 0 and not stdout and not stderr, stderr
    (tmp_path / "launcher-exited").touch()
    async with asyncio.timeout(5):
        while not (tmp_path / "done").exists():
            await asyncio.sleep(.01)


@pytest.mark.parametrize(("settings", "workers"), [
    ({}, {"RKAT_WORKER_THREADS": "2"}),
    ({"RKAT_WORKER_THREADS": "3"}, {"RKAT_WORKER_THREADS": "3"}),
    ({"TOKIO_WORKER_THREADS": "1"}, {"TOKIO_WORKER_THREADS": "1"}),
])
async def test_control_worker_budget_preserves_host_overrides(tmp_path, settings, workers):
    pin = operator(tmp_path, """
# Read the request before replying so a fast child cannot close the pipe first.
assert json.load(sys.stdin) == {"command": {"action": "status"}}
reply({k: v for k, v in os.environ.items() if k.endswith("_WORKER_THREADS")})
""")
    env = {"HOME": str(tmp_path), **settings}
    native = client.ColonyClient(tmp_path, pin, None, colony_env=env)
    assert await native.control(TEAM.digest, {"action": "status"}) == workers
    assert env == {"HOME": str(tmp_path), **settings}


async def test_control_binds_only_status_without_instance_and_rechecks_executable(tmp_path):
    native = make_client(tmp_path, """
assert action == "browser-control" and set(args) == {"--state-dir","--approved-sha256"}
assert "private" not in " ".join(sys.argv)
reply(json.load(sys.stdin))
""")
    for instance in (None, "unreviewed"):
        with pytest.raises(client.ColonyError):
            await native.control(TEAM.digest, {"action": "stop"}, instance)
    status = {"action": "status"}
    assert await native.control(TEAM.digest, status) == {"command": status}
    command = {"action": "confirm", "review_id": "private"}
    reply = await native.control(TEAM.digest, command, INSTANCE)
    assert reply == {"command": command, "instance": INSTANCE}
    (tmp_path / "meerkat-colony").write_text("#!/bin/sh\necho '{}'")
    with pytest.raises(client.ColonyError):
        await native.control(TEAM.digest, status)


@pytest.mark.parametrize("source", [
    "print('{')", "print('[]')", "print('{\"status\":1,\"status\":2}')", "print('{\"x\":NaN}')",
    "print('{}'); print('{}')", "print('{}'); sys.exit(2)", "print('{}', end='')",
    "reply({'too_long':'X'*1000})",
])
async def test_control_rejects_invalid_responses_without_disclosing_output(tmp_path, monkeypatch, source):
    monkeypatch.setattr(client, "RESPONSE_LIMIT", 128)
    native = make_client(tmp_path, 'print("private", file=sys.stderr)\n' + source)
    with pytest.raises(client.ColonyError) as failure:
        await native.control(TEAM.digest, {"action": "status"})
    assert "private" not in str(failure.value)


@pytest.mark.parametrize("response", [
    "reply({'receipt':'private'})",
    "reply({'receipt':{},'error':'private'})",
    "reply({'receipt':{}}); sys.exit(1)",
    "reply({'receipt':{}}); print('{}')",
])
async def test_bad_receipt_or_unclean_exit_cannot_launch_host(tmp_path, response):
    native = make_client(tmp_path, """
if action == "browser-host":
    (home / "unexpected").touch()
reply({"services":{}})
sys.stdin.readline()
""" + response)
    plan = await native.plan(TEAM)
    with pytest.raises(client.ColonyError) as failure:
        await plan.deploy(LAUNCH)
    assert "private" not in str(failure.value)
    assert plan.closed and not (tmp_path / "unexpected").exists()


async def test_bad_team_and_untrusted_home_rejected_before_retaining_any_file(tmp_path):
    pin = operator(tmp_path, 'reply({"services":{}})')
    for home, selected in (("relative", TEAM), (str(tmp_path), replace(TEAM, content=b"changed")),
                           (str(tmp_path), replace(TEAM, digest="../other"))):
        native = client.ColonyClient(tmp_path, pin, None, colony_env={"HOME": home})
        with pytest.raises(client.ColonyError):
            await native.plan(selected)
    assert not (tmp_path / "local-teams").exists()


@pytest.mark.parametrize("cancel", [True, False])
async def test_timeout_or_cancel_retires_plan_before_another_request(tmp_path, monkeypatch, cancel):
    native = make_client(tmp_path, """
reply({"services":{}})
sys.stdin.readline()
(home / "sent").touch()
sys.stdin.read()
""")
    plan = await native.plan(TEAM)
    monkeypatch.setattr(client, "COMMAND_TIMEOUT", 2 if cancel else .1)
    task = asyncio.create_task(plan.setup({"action": "login"}))
    if cancel:
        async with asyncio.timeout(2):
            while not (tmp_path / "sent").exists():
                await asyncio.sleep(.01)
        task.cancel()
    with pytest.raises(asyncio.CancelledError if cancel else client.ColonyError):
        await task
    assert plan.closed
    with pytest.raises(client.ColonyError):
        await plan.setup({"action": "login"})


async def test_initial_native_error_is_safe_but_never_leaves_an_open_plan(tmp_path):
    native = make_client(tmp_path, """
reply({"error":"Review your model settings."})
assert sys.stdin.read() == ""
(home / "closed").touch()
""")
    with pytest.raises(client.ColonyError, match="Review your model settings"):
        await native.plan(TEAM)
    assert (tmp_path / "closed").exists()


async def test_bad_setup_envelope_retires_plan_and_does_not_return_private_fields(tmp_path):
    native = make_client(tmp_path, """
reply({"services":{}})
sys.stdin.readline()
reply({"services":{}, "result":{}, "receipt":{"token":"private"}})
""")
    plan = await native.plan(TEAM)
    with pytest.raises(client.ColonyError) as failure:
        await plan.setup({"action": "review"})
    assert "private" not in str(failure.value)
    assert plan.closed


async def test_executable_is_checked_again_between_plan_and_deploy(tmp_path):
    native = make_client(tmp_path, """
reply({"services":{}})
sys.stdin.readline()
reply({"receipt":{"token":"private"}})
""")
    plan = await native.plan(TEAM)
    with (tmp_path / "meerkat-colony").open("a") as file:
        file.write("# changed")
    with pytest.raises(client.ColonyError):
        await plan.deploy(LAUNCH)
    assert plan.closed


async def test_prelaunch_conflict_propagates_without_starting_host(tmp_path, monkeypatch):
    native = make_client(tmp_path, """
reply({"services":{}})
sys.stdin.readline()
reply({"receipt":{"token":"private"}})
""")
    plan = await native.plan(TEAM)

    async def recheck():
        assert plan.closed
        raise ValueError("Saved team changed")

    monkeypatch.setattr(client, "_detach", lambda *args: pytest.fail("Started a stale team"))
    with pytest.raises(ValueError, match="Saved team changed"):
        await plan.deploy(LAUNCH, before_launch=recheck)


async def test_destination_keys_are_private_per_team_and_never_applied_to_forge(tmp_path, monkeypatch):
    from launchkit.provider_settings import ProviderSettings

    ProviderSettings(tmp_path, environ={}).save("openai", "guide-only")
    monkeypatch.setenv("OPENAI_API_KEY", "guide-only")
    native = make_client(tmp_path, """
assert "destination-only" not in " ".join(sys.argv)
if action == "browser-control":
    assert "OPENAI_API_KEY" not in os.environ
    reply({"status":"absent"})
else:
    assert os.environ["OPENAI_API_KEY"] == "destination-only"
    reply({"services":{}})
    sys.stdin.readline()
    reply({"receipt":{"token":"local"}})
""")
    other = CONTENT + b"\n"
    second = replace(TEAM, content=other, digest=hashlib.sha256(other).hexdigest())
    empty = {"host_configured": False, "providers": [
        {"provider": "openai", "configured": False, "editable": True, "source": None}]}
    assert await native.providers(TEAM) == empty
    for wrong in ("gemini", "anthropic", "../openai"):
        with pytest.raises(client.ColonyError):
            await native.save_provider(TEAM, wrong, "destination-only")
    status = await native.save_provider(TEAM, "openai", "destination-only")
    assert status == {"host_configured": False, "providers": [
        {"provider": "openai", "configured": True, "editable": True, "source": "saved"}]}
    assert await native.providers(TEAM) == status
    assert await native.providers(second) == empty
    assert os.environ["OPENAI_API_KEY"] == "guide-only"
    saved, = tmp_path.glob("colony-*/provider-settings.json")
    assert saved.stat().st_mode & 0o077 == 0 and saved.parent.stat().st_mode & 0o077 == 0
    await native.control(TEAM.digest, {"action": "status"})
    plan = await native.plan(TEAM)
    received = []
    monkeypatch.setattr(client, "_detach", lambda args, env, data: received.append(env))
    await plan.deploy(LAUNCH)
    assert received == [{"HOME": str(tmp_path), "RKAT_WORKER_THREADS": "2", "OPENAI_API_KEY": "destination-only"}]
    assert await native.remove_provider(TEAM, "openai") == empty
    assert not saved.exists()
    assert os.environ["OPENAI_API_KEY"] == "guide-only"


async def test_inherited_alias_and_config_file_win_over_browser_model_setup(tmp_path):
    pin = operator(tmp_path, """
assert "OPENAI_API_KEY" not in os.environ
reply({"services":{}})
sys.stdin.read()
""")
    env = {"HOME": str(tmp_path)}
    defaults = client.ColonyClient(tmp_path, pin, None, colony_env=env)
    await defaults.save_provider(TEAM, "openai", "saved")
    inherited = client.ColonyClient(tmp_path, pin, None, colony_env={**env, "RKAT_OPENAI_API_KEY": "external"})
    explicit = client.ColonyClient(tmp_path, pin, tmp_path / "config.toml", colony_env=env)
    assert await inherited.providers(TEAM) == {"host_configured": False, "providers": [
        {"provider": "openai", "configured": True, "editable": False, "source": "environment"}]}
    assert await explicit.providers(TEAM) == {"host_configured": True, "providers": []}
    for native in (explicit, inherited):
        with pytest.raises(client.ColonyError):
            await native.save_provider(TEAM, "openai", "replacement")
        with pytest.raises(client.ColonyError):
            await native.remove_provider(TEAM, "openai")
        await (await native.plan(TEAM)).close()


async def test_changed_model_selection_aborts_before_recording_a_launch(tmp_path, monkeypatch):
    native = make_client(tmp_path, """
reply({"services":{}})
sys.stdin.readline()
reply({"receipt":{"token":"private"}})
""")
    await native.save_provider(TEAM, "openai", "previous")
    plan = await native.plan(TEAM)
    await native.save_provider(TEAM, "openai", "different")
    monkeypatch.setattr(client, "_detach", lambda *args: pytest.fail("Changed settings reached the host"))
    with pytest.raises(client.ColonyError, match="settings changed"):
        await plan.deploy(LAUNCH, before_launch=lambda: pytest.fail("Recorded a stale launch"))
    assert plan.closed


async def test_unsafe_settings_fail_closed_and_are_never_replaced(tmp_path):
    native = make_client(tmp_path, 'reply({"services":{}})')
    await native.save_provider(TEAM, "openai", "private")
    saved, = tmp_path.glob("colony-*/provider-settings.json")
    saved.chmod(0o644)
    for operation in [native.providers(TEAM), native.plan(TEAM),
                      native.save_provider(TEAM, "openai", "updated"), native.remove_provider(TEAM, "openai")]:
        with pytest.raises(client.ColonyError) as error:
            await operation
        assert "private" not in str(error.value) and "updated" not in str(error.value)
    assert "private" in saved.read_text()


async def test_early_host_exit_signals_startup_observer(tmp_path):
    native = make_client(tmp_path, """
if action == "browser-host":
    json.load(sys.stdin)
    sys.exit(1)
reply({"services":{}})
sys.stdin.readline()
reply({"receipt":{"token":"local"}})
""")
    plan = await native.plan(TEAM)
    exited = await plan.deploy(LAUNCH)
    assert await asyncio.to_thread(exited.wait, 2)
    assert exited.returncode == 1 and "exited" in exited.detail()
