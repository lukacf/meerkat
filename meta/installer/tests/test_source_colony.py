"""The local source launcher selects the Guide and host from one build."""

import asyncio
import hashlib
import json
from pathlib import Path
import sys

import pytest

from cli_support import cli
from launchkit import local_team, source_colony as source
from launchkit.meta_host_startup import CustodyError
from launchkit.guide import BROWSER_GUIDANCE, LOCAL_COLONY_GUIDANCE, TERMINAL_GUIDANCE
from test_game_studio_guide import IDEA, answer, studio


@pytest.mark.parametrize("settings, expected", [
    ({}, []), ({"META_FORGE_PORT": "8787"}, ["--port", "8787"]),
    ({"MOBKIT_LAUNCH_PORT": "9012"}, ["--port", "9012"]),
])
async def test_shortcut_pins_only_configured_ports(settings, expected):
    calls = []
    result = await cli(["serve", "--colony", "--install-shortcut"], environ={"PATH": "/bin", **settings},
                       executor=lambda *args: calls.append(args))
    assert result.code == 0, result.text
    (_, args, _), = calls
    assert args[5:] == [*expected, "--install-shortcut"]


@pytest.mark.parametrize("search", ["--web-search", "--exa-search"])
async def test_serve_colony_uses_private_launcher_and_cli_environment(tmp_path, search):
    calls = []
    result = await cli(["serve", "--colony", "--home", str(tmp_path), "--port", "8134",
                        "--find-reads", "private-model", search],
                       environ={"OPENAI_API_KEY": "fixture", "PATH": "/bin"},
                       executor=lambda *args: calls.append(args))
    assert result.code == 0, result.text
    (executable, args, env), = calls
    assert executable == sys.executable
    assert args == [sys.executable, "-B", "-I", "-m", "launchkit.source_colony", "--port", "8134",
                    "--find-reads", "private-model", search]
    assert "OPENAI_API_KEY" not in env and env["META_FORGE_HOME"] == str(tmp_path)


@pytest.mark.parametrize("options", [
    ["--colony-config", "local.toml"], ["--find-reads", "local"], ["--web-search"], ["--colony", "--web-search"],
    ["--exa-search"], ["--colony", "--exa-search"], ["--colony", "--find-reads", "model", "--web-search", "--exa-search"],
    ["--colony", "--find-reads", "a b"], ["--colony", "--find-reads="],
])
async def test_refuse_ambiguous_colony_research(options):
    result = await cli(["serve", *options], executor=lambda *args: pytest.fail("unexpected launch"))
    assert result.code == 2


async def test_guide_only_offers_local_deployment_with_a_host(studio):
    captured = []
    respond = studio.architect.message

    async def observe(prompt, *args, **kwargs):
        captured.append(prompt)
        return await respond(prompt, *args, **kwargs)

    studio.architect.message = observe
    available = False
    studio.local_colony_available = lambda: available
    draft = await answer(studio, await studio.create(), IDEA)
    assert LOCAL_COLONY_GUIDANCE not in captured[-1]
    available = True
    await answer(studio, draft, "Players can finish a round on a phone.")
    assert LOCAL_COLONY_GUIDANCE in captured[-1]
    terminal_prompt = captured[-1]
    assert "The producer can propose a build in chat." in terminal_prompt
    assert "private_replay.source_html" in terminal_prompt and "Ask before including this option" in terminal_prompt
    assert "Players choose freely" in terminal_prompt and "balanced A/B comparison" in terminal_prompt
    commands = ("/background", "/report during startup setup", "/playtest NUMBER RUN_ID STEP",
                "/compare NUMBER RUN_A RUN_B STEP", "/publish NUMBER RUN_ID STEP")
    assert all(command in terminal_prompt for command in commands)
    studio.local_colony_browser = lambda: True
    await answer(studio, await studio.create(), IDEA)
    assert LOCAL_COLONY_GUIDANCE in captured[-1]
    assert "Open in Meta Console" in " ".join(captured[-1].split())
    assert "Connect services" in captured[-1]
    assert BROWSER_GUIDANCE in captured[-1] and BROWSER_GUIDANCE not in terminal_prompt
    assert "missing_sources" in captured[-1]
    assert "Set needed_read to the host's exact request line alone" in captured[-1]
    assert r"JSON escape \n" in captured[-1]
    assert all(command not in captured[-1] for command in commands)
    assert "browser cannot approve chat-only builds" in captured[-1]
    browser_prompt = " ".join(captured[-1].split())
    assert "In the publication's message, answer the person's latest question first" in browser_prompt
    assert "Skip a recap of the visible plan" in browser_prompt
    assert "Put the follow-up and its choices in the question field" in browser_prompt
    assert "Keep material risks, access limits and required approvals explicit" in browser_prompt
    assert "private_revision.source_html" in browser_prompt and "private_revision.feedback" in browser_prompt
    assert "Run revision once shares the complete private HTML and feedback with every step" in browser_prompt


