"""The Windows runtime stream contract over real Python pipes, without an OS service."""
import asyncio
import json
from pathlib import Path
import sys

import httpx
import pytest

from launchkit import deployment, deployment_application_bootstrap, deployment_worker as worker


ROOT = Path(worker.__file__).parent
DEFINITION = {"agents": [{"identity": "lead:main"}]}
# Use the generated application's actual startup reporting and stop listener.
# Only the native runtime and the HTTP observation are stand-ins.
APP = f"""
import asyncio, json, os, pathlib, sys
from types import SimpleNamespace
sys.path[:0] = {[str(ROOT / "templates_v2"), str(ROOT / "templates"), str(ROOT)]!r}
import app

class Runtime:
    rust_http_base_url = "http://127.0.0.1:18186"
    gateway_shutdown_horizon_ms = 1234
    async def identity_bootstrap_status(self):
        observed = dict(complete=True, ready=True, counts=dict(broken=0),
                        identities={{"lead:main": {{"state": "ready"}}}})
        return SimpleNamespace(ready=True, complete=True, counts=SimpleNamespace(broken=0),
                               to_dict=lambda: observed)

async def run():
    stop = asyncio.Event()
    app._install_runtime_stop(stop)
    assert sys.stdin.buffer.read() == b""
    assert "FORGE_TEST_SECRET" not in os.environ
    print("normal log", flush=True)
    os.write(1, b'{{"refused":"log only"}}\\n')
    app.report_startup_step("application_loaded")
    if not pathlib.Path("pending").exists():
        await app.report_host_readiness(Runtime(), stop=stop)
    await asyncio.wait_for(app.await_service_shutdown(stop, None), 5)
    await asyncio.sleep(.01)
    pathlib.Path("cleaned").write_text(str(os.getpid()))

asyncio.run(run())
"""


@pytest.fixture
def runtime(tmp_path, monkeypatch):
    (tmp_path / "app.py").write_text(APP)
    (tmp_path / ".mobkit").mkdir()
    deployment.write_private_settings(tmp_path, {"MOBKIT_PORT": "18186"})
    monkeypatch.setenv("FORGE_TEST_SECRET", "never forward")
    monkeypatch.setattr(worker, "_WINDOWS", True)
    receipt = {"deployment_id": "local", "destination": str(tmp_path), "package_sha256": "fixture"}
    rows = []

    def record(directory, *args, **values):
        receipt.update(values)
        rows.append(values)
        return receipt.copy()

    monkeypatch.setattr(worker, "read_receipt", lambda _: receipt.copy())
    monkeypatch.setattr(worker, "journal", record)
    monkeypatch.setattr(worker, "update_receipt", record)
    monkeypatch.setattr(worker, "require_available_console_port", lambda _: {})
    monkeypatch.setattr(deployment_application_bootstrap, "require_bootstrap_history_settled", lambda *a, **kw: None)
    # Use this test interpreter directly. No service, gateway or venv redirector.
    spawn = worker.spawn_owned_worker

    async def launch(executable, *args, **kwargs):
        assert Path(executable) == tmp_path / ".venv/Scripts/python.exe"
        assert "pass_fds" not in kwargs
        return await spawn(sys.executable, *args, **kwargs)

    monkeypatch.setattr(worker, "spawn_owned_worker", launch)
    return worker.Supervisor(tmp_path), receipt, rows


