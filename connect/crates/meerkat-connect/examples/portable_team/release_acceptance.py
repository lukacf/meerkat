"""Exercise the local studio release operator with a loopback model.

Run python3 -B release_acceptance.py PATH_TO_MEERKAT_COLONY.
Set CONNECT_GUIDED_INTERVIEW=1 to use the team and review line from Forge.
"""
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import re
import select
import signal
import subprocess
import sys
import tempfile
import threading
import time

from acceptance import CONFIG, HERE, Provider
from busy_acceptance import prompt
from forge_acceptance import operator_environment


TEAM = HERE.parents[1] / "tests/fixtures/portable/studio.json"
REVIEW = "Please review build.publish on studio-daily for game-release (producer:main)."
HTML = """<!doctype html>
<html lang="en"><meta charset="utf-8"><title>Moon Post</title>
<h1>Moon Post</h1><p>Which parcel belongs on the moon?</p>
<details><summary>A jar of rain</summary>Try again.</details>
<details><summary>A crate of craters</summary>Delivered!</details>
</html>"""
CONTENT = HTML.encode()
DIGEST = hashlib.sha256(CONTENT).hexdigest()
PROPOSAL = HTML + "\n" + REVIEW
CONFIRM = re.compile(rb"Type publish ([0-9a-f]{64}) to deliver, or press Enter to reject > $")


def publication_prompt(child):
    """Stop at the challenge or the operator prompt, before sending any answer."""
    deadline = time.monotonic() + 30
    output = bytearray()
    while not output.endswith(b"operator > "):
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([child.stdout], [], [], remaining)[0]:
            raise TimeoutError(f"Missing publication prompt after {output!r}")
        chunk = os.read(child.stdout.fileno(), 8192)
        if not chunk:
            raise RuntimeError(f"Operator stopped during publication: {output!r}")
        output.extend(chunk)
        match = CONFIRM.search(output)
        if match:
            # The challenge covers the rendered review, including the Meta turn.
            raw = output[output.index(b"{"):output.index(b"\nComplete HTML (quoted)")]
            digest = hashlib.sha256(raw).hexdigest()
            assert match.group(1).decode() == digest
            review = json.loads(raw)
            if "turn" in review:
                assert b"Chat proposal only. No workflow review is attached." in output
            else:
                assert "workflow" in review and b"Original workflow proposal." in output
            return digest, review
    assert b"No matching build" in output or b"could not verify and hold" in output, output
    return None