def test_browser_guide_service_approvals():
    browser_prompt = " ".join(BROWSER_GUIDANCE.split())
    terminal_prompt = LOCAL_COLONY_GUIDANCE + TERMINAL_GUIDANCE
    assert "Local Node MCPB package" in browser_prompt
    assert "cannot satisfy a required startup read or a write" in browser_prompt
    assert "Never supply a trusted digest" in browser_prompt
    assert "operator's file and network access" in browser_prompt
    slack = browser_prompt.split("Keep the Slack setup steps", 1)[1].split("For other services", 1)[0]
    assert "/client/T…/C…" in slack and "Use a Slack channel link" in slack
    assert slack.index("Review service access") < slack.index("Approve service setup")
    assert slack.index("Review additional services") < slack.index("Apply additional services")
    optional = slack.split('during initial setup or restart, "Deploy" first.', 1)[1]
    assert optional.index("Add account read") < optional.index("Review Slack secret setup")
    assert optional.index("Review Slack secret setup") < optional.index("Set Slack secret") < optional.index("Review sign-in")
    assert "Show service access" in browser_prompt and "Show service access" not in terminal_prompt
    assert "Missing a service?" in browser_prompt
    assert "16 reads per member in total" in browser_prompt
    assert "leave existing schedules unchanged" in browser_prompt
    assert "Older deployments may lack these controls even after restart" in browser_prompt
    for path in [
        ("Inspect tools and add a public read", "Preview tool definition", "Review public read", "Add public read"),
        ("Set up a package without stopping", "Install and allow launch", "Review installed read", "Add installed read"),
    ]:
        steps = [browser_prompt.index(f'"{label}"') for label in path]
        assert steps == sorted(steps)
        assert steps[-1] < browser_prompt.index("No addition grants access")
        assert path[0] not in terminal_prompt
    assert 'Under "Service access" review and confirm a separate member grant' in browser_prompt
    assert "Find a public server or package before stopping" in browser_prompt
    assert "replace any outdated schedules separately" in browser_prompt
    assert "Find a public server or package before stopping" not in terminal_prompt
    assert "Add public search phrases" in browser_prompt
    assert "Retirement does not free capacity" in browser_prompt
    assert "Account reads cannot be edited or retired while running" in browser_prompt


def test_running_account_read_requires_separate_sign_in_grant_and_idle_rebuild():
    walkthrough = (Path(__file__).parents[1] / "COLONY.md").read_text()
    for text in [BROWSER_GUIDANCE.split("To add an account read while running", 1)[1],
                 walkthrough.split("#### Add a service with sign-in", 1)[1].split("### Retire a read", 1)[0]]:
        section = " ".join(text.split())
        steps = [section.index(label) for label in (
            "Add a service with sign-in without stopping", "Review account read", "Add account read",
            "Review sign-in", "separate member grant", "idle", "Review member rebuild", "Rebuild member",
        )]
        assert steps == sorted(steps)
        assert "Sign in" in section.split("Review sign-in", 1)[1].split("separate member grant", 1)[0]
        assert "next member build" in section
        assert "one active direct grant" in section
        assert "interrupt" in section


def compiler_output(tmp_path):
    messages = []
    for name, package in source.TARGETS.items():
        path = tmp_path / name
        path.write_bytes(name.encode())
        path.chmod(0o700)
        messages.append(dict(reason="compiler-artifact", executable=str(path),
                             target=dict(name=name, kind=["bin"]), profile=dict(test=False),
                             manifest_path=str(source.ROOT / package / "Cargo.toml")))
    return messages


