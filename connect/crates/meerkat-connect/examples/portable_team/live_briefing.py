"""Check one real two-member Microsoft Learn workflow in a fresh, stopped colony."""
import argparse
import json
from pathlib import Path

from live_public_read import first_article
from live_workflow import read_workflow, reply, reviewed_output


def check(database, tool, team):
    sessions, calls = read_workflow(database, team)
    if len(calls) != 1 or calls[0][2]["name"] != tool or calls[0][2]["args"] != {}:
        raise ValueError("Expected one fixed documentation read and no other tool calls, including peer messages")
    key, index, call = calls[0]
    read, = team["requirements"]["needs"]
    if key != read["member"]:
        raise ValueError("Documentation read came from the wrong member")
    research = sessions.pop(key)
    results = [item for message in research[index + 1:] if message["role"] == "tool_results"
               for item in message["results"] if item["tool_use_id"] == call["id"]]
    if len(results) != 1 or results[0]["is_error"] is not False:
        raise ValueError("Missing successful read in the researcher's session")
    url = first_article(results[0])
    brief = reply(research[-1])
    if not url or url not in brief:
        raise ValueError("Researcher did not cite the first Microsoft Learn article")
    review, = sessions.values()
    reviewed_output(review, brief)
    print("Verified one cited Microsoft Learn read, exact workflow delivery and a reviewer reply.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("database", type=Path, help="Private runtime.sqlite for this test only")
    parser.add_argument("--team", type=Path, required=True, help="Reviewed portable team JSON from Forge")
    parser.add_argument("--tool", default="microsoft_learn", help="Researcher's local read tool name")
    args = parser.parse_args()
    check(args.database, args.tool, json.loads(args.team.read_bytes()))
