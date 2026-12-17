"""Take a Forge studio through one daily run, source review and private handoff.

Use the same prerequisites as guided_download.py. Only the architect and
model are scripted. The actual minute boundary and restarts take 1–2 minutes.
"""
import http.server
import json
from pathlib import Path
import sys
import tempfile
import threading
import time

from daily_acceptance import RUNS, SCHEDULES
from guided_download import interview
from release_acceptance import CONFIG, CONTENT, DIGEST, HTML, PROPOSAL, Provider, session


FEEDBACK = "The two parcels are tap targets. Test their spacing on a phone before release."


def exercise(binary, root, server):
    team = interview(root, studio=True)
    line = (root / "review.txt").read_text()
    (root / "loopback.toml").write_text(CONFIG.format(port=server.server_port))
    server.calls, server.paths = [], []
    server.reads = {0: "read_ideas"}
    server.replies = {1: HTML, 2: FEEDBACK, 3: PROPOSAL}
    releases = root / "state/releases"

    with session(binary, root, team, line, first=True) as (command, hold, _):
        assert "prototype" in command("/flows")
        assert not SCHEDULES.search(command("/schedules"))
        assert hold() is None and not server.calls
        due = (int(time.time() + 60) // 60 + 1) * 60
        clock = time.strftime("%H:%M", time.gmtime(due))
        command(f'/daily {clock} UTC prototype {{"theme":"moon-post"}}')
        schedule, = SCHEDULES.findall(command("/schedules"))
        print(f"Approved daily prototype at {clock} UTC. Reopening before its first run.", flush=True)

    with session(binary, root, team, line) as (command, hold, _):
        assert time.time() < due and not server.calls
        while time.time() < due:
            assert not server.calls, "A model ran early"
            time.sleep(0.25)
        while True:
            result = command("/schedules")
            assert SCHEDULES.findall(result) == [schedule], result
            runs = RUNS.findall(result)
            if runs:
                run, = runs
                break
            assert time.time() < due + 120, result
            time.sleep(0.5)
        assert "Moon Post" in command(f"/status {run} build")
        assert FEEDBACK in command(f"/status {run} review")
        assert len(server.calls) == 3
        assert "local idea" in json.dumps(server.calls[1]["input"])
        tester = json.dumps(server.calls[2]["input"])
        assert "A crate of craters" in tester and "moon-post" in tester and "local idea" not in tester
        assert hold() is None and not releases.exists()
        command("/unschedule " + schedule)
        print(f"Run {run} delivered the source to the playtester. No file released.", flush=True)

    with session(binary, root, team, line) as (command, hold, _):
        assert not SCHEDULES.search(command("/schedules"))
        assert FEEDBACK in command(f"/status {run} review")
        assert len(server.calls) == 3 and hold() is None
        reply = command("Propose the same Moon Post HTML for a private local release.")
        assert "Build proposed." in reply
        challenge, review = hold()
        assert review["content_sha256"] == DIGEST and not releases.exists()
        assert "Delivered locally" in command("publish " + challenge)
        target, = releases.rglob("*.html")
        assert target.read_bytes() == CONTENT

    assert server.paths == ["/v1/responses"] * 4
    for index, request in enumerate(server.calls):
        tools = {tool["name"] for tool in request["tools"]}
        assert ("read_ideas" in tools) == (index != 2), tools
        assert not any(any(key in name for key in ("schedule", "publish", "upload", "write", "shell"))
                       for name in tools), tools
    print("An explicit new proposal and operator decision delivered the identical HTML privately.")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so the acceptance checks execute.")
    with tempfile.TemporaryDirectory() as tmp, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            exercise(Path(sys.argv[1]).resolve(), Path(tmp).resolve(), server)
        finally:
            server.shutdown()
            worker.join()