def test_one_build_pins_all_three_executables_outside_cargo(tmp_path, monkeypatch):
    builds = compiler_output(tmp_path)
    monkeypatch.setattr(source, "checkout", lambda: "a"*40)
    monkeypatch.setenv("META_FORGE_HOME", str(tmp_path / "forge"))
    monkeypatch.setenv("OPENAI_API_KEY", "fixture")
    calls = []

    def run(command, *, env, **kwargs):
        assert "OPENAI_API_KEY" not in env
        calls.append(command)
        if "stdout" in kwargs:
            for item in builds:
                print(json.dumps(item), file=kwargs["stdout"])

    monkeypatch.setattr(source.subprocess, "run", run)
    guide, host, connect = source.prepare()
    assert len(calls) == 2 and "--locked" in calls[-1]
    command = calls[-1]
    assert set(command[command.index("--features") + 1].split(",")) == {
        "meerkat-connect/colony-host", "meerkat-connect/agent-cli"}
    assert {command[i + 1] for i, arg in enumerate(command) if arg == "--bin"} == {
        "rpc_gateway", "meerkat-colony", "meerkat-connect"}
    assert guide.foreground_terminal is True
    assert guide.core_source == guide.meta_source == "a"*40
    for name, pin in (("rpc_gateway", guide.gateway), ("meerkat-colony", host), ("meerkat-connect", connect)):
        assert pin.path.parent == tmp_path / "forge/colony-tools"
        assert pin.sha256 == hashlib.sha256(name.encode()).hexdigest()
        assert pin.path.stat().st_mode & 0o777 == 0o500
        (tmp_path / name).write_bytes(b"rebuilt")
        pin.verify(executable=True)
    assert guide.model_configuration is None


@pytest.mark.parametrize("variant", ["duplicate", "missing", "test", "renamed", "wrong-package"])
def test_only_accept_all_matching_production_artifacts(tmp_path, variant):
    lines = compiler_output(tmp_path)
    if variant == "duplicate":
        lines.append(lines[-1])
    elif variant == "missing":
        lines.pop()
    elif variant == "test":
        lines[0]["profile"]["test"] = True
    elif variant == "renamed":
        lines[0]["executable"] = lines[-1]["executable"]
    elif variant == "wrong-package":
        lines[0]["manifest_path"] = lines[-1]["manifest_path"]
    with pytest.raises(ValueError):
        source.artifacts(map(json.dumps, lines))


async def test_replaced_host_cannot_start_a_team(tmp_path, monkeypatch):
    output = Path(compiler_output(tmp_path)[1]["executable"])
    pin = source.retain(output, tmp_path / "tools")
    pin.path.chmod(0o700)
    pin.path.write_bytes(b"other program")
    with pytest.raises(CustodyError):
        source.retain(output, tmp_path / "tools")
    monkeypatch.setattr(asyncio, "create_subprocess_exec", lambda *args: pytest.fail("unexpected launch"))
    done = asyncio.Event()
    terminal = local_team.Terminal()
    selected = local_team.SelectedTeam("test", 1, "project", hashlib.sha256(b"team").hexdigest(), b"team")
    terminal.offer(selected)
    terminal.ready(selected)
    finish = terminal.finish

    def finished(team):
        finish(team)
        done.set()

    monkeypatch.setattr(terminal, "finish", finished)
    worker = asyncio.create_task(local_team.operate(terminal, tmp_path, pin, None))
    try:
        await asyncio.wait_for(done.wait(), 3)
        assert terminal.pending is None
    finally:
        worker.cancel()
        with pytest.raises(asyncio.CancelledError):
            await worker


async def test_guide_binding_and_team_config_are_independent(tmp_path):
    options = ["--guide-host", str(tmp_path / "guide.toml"), "anthropic", "claude-opus-5-5", "global:guide"]
    refused = await cli(["serve", *options], executor=lambda *args: pytest.fail("unexpected launch"))
    assert refused.code == 2
    calls = []
    team = str(tmp_path / "team.toml")
    result = await cli(["serve", "--colony", *options, "--colony-config", team],
                       environ={"XDG_CONFIG_HOME": str(tmp_path), "ANTHROPIC_API_KEY": "withheld"},
                       executor=lambda *args: calls.append(args))
    assert result.code == 0, result.text
    (_, args, env), = calls
    assert args[args.index("--guide-host"):] == [*options, "--colony-config", team]
    assert "ANTHROPIC_API_KEY" not in env and env["XDG_CONFIG_HOME"] == str(tmp_path)


