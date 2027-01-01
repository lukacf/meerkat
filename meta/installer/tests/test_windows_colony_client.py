"""Exercise the Windows handoff with real pipes, including on Unix test workers."""
import asyncio
import hashlib
import os
from pathlib import Path, PureWindowsPath
import subprocess
import sys
from threading import Event, get_ident
import time
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock
from uuid import uuid4

import pytest

from launchkit import colony_client as client, meta_host_startup as startup, windows_launcher_storage


@pytest.fixture
def windows(monkeypatch):
    monkeypatch.setattr(client, "_WINDOWS", True)
    if os.name != "nt":
        # Simulate only platform constants and drive classification.
        for name, value in (("CREATE_NO_WINDOW", 0x08000000), ("DETACHED_PROCESS", 8),
                            ("CREATE_NEW_PROCESS_GROUP", 0x200)):
            monkeypatch.setattr(subprocess, name, value, raising=False)
    api = SimpleNamespace(GetDriveTypeW=lambda anchor: 4 if anchor == "Z:\\" else 3)
    monkeypatch.setattr(windows_launcher_storage, "_api", lambda: api)


@pytest.fixture
def children(windows, monkeypatch):
    created = []
    popen = subprocess.Popen

    def start(*args, **kwargs):
        assert kwargs["creationflags"] == subprocess.DETACHED_PROCESS | subprocess.CREATE_NEW_PROCESS_GROUP
        assert kwargs["stdin"] == subprocess.PIPE and kwargs["bufsize"] == 0
        assert kwargs["stdout"] == kwargs["stderr"] == subprocess.DEVNULL
        if os.name != "nt":
            del kwargs["creationflags"]
        child = popen(*args, **kwargs)
        created.append(child)
        return child

    monkeypatch.setattr(subprocess, "Popen", start)
    yield created
    for child in created:
        if child.poll() is None:
            child.kill()
            child.wait(timeout=3)


def child_env():
    return {"SYSTEMROOT": os.environ["SYSTEMROOT"]} if os.name == "nt" else {}


def test_receipt_is_private_complete_and_reaped_after_handoff(children, tmp_path):
    finish = tmp_path / "finish"
    args = [sys.executable, "-I", "-S", "-c", """
import os, sys, time
data = sys.stdin.buffer.read()
assert data == b'{"value":"' + b'x' * 200000 + b'"}\\n'
for _ in range(500):
    if os.path.exists(sys.argv[1]):
        sys.exit(44)
    time.sleep(.01)
""", str(finish)]
    exit_signal = client._detach(args, child_env(), client._request({"value": "x" * 200000}))
    assert len(children) == 1 and children[0].stdin.closed
    assert not exit_signal.is_set()
    finish.touch()
    assert exit_signal.wait(6) and exit_signal.returncode == 44


def test_detached_process_outlives_launcher(tmp_path):
    release, done = tmp_path / "release", tmp_path / "done"
    host = """
from pathlib import Path
import sys, time
assert sys.stdin.buffer.read() == b'{}\\n'
for _ in range(800):
    if Path(sys.argv[1]).exists():
        Path(sys.argv[2]).touch()
        break
    time.sleep(.01)
"""
    launcher = f"""
import os, subprocess, sys
from launchkit import colony_client as client
if os.name != "nt":
    client._WINDOWS = True
    subprocess.DETACHED_PROCESS = subprocess.CREATE_NEW_PROCESS_GROUP = 0
args = [sys.executable, "-I", "-S", "-c", {host!r}, *sys.argv[1:]]
assert not client._detach(args, {child_env()!r}, b'{{}}\\n').is_set()
"""
    subprocess.run([sys.executable, "-B", "-c", launcher, str(release), str(done)],
                   cwd=Path(__file__).resolve().parents[1], env=child_env(), check=True, timeout=10)
    release.touch()
    deadline = time.monotonic() + 6
    while not done.exists() and time.monotonic() < deadline:
        time.sleep(.01)
    assert done.exists()


@pytest.mark.parametrize("early_exit", [False, True])
def test_failed_delivery_closes_pipe_and_reaps_without_a_second_start(children, monkeypatch, early_exit):
    code = "raise SystemExit(41)" if early_exit else "import time; time.sleep(15)"
    monkeypatch.setattr(client, "_RECEIPT_TIMEOUT", 3 if early_exit else .25)
    start = time.monotonic()
    with pytest.raises(OSError) as failure:
        client._detach([sys.executable, "-I", "-S", "-c", code], child_env(), b"x" * client.REQUEST_LIMIT)
    assert isinstance(failure.value, TimeoutError) is not early_exit
    assert time.monotonic() - start < 8
    assert len(children) == 1 and children[0].stdin.closed and children[0].returncode is not None


