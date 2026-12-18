"""Run a saved team straight from the local Forge browser with no download."""
import asyncio
from contextlib import contextmanager
from datetime import datetime, timedelta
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
from zoneinfo import ZoneInfo

from acceptance import CONFIG, Provider
from busy_acceptance import prompt
from daily_acceptance import DAILY, SCHEDULES, review_prompt
from forge_acceptance import operator_environment
from guided_download import TEAM, exercise


def wait_for_selection(child, project, team):
    output = bytearray()
    until = time.monotonic() + 90
    while f"Type open {project} to approve this exact team and continue > ".encode() not in output:
        assert select.select([child.stdout], [], [], max(0, until - time.monotonic()))[0], output
        chunk = os.read(child.stdout.fileno(), 8192)
        assert chunk, output
        output.extend(chunk)
    assert hashlib.sha256(team.read_bytes()).hexdigest().encode() in output
    assert b"Team ready" not in output


@contextmanager
def open_from_browser(binary, root, node, server, daily, start, *, studio=False):
    project = "daily-arcade" if studio else "launch-desk"
    team = TEAM.parent / "studio.json" if studio else TEAM
    flow = "prototype" if studio else "briefing"
    zone = "UTC" if studio else "Europe/Stockholm"
    env = operator_environment(root)
    env["META_FORGE_HOME"] = str(root / "forge")
    if os.getenv("CHROME_EXECUTABLE"):
        env["CHROME_EXECUTABLE"] = os.environ["CHROME_EXECUTABLE"]
    if studio:
        env["CONNECT_LOCAL_STUDIO"] = "1"
    if os.getenv("CONNECT_GUIDE_GATEWAY"):
        env["CONNECT_GUIDE_GATEWAY"] = str(Path(os.environ["CONNECT_GUIDE_GATEWAY"]).resolve(strict=True))
        env["CONNECT_GUIDE_REVISION"] = os.environ["CONNECT_GUIDE_REVISION"]
    if daily:
        env["CONNECT_DAILY_START"] = start
    schedules = []
    args = [sys.executable, "-B", Path(__file__).resolve(), binary, root, node]
    with subprocess.Popen(args, cwd=root, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as child:
        closing = False

        def command(line, *, challenge=None, exit_operator=False):
            nonlocal closing
            child.stdin.write((line + "\n").encode())
            child.stdin.flush()
            if exit_operator:
                closing = True
                return
            if challenge is not None:
                return review_prompt(child, challenge)
            return prompt(child, 60)

        try:
            wait_for_selection(child, project, team)
            assert not server.calls
            setup = "open launch-desk\nrelease_calendar\nCommunity garden Friday\nlaunch_history\nSeeds on Thursday\nlaunch-desk"
            if studio:
                setup = "open daily-arcade\nread_ideas\nlocal idea\ndaily-arcade"
            if daily:
                child.stdin.write((setup + "\n").encode())
                child.stdin.flush()
                output = bytearray()
                deadline = time.monotonic() + 60
                while not (challenge := DAILY.search(output.decode(errors="replace"))):
                    assert select.select([child.stdout], [], [], max(0, deadline - time.monotonic()))[0], output
                    chunk = os.read(child.stdout.fileno(), 8192)
                    assert chunk, output
                    output.extend(chunk)
                review = output.decode()
                assert all(word in review for word in (start, zone, flow)), review
                assert not server.calls and "saved. Keep this operator" not in review
                ready = review + command(challenge.group(1) if daily == "approve" else "")
                listing = command("/schedules")
                schedules = SCHEDULES.findall(listing)
                assert len(schedules) == int(daily == "approve"), listing
                if schedules:
                    assert start in listing and zone in listing and flow in listing, listing
                print(f"Daily draft reached the terminal. Decision {daily}. Schedule count {len(schedules)}.")
            else:
                ready = command(setup)
            assert "Team ready." in ready and not server.calls, ready
            yield command, schedules
            if not closing:
                child.stdin.write(b"/quit\n")
                child.stdin.flush()
            tail, _ = child.communicate(timeout=60 if closing else 30)
            assert child.returncode == 0 and b"operator exited with status 0" in tail, tail
            if "CONNECT_GUIDE_GATEWAY" in env:
                assert b"Native Guide completed" in tail, tail
                print(f"Native Guide completed {7 if studio else 2} browser turns through the selected RPC gateway.")
            if closing:
                assert b"Background team ready." in tail, tail
        finally:
            if child.poll() is None:
                child.kill()


def verify(binary, root, node, server):
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=server.server_port))
    server.calls, server.paths = [], []
    server.reads = {0: "launch_history", 2: "release_calendar"}
    server.replies = {1: "Thursday for seeds.", 3: "Check the calendar for Friday."}
    daily = os.getenv("CONNECT_REVIEW_DAILY", "")
    assert daily in ("", "approve", "cancel")
    # Keep the chosen start well outside this exercise even on a clock change.
    start = (datetime.now(ZoneInfo("Europe/Stockholm")) + timedelta(hours=6)).strftime("%H:%M")
    env = operator_environment(root)
    with open_from_browser(binary, root, node, server, daily, start) as (command, schedules):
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
    assert "Thursday for seeds." in json.dumps(server.calls[2]["input"])
    for index, request in enumerate(server.calls):
        names = {tool["name"] for tool in request["tools"]}
        assert ("launch_history" in names) == (index < 2)
        assert ("release_calendar" in names) == (index >= 2)
    print("Opened the accepted team directly from Chromium. Two scoped reads and a workflow completed.")
    snapshot, = (root / "forge/local-teams").glob("*.team.json")
    line = "launch-desk " + hashlib.sha256(TEAM.read_bytes()).hexdigest()
    result = subprocess.run([binary, "open", snapshot, "--meerkat-config", config], cwd=root, env=env,
                            capture_output=True, text=True, input=f"{line}\n/schedules\n{status}\n/quit\n", timeout=45)
    assert result.returncode == 0 and "Check the calendar for Friday" in result.stdout, result.stderr
    assert SCHEDULES.findall(result.stdout) == schedules and "to schedule, or press Enter" not in result.stdout
    assert len(server.calls) == 4
    print("Reopened the same team with Forge stopped. The completed run survived without replay.")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O to enable acceptance assertions.")
    if len(sys.argv) == 4 and os.getenv("CONNECT_GUIDE_GATEWAY"):
        from native_guide import interview
        interview(Path(sys.argv[2]), sys.argv[3], Path(sys.argv[1]))
    elif len(sys.argv) == 4:
        asyncio.run(exercise(Path(sys.argv[2]), sys.argv[3], os.getenv("CONNECT_LOCAL_STUDIO") == "1",
                             Path(sys.argv[1]),
                             daily_start=os.getenv("CONNECT_DAILY_START", "")))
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
        raise SystemExit("Usage: local_acceptance.py PATH_TO_MEERKAT_COLONY")
