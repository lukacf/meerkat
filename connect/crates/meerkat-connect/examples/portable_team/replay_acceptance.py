"""Compare two private games in Chromium and revise the older one.

Run python3 -B replay_acceptance.py PATH_TO_MEERKAT_COLONY on a disposable
Linux host with the browser prerequisites in README.md. Set
CONNECT_GUIDED_INTERVIEW=1 to start with the Forge interview.
"""
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

from acceptance import CONFIG, HERE, Provider
from busy_acceptance import prompt
from forge_acceptance import operator_environment
from playtest_acceptance import BROKEN, FIXED, RESPONSE, wait_for
from release_acceptance import REVIEW, TEAM, publication_prompt

REVISED = BROKEN.replace("to === 'Mars'", "to === 'Moon'").replace("Wrong planet", "Try the Moon")
PASTE = b"Paste the replay report or press Enter to cancel > "
CHOOSE = b"Type revise A or revise B, or press Enter to finish > "
ITERATE = b"to run prototype again, or press Enter to finish > "


def digest(data):
    return hashlib.sha256(data).hexdigest()


def playroom(root, a, b):
    # Never open arbitrary model output in the browser.
    assert a.read_bytes() == BROKEN.encode() and b.read_bytes() == FIXED.encode()
    node = Path(shutil.which("node")).resolve()
    env = dict(HOME=str(root), PATH=str(node.parent) + os.pathsep + os.defpath)
    for key in ("CHROME_EXECUTABLE", "PLAYWRIGHT_BROWSERS_PATH"):
        if key in os.environ:
            env[key] = os.environ[key]
    output = subprocess.check_output([node, "playroom.test.mjs", "--report", a, b],
                                     cwd=HERE, env=env, text=True, timeout=120)
    line, = output.splitlines()
    assert json.loads(line) == {
        "version": 1, "metric": "replay",
        "arms": [dict(content_sha256=file.stem, visits=2, replays=1) for file in (a, b)],
    }, output
    return line


