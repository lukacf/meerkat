"""Run python3 -B report_acceptance.py PATH_TO_MEERKAT_COLONY on Unix.

Drive the real studio workflow with a loopback model and a private popularity
report. Only the local publisher replaces the report, never the agent.
"""
import http.server
import json
import os
from pathlib import Path
import stat
import sys
import tempfile
import threading
import time

from acceptance import CONFIG, Provider
from background_acceptance import send, terminal
from busy_acceptance import prompt
from release_acceptance import PROPOSAL, TEAM, session
from replay_acceptance import completed
from service_acceptance import digest


AGE = 3600
# The issue identifiers and vote totals are private to the producer. The
# playtester receives only the game source with its title and controls.
MOON = dict(issue="IDEA-117", title="Moon Post", votes=236)
HARBOR = dict(issue="IDEA-238", title="Harbor Post", votes=492)
STALE = dict(issue="IDEA-349", title="Desert Post", votes=805)
GARDEN = dict(issue="IDEA-450", title="Garden Post", votes=611)
IDEAS = (MOON, HARBOR, STALE, GARDEN)
NO_BUILD = "No current popularity report. No prototype prepared."


def replace_report(path, idea, *, age=0):
    report = dict(operation="issues.read", resource="studio-ideas", purpose="game-design",
                  as_of_unix=int(time.time()) - age, data={"most_popular": idea})
    with tempfile.NamedTemporaryFile("w", dir=path.parent, delete=False) as pending:
        json.dump(report, pending)
    os.replace(pending.name, path)
    assert stat.S_IMODE(path.stat().st_mode) == 0o600


def read_result(request, index):
    # A standing producer retains previous reports. Only this exact call
    # establishes what the current read delivered to the model.
    result, = (item for item in request["input"] if item.get("type") == "function_call_output"
               and item["call_id"] == f"call_{index}")
    return json.dumps(result["output"])


def prototype(command, server, report, expected):
    index = len(server.calls)

    def build(request):
        current = read_result(request, index)
        if HARBOR["issue"] in current:
            return PROPOSAL.replace("Moon Post", "Harbor Post").replace("the moon", "the harbor").replace(
                "A crate of craters", "A coil of rope")
        if GARDEN["issue"] in current:
            return PROPOSAL.replace("Moon Post", "Garden Post").replace("the moon", "the garden").replace(
                "A crate of craters", "A packet of seeds")
        if MOON["issue"] in current:
            return PROPOSAL
        return NO_BUILD

    server.reads[index] = "read_ideas"
    server.replies[index + 1] = build
    server.replies[index + 2] = "Check touch target spacing." if expected else "Waiting for fresh votes."
    run = completed(command, command("/run prototype"))
    producer, reply, tester = server.calls[index:]
    for request in (producer, reply, tester):
        payload = json.dumps(request)
        assert str(report.parent) not in payload and report.name not in payload
        tools = {t["name"] for t in request["tools"]}
        assert ("read_ideas" in tools) == (request is not tester), tools
        assert not any("publish" in tool or "shell" in tool for tool in tools), tools

    current = read_result(reply, index)
    for idea in IDEAS:
        assert (idea["issue"] in current) == (idea == expected), current
        assert idea["issue"] not in json.dumps(tester)
    if expected:
        assert expected["title"] in current and str(expected["votes"]) in current, current
        assert expected["issue"] not in json.dumps(producer)
        outcome = expected["title"]
    else:
        assert any(marker in current.lower() for marker in
                   ("access_denied", "access denied", "not allowed by policy")), current
        assert "most_popular" not in current and STALE["issue"] not in json.dumps(reply)
        outcome = NO_BUILD
    assert outcome in command(f"/status {run} build")
    assert outcome in json.dumps(tester["input"])
    return run


def exercise(binary, root, server):
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=server.server_port))
    report = root / "private-polls" / "idea-popularity.json"
    report.parent.mkdir(mode=0o700)
    assert stat.S_IMODE(report.parent.stat().st_mode) == 0o700
    replace_report(report, MOON)
    state = root / "state"
    startup = state / "startup.json"
    review = "daily-arcade " + digest(TEAM)
    args = [binary, "open", TEAM, "--state-dir", state, "--meerkat-config", config]
    server.calls, server.paths, server.reads, server.replies = [], [], {}, {}
    with terminal(args, root) as child:
        def command(line):
            send(child, line)
            return prompt(child, 70)

        for answer in (review, "/report", "read_ideas", str(report), str(AGE), "daily-arcade"):
            send(child, answer)
        ready = prompt(child, 90)
        assert "Team ready. Entrypoint producer:main." in ready, ready
        assert "issues.read on studio-ideas" in ready and not server.calls, ready
        original = startup.read_bytes()
        assert str(report).encode() in original and MOON["issue"].encode() not in original
        first = prototype(command, server, report, MOON)
        replace_report(report, HARBOR)
        second = prototype(command, server, report, HARBOR)
        replace_report(report, STALE, age=AGE + 600)
        refused = prototype(command, server, report, None)
        send(child, "/quit")
        assert child.wait(timeout=45) == 0

    # Recover the original destination binding without a second /report.
    replace_report(report, GARDEN)
    with session(binary, root, TEAM, review) as (command, _, _):
        assert "Harbor Post" in command(f"/status {second} build")
        assert len(server.calls) == 9
        reopened = prototype(command, server, report, GARDEN)
        assert len({first, second, refused, reopened}) == 4
    assert startup.read_bytes() == original
    assert server.paths == ["/v1/responses"] * 12, server.paths
    assert not (state / "releases").exists()
    print("Two live popularity results, a denied stale read and a fresh result after restart.")


if __name__ == "__main__":
    if not __debug__ or os.name != "posix" or len(sys.argv) != 2:
        raise SystemExit("Run python3 -B report_acceptance.py PATH_TO_MEERKAT_COLONY on Unix without -O.")
    with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0), Provider) as server:
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            exercise(Path(sys.argv[1]).resolve(), Path(tmp).resolve(), server)
        finally:
            server.shutdown()
            worker.join()
