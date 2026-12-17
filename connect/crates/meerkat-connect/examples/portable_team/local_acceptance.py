"""Run a saved team straight from the local Forge browser with no download."""
import asyncio
import hashlib
import http.server
import json
import os
from pathlib import Path
import re
import select
import shutil
import subprocess
import sys
import tempfile
import threading
import time

from acceptance import CONFIG, Provider
from busy_acceptance import prompt
from forge_acceptance import operator_environment
from guided_download import TEAM, exercise


def wait_for_selection(child):
    output = bytearray()
    until = time.monotonic() + 90
    while b"Type open launch-desk to approve this exact team and continue > " not in output:
        assert select.select([child.stdout], [], [], max(0, until - time.monotonic()))[0], output
        chunk = os.read(child.stdout.fileno(), 8192)
        assert chunk, output
        output.extend(chunk)
    assert hashlib.sha256(TEAM.read_bytes()).hexdigest().encode() in output
    assert b"Team ready" not in output


def verify(binary, root, node, server):
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=server.server_port))
    env = operator_environment(root)
    env["META_FORGE_HOME"] = str(root / "forge")
    if os.getenv("CHROME_EXECUTABLE"):
        env["CHROME_EXECUTABLE"] = os.environ["CHROME_EXECUTABLE"]
    server.calls, server.paths = [], []
    server.reads = {0: "launch_history", 2: "release_calendar"}
    server.replies = {1: "Thursday for seeds.", 3: "Check the calendar for Friday."}
    args = [sys.executable, "-B", Path(__file__).resolve(), binary, root, node]
    with subprocess.Popen(args, cwd=root, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as child:
        def command(line):
            child.stdin.write((line + "\n").encode())
            child.stdin.flush()
            return prompt(child, 60)

        try:
            wait_for_selection(child)
            assert not server.calls
            ready = command("open launch-desk\nrelease_calendar\nCommunity garden Friday\nlaunch_history\nSeeds on Thursday\nlaunch-desk")
            assert "Team ready." in ready and not server.calls, ready
            result = command('/run briefing {"topic":"seeds"}')
            status = "/status " + re.search(r"/status ([a-f0-9-]+)", result).group(1)
            until = time.monotonic() + 60
            while True:
                result = command(status)
                if "   completed" in result:
                    break
                assert time.monotonic() < until and "failed" not in result, result
                time.sleep(0.25)
            assert "Check the calendar for Friday" in result and len(server.calls) == 4
            child.stdin.write(b"/quit\n")
            child.stdin.flush()
            tail, _ = child.communicate(timeout=30)
            assert child.returncode == 0 and b"operator exited with status 0" in tail, tail
        finally:
            if child.poll() is None:
                child.kill()

    assert "Thursday for seeds." in json.dumps(server.calls[2]["input"])
    for index, request in enumerate(server.calls):
        names = {tool["name"] for tool in request["tools"]}
        assert ("launch_history" in names) == (index < 2)
        assert ("release_calendar" in names) == (index >= 2)
    print("Opened the accepted team directly from Chromium. Two scoped reads and a workflow completed.")
    snapshot, = (root / "forge/local-teams").glob("*.team.json")
    line = "launch-desk " + hashlib.sha256(TEAM.read_bytes()).hexdigest()
    result = subprocess.run([binary, "open", snapshot, "--meerkat-config", config], cwd=root, env=env,
                            capture_output=True, text=True, input=f"{line}\n{status}\n/quit\n", timeout=45)
    assert result.returncode == 0 and "Check the calendar for Friday" in result.stdout, result.stderr
    assert len(server.calls) == 4
    print("Reopened the same team with Forge stopped. The completed run survived without replay.")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O to enable acceptance assertions.")
    if len(sys.argv) == 4:
        asyncio.run(exercise(Path(sys.argv[2]), sys.argv[3], False, Path(sys.argv[1])))
    elif len(sys.argv) == 2:
        with tempfile.TemporaryDirectory() as tmp, \
                http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as fixture:
            worker = threading.Thread(target=fixture.serve_forever)
            worker.start()
            try:
                verify(Path(sys.argv[1]).resolve(), Path(tmp).resolve(), shutil.which("node"), fixture)
            finally:
                fixture.shutdown()
                worker.join()
    else:
        raise SystemExit("Usage: local_acceptance.py PATH_TO_PORTABLE_TEAM")