@contextlib.contextmanager
def studio(binary, root, team, *, first=False):
    args = [binary, "open", team, "--meerkat-config", root / "loopback.toml",
            "--state-dir", root / "state"]
    with subprocess.Popen(args, cwd=root, env=operator_environment(root), stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as child:
        def send(line):
            child.stdin.write((line + "\n").encode())
            child.stdin.flush()

        def command(line):
            send(line)
            return prompt(child, 60)

        try:
            send("daily-arcade " + digest(team.read_bytes()))
            if first:
                send("read_ideas\nlocal idea\ndaily-arcade")
            ready = prompt(child, 80)
            assert "Team ready. Entrypoint producer:main." in ready, ready
            yield child, send, command
            send("/quit")
            assert child.wait(timeout=30) == 0
        finally:
            if child.poll() is None:
                child.kill()


def completed(command, reply, flow="prototype"):
    match = re.search(rf"Workflow {re.escape(flow)} started\. Check /status ([a-f0-9-]+)", reply)
    assert match, reply
    run = match.group(1)
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline:
        status = command("/status " + run)
        if "   completed" in status:
            return run
        assert "   failed" not in status, status
        time.sleep(0.1)
    raise TimeoutError(f"Workflow {run} did not finish")


def activation(request):
    # Inspect only this step's incoming message. Earlier turns may contain
    # both games and cannot establish which one the operator chose.
    for row in reversed(request["input"]):
        if row.get("role") != "user":
            continue
        content = row["content"]
        if isinstance(content, list):
            content = "".join(part.get("text", "") for part in content)
        _, marker, params = content.partition("Activation parameters:")
        if marker:
            return json.JSONDecoder().raw_decode(params.lstrip())[0]
    raise AssertionError("Missing workflow activation parameters")


def exercise(binary, root, server):
    team = TEAM
    if os.getenv("CONNECT_GUIDED_INTERVIEW") == "1":
        from guided_download import interview
        team = interview(root, studio=True)
    (root / "loopback.toml").write_text(CONFIG.format(port=server.server_port))
    page = root / "private playroom.html"
    create = [binary, "playroom", page]
    subprocess.run(create, cwd=root, env=operator_environment(root), check=True)
    assert page.read_bytes() == (HERE / "playroom.html").read_bytes()
    page.write_bytes(b"do not replace")
    assert subprocess.run(create, cwd=root, env=operator_environment(root), capture_output=True).returncode
    assert page.read_bytes() == b"do not replace"
    state = root / "state"
    server.calls, server.paths, server.reads = [], [], {0: "read_ideas"}
    server.replies = {1: BROKEN + "\n" + REVIEW, 2: RESPONSE,
                      3: FIXED + "\n" + REVIEW, 4: RESPONSE,
                      5: REVISED + "\n" + REVIEW, 6: RESPONSE}

    def publish(run, html):
        send(f"/publish 1 {run} build")
        challenge, review = publication_prompt(child)
        assert review["workflow"]["run_id"] == run
        sha = digest(html.encode())
        assert review["content_sha256"] == sha
        target = state / "releases/studio-daily" / f"{sha}.html"
        assert not target.exists()
        assert "Delivered locally" in command("publish " + challenge)
        assert target.read_bytes() == html.encode()
        return target

    with studio(binary, root, team, first=True) as (child, send, command):
        first = completed(command, command("/run prototype"))
        a = publish(first, BROKEN)
        second = completed(command, command("/run prototype"))
        b = publish(second, FIXED)
        assert first != second and a != b and len(server.calls) == 5

    line = playroom(root, a, b)
    report = json.loads(line)
    arms = [dict(row, label=label, run_id=run, step="build")
            for row, label, run in zip(report["arms"], "AB", (first, second), strict=True)]
    compare = f"/compare 1 {first} {second} "

    def unchanged():
        assert len(server.calls) == 5
        assert set(state.rglob("*.html")) == {a, b}
        assert a.read_bytes() == BROKEN.encode() and b.read_bytes() == FIXED.encode()

    def compare_builds(raw, menu=False):
        if menu:
            send("/compare")
            builds = wait_for(child, b"Enter two numbers in A B order, or press Enter to cancel > ")
            assert builds.index(b.stem) < builds.index(a.stem), builds
            send("2 1")
        else:
            send(compare + "build")
        listing = wait_for(child, PASTE)
        assert listing.index(a.stem) < listing.index(b.stem), listing
        send(raw)

    def review(menu=False):
        compare_builds(line, menu)
        wait_for(child, CHOOSE)
        send("revise A")
        challenge = wait_for(child, ITERATE)
        rendered = challenge[challenge.index("{"):challenge.index("\nStarting another run")]
        answer = "iterate " + digest(rendered.encode())
        assert "Type " + answer + " " in challenge, challenge
        inputs = json.loads(rendered)["inputs"]
        replay = inputs["private_replay"]
        assert replay["selected"] == "A" and replay["source_html"] == BROKEN, replay
        assert replay["arms"] == arms, replay
        return answer, inputs

    with studio(binary, root, team) as (child, send, command):
        for attempt in ("1 1", "1 3", "1 2 extra", ""):
            send("/compare")
            wait_for(child, b"Enter two numbers in A B order, or press Enter to cancel > ")
            assert PASTE.decode() not in command(attempt)
        wrong = command(compare + "review")
        assert "No matching private deliveries" in wrong and PASTE.decode() not in wrong, wrong
        for invalid in (report["arms"][::-1], [dict(report["arms"][0], content_sha256="0" * 64),
                                              report["arms"][1]]):
            compare_builds(json.dumps(dict(report, arms=invalid)))
            rejection = wait_for(child, b"until /resume-chat or /quit > ")
            assert "Replay report rejected." in rejection, rejection
            command("/resume-chat")
        unchanged()

        compare_builds(line)
        wait_for(child, CHOOSE)
        command("")
        stale, _ = review()
        assert "No new workflow started" in command("")
        current, _ = review()
        assert stale != current and "No new workflow started" in command(stale)
        unchanged()

        # Even an edit to the other arm invalidates the reviewed comparison.
        answer, _ = review()
        b.write_bytes(b"changed")
        try:
            assert "Workflow start unconfirmed" in command(answer)
        finally:
            b.write_bytes(FIXED.encode())
        unchanged()

        answer, inputs = review(menu=True)
        third = completed(command, command(answer))
        assert third not in (first, second) and len(server.calls) == 7
        producer, tester = server.calls[5:]
        assert activation(producer) == inputs == activation(tester)
        assert "private_replay.source_html" in json.dumps(producer["input"])
        assert "Try the Moon" in json.dumps(tester["input"])
        assert "read_ideas" in {t.get("name") for t in producer["tools"]}
        assert "read_ideas" not in {t.get("name") for t in tester.get("tools", [])}
        assert set(state.rglob("*.html")) == {a, b}
        c = publish(third, REVISED)
        assert set(state.rglob("*.html")) == {a, b, c}
        assert a.read_bytes() == BROKEN.encode() and b.read_bytes() == FIXED.encode()
        assert server.paths == ["/v1/responses"] * 7
    print("Passed private replay comparison, exact earlier source, stale checks and separate publication.")


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 2:
        raise SystemExit("Run python3 -B replay_acceptance.py PATH_TO_MEERKAT_COLONY without -O.")
    with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0), Provider) as server:
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            exercise(Path(sys.argv[1]).resolve(), Path(tmp).resolve(), server)
        finally:
            server.shutdown()
            worker.join()