@pytest.mark.parametrize("pending", [False, True])
async def test_windows_readiness_and_cooperative_stop(runtime, tmp_path, monkeypatch, pending):
    supervisor, receipt, rows = runtime
    checked = []
    if pending:
        (tmp_path / "pending").touch()

    async def health(client, url, *, headers):
        checked.append(url)
        return httpx.Response(200, json={"identities": DEFINITION["agents"]})

    monkeypatch.setattr(worker, "console_health_headers", lambda _: {})
    monkeypatch.setattr(httpx.AsyncClient, "get", health)
    task = asyncio.create_task(supervisor.start(DEFINITION))
    try:
        async with asyncio.timeout(8):
            while not task.done() and not (receipt.get("startup_steps") if pending else receipt.get("status") == "running"):
                await asyncio.sleep(.01)
            if task.done():
                await task
            pid = supervisor.child.pid
            assert receipt["runtime_pid"] == pid
            assert any(row.get("startup_steps") for row in rows)
            if pending:
                assert not checked and receipt["health"] == "unknown"
            else:
                assert checked == ["http://127.0.0.1:18186/console/identities"]
                assert receipt["health"] == "ready" and receipt["gateway_shutdown_horizon_ms"] == 1234
            supervisor.stop.set()
            if pending:
                with pytest.raises(asyncio.CancelledError):
                    await task
            else:
                await task
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)
    assert supervisor.child is None
    assert (tmp_path / "cleaned").read_text() == str(pid)
    assert [row["text"] for row in supervisor.logs] == ["normal log", '{"refused":"log only"}']


@pytest.mark.parametrize("matching", [False, True])
async def test_isolated_start_preserves_arguments_and_checks_pid_before_entry(tmp_path, matching):
    args = ("-I", "-c", """import json, pathlib
assert sys.flags.isolated and sys.argv[1:] == ["one", "two"]
pathlib.Path("entered").touch()
os.write(int(os.environ["MOBKIT_LAUNCH_READY_FD"]), b'{"progress":{"step":"runtime_ready"}}\\n')
""", "one", "two")
    process = await asyncio.create_subprocess_exec(sys.executable, *worker._windows_runtime_arguments(args),
        cwd=tmp_path, stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE)
    out, err = await asyncio.wait_for(process.communicate(f"{process.pid if matching else 0}\n".encode()), 5)
    assert not err and (tmp_path / "entered").exists() == matching
    if matching:
        assert process.returncode == 0 and json.loads(out) == {"progress": {"step": "runtime_ready"}}
    else:
        assert process.returncode != 0 and "redirector" in worker.startup_refusal(out)


async def test_windows_no_clean_exit_keeps_child_handle(runtime, tmp_path):
    supervisor, _, _ = runtime
    process = await asyncio.create_subprocess_exec(sys.executable, "-I", "-c",
        "import sys, time; sys.stdin.buffer.read(); time.sleep(.15); sys.exit(1)",
        stdin=asyncio.subprocess.PIPE, cwd=tmp_path)
    supervisor.child = supervisor._windows_runtime = process
    try:
        with pytest.raises(RuntimeError, match="did not confirm exit"):
            await supervisor.cleanup_child(process, timeout=.01)
        assert supervisor.child is process
    finally:
        await asyncio.wait_for(process.wait(), 5)
    with pytest.raises(RuntimeError, match="clean shutdown"):
        await supervisor.cleanup_child(process, timeout=1)
    assert supervisor.child is process


async def test_cancelled_spawn_never_admits_child(runtime, tmp_path, monkeypatch):
    supervisor, _, _ = runtime
    spawn = supervisor.spawn_child
    (tmp_path / "app.py").write_text('from pathlib import Path; Path("entered").touch()')

    async def interrupted(*args, **kwargs):
        process, _ = await spawn(*args, **kwargs)
        return process, True

    monkeypatch.setattr(supervisor, "spawn_child", interrupted)
    with pytest.raises(asyncio.CancelledError):
        await asyncio.wait_for(supervisor.start(DEFINITION), 5)
    assert supervisor.child is None
    assert not (tmp_path / "entered").exists()


async def test_wrong_pid_readiness_still_refuses_and_stops_original_runtime(runtime, tmp_path):
    supervisor, receipt, _ = runtime
    (tmp_path / "app.py").write_text(APP.replace(
        "await app.report_host_readiness(Runtime(), stop=stop)",
        """fd = int(os.environ.pop("MOBKIT_LAUNCH_READY_FD"))
        os.write(fd, b'{"pid":0}\\n')
        os.close(fd)"""))
    with pytest.raises(ValueError, match="owned startup evidence"):
        await asyncio.wait_for(supervisor.start(DEFINITION), 8)
    assert receipt["health"] == "unknown" and not receipt.get("console_url")
    assert supervisor.child is None and (tmp_path / "cleaned").read_text() == str(receipt["runtime_pid"])
