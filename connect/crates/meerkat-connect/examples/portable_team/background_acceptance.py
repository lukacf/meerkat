"""Linux only. Run python3 -B background_acceptance.py PATH_TO_MEERKAT_COLONY.

Exercise the real foreground handoff and detached host twice. The briefing is
due six hours later, so neither a model request nor a workflow run is expected.
"""
import contextlib
import ctypes
import http.server
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import threading
import time

from acceptance import CONFIG, Provider
from busy_acceptance import prompt
from daily_acceptance import DAILY, DESTINATION, RUNS, SCHEDULES, TEAM, review_prompt, session
from forge_acceptance import operator_environment
from service_acceptance import digest, roster


BACKGROUND = re.compile(r"Type (background [0-9a-f]{64}) to close this operator and run the team, "
                        r"or press Enter to cancel > $")
STOP = re.compile(r"Type (stop [0-9a-f]{64}) to stop the background team, "
                  r"or press Enter to leave it running > $")
READY = "Background team ready."
ABSENT = "No background team."
STOPPED = "Background team stopped."


@contextlib.contextmanager
def terminal(args, root):
    with subprocess.Popen(args, cwd=root, env=operator_environment(root), stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as child:
        try:
            yield child
        finally:
            if child.poll() is None:
                child.kill()


def send(child, line):
    child.stdin.write((line + "\n").encode())
    child.stdin.flush()


def finish(child, line, expected=None):
    output, _ = child.communicate((line + "\n").encode(), timeout=155)
    text = output.decode()
    if expected:
        assert child.returncode == 0 and expected in text, (child.returncode, text)
    else:
        assert child.returncode >= 0 and STOPPED not in text, (child.returncode, text)


def handoff(args, root, pin, status, schedule=None):
    with terminal(args, root) as child:
        def command(line):
            send(child, line)
            return prompt(child, 60)

        def challenge():
            send(child, "/background")
            review, answer = review_prompt(child, BACKGROUND)
            assert answer and pin in review and "launch-desk" in review, review
            assert "fixture-only" not in review and "seed-library" not in review, review
            return answer

        ready = prompt(child, 90)
        assert "Team ready. Entrypoint research:main." in ready, ready
        assert roster(command) == ["editor:main", "research:main"]
        if schedule is None:
            send(child, "/background")
            refused, answer = review_prompt(child, BACKGROUND)
            assert answer is None and "schedule" in refused.lower(), refused
            clock = time.strftime("%H:%M", time.gmtime(time.time() + 6 * 3600))
            send(child, f'/daily {clock} UTC briefing {{"topic":"seed-library"}}')
            review, answer = review_prompt(child, DAILY)
            assert answer and clock in review and "seed-library" in review, review
            command(answer)
            listing = command("/schedules")
            schedule, = SCHEDULES.findall(listing)
            assert not RUNS.search(listing), listing

            stale = challenge()
            command("")
            status(ABSENT)
            assert challenge() != stale
            command(stale)
            status(ABSENT)

        listing = command("/schedules")
        assert SCHEDULES.findall(listing) == [schedule] and not RUNS.search(listing), listing
        finish(child, challenge(), READY)
    # Both the interactive process and its output pipe must be gone.
    status(READY)
    return schedule


def exercise(binary, root, server):
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=server.server_port))
    team, destination, state = root / "team.json", root / "destination.json", root / "state"
    team.write_bytes(TEAM.read_bytes())
    destination.write_bytes(DESTINATION.read_bytes())
    pin = digest(team)
    args = [binary, "--team", team, "--approved-sha256", pin, "--project", "launch-desk",
            "--destination", destination, "--destination-sha256", digest(destination),
            "--meerkat-config", config, "--state-dir", state, "--interactive"]
    control = [binary, "background", state, pin]

    def query(argv):
        return subprocess.run(argv, cwd=root, env=operator_environment(root), stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=30)

    def status(expected):
        result = query(control)
        assert result.returncode == 0 and expected in result.stdout, result
        assert (READY in result.stdout) == (expected == READY), result
        assert (ABSENT in result.stdout) == (expected == ABSENT), result

    def stop(reply=None):
        with terminal([*control, "--stop"], root) as child:
            review, answer = review_prompt(child, STOP)
            assert answer, review
            finish(child, answer if reply is None else reply, STOPPED if reply is None else None)
        status(ABSENT if reply is None else READY)
        return answer

    schedule = handoff(args, root, pin, status)
    for flags in ([], ["--stop"]):
        wrong = query([*control[:-1], "0" * 64, *flags])
        assert wrong.returncode > 0 or ABSENT in wrong.stdout, wrong
        assert all(s not in wrong.stdout for s in (READY, "Type stop ", STOPPED)), wrong
        status(READY)
    stop("")
    # Keep a second review open. Even a matching answer at that original
    # prompt must not stop the next host listening at the same address.
    with terminal([*control, "--stop"], root) as old:
        review, original = review_prompt(old, STOP)
        assert original, review
        previous = stop()
        handoff(args, root, pin, status, schedule)
        finish(old, original)
        status(READY)
    # Replaying a previously accepted answer at a fresh prompt also fails.
    assert stop(previous) != previous
    stop()
    reap_hosts()
    with session(args, root) as command:
        listing = command("/schedules")
        assert SCHEDULES.findall(listing) == [schedule] and not RUNS.search(listing), listing
        command("/unschedule " + schedule)
        assert not SCHEDULES.search(command("/schedules"))
    assert not server.calls, server.paths
    print("Two clean handoffs. Wrong team, cancellation and stale confirmations left the host unchanged.")


def reap_hosts(*, abort=False):
    # All foreground commands have been reaped. Any remaining children are
    # detached descendants of this test. Never take a PID from a state file.
    deadline = time.monotonic() + 15
    notified = set()
    while time.monotonic() < deadline:
        try:
            pid, _ = os.waitpid(-1, os.WNOHANG)
        except ChildProcessError:
            return
        if pid == 0:
            if abort:
                for child in Path("/proc/thread-self/children").read_text().split():
                    action = signal.SIGTERM if time.monotonic() < deadline - 5 else signal.SIGKILL
                    if (child, action) in notified:
                        continue
                    with contextlib.suppress(ProcessLookupError):
                        os.kill(int(child), action)
                        notified.add((child, action))
            time.sleep(0.05)
    raise TimeoutError("Background team process did not exit")


@contextlib.contextmanager
def own_children():
    # Adopt the detached host after the operator exits. On failure, even a
    # broken status or stop command must not leave it running past this test.
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.prctl(36, 1, 0, 0, 0) != 0:  # PR_SET_CHILD_SUBREAPER
        raise OSError(ctypes.get_errno(), "Cannot adopt the test host")
    try:
        yield
    finally:
        reap_hosts(abort=True)


if __name__ == "__main__":
    if not __debug__ or not sys.platform.startswith("linux") or len(sys.argv) != 2:
        raise SystemExit("Run python3 -B background_acceptance.py PATH_TO_MEERKAT_COLONY on Linux without -O.")
    with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0), Provider) as server, own_children():
        server.calls, server.paths, server.reads, server.replies = [], [], {}, {}
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            exercise(Path(sys.argv[1]).resolve(), Path(tmp).resolve(), server)
        finally:
            server.shutdown()
            worker.join()
