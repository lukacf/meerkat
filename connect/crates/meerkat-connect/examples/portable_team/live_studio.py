"""Inspect one real, stopped studio workflow and its private HTML delivery."""
import argparse
import hashlib
import json
from pathlib import Path

from live_workflow import read_workflow, reply, reviewed_output


def check(team, state):
    document = team.read_bytes()
    if hashlib.sha256(document).hexdigest() != state.name:
        raise ValueError("Use the private state directory for this exact team")
    plan = json.loads(document)
    requirements = plan["requirements"]
    request, = requirements["may_request"]
    if (requirements["needs"] or request["operation"] != "build.publish"
            or request["effect"] != "write" or request["review"] != "operator"):
        raise ValueError("Expected only one reviewed build request and no startup reads")
    database, = state.rglob("runtime.sqlite")
    sessions, calls = read_workflow(database, plan)
    if calls:
        raise ValueError("Unexpected member tool call in a source-only workflow")

    # Start with the operator's file. Never use a model-supplied path or open a browser.
    game, = (state / "releases").glob("*/*.html")
    content = game.read_bytes()
    digest = hashlib.sha256(content).hexdigest()
    if game.parent.name != request["resource"] or game.name != f"{digest}.html":
        raise ValueError("Private build does not match the requested resource and content hash")
    expected = (content.decode("utf-8") + "\nPlease review build.publish on "
                + "{resource} for {purpose} ({member}).".format(**request))
    producers = [key for key, messages in sessions.items() if reply(messages[-1]) in (expected, expected + "\n")]
    if producers != [request["member"]]:
        raise ValueError("Expected the delivered HTML and exact review line from one member")
    original = reply(sessions.pop(producers[0])[-1])
    review, = sessions.values()
    response = reviewed_output(review, original)
    if not response.rstrip().splitlines()[-1].startswith("Playtest "):
        raise ValueError("Missing final tester suggestion")
    print("Verified private file, exact workflow handoff and tester reply for", digest)
    print("Only the operator's /playtest checks and runs the suggested actions.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("team", type=Path, help="Reviewed portable team JSON from Forge")
    parser.add_argument("state", type=Path, help="Fresh private state directory printed by the operator")
    args = parser.parse_args()
    check(args.team, args.state)
