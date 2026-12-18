"""Run one real UTC occurrence with python3 -B daily_acceptance.py PATH_TO_MEERKAT_COLONY.

Set CONNECT_GUIDED_INTERVIEW=1 to take the briefing and review line from Forge.
The operator exits and reopens before the chosen minute, normally 1–2 minutes away.
CONNECT_DAILY_DRAIN=1 also shuts down with the first model response outstanding.
CONNECT_DAILY_CRASH=1 instead kills the test host before the first response.
"""
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import re
import select
import subprocess
import sys
import tempfile
import threading
import time

from acceptance import CONFIG, HERE, Provider
from busy_acceptance import prompt
from forge_acceptance import operator_environment


TEAM = HERE.parents[1] / "tests/fixtures/portable/briefing.json"
DESTINATION = HERE / "paired.snapshots.json"
RESEARCH = "Channel reports Thursday. The seed exchange is unconfirmed."
EDIT = "Calendar confirms Friday at 10 a.m. Flag the conflicting dates."
UUID = r"[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}"
SCHEDULES = re.compile(rf"\bSchedule ({UUID})\b")
RUNS = re.compile(rf"\bRun ({UUID})\b")
DAILY = re.compile(r"Type (daily [0-9a-f]{64}) to schedule, or press Enter to cancel > $")
REMOVE = re.compile(rf"Type (remove {UUID}) to stop future runs > $")


class TimedProvider(Provider):
    def do_POST(self):
        if not self.server.started.is_set():
            self.server.first_request = time.time()
            self.server.started.set()
            assert self.server.proceed.wait(60), "Host did not stop with the active run"
            if self.server.crash:
                # The original connection was lost before any reply or tool call.
                return
        super().do_POST()


def review_prompt(child, pattern):
    """A duplicate can return directly to the operator without another challenge."""
    output = bytearray()
    deadline = time.monotonic() + 60
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([child.stdout], [], [], remaining)[0]:
            raise TimeoutError(f"Missing review prompt after {output!r}")
        chunk = os.read(child.stdout.fileno(), 8192)
        if not chunk:
            raise RuntimeError(f"Operator stopped during review: {output!r}")
        output.extend(chunk)
        if output.endswith(b" > "):
            text = output.decode()
            match = pattern.search(text)
            assert match or text.endswith("operator > "), text
            return text, match.group(1) if match else None