@pytest.mark.skipif(sys.platform != "linux", reason="Native Guide custody requires Linux")
def test_guide_pins_private_host_before_build_and_rechecks_afterwards(tmp_path, monkeypatch):
    config = tmp_path / "guide.toml"
    config.write_text("# native configuration")
    config.chmod(0o600)
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path))
    monkeypatch.setenv("META_FORGE_HOME", str(tmp_path / "forge"))
    monkeypatch.setattr(source, "checkout", lambda: "a"*40)
    builds = compiler_output(tmp_path)
    monkeypatch.setattr(source, "build", lambda: source.artifacts(map(json.dumps, builds)))
    selection = [str(config), "anthropic", "claude-opus-5-5", "global:guide"]
    guide, _, _ = source.prepare(selection)
    assert guide.model_configuration == {
        "meerkat_config_path": str(config), "provider": "anthropic", "model": "claude-opus-5-5",
        "auth_binding": {"realm": "global", "binding": "guide"}}
    replacement = tmp_path / "other"
    replacement.write_bytes(config.read_bytes())
    replacement.chmod(0o600)
    replacement.replace(config)
    with pytest.raises(CustodyError):
        guide.recheck()


@pytest.mark.parametrize("problem", ["no-root", "relative", "provider", "binding", "permissions", "linked"])
def test_guide_rejects_invalid_selection_before_build(tmp_path, monkeypatch, problem):
    monkeypatch.setattr(source, "checkout", lambda: pytest.fail("unexpected checkout"))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path))
    config = tmp_path / "guide.toml"
    config.write_text("# private data")
    config.chmod(0o600)
    selection = [str(config), "anthropic", "claude-opus-5-5", "global:guide"]
    if problem == "no-root":
        monkeypatch.delenv("XDG_CONFIG_HOME")
    elif problem == "relative":
        selection[0] = config.name
    elif problem == "provider":
        selection[1] = "openai"
    elif problem == "binding":
        selection[-1] = "global:"
    elif problem == "permissions":
        config.chmod(0o644)
    else:
        link = tmp_path / "link"
        link.symlink_to(config)
        selection[0] = str(link)
    with pytest.raises(ValueError) as error:
        source.prepare(selection)
    assert str(config) not in str(error.value) and "private data" not in str(error.value)


@pytest.mark.skipif(sys.platform != "linux", reason="Native Guide custody requires Linux")
def test_trial_restores_original_root_and_limits_binding_to_matching_models(tmp_path, monkeypatch):
    import tomllib
    from launchkit import bootstrap, guide_runtime, rehearsal, rehearsal_worker
    from launchkit.blueprint import Blueprint, starter_blueprint
    from launchkit.compiler import mob_toml

    config = tmp_path / "guide.toml"
    config.write_text("# private")
    config.chmod(0o600)
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path))
    monkeypatch.setenv("META_FORGE_HOME", str(tmp_path / "forge"))
    monkeypatch.setattr(source, "checkout", lambda: "a"*40)
    builds = compiler_output(tmp_path)
    monkeypatch.setattr(source, "build", lambda: source.artifacts(map(json.dumps, builds)))
    selection = [str(config), "openai", "gpt-6.1-sol", "global:_guide"]
    guide, _, _ = source.prepare(selection)
    monkeypatch.setattr(bootstrap, "_selected_guide_runtime", guide)
    value = starter_blueprint().model_dump(mode="json")
    value["agent_classes"][1]["model"] = "gpt-5"
    spec = Blueprint.model_validate(value)
    env = rehearsal.worker_environment(tmp_path, spec)
    assert "XDG_CONFIG_HOME" not in env
    digest = guide_runtime.capture_worker_runtime(tmp_path, environment=env)
    assert env["XDG_CONFIG_HOME"] == str(tmp_path)
    monkeypatch.setattr(bootstrap, "_selected_guide_runtime", None)
    monkeypatch.setattr(source.os, "environ", env)
    guide_runtime.restore_worker_runtime(tmp_path, digest)
    profiles = tomllib.loads(rehearsal_worker.rehearsal_mob_toml(spec))["profiles"]
    assert {row["model"] for row in profiles.values()} == {"gpt-6.1-sol", "gpt-5"}
    for row in profiles.values():
        if row["model"] == "gpt-6.1-sol":
            assert row["auth_binding"] == {"realm": "global", "binding": "_guide"}
        else:
            assert "auth_binding" not in row
    assert "auth_binding" not in mob_toml(spec)


