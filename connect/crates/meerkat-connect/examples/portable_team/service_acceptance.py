"""Run a real unattended UTC briefing on Linux, normally in 1–2 minutes.

Run python3 -B service_acceptance.py PATH_TO_MEERKAT_COLONY. The only model
is a scripted loopback server. The service has no terminal or stdin.
"""
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import re
import select
import shlex
import signal
import subprocess
import sys
import tempfile
import threading
import time

from acceptance import CONFIG
from busy_acceptance import prompt
from daily_acceptance import (DAILY, DESTINATION, EDIT, RESEARCH, RUNS, SCHEDULES, TEAM,
                              TimedProvider, check_calls, review_prompt, session)
from forge_acceptance import operator_environment


SERVICE = re.compile(r"Type (service [0-9a-f]{64}) to save, or press Enter to cancel > $")
READY = b"Service ready."


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def check_command(saved, binary, profile, pin):
    line, = [line for line in saved.splitlines() if "' serve '" in line]
    assert shlex.split(line) == [str(Path(binary).resolve()), "serve", str(profile.resolve()), pin]


def roster(command):
    return sorted(re.findall(r'^"([^"]+)"$', command("/members"), re.MULTILINE))


def prepare(args, root, profile):
    with subprocess.Popen(args, cwd=root, env=operator_environment(root), stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as child:
        def send(line):
            child.stdin.write((line + "\n").encode())
            child.stdin.flush()

        def command(line):
            send(line)
            return prompt(child, 60)

        def challenge():
            send(f"/service {profile}")
            review, answer = review_prompt(child, SERVICE)
            assert answer and not profile.exists(), review
            return answer

        try:
            ready = prompt(child, 90)
            assert "Team ready. Entrypoint research:main." in ready, ready
            members = roster(command)
            assert members == ["editor:main", "research:main"], members
            assert "active, matching schedule" in command(f"/service {profile}")
            assert not profile.exists()
            due = (int(time.time() + 60) // 60 + 1) * 60
            clock = time.strftime("%H:%M", time.gmtime(due))
            send(f'/daily {clock} UTC briefing {{"topic":"seed-library"}}')
            review, answer = review_prompt(child, DAILY)
            assert answer and "seed-library" in review and clock in review, review
            command(answer)
            listing = command("/schedules")
            schedule, = SCHEDULES.findall(listing)
            assert not RUNS.search(listing), listing

            stale = challenge()
            command("")
            assert not profile.exists()
            assert challenge() != stale
            command(stale)
            assert not profile.exists()
            saved = command(challenge())
            assert profile.is_file() and profile.stat().st_mode & 0o077 == 0
            pin = digest(profile)
            check_command(saved, args[0], profile, pin)
            send("/quit")
            assert child.wait(timeout=45) == 0
            print(f"Operator exited. Schedule {schedule} is due at {clock} UTC.", flush=True)
            return due, schedule, pin, members
        finally:
            if child.poll() is None:
                child.kill()


def read_until(child, marker, seconds):
    deadline = time.monotonic() + seconds
    output = bytearray()
    while marker not in output:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([child.stderr], [], [], remaining)[0]:
            raise TimeoutError(f"Missing {marker!r} in service diagnostics {output!r}")
        chunk = os.read(child.stderr.fileno(), 8192)
        assert chunk, output
        output.extend(chunk)
    return bytes(output)


@contextlib.contextmanager
def service(cmd, root, server):
    with subprocess.Popen(cmd, cwd=root, env=operator_environment(root), stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True) as child:
        try:
            diagnostics = read_until(child, READY, 80)
            yield child
            stdout, stderr = child.communicate(timeout=60)
            assert not stdout and child.returncode == 0, (stdout, diagnostics, stderr)
        finally:
            if child.poll() is None:
                server.proceed.set()
                child.kill()


def exercise(binary, root, server):
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=server.server_port) + "\n# private configuration marker\n")
    team = root / "team.json"
    team.write_bytes(TEAM.read_bytes())
    destination = root / "destination.json"
    destination.write_bytes(DESTINATION.read_bytes())
    profile = root / "service.json"
    args = [binary, "--team", team, "--approved-sha256", digest(team), "--project", "launch-desk",
            "--destination", destination, "--destination-sha256", digest(destination),
            "--meerkat-config", config, "--state-dir", root / "state", "--interactive"]
    server.calls, server.paths = [], []
    server.reads = {0: "launch_history", 2: "release_calendar"}
    server.replies = {1: RESEARCH, 3: EDIT}

    due, schedule, pin, members = prepare(args, root, profile)
    raw = profile.read_text()
    assert isinstance(json.loads(raw), dict)
    for private in ("definition_toml", "You are Researcher", "seed-library", "basil",
                    "Community garden", RESEARCH, EDIT, "private configuration marker",
                    "OPENAI_API_KEY", operator_environment(root)["OPENAI_API_KEY"], "127.0.0.1"):
        assert private not in raw, private
    cmd = [binary, "serve", profile, pin]

    def refused(command, cwd=root):
        result = subprocess.run(command, cwd=cwd, env=operator_environment(root), stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=25)
        assert result.returncode > 0 and result.stderr and READY not in result.stderr, result
        assert not result.stdout and digest(profile) == pin

    refused([*cmd[:-1], "0" * 64])
    refused(cmd, root / "state")
    symlink = root / "linked-profile.json"
    symlink.symlink_to(profile)
    refused([binary, "serve", symlink, pin])
    invalid = root / "invalid.json"
    for raw_bytes in (profile.read_bytes() + b" ", b'{"extra":1,' + profile.read_bytes()[1:],
                      b"x" * (1024 * 1024 + 1)):
        invalid.write_bytes(raw_bytes)
        refused([binary, "serve", invalid, digest(invalid)])
    # The modified sources remain syntactically valid. Only their reviewed bytes changed.
    for path in (config, destination, team):
        original = path.read_bytes()
        try:
            path.write_bytes(original + b"\n")
            refused(cmd)
        finally:
            path.write_bytes(original)
    assert not server.started.is_set()
    with service(cmd, root, server) as child:
        refused(cmd)
        assert child.poll() is None and not server.started.is_set()
        child.send_signal(signal.SIGTERM)

    with service(cmd, root, server) as child:
        assert time.time() < due and not server.started.is_set(), "Missed the pre-occurrence restart"
        assert server.started.wait(due - time.time() + 120), "No scheduled model turn"
        assert server.first_request >= due, "Service ran before the approved UTC minute"
        child.send_signal(signal.SIGTERM)
        try:
            read_until(child, b"Waiting for scheduled work", 20)
            assert child.poll() is None and not server.calls
        finally:
            server.proceed.set()
    check_calls(server)

    with session(args, root) as command:
        assert roster(command) == members
        listing = command("/schedules")
        assert SCHEDULES.findall(listing) == [schedule], listing
        run, = RUNS.findall(listing)
        status = command("/status " + run)
        assert f"Workflow briefing run {run}   completed" in status, status
        assert RESEARCH in status and EDIT in status, status
    with session(args, root) as command:
        listing = command("/schedules")
        assert SCHEDULES.findall(listing) == [schedule] and RUNS.findall(listing) == [run], listing
        assert RESEARCH in command(f"/status {run} research")
        assert EDIT in command(f"/status {run} edit")
        command("/unschedule " + schedule)
        assert not SCHEDULES.search(command("/schedules"))
    refused(cmd)
    check_calls(server)
    print(f"One unattended briefing {run} survived SIGTERM and two reopens. No replay after removal.")


if __name__ == "__main__":
    if not __debug__ or not sys.platform.startswith("linux") or len(sys.argv) != 2:
        raise SystemExit("Run python3 -B service_acceptance.py PATH_TO_MEERKAT_COLONY on Linux without -O.")
    with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0), TimedProvider) as server:
        server.started, server.proceed, server.crash = threading.Event(), threading.Event(), False
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            exercise(Path(sys.argv[1]).resolve(), Path(tmp).resolve(), server)
        finally:
            server.proceed.set()
            server.shutdown()
            worker.join()
