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
from launchkit.guide import LOCAL_COLONY_GUIDANCE
from test_game_studio_guide import IDEA, answer, studio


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
