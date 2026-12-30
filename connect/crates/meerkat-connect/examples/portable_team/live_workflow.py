"""Inspect a fresh, stopped colony without sending any model input."""
from contextlib import closing
import json
from pathlib import Path
import sqlite3
import sys
import tomllib


def reply(message):
    if message["role"] == "block_assistant":
        text = "".join(block["data"]["text"] for block in message["blocks"] if block["block_type"] == "text")
        if text.strip():
            return text
    raise ValueError("Missing final member reply")


def verified_members(db, team):
    """Bind each native session and current model route to a reviewed member."""
    sys.path.insert(0, str(Path(__file__).resolve().parents[5] / "meta/installer"))
    from launchkit.connect_member_class_requests import _roster_member

    profiles = tomllib.loads(team["definition_toml"])["profiles"]
    project = team["requirements"]["project"]
    roster = {_roster_member(row["identity"]): row for row in team["roster"]}
    if not roster or len(roster) != len(team["roster"]):
        raise ValueError("Missing or duplicate members in the reviewed roster")

    # Join the current metadata cell, not a historical model selection.
    # This observes Core's record. It cannot attest to an upstream gateway.
    rows = db.execute("""
        SELECT h.session_id, h.strand, h.head_json, c.metadata_json
        FROM session_heads AS h
        JOIN session_head_metadata_current AS m USING (session_id)
        JOIN session_head_metadata_cells AS c
            USING (session_id, metadata_key, key_route, exact_value_digest)
        WHERE m.metadata_key = 'session_metadata'
    """)
    outputs = {}
    for session, strand, raw_head, raw_metadata in rows:
        metadata = json.loads(raw_metadata)
        binding = metadata.get("mob_member_binding") or {}
        role = binding.get("role")
        member = roster.pop(binding.get("member"), None)
        if binding.get("mob_id") != project or not member or role != member["profile"]:
            raise ValueError("Unexpected member, role or project in the private test database")
        profile = profiles[role]
        if any(metadata.get(k) != profile[k] for k in ("provider", "model")):
            raise ValueError(f"Recorded model route differs from the reviewed profile for {role}")
        usage = json.loads(raw_head)["usage"]
        if usage["input_tokens"] <= 0 or usage["output_tokens"] <= 0:
            raise ValueError(f"Missing recorded input or output tokens for {role}")
        outputs[session, strand] = (member["identity"], usage["output_tokens"])
        print("Recorded", role, profile["provider"], profile["model"],
              usage["output_tokens"], "output tokens.", flush=True)
    if roster:
        raise ValueError("Missing member sessions for the reviewed team")
    return outputs


def read_workflow(database, team, *, turns=1):
    # Observe the two native sessions. This never sends a turn or opens a grant.
    sessions = {}
    with closing(sqlite3.connect(database.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        members = verified_members(db, team)
        for session, strand, raw in db.execute(
                "SELECT session_id, strand, message_json FROM session_strand_messages "
                "ORDER BY session_id, strand, seq"):
            sessions.setdefault((session, strand), []).append(json.loads(raw))
    if sessions.keys() != members.keys() or len(sessions) != 2:
        raise ValueError("Use a fresh team with exactly two member sessions")
    sessions = {members[key][0]: messages for key, messages in sessions.items()}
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
