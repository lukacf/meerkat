"""Exercise actual Forge browser downloads with the compiled Connect operator on Linux."""
import hashlib
import http.server
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

from acceptance import CONFIG, HERE, PIN, Provider, prepare_running_read

FORGE = HERE.parents[4] / "meta/installer"


def download(root):
    # Reserve the loopback port through startup. Never use the operator's real Forge state.
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        address = listener.getsockname()
        env = dict(HOME=str(root), META_FORGE_HOME=str(root / "forge"), PATH=os.defpath)
        command = [sys.executable, "-B", "-m", "uvicorn", "launchkit.server:app",
                   "--fd", str(listener.fileno()), "--log-level", "warning"]
        with subprocess.Popen(command, cwd=FORGE, env=env, pass_fds=(listener.fileno(),)) as forge:
            try:
                deadline = time.monotonic() + 30
                while True:
                    if forge.poll() is not None or time.monotonic() > deadline:
                        raise RuntimeError("Forge did not start")
                    try:
                        with socket.create_connection(address, timeout=1):
                            break
                    except ConnectionRefusedError:
                        time.sleep(0.1)
                subprocess.run(["node", HERE / "forge_download.mjs", f"http://127.0.0.1:{address[1]}",
                                root], check=True, timeout=120)
            finally:
                forge.send_signal(signal.SIGINT)
                try:
                    forge.wait(timeout=20)
                except subprocess.TimeoutExpired:
                    forge.kill()
                    raise
            assert forge.returncode in (0, -signal.SIGINT), forge.returncode


def exercise(binary, root):
    # Forge has exited. The team must still work in an independent host.
    env = dict(HOME=str(root), PATH=os.defpath, XDG_CONFIG_HOME=str(root / "config"),
               OPENAI_API_KEY="fixture-only", RUST_MIN_STACK="16777216")
    for variant in ("mixed", "optional", "startup"):
        team = root / f"{variant}.json"
        digest = hashlib.sha256(team.read_bytes()).hexdigest()
        if variant == "mixed":
            assert digest == PIN, "the browser export differs from the reviewed example"
        args = [binary, "--team", team, "--project", "launch-brief", "--approved-sha256", digest, "--check"]
        if variant != "optional":
            refused = subprocess.run(args, env=env, cwd=root, capture_output=True, timeout=15)
            assert refused.returncode and b"messages.history" in refused.stderr, refused.stderr
            args.extend(["--destination", HERE / "launch-brief.history.json"])
        report = json.loads(subprocess.check_output(args, env=env, cwd=root, timeout=15))
        assert len(report["startup_reads"]) == int(variant != "optional")
        assert len(report["unconfigured_reads"]) == int(variant != "startup")
        assert not report["optional_reads"]

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        server.reads, server.replies, server.calls, server.paths = {}, {}, [], []
        config = root / "loopback.toml"
        config.write_text(CONFIG.format(port=server.server_port))
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            prepare_running_read(binary, root, config, env, server, team=root / "mixed.json")
        finally:
            server.shutdown()
            worker.join()


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so the acceptance checks execute.")
    with tempfile.TemporaryDirectory() as tmp:
        download(Path(tmp))
        exercise(Path(sys.argv[1]).resolve(), Path(tmp))
