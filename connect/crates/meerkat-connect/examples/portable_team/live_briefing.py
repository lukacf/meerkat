"""Check one real two-member Microsoft Learn workflow in a fresh, stopped colony."""
import argparse
from contextlib import closing
import json
from pathlib import Path
import sqlite3

from live_public_read import first_article


def reply(message):
    if message["role"] == "block_assistant":
        text = "".join(block["data"]["text"] for block in message["blocks"] if block["block_type"] == "text")
        if text.strip():
            return text
    raise ValueError("Missing final member reply")


def check(database, tool):
    # Observe the two native sessions. This never sends a turn or opens a grant.
    sessions = {}
    with closing(sqlite3.connect(database.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        for session, strand, raw in db.execute(
                "SELECT session_id, strand, message_json FROM session_strand_messages "
                "ORDER BY session_id, strand, seq"):
            sessions.setdefault((session, strand), []).append(json.loads(raw))
    if len(sessions) != 2:
        raise ValueError("Use a fresh team with exactly two member sessions")
    calls = []
    for key, messages in sessions.items():
        if sum(message["role"] == "user" for message in messages) != 1:
            raise ValueError("Check one workflow before sending any extra turns")
        for index, message in enumerate(messages):
            if message["role"] == "block_assistant":
                calls.extend((key, index, block["data"]) for block in message["blocks"]
                             if block["block_type"] == "tool_use")
    if len(calls) != 1 or calls[0][2]["name"] != tool or calls[0][2]["args"] != {}:
        raise ValueError("Expected one fixed documentation read and no other tool calls, including peer messages")
    key, index, call = calls[0]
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
    request, = (message["content"] for message in review if message["role"] == "user")
    _, marker, payload = request.partition("\n\nOutput from ")
    if not marker or list(json.loads(payload.split(":\n", 1)[1]).values()) != [brief]:
        raise ValueError("The reviewer did not receive the exact brief as its only step input")
    reply(review[-1])
    print("Verified one cited Microsoft Learn read, exact workflow delivery and a reviewer reply.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("database", type=Path, help="Private runtime.sqlite for this test only")
    parser.add_argument("--tool", default="microsoft_learn", help="Researcher's local read tool name")
    args = parser.parse_args()
    check(args.database, args.tool)
