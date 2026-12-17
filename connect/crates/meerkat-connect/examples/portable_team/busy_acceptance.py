"""Opt-in Linux test: python3 busy_acceptance.py PATH_TO_MEERKAT_COLONY.

Waits for the operator's real 55-second pending ticket. Uses only loopback.
"""
import hashlib
import http.server
import os
from pathlib import Path
import re
import select
import subprocess
import sys
import tempfile
import threading
import time

from acceptance import CONFIG, HERE, MEMBER, PIN, TEAM, Provider


REPLY = "Finished the held launch discussion."
UPDATE = "Meta updated the team definition"


class HeldProvider(Provider):
    def end_headers(self):
        # Provider has recorded the request. Establish the SSE connection now
        # but hold its answer until the operator has rejected the busy update.
        super().end_headers()
        self.server.started.set()
        if not self.server.release.wait(180):
            raise TimeoutError("The operator never released the model turn")


def prompt(child, seconds=30):
    """Read through the flushed, unterminated prompt without buffered read-ahead."""
    deadline = time.monotonic() + seconds
    output = bytearray()
    while not output.endswith(b"operator > "):
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([child.stdout], [], [], remaining)[0]:
            raise TimeoutError(f"Missing operator prompt after {output!r}")
        chunk = os.read(child.stdout.fileno(), 8192)
        if not chunk:
            raise RuntimeError(f"Operator stopped before prompting: {output!r}")
        output.extend(chunk)
    return output.decode()


def run(binary, root, server):
    base = HERE / "launch-brief.history.json"
    addition = HERE / "launch-brief.decision.json"
    digest = hashlib.sha256(addition.read_bytes()).hexdigest()
    update = f"/add-read {digest} {addition}\napply 1"
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=server.server_port))
    env = dict(HOME=str(root), PATH=os.defpath, XDG_CONFIG_HOME=str(root / "config"),
               OPENAI_API_KEY="fixture-only", RUST_MIN_STACK="16777216")
    cmd = [binary, "--team", TEAM, "--approved-sha256", PIN, "--project", "launch-brief",
           "--destination", base, "--destination-sha256", hashlib.sha256(base.read_bytes()).hexdigest(),
           "--meerkat-config", config, "--state-dir", root / "state", "--interactive"]

    # The operator prints definition commits on stderr and commands on stdout.
    with subprocess.Popen(cmd, cwd=root, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as child:
        def send(command):
            child.stdin.write((command + "\n").encode())
            child.stdin.flush()

        try:
            ready = prompt(child, 80)
            assert "Team ready." in ready, ready
            send("Check the latest launch discussion.")
            assert server.started.wait(20), "No loopback request"
            pending = prompt(child, 75)
            ticket = re.search(rf"Turn still pending\..*use /wait {re.escape(MEMBER)} ([\w-]+)", pending)
            assert ticket, pending

            send(update)
            busy = prompt(child)
            assert "Team not confirmed idle." in busy, busy
            send("/reads")
            missing = prompt(child)
            assert "Needs setup" in missing and "project-documents" in missing, missing
            assert UPDATE not in ready + pending + busy + missing
            assert server.paths == ["/v1/responses"], server.paths

            server.release.set()
            send(f"/wait {MEMBER} {ticket.group(1)}")
            answer = prompt(child, 70)
            assert REPLY in answer and UPDATE not in answer, answer
            send(update)
            applied = prompt(child, 90)
            assert applied.count(UPDATE) == 1 and f"{UPDATE} from epoch 1 to 2." in applied, applied
            assert "Team ready." in applied, applied
            send("/reads")
            listed = prompt(child)
            assert "launch_decision" in listed and "Active direct grants   0" in listed, listed
            assert "Needs setup" not in listed, listed
            tail, _ = child.communicate(b"/quit\n", timeout=30)
            assert child.returncode == 0 and UPDATE not in listed + tail.decode(), tail
            assert server.paths == ["/v1/responses"], server.paths
        finally:
            server.release.set()
            if child.poll() is None:
                child.kill()
                child.wait()
    print("Passed busy refusal, original ticket completion and one idle update without a grant.")


if __name__ == "__main__":
    if not __debug__ or not sys.platform.startswith("linux") or len(sys.argv) != 2:
        raise SystemExit("On Linux run python3 busy_acceptance.py PATH_TO_MEERKAT_COLONY without -O.")
    with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0), HeldProvider) as server:
        server.calls, server.paths = [], []
        server.reads, server.replies = {}, {0: REPLY}
        server.started, server.release = threading.Event(), threading.Event()
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            run(Path(sys.argv[1]).resolve(), Path(tmp), server)
        finally:
            server.release.set()
            server.shutdown()
            worker.join()
