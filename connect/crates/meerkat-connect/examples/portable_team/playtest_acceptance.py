"""Approve, play, revise and replay one private game with a scripted studio.

Run on a disposable Linux host with the browser prerequisites in README.md.
Only the two HTML constants in this test are eligible for browser execution.
"""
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

from acceptance import CONFIG, HERE, Provider
from busy_acceptance import prompt
from forge_acceptance import operator_environment
from release_acceptance import REVIEW, TEAM, publication_prompt

PLAN = [{"tap": "Start"}, {"expect": "Route parcel"}, {"tap": "Moon"}, {"expect": "Delivered!"}]
RESPONSE = "Check the Moon delivery on a touch screen.\nPlaytest " + json.dumps(PLAN)
BROKEN = """<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Night mail</title><style>button{font:24px system-ui;padding:20px}</style>
<h1>Night mail</h1><p id="job">Destination Moon</p>
<button id="start">Start</button><button hidden id="moon">Moon</button>
<button hidden id="mars">Mars</button>
<script>
const job = document.querySelector('#job');
const start = document.querySelector('#start');
const moon = document.querySelector('#moon');
const mars = document.querySelector('#mars');
start.onclick = () => {
  start.hidden = true;
  moon.hidden = mars.hidden = false;
  job.textContent = 'Route parcel';
};
function route(to) {
  job.textContent = to === 'Mars' ? 'Delivered!' : 'Wrong planet';
}
moon.onclick = () => route('Moon');
mars.onclick = () => route('Mars');
</script></html>"""
FIXED = BROKEN.replace("to === 'Mars'", "to === 'Moon'")


def wait_for(child, suffix):
    data = bytearray()
    deadline = time.monotonic() + 45
    while not data.endswith(suffix):
        assert select.select([child.stdout], [], [], max(0, deadline - time.monotonic()))[0], data
        chunk = os.read(child.stdout.fileno(), 8192)
        assert chunk, data
        data.extend(chunk)
        assert not data.endswith(b"operator > "), data
    return data.decode()


def exercise(binary, root, provider):
    team = TEAM
    if os.getenv("CONNECT_GUIDED_INTERVIEW") == "1":
        from guided_download import interview
        team = interview(root, studio=True)
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=provider.server_port))
    env = operator_environment(root)
    node = Path(shutil.which("node")).resolve()
    env["PATH"] = str(node.parent) + os.pathsep + os.defpath
    for key in ("CHROME_EXECUTABLE", "PLAYWRIGHT_BROWSERS_PATH"):
        if key in os.environ:
            env[key] = os.environ[key]
    provider.calls, provider.paths, provider.reads = [], [], {0: "read_ideas"}
    def revise(request):
        context = json.dumps(request["input"])
        assert hashlib.sha256(BROKEN.encode()).hexdigest() in context
        assert "expectation_missing" in context and "Delivered!" in context
        assert "revise the previous game" in context
        assert json.dumps(BROKEN)[1:-1] in context, "Producer did not receive the original game"
        return FIXED + "\n" + REVIEW

    provider.replies = {1: BROKEN + "\n" + REVIEW, 2: RESPONSE,
                        3: revise, 4: RESPONSE}
    state = root / "state"
    args = [binary, "open", team, "--meerkat-config", config, "--state-dir", state,
            "--playtest-runner", HERE / "playtest.mjs"]
    with subprocess.Popen(args, cwd=root, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as child:
        def send(line):
            child.stdin.write((line + "\n").encode())
            child.stdin.flush()

        def command(line):
            send(line)
            return prompt(child, 60)

        def completed(reply):
            match = re.search(r"Workflow prototype started. Check /status ([a-f0-9-]+)", reply)
            assert match, reply
            run = match.group(1)
            deadline = time.monotonic() + 60
            while time.monotonic() < deadline:
                response = command("/status " + run)
                if "   completed" in response:
                    return run
                assert "failed" not in response, response
                time.sleep(0.1)
            raise TimeoutError("No completed workflow")

        def publish(run, html):
            selection = f"1 {run} build"
            assert "No matching private delivery" in command("/playtest " + selection)
            send("/publish " + selection)
            challenge, review = publication_prompt(child)
            assert review["workflow"]["run_id"] == run
            digest = hashlib.sha256(html.encode()).hexdigest()
            assert review["content_sha256"] == digest
            assert "Delivered locally" in command("publish " + challenge)
            file = state / "releases/studio-daily" / f"{digest}.html"
            assert file.read_bytes() == html.encode()
            return file

        def select_plan(run, answer="suggested"):
            send(f"/playtest 1 {run} build")
            summary = wait_for(child, b"or press Enter to cancel > ")
            assert "Suggested plan" in summary and "Type suggested" in summary, summary
            send(answer)
            review = wait_for(child, b"to run, or press Enter to cancel > ")
            return re.search(r"Type (playtest [a-f0-9]{64}) to run", review).group(1)

        def play(run, file, html):
            approval = select_plan(run)
            assert file.read_bytes() == html.encode()
            send(approval)
            result = wait_for(child, b"to run prototype again, or press Enter to finish > ")
            rendered = result[result.index("{"):result.index("\nStarting another run")]
            expected = "iterate " + hashlib.sha256(rendered.encode()).hexdigest()
            assert expected in result, result
            report = json.loads(rendered)["inputs"]["playtest"]
            assert report["content_sha256"] == file.stem and report["run_id"] == run
            assert report["steps"] == PLAN and report["step"] == "build"
            return report, expected

        try:
            line = "daily-arcade " + hashlib.sha256(team.read_bytes()).hexdigest()
            assert "Team ready." in command(line + "\nread_ideas\nlocal idea\ndaily-arcade")
            first = completed(command("/run prototype"))
            assert "using the game's actual labels" in json.dumps(provider.calls[2]["input"])
            file = publish(first, BROKEN)
            assert "No matching private delivery" in command(f"/playtest 1 {first} review")
            stale = select_plan(first)
            assert "cancelled" in command("")
            assert stale != select_plan(first, "plan " + json.dumps(PLAN))
            assert "cancelled" in command(stale)
            approval = select_plan(first)
            file.write_bytes(b"changed")
            assert "unconfirmed" in command(approval)
            file.write_bytes(BROKEN.encode())
            report, retry = play(first, file, BROKEN)
            assert (report["completed"], report["result"], report["reason"]) == (3, "failed", "expectation_missing")
            assert len(provider.calls) == 3
            print("First release failed on its fourth step. No new run before explicit feedback.", flush=True)
            second = completed(command(retry))
            assert second != first and len(provider.calls) == 5
            for request in provider.calls[3:]:
                text = json.dumps(request["input"])
                assert file.stem in text and first in text and "expectation_missing" in text
            updated = publish(second, FIXED)
            assert updated != file and file.read_bytes() == BROKEN.encode()
            report, next_run = play(second, updated, FIXED)
            assert (report["completed"], report["result"], report["reason"]) == (4, "passed", "completed")
            assert next_run != retry and "No new workflow started" in command(retry)
            assert len(provider.calls) == 5 and len(list(state.rglob("*.html"))) == 2
            print("Revised build passed four actions in Chromium. Stale feedback refused. Both private files intact.")
            send("/quit")
            assert child.wait(timeout=30) == 0
        finally:
            if child.poll() is None:
                child.kill()


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so the acceptance checks execute.")
    with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            exercise(Path(sys.argv[1]).resolve(), Path(tmp).resolve(), server)
        finally:
            server.shutdown()
            worker.join()
