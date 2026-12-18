"""Run three real Forge improvement workflows against changing example visits."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import sys
import time

from live_public_read import host, require
from live_workflow import read_workflow, reply, reviewed_output

FORGE = Path(__file__).resolve().parents[5] / "meta/installer"
STUDIO = FORGE / "examples/capability-requirements/live-studio"
sys.path.insert(0, str(FORGE))
sys.path.insert(0, str(STUDIO))
import arcade_usage
from launchkit.portable_team import export_team

GAMES = {
    "orbit": ("Orbit Relay", "Which number completes the countdown? 5, 4, 3, …", "Two", "Zero"),
    "reef": ("Reef Riddle", "Which animal has eight arms?", "Octopus", "Seahorse"),
}
WINDOWS = [("orbit", (41, 18)), ("reef", (43, 80)), (None, (85, 85))]
SUFFIX = "\nPlease review build.publish on studio-daily for game-release (producer:main)."


def game(title, question, right, wrong):
    # Original, offline source for the report. The exercise never executes HTML.
    return f"""<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title><style>body{{font:24px system-ui;text-align:center}}
button{{padding:1em;font-size:1em}}</style><h1>{title}</h1><p>{question}</p>
<div id="answers"><button onclick="end(true)">{right}</button>
<button onclick="end(false)">{wrong}</button></div><p role="status" id="result"></p>
<button onclick="location.reload()">Replay</button>
<script>function end(win){{document.querySelector('#answers').hidden=true;
document.querySelector('#result').textContent=win?'You win!':'Try again!'}}</script></html>""".encode()


def team_file(args, root):
    plan = json.loads((STUDIO / "blueprint.json").read_bytes())
    reviewed = (STUDIO / "review.txt").read_text().strip()
    if reviewed != "live-arcade " + hashlib.sha256(export_team(plan)).hexdigest():
        raise ValueError("Check the reviewed studio export before changing its model")
    for member in plan["agent_classes"]:
        member.update(provider=args.provider, model=args.model)
    payload = export_team(plan)
    path = root / "team.json"
    path.write_bytes(payload)
    return path, hashlib.sha256(payload).hexdigest()


def run(send):
    started = send("/run improve", "operator > ")
    run_id = require(r"Workflow improve started. Check /status (\S+)", started)[1]
    print("Started", run_id, flush=True)
    deadline = time.monotonic() + 1200
    while time.monotonic() < deadline:
        status = send(f"/status {run_id}", "operator > ")
        phase = require(r"^Workflow improve run " + re.escape(run_id) + r" +(\w+)", status)[1]
        if phase == "completed":
            return run_id, status
        if phase in {"failed", "canceled", "cancelled"}:
            raise ValueError("The workflow stopped without completing")
        time.sleep(2)
    raise TimeoutError("The workflow did not finish")


def split_turns(messages):
    starts = [i for i, message in enumerate(messages) if message["role"] == "user"]
    return [messages[i:j] for i, j in zip(starts, starts[1:] + [len(messages)], strict=True)]


def verify(state, checks, team):
    if any((state / "releases").rglob("*.html")):
        raise ValueError("A private game was saved despite rejection")
    database, = state.rglob("runtime.sqlite")
    sessions, calls = read_workflow(database, team, turns=len(WINDOWS))
    if len(calls) != len(WINDOWS) or len({key for key, _, _ in calls}) != 1:
        raise ValueError("Expected only the producer to read usage, once per workflow")
    read, = team["requirements"]["needs"]
    if calls[0][0] != read["member"]:
        raise ValueError("Analytics read came from the wrong member")
    producer = split_turns(sessions.pop(read["member"]))
    tester, = sessions.values()
    for (leader, _), (report, review), turn, inspection in zip(
            WINDOWS, checks, producer, split_turns(tester), strict=True):
        call, = (block["data"] for message in turn if message["role"] == "block_assistant"
                 for block in message["blocks"] if block["block_type"] == "tool_use")
        if call["name"] != "usage" or call["args"] != {}:
            raise ValueError("Expected exactly the scoped usage read")
        result, = (item for msg in turn if msg["role"] == "tool_results"
                   for item in msg["results"] if item["tool_use_id"] == call["id"])
        if result["is_error"] or json.loads(result["content"]) != report:
            raise ValueError("The current read did not return this window's report")
        text = reply(turn[-1])
        response = reviewed_output(inspection, text)
        selected = report["data"]["selected"]
        if leader is None:
            if (selected is not None or re.search(r"<!doctype|<\s*/?\s*[a-z]+\b|please review build\.publish", text, re.I)
                    or not re.search(r"\b(tie|tied|equal|draw|same (?:number of )?visits)\b", text, re.I)):
                raise ValueError("Expected a tie explanation without a build")
            continue
        body = text.removesuffix("\n").removesuffix(SUFFIX)
        title, _, right, wrong = GAMES[leader]
        if (not text.removesuffix("\n").endswith(SUFFIX) or selected["game"] != leader
                or body == selected["source_html"]
                or any(word.casefold() not in body.casefold() for word in (title, right, wrong))
                or any(game[0] in body for name, game in GAMES.items() if name != leader)
                or review["request"] != dict(member="producer:main", resource="studio-daily", purpose="game-release")
                or review["workflow"]["flow_id"] != "improve" or review["workflow"]["step"] != "build"
                or review["content_sha256"] != hashlib.sha256(body.encode()).hexdigest()
                or review["workflow"]["responses"] != [
                    {"step": "review", "member": "tester:main", "output": response}]):
            raise ValueError("Expected the selected game revised and reviewed by the tester")
    print("Verified fresh reports, revised titles and answers, exact reviews and no build on a tie.")


def exercise(args):
    root = args.new_directory.resolve()
    root.mkdir(mode=0o700)
    state = root / "state"
    reports = root / "reports"
    reports.mkdir(mode=0o700)
    team, digest = team_file(args, root)
    plan = json.loads(team.read_bytes())
    print("Live arcade", digest, args.provider, args.model, flush=True)
    command = [args.binary.resolve(strict=True), "open", team, "--state-dir", state,
               "--meerkat-config", args.config.resolve(strict=True), "--review-local", "live-arcade", digest]
    builds = [(name, game(*values)) for name, values in GAMES.items()]
    checks = []
    with host(command, root) as send:
        require("Type open live-arcade", send())
        require("Unique tool name", send("open live-arcade"))
        require("Published tool name", send("/report"))
        require("Canonical absolute path", send("usage"))
        require("Maximum report age", send(str(reports / "usage.json")))
        setup = send("3600")
        expected = ('  Live report   "producer:main" requires "analytics.read" on "arcade-usage" '
                    'for "game-improvement" using tool "usage". Source '
                    + json.dumps(str(reports / "usage.json"), ensure_ascii=False) + ', maximum age 3600 seconds.')
        if [line for line in setup.splitlines() if line.startswith("  Live report")] != [expected]:
            raise ValueError("Check the host's report scope before approval")
        require("Type the exact project slug", setup)
        require("Team ready", send("live-arcade", "operator > "))
        for leader, counts in WINDOWS:
            now = int(time.time())
            rows = [[str(now), name, hashlib.sha256(content).hexdigest(), str(count), "0"]
                    for (name, content), count in zip(builds, counts, strict=True)]
            report = arcade_usage.prepare_rows(rows, builds, now)
            arcade_usage.publish(reports, report)
            print("Example visits", counts, flush=True)
            run_id, status = run(send)
            suggestion = f"Review the original build with /publish 1 {run_id} build"
            if not leader:
                if suggestion in status:
                    raise ValueError("Unexpected build on tied visits")
                checks.append((report, None))
                continue
            require("^" + re.escape(suggestion) + "$", status)
            prompt = send(f"/publish 1 {run_id} build")
            require("Type publish [a-f0-9]{64} to deliver", prompt)
            review = json.JSONDecoder().raw_decode(prompt[prompt.index("{"):])[0]
            require("Rejected. No file delivered.", send("", "operator > "))
            if review["workflow"]["run_id"] != run_id or review["team_sha256"] != digest:
                raise ValueError("Review does not match the live workflow")
            checks.append((report, review))
    verify(state, checks, plan)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("new_directory", type=Path)
    parser.add_argument("--config", type=Path, required=True)
    parser.add_argument("--provider", default="anthropic")
    parser.add_argument("--model", required=True)
    exercise(parser.parse_args())