@pytest.mark.parametrize("option", ["--terminal", "--install-shortcut"])
async def test_explicit_launch_mode_is_colony_only(option):
    calls = []
    result = await cli(["serve", "--colony", option], executor=lambda *args: calls.append(args))
    assert result.code == 0 and calls[0][1][-1] == option
    for options in (["serve", option], ["serve", "--colony", option, "--install-shortcut", "--inherit-provider-env"]):
        refused = await cli(options, executor=lambda *args: pytest.fail("unexpected launch"))
        assert refused.code == 2


@pytest.mark.parametrize("switches", [["--terminal"], ["--find-reads", "research-model"]])
def test_terminal_modes_require_a_tty_before_build(monkeypatch, switches):
    monkeypatch.setattr(sys, "argv", ["source_colony", *switches])
    monkeypatch.setattr(sys, "stdin", None)
    monkeypatch.setattr(source, "prepare", lambda *a, **kw: pytest.fail("unexpected build"))
    with pytest.raises(SystemExit) as error:
        source.main()
    assert error.value.code == 2


def test_source_shortcut_reuses_only_verified_build_and_reopens_existing_browser(tmp_path, monkeypatch):
    from launchkit import colony_browser_session

    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(source.os, "environ", {})
    monkeypatch.setattr(source.os, "umask", lambda mask: None)
    monkeypatch.setattr(sys, "stdin", None)
    git = tmp_path / "Shell tools/git"
    monkeypatch.setattr(source.shutil, "which", lambda name: str(git) if name == "git" else None)
    checks = []
    monkeypatch.setattr(source, "checkout", lambda selected=None: checks.append(selected) or "a" * 40)
    monkeypatch.setenv("META_FORGE_HOME", str(tmp_path / "forge"))
    outputs = source.artifacts(map(json.dumps, compiler_output(tmp_path)))
    monkeypatch.setattr(source, "build", lambda: outputs)
    monkeypatch.setattr(source.bootstrap, "configure_selected_guide_runtime", lambda guide: guide.recheck())
    monkeypatch.setattr(colony_browser_session, "reopen_colony_browser", lambda home: pytest.fail("unexpected reopen"))
    commands = []
    monkeypatch.setattr(source, "install_shortcut", lambda args, command, home: commands.append(command))
    monkeypatch.setattr(sys, "argv", ["source_colony", "--install-shortcut"])
    source.main()
    (command,) = commands
    assert command[5:7] == ["--installed-git", str(git)]
    monkeypatch.setenv("PATH", "")
    assert command[:5] == [sys.executable, "-B", "-I", "-m", "launchkit.source_colony"]
    monkeypatch.setattr(source, "build", lambda: pytest.fail("shortcut must not rebuild"))
    monkeypatch.setattr(sys, "argv", command[4:])
    monkeypatch.setenv("RKAT_OPENAI_API_KEY", "withheld")
    monkeypatch.setattr(colony_browser_session, "reopen_colony_browser", lambda home: False)
    launches = []

    async def serve(pin, config, port, **options):
        pin.verify(executable=True)
        assert "RKAT_OPENAI_API_KEY" not in source.os.environ
        launches.append((pin, options["browser_mode"]))

    monkeypatch.setattr(local_team, "serve", serve)
    source.main()
    (pin, browser), = launches
    assert checks == [None, None, git]
    assert browser and pin.path.parent == tmp_path / "forge/colony-tools"
    monkeypatch.setattr(colony_browser_session, "reopen_colony_browser", lambda home: home == tmp_path / "forge")
    source.main()
    assert len(launches) == 1
    monkeypatch.setattr(colony_browser_session, "reopen_colony_browser", lambda home: False)
    pin.path.chmod(0o700)
    pin.path.write_bytes(b"changed")
    with pytest.raises(SystemExit):
        source.main()
    monkeypatch.setattr(source, "checkout", lambda: "b" * 40)
    with pytest.raises(ValueError, match="checkout changed"):
        source.prepare(installed_build=command[-4:])
    assert len(launches) == 1