def test_worker_start_failure_has_no_live_child(children, monkeypatch):
    def fail(_):
        raise RuntimeError("cannot start thread")

    monkeypatch.setattr(client.Thread, "start", fail)
    with pytest.raises(RuntimeError):
        client._detach([sys.executable, "-I", "-S", "-c", "import time; time.sleep(15)"],
                       child_env(), b"{}\n")
    assert len(children) == 1 and children[0].stdin.closed and children[0].returncode is not None


@pytest.mark.parametrize("home", ["relative", "C:relative", r"\\server\share\user", r"Z:\user", r"C:\usr\..\user"])
def test_bad_destination_stops_before_retaining_team(windows, tmp_path, monkeypatch, home):
    native = client.ColonyClient(tmp_path, tmp_path / "host.exe", None,
                                 colony_env={"SystemRoot": r"C:\Windows", "HOME": home})
    monkeypatch.setattr(client, "Path", PureWindowsPath)
    with pytest.raises(ValueError):
        native._destination("a" * 64)


@pytest.mark.parametrize("home", [None, r"D:\Chosen Home"])
async def test_command_environments_and_exact_approved_handoff(windows, tmp_path, monkeypatch, home):
    source = {"SystemRoot": r"C:\Windows", "UserProfile": r"C:\Users\Sample Name", "OTHER": "private"}
    if home:
        source["HOME"] = home
    operator = tmp_path / "host.exe"
    pinned = []
    # Exercise a plain path and an exact executable through the same commands.
    if home:
        operator = client.ExactFile(operator, "a" * 64)
        monkeypatch.setattr(startup, "sys", SimpleNamespace(platform="win32"))
        loop_thread = get_ident()

        def hold(self, held, *, executable, materialize):
            assert get_ident() != loop_thread
            assert executable and not materialize and not pinned
            pinned.append(self.path)
            held.callback(pinned.pop)

        monkeypatch.setattr(client.ExactFile, "_windows_bytes", hold)
    native = client.ColonyClient(tmp_path, operator, tmp_path / "config", colony_env=source)
    selection = native._selection

    def check_pin():
        assert pinned == ([operator.path] if home else [])

    def read_settings(team):
        check_pin()
        return selection(team)

    monkeypatch.setattr(native, "_selection", read_settings)
    monkeypatch.setattr(client, "Path", PureWindowsPath)
    launch = str(uuid4())
    content = b"reviewed team"
    team = client.SelectedTeam("guide", 2, "briefing", hashlib.sha256(content).hexdigest(), content)
    path = tmp_path / "retained team"
    monkeypatch.setattr(client, "retained_file", lambda *_: path)
    models = {"anthropic": ["claude-opus-5-5"], "openai": ["gpt-6.1-sol"], "gemini": ["gemini-3.1-pro-preview"]}
    receipt = {"launch": launch, "team": team.digest, "inputs": "opaque"}
    replies = {"browser-models": [models], "browser-plan": [{"services": {}}, {"receipt": receipt}],
               "browser-control": [{"status": "absent"}]}
    calls = {}

    async def run(executable, action, *args, **kwargs):
        await asyncio.sleep(0)
        check_pin()
        assert executable == tmp_path / "host.exe"
        assert kwargs["creationflags"] == subprocess.CREATE_NO_WINDOW
        stdout = asyncio.StreamReader()
        for reply in replies[action]:
            stdout.feed_data(client._request(reply))
        stdout.feed_eof()
        stdin = None if action == "browser-models" else Mock(drain=AsyncMock(), is_closing=lambda: False)
        calls[action] = (list(args), kwargs["env"], stdin)
        return SimpleNamespace(stdin=stdin, stdout=stdout, wait=AsyncMock(return_value=0), returncode=None)

    monkeypatch.setattr(asyncio, "create_subprocess_exec", run)
    assert await native.guide_models() == models
    assert not pinned
    assert calls["browser-models"] == ([], {"SYSTEMROOT": r"C:\Windows", "RKAT_WORKER_THREADS": "2"}, None)
    assert await native.control(team.digest, {"action": "status"}) == {"status": "absent"}
    assert not pinned
    destination = PureWindowsPath(home or source["UserProfile"]) / ".local/state/meerkat/portable-teams" / team.digest
    target = ["--state-dir", destination, "--approved-sha256", team.digest]
    assert calls["browser-control"][0] == target
    plan = await native.plan(team)
    assert not pinned
    arguments, env, stdin = calls["browser-plan"]
    assert arguments == ["--team", path, "--project", team.project, *target, "--meerkat-config", tmp_path / "config"]
    assert env == calls["browser-control"][1] == {
        "SYSTEMROOT": source["SystemRoot"], "HOME": home or source["UserProfile"],
        "USERPROFILE": source["UserProfile"], "OTHER": "private", "RKAT_WORKER_THREADS": "2",
    }
    assert "RKAT_WORKER_THREADS" not in source
    recorded = []

    async def record():
        check_pin()
        stdin.close.assert_called_once()
        recorded.append(launch)

    def detach(args, host_env, data):
        check_pin()
        assert recorded == [launch]
        assert args == [tmp_path / "host.exe", "browser-host", *arguments]
        assert host_env == env and data == client._request(receipt)
        return client.LaunchExit()

    monkeypatch.setattr(client, "_detach", detach)
    await plan.deploy(launch, before_launch=record)
    assert not pinned
    stdin.write.assert_called_once_with(client._request({"action": "deploy", "launch": launch}))


