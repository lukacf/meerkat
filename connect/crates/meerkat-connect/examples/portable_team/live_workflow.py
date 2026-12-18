"""Inspect a fresh, stopped two-member colony without sending any model input."""
from contextlib import closing
import json
import sqlite3


def reply(message):
    if message["role"] == "block_assistant":
        text = "".join(block["data"]["text"] for block in message["blocks"] if block["block_type"] == "text")
        if text.strip():
            return text
    raise ValueError("Missing final member reply")


def read_workflow(database, *, turns=1):
    # Observe the two native sessions. This never sends a turn or opens a grant.
    sessions = {}
    with closing(sqlite3.connect(database.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        for session, strand, raw in db.execute(
                "SELECT session_id, strand, message_json FROM session_strand_messages "
                "ORDER BY session_id, strand, seq"):
            sessions.setdefault((session, strand), []).append(json.loads(raw))
    if len(sessions) != 2 or len({session for session, _ in sessions}) != 2:
        raise ValueError("Use a fresh team with exactly two member sessions")
    calls = []
    for key, messages in sessions.items():
        if sum(message["role"] == "user" for message in messages) != turns:
            raise ValueError(f"Expected exactly {turns} workflow turns per member")
        for index, message in enumerate(messages):
            if message["role"] == "block_assistant":
                calls.extend((key, index, block["data"]) for block in message["blocks"]
                             if block["block_type"] == "tool_use")
    return sessions, calls


def reviewed_output(review, output):
    request, = (message["content"] for message in review if message["role"] == "user")
    _, marker, payload = request.partition("\n\nOutput from ")
    if not marker or list(json.loads(payload.split(":\n", 1)[1]).values()) != [output]:
        raise ValueError("The reviewer did not receive the exact output as its only step input")
    return reply(review[-1])