@contextlib.contextmanager
def session(args, root, *, drain=None, crash=False):
    with subprocess.Popen(args, cwd=root, env=operator_environment(root), stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as child:
        def command(line, *, cancel=False, duplicate=False):
            child.stdin.write((line + "\n").encode())
            child.stdin.flush()
            if line.startswith(("/daily ", "/unschedule ")):
                daily = line.startswith("/daily ")
                review, answer = review_prompt(child, DAILY if daily else REMOVE)
                if answer is None:
                    assert duplicate, review
                    return review
                if daily:
                    assert all(part in review for part in (line.split()[1], "briefing", "seed-library")), review
                else:
                    assert answer == "remove " + line.split()[1], review
                child.stdin.write(b"\n" if cancel else (answer + "\n").encode())
                child.stdin.flush()
            return prompt(child, 60)

        try:
            ready = prompt(child, 90)
            assert "Team ready. Entrypoint research:main." in ready, ready
            yield command
            if crash:
                child.kill()
                child.wait(timeout=10)
                drain.set()
                return
            child.stdin.write(b"/quit\n")
            child.stdin.flush()
            if drain is not None:
                try:
                    deadline = time.monotonic() + 15
                    output = bytearray()
                    while b"Waiting for scheduled work" not in output:
                        assert select.select([child.stdout], [], [], max(0, deadline - time.monotonic()))[0], output
                        chunk = os.read(child.stdout.fileno(), 8192)
                        assert chunk, output
                        output.extend(chunk)
                finally:
                    drain.set()
            assert child.wait(timeout=45) == 0
        finally:
            if child.poll() is None:
                child.kill()


def check_calls(server):
    assert server.paths == ["/v1/responses"] * 4, server.paths
    for index, request in enumerate(server.calls):
        names = {tool["name"] for tool in request["tools"]}
        assert ("launch_history" in names) == (index < 2), names
        assert ("release_calendar" in names) == (index >= 2), names
        assert not any("schedule" in name for name in names), names
    inputs = [json.dumps(request["input"]) for request in server.calls]
    assert "seed-library" in inputs[0] and "seed-library" in inputs[2]
    assert "basil" in inputs[1] and RESEARCH in inputs[2]
    assert "basil" not in inputs[2] and "basil" not in inputs[3]
    assert "Community garden" in inputs[3]


def check_interrupted(args, root, server, schedule, run):
    # A member turn and a workflow have distinct recovery semantics. The
    # former can resume while Core cancels the latter on loss of custody.
    with session(args, root) as command:
        deadline = time.monotonic() + 150
        while True:
            listing = command("/schedules")
            assert SCHEDULES.findall(listing) == [schedule] and not RUNS.search(listing), listing
            if "DeliveryFailed" in listing and len(server.calls) >= 2:
                break
            assert time.monotonic() < deadline, listing
            time.sleep(0.5)
        assert f"Check /status {run}" in listing and "member turn can resume" in listing, listing
        status = command("/status " + run)
        assert f"Workflow briefing run {run}   canceled" in status, status
        command("/unschedule " + schedule)
    with session(args, root) as command:
        assert not SCHEDULES.search(command("/schedules"))
        assert "   canceled" in command("/status " + run)
    assert server.paths == ["/v1/responses"] * 2, server.paths
    for request in server.calls:
        tools = {tool["name"] for tool in request["tools"]}
        assert "launch_history" in tools and "release_calendar" not in tools, tools
        assert not any("schedule" in name for name in tools), tools
    assert "seed-library" in json.dumps(server.calls[0]["input"])
    assert "basil" in json.dumps(server.calls[1]["input"])
    print(f"Run {run} canceled. The interrupted researcher turn resumed. No editor step or second replay.")


def exercise(binary, root, server, team, review_line):
    project, digest = review_line.split()
    assert project == "launch-desk" and team.read_bytes() == TEAM.read_bytes()
    assert hashlib.sha256(team.read_bytes()).hexdigest() == digest
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=server.server_port))
    destination = root / "reviewed-destination.json"
    destination.write_bytes(DESTINATION.read_bytes())
    args = [binary, "--team", team, "--approved-sha256", digest, "--project", project,
            "--destination", destination, "--destination-sha256", hashlib.sha256(DESTINATION.read_bytes()).hexdigest(),
            "--meerkat-config", config, "--state-dir", root / "state", "--interactive"]
    server.reads = {0: "launch_history", 2: "release_calendar"}
    server.replies = {1: RESEARCH, 3: EDIT}
    server.calls, server.paths = [], []
    server.started = threading.Event()
    server.proceed = threading.Event()
    server.crash = os.getenv("CONNECT_DAILY_CRASH") == "1"
    drain = server.crash or os.getenv("CONNECT_DAILY_DRAIN") == "1"
    if not drain:
        server.proceed.set()

    with session(args, root) as command:
        # Round forward past the next minute. gmtime also handles a UTC date change.
        due = (int(time.time() + 60) // 60 + 1) * 60
        clock = time.strftime("%H:%M", time.gmtime(due))
        daily = f'/daily {clock} UTC briefing {{"topic":"seed-library"}}'
        command(daily, cancel=True)
        assert not SCHEDULES.search(command("/schedules"))
        command(daily)
        listing = command("/schedules")
        assert len(SCHEDULES.findall(listing)) == 1, listing
        schedule = SCHEDULES.search(listing).group(1)
        command(daily, duplicate=True)
        listing = command("/schedules")
        assert SCHEDULES.findall(listing) == [schedule] and not RUNS.search(listing), listing
        print(f"Schedule {schedule} approved for {clock} UTC. Restarting before delivery.", flush=True)

    with session(args, root, drain=server.proceed if drain else None, crash=server.crash) as command:
        listing = command("/schedules")
        assert SCHEDULES.findall(listing) == [schedule] and not RUNS.search(listing), listing
        assert time.time() < due and not server.started.is_set(), "Expected a future first occurrence"
        # Leave stdin idle. Only the persisted schedule can start this flow.
        assert server.started.wait(due - time.time() + 120), "No scheduled model request"
        assert server.first_request >= due, "Workflow started before its approved UTC minute"
        if drain:
            # Keep the first request blocked until shutdown starts.
            listing = command("/schedules")
            pending = re.findall(rf"Use /status ({UUID})", listing)
            assert len(pending) == 1 and not RUNS.search(listing), listing
            print(f"Stopping with run {pending[0]} outstanding.", flush=True)

    if server.crash:
        return check_interrupted(args, root, server, schedule, pending[0])

    with session(args, root) as command:
        deadline = time.monotonic() + 120
        while True:
            listing = command("/schedules")
            assert SCHEDULES.findall(listing) == [schedule], listing
            runs = RUNS.findall(listing)
            if runs:
                assert len(runs) == 1, listing
                run = runs[0]
                if drain:
                    assert pending == [run], listing
                status = command("/status " + run)
                assert f"Workflow briefing run {run}" in status, status
                assert "   failed" not in status and "   canceled" not in status, status
                if "   completed" in status:
                    assert RESEARCH in status and EDIT in status, status
                    break
            assert time.monotonic() < deadline, listing
            time.sleep(0.5)
        check_calls(server)
        print(f"Run {run} completed. {EDIT}", flush=True)

    with session(args, root) as command:
        listing = command("/schedules")
        assert SCHEDULES.findall(listing) == [schedule] and RUNS.findall(listing) == [run], listing
        assert RESEARCH in command(f"/status {run} research")
        assert EDIT in command(f"/status {run} edit")
        # Losing the source must not strand an active schedule.
        destination.unlink()
        assert SCHEDULES.findall(command("/schedules")) == [schedule]
        command("/unschedule " + schedule, cancel=True)
        assert SCHEDULES.findall(command("/schedules")) == [schedule]
        command("/unschedule " + schedule)
        assert not SCHEDULES.search(command("/schedules"))
        destination.write_bytes(DESTINATION.read_bytes())
    with session(args, root) as command:
        assert not SCHEDULES.search(command("/schedules"))
        assert EDIT in command(f"/status {run} edit")
    check_calls(server)
    print("Removed the schedule. The completed briefing survived restart with no replay.")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so the acceptance checks execute.")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        if os.getenv("CONNECT_GUIDED_INTERVIEW") == "1":
            from guided_download import interview
            team = interview(root)
            review_line = (root / "review.txt").read_text()
        else:
            team = TEAM
            review_line = "launch-desk " + hashlib.sha256(team.read_bytes()).hexdigest()
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), TimedProvider) as server:
            worker = threading.Thread(target=server.serve_forever)
            worker.start()
            try:
                exercise(Path(sys.argv[1]).resolve(), root, server, team, review_line)
            finally:
                server.shutdown()
                worker.join()