def approved_plan(tmp_path, monkeypatch):
    monkeypatch.setattr(startup, "sys", SimpleNamespace(platform="win32"))
    exact = client.ExactFile(tmp_path / "host.exe", "a" * 64)
    native = client.ColonyClient(tmp_path, exact, tmp_path / "config", colony_env={"SystemRoot": r"C:\Windows"})
    stdout = asyncio.StreamReader()
    stdout.feed_data(b'{"receipt":{"token":"approved"}}\n')
    stdout.feed_eof()
    stdin = Mock(drain=AsyncMock())
    stdin.is_closing = lambda: stdin.close.called
    process = SimpleNamespace(stdin=stdin, stdout=stdout, wait=AsyncMock(return_value=0), returncode=None)
    return client.ColonyPlan(native, process, [], {}, None, native._env)


async def test_missing_pin_consumes_receipt_without_recording_or_starting(windows, tmp_path, monkeypatch):
    plan = approved_plan(tmp_path, monkeypatch)
    monkeypatch.setattr(client.ExactFile, "_windows_bytes", Mock(side_effect=FileNotFoundError))
    monkeypatch.setattr(client, "_detach", Mock(side_effect=AssertionError))
    record = AsyncMock()
    with pytest.raises(client.ColonyError):
        await plan.deploy(str(uuid4()), before_launch=record)
    assert plan.closed
    with pytest.raises(client.ColonyError, match="Review this team again"):
        await plan.deploy(str(uuid4()), before_launch=record)
    record.assert_not_awaited()
    client._detach.assert_not_called()


@pytest.mark.parametrize("pause", ["verify", "select", "detach"])
async def test_cancel_joins_worker_before_unpinning(windows, tmp_path, monkeypatch, pause):
    plan = approved_plan(tmp_path, monkeypatch)
    loop = asyncio.get_running_loop()
    started, resume, released = asyncio.Event(), Event(), Event()
    calls = []

    def step(name):
        calls.append(name)
        if name == pause:
            loop.call_soon_threadsafe(started.set)
            assert resume.wait(5)
            assert not released.is_set()

    def verify(self, held, **kwargs):
        held.callback(released.set)
        step("verify")

    def selection(team):
        step("select")
        return {}, plan._env

    def detach(*args):
        step("detach")
        return client.LaunchExit()

    monkeypatch.setattr(client.ExactFile, "_windows_bytes", verify)
    monkeypatch.setattr(plan._client, "_selection", selection)
    monkeypatch.setattr(client, "_detach", detach)
    task = asyncio.create_task(plan.deploy(str(uuid4())))
    try:
        await asyncio.wait_for(started.wait(), 3)
        for _ in range(2):
            task.cancel()
            await asyncio.sleep(0)
            assert not task.done() and not released.is_set()
    finally:
        resume.set()
    with pytest.raises(asyncio.CancelledError):
        await asyncio.wait_for(task, 3)
    assert plan.closed and released.is_set()
    assert calls == ["verify", "select", "detach"][:calls.index(pause) + 1]