@contextlib.contextmanager
def session(binary, root, team, review_line, first=False, *, state=None):
    args = [binary, "open", team, "--state-dir", state or root / "state", "--meerkat-config", root / "loopback.toml"]
    with subprocess.Popen(args, cwd=root, env=operator_environment(root), stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as child:
        def send(line):
            child.stdin.write((line + "\n").encode())
            child.stdin.flush()

        def command(line):
            send(line)
            if line.startswith(("/daily ", "/unschedule ")):
                from daily_acceptance import DAILY, REMOVE, review_prompt
                daily = line.startswith("/daily ")
                rendered, answer = review_prompt(child, DAILY if daily else REMOVE)
                assert answer, rendered
                if daily:
                    assert all(word in rendered for word in
                               ("prototype", "producer:main", "tester:main", "moon-post", line.split()[1]))
                else:
                    assert answer == "remove " + line.split()[1]
                send(answer)
            return prompt(child, 70)

        def hold(selection=""):
            send(("/publish 1 " + selection).strip())
            return publication_prompt(child)

        def interrupt():
            child.send_signal(signal.SIGINT)
            assert child.wait(timeout=30) == 0, "Ctrl-C did not shut down cleanly"

        try:
            send(review_line)
            if first:
                send("read_ideas\nlocal idea\ndaily-arcade")
            ready = prompt(child, 80)
            assert "Team ready. Entrypoint producer:main." in ready, ready
            if first:
                assert "issues.read on studio-ideas" in ready, ready
            listing = command("/releases")
            for field in ("producer:main", "build.publish", "studio-daily", "game-release"):
                assert field in listing, listing
            yield command, hold, interrupt
            if child.poll() is None:
                send("/quit")
                assert child.wait(timeout=30) == 0
        finally:
            if child.poll() is None:
                child.kill()


def audit_entries(binary, root, team, review_line, *, state=None):
    state = state or root / "state"
    startup = state / "startup.json"
    config = root / "loopback.toml"
    # Reopen in trusted local RPC mode and ask Meta, the decision owner.
    requests = [
        {"id": 1, "jsonrpc": "2.0", "method": "meta/gating/pending", "params": {}},
        {"id": 2, "jsonrpc": "2.0", "method": "meta/gating/audit", "params": {"limit": 100}},
    ]
    inspected = subprocess.run(
        [binary, "--team", team, "--project", "daily-arcade", "--approved-sha256", review_line.split()[1],
         "--destination", startup, "--destination-sha256", hashlib.sha256(startup.read_bytes()).hexdigest(),
         "--state-dir", state, "--meerkat-config", config],
        cwd=root, env=operator_environment(root), check=True, capture_output=True, timeout=70,
        input="".join(json.dumps(request) + "\n" for request in requests), text=True)
    pending, audit = [json.loads(line)["result"] for line in inspected.stdout.splitlines()]
    assert pending["pending"] == []
    rows = audit["entries"]
    return rows


def exercise(binary, root, server, team, review_line):
    state = root / "state"
    releases = state / "releases"
    target = releases / "studio-daily" / f"{DIGEST}.html"
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=server.server_port))
    server.calls, server.paths = [], []
    server.reads = {0: "read_ideas"}
    server.replies = {1: HTML, **dict.fromkeys(range(2, 9), PROPOSAL)}
    startup = state / "startup.json"
    actions = {}

    def propose(text):
        reply = command(text)
        assert REVIEW in reply and "Build proposed." in reply, reply
        challenge, review = hold()
        assert review["project"] == "daily-arcade"
        assert review["team_sha256"] == review_line.split()[1]
        assert review["destination_sha256"] == hashlib.sha256(startup.read_bytes()).hexdigest()
        assert review["operation"] == "build.publish"
        assert review["request"] == dict(member="producer:main", resource="studio-daily",
                                          purpose="game-release")
        assert review["content_sha256"] == DIGEST
        assert review["local_file"] == str(target.resolve())
        assert challenge not in actions
        actions[challenge] = review["turn"]
        return "publish " + challenge, review["turn"]

    def unpublished():
        assert not any(releases.rglob("*.html")), "An unapproved build was published"

    def published():
        assert list(releases.rglob("*.html")) == [target]
        assert target.read_bytes() == CONTENT
        stat = target.stat()
        return stat.st_ino, stat.st_mtime_ns

    with session(binary, root, team, review_line, first=True) as (command, hold, interrupt):
        assert not server.calls
        draft = command("Read the local idea and show me a draft only.")
        assert "Moon Post" in draft and REVIEW not in draft, draft
        result, = (item for item in server.calls[1]["input"]
                   if item.get("type") == "function_call_output" and item["call_id"] == "call_0")
        assert "local idea" in json.dumps(result)
        assert hold() is None
        unpublished()

        stale, ticket = propose("Propose the game for release.")
        unpublished()
        assert "Rejected. No file delivered." in command("")
        replay = command(f"/wait producer:main {ticket}")
        assert REVIEW in replay and "Build proposed." not in replay, replay
        assert hold() is None
        unpublished()

        # Same content, different member turn. The first challenge is invalid.
        fresh, _ = propose("Submit the build for another review.")
        assert fresh != stale
        assert "Rejected. No file delivered." in command(stale)
        assert hold() is None
        unpublished()

        confirmation, _ = propose("Review the same game with the original idea.")
        original_startup = startup.read_bytes()
        try:
            startup.write_bytes(original_startup + b"\n")
            assert "Rejected. No file delivered." in command(confirmation)
        finally:
            startup.write_bytes(original_startup)
        assert hold() is None
        unpublished()

        propose("Prepare the local game once more.")
        interrupt()
        unpublished()

    with session(binary, root, team, review_line) as (command, hold, _):
        assert hold() is None
        assert len(server.calls) == 6, "Reopening replayed the interrupted proposal"
        unpublished()
        confirmation, _ = propose("Submit a new proposal after the interruption.")
        unpublished()
        assert "Delivered locally" in command(confirmation)
        original = published()
        assert hold() is None

    with session(binary, root, team, review_line) as (command, hold, _):
        assert hold() is None
        assert len(server.calls) == 7, "Reopening replayed a model turn"
        assert published() == original
        confirmation, _ = propose("Propose the same build again.")
        assert "No file was replaced." in command(confirmation)
        assert published() == original, "The original release was overwritten"
        assert "Build proposed." in command("Prepare a separate chat proposal.")
        assert "Cleared the chat proposal" in command("/flows")
        assert hold() is None, "Workflow selection retained a stale chat proposal"

    rows = audit_entries(binary, root, team, review_line)
    terminals = ["rejection_decided"] * 3 + ["request_withdrawn"] + ["approval_decided"] * 2
    for (digest, ticket), decision in zip(actions.items(), terminals, strict=True):
        creation, = (r for r in rows if r["event_type"] == "pending_created"
                     and r["detail"]["action"] == "publish_local_file:sha256:" + digest)
        assert creation["actor_id"] == "producer:main"
        assert creation["detail"]["origin"]["interaction_id"] == ticket
        assert [r["event_type"] for r in rows if r["pending_id"] == creation["pending_id"]
                and r["event_type"] in terminals] == [decision]
    assert published() == original
    print("Restored Meta audit has three rejections, one withdrawal, two approvals and no pending review.")

    assert server.paths == ["/v1/responses"] * 9, server.paths
    for request in server.calls:
        names = {tool["name"] for tool in request["tools"]}
        assert "read_ideas" in names, names
        assert not any(re.search(r"publish|release|upload|write|shell|request_tool_grant", name)
                       for name in names), names
    print("Verified the studio read, stale approval, changed file, Ctrl-C, delivery and replay protection.")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so the acceptance checks execute.")
    with tempfile.TemporaryDirectory() as tmp, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        root = Path(tmp).resolve()
        if os.getenv("CONNECT_GUIDED_INTERVIEW") == "1":
            import guided_download
            team = guided_download.interview(root, studio=True)
            review_line = (root / "review.txt").read_text()
        else:
            team = TEAM
            review_line = "daily-arcade " + hashlib.sha256(team.read_bytes()).hexdigest()
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            exercise(Path(sys.argv[1]).resolve(), root, server, team, review_line)
        finally:
            server.shutdown()
            worker.join()
