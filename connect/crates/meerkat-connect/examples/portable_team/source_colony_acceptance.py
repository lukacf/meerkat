"""Exercise the source launcher and a saved local plan with no external model.

Run from the checkout with the Forge Python environment after
./meta-forge serve --colony --prepare-only. Uses the existing build cache.
"""
import hashlib
import http.server
import json
import os
from pathlib import Path
import pty
import select
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

import httpx

from acceptance import CONFIG, Provider
from forge_acceptance import FORGE
from guided_download import PLAN, TEAM


def exercise(root, model):
    sys.path.insert(0, str(FORGE))
    from launchkit.guide_store import GuideStore
    from launchkit.guide_sdk import SELECTED_VERSION

    saved = GuideStore(root / "forge").create(dict(
        status="ready", proposal=None, blueprint=json.loads(PLAN.read_bytes())))
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    origin = f"http://127.0.0.1:{port}"
    config = root / "colony settings.toml"
    config.write_text(CONFIG.format(port=model.server_port).replace("OPENAI_API_KEY", "STUDIO_FIXTURE"))
    model.calls, model.paths, model.reads, model.replies = [], [], {}, {}
    env = {key: value for key, value in os.environ.items() if key in {
        "PATH", "CARGO_HOME", "CARGO_TARGET_DIR", "CARGO_BUILD_JOBS", "RUST_LANE_ID",
        "RUSTUP_HOME", "RUSTUP_TOOLCHAIN", "RUSTFLAGS", "TMPDIR", "RUSTC_WRAPPER"}}
    env.setdefault("RUSTUP_HOME", str(Path.home() / ".rustup"))
    env.setdefault("XDG_CACHE_HOME", os.getenv("XDG_CACHE_HOME", str(Path.home() / ".cache")))
    # The Guide needs a configured provider to warm up its real roster.
    # Do not forward any caller credentials or send any Guide turns.
    env.update(HOME=str(root), OPENAI_API_KEY="guide-fixture-only", STUDIO_FIXTURE="fixture-only",
               RUST_MIN_STACK="16777216", CARGO_NET_OFFLINE="true",
               HTTPS_PROXY="http://127.0.0.1:1", HTTP_PROXY="http://127.0.0.1:1",
               NO_PROXY="127.0.0.1,localhost,::1")
    launch = [FORGE / "meta-forge", "serve", "--colony", "--inherit-provider-env", "--colony-config", config,
              "--port", str(port), "--home", root / "forge", "--find-reads", "private-finder"]
    master, slave = pty.openpty()

    def until(marker, seconds=60):
        data = bytearray()
        deadline = time.monotonic() + seconds
        while marker not in data:
            assert select.select([master], [], [], max(0, deadline - time.monotonic()))[0], data[-1000:]
            try:
                chunk = os.read(master, 16384)
            except OSError as exc:
                raise AssertionError(data[-1000:]) from exc
            assert chunk, data[-1000:]
            data.extend(chunk)
        return data

    try:
        with subprocess.Popen(launch, cwd=root, env=env, stdin=slave, stdout=slave, stderr=slave,
                              start_new_session=True) as child, httpx.Client(
                base_url=origin, headers={"Origin": origin}, trust_env=False, timeout=30) as client:
            try:
                os.close(slave)
                slave = None
                until(origin.encode(), 240)
                deadline = time.monotonic() + 20
                while True:
                    try:
                        response = client.get("/api/workbench")
                        break
                    except httpx.ConnectError:
                        assert child.poll() is None and time.monotonic() < deadline
                        time.sleep(0.1)
                workbench = response.raise_for_status().json()
                assert workbench["local_team_terminal"] is True
                runtime = workbench["capabilities"]["guide_runtime"]
                assert runtime["version"] == runtime["core_version"] == SELECTED_VERSION
                tools = root / "forge/colony-tools"
                assert (tools / ("rpc_gateway-" + runtime["gateway_sha256"])).is_file()
                assert str(root) not in json.dumps(runtime)
                ready = client.post("/api/architect/start", timeout=330)
                if ready.status_code != 200:
                    status = client.get("/api/architect/status").raise_for_status().json()
                    raise AssertionError((ready.status_code, ready.text, status["startup_phase"],
                                          status["startup_error_kind"], status["startup_error_code"]))
                assert ready.json()["status"] == "ready"
                assert set(ready.json()["identities"]) == {
                    "architect:main", "connectors:main", "reviewer:main", "visualizer:main"}
                print("Forge started the matched native Guide and all four setup members.", flush=True)

                digest = hashlib.sha256(TEAM.read_bytes()).hexdigest()
                reply = client.post("/api/guide/" + saved["id"] + "/local-team",
                                    json={"version": saved["version"], "sha256": digest})
                assert reply.status_code == 202 and reply.json() == {"status": "sent_to_terminal"}
                assert digest.encode() in until(b"Type open launch-desk to approve this exact team and continue > ")
                os.write(master, b"open launch-desk\n")
                review = until(b"Unique tool name")
                assert b"/find" in review
                os.write(master, b"release_calendar\nFriday\nlaunch_history\nThursday\n")
                until(b"save privately and start setup > ")
                assert not model.calls
                os.write(master, b"launch-desk\n")
                assert b"Team ready" in until(b"operator > ")
                os.write(master, b"Summarize this launch.\n")
                assert b"Test reply 0" in until(b"operator > ")
                assert len(model.calls) == 1
                os.write(master, b"/quit\n")
                assert b"status 0" in until(b"Choose Review team JSON")
                print("Approved the team and both reads. The real host answered via the loopback model.")
                stopped = client.post("/api/architect/stop", timeout=60).raise_for_status().json()
                assert stopped["status"] == "stopped" and stopped["identities"] == []
                os.killpg(child.pid, signal.SIGINT)
                assert child.wait(timeout=40) in (0, -signal.SIGINT)
            finally:
                if child.poll() is None:
                    os.killpg(child.pid, signal.SIGKILL)
                    child.wait()
    finally:
        os.close(master)
        if slave is not None:
            os.close(slave)


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 1:
        raise SystemExit("Run with the Forge Python environment without -O.")
    with tempfile.TemporaryDirectory() as temp, http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0), Provider) as server:
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            exercise(Path(temp).resolve(), server)
        finally:
            server.shutdown()
            worker.join()
