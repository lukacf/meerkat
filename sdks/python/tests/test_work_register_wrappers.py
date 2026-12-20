"""The responsibility register's read (`workgraph/register/read`) sends the
exact RPC literal with one snake_case name and reads the answer checked.

The read is made for the party the host bound on the server; a server whose
host bound none (a plain ``rkat-rpc``) refuses ``actor_required``, and a
responsibility the party takes no part in is refused
``responsibility_not_found``. The roles, the states of a responsibility, a
proposal and a ruling, a ruling's verdict, a party's ``kind`` and a
refusal's ``code`` are closed: a value this SDK does not know fails the read
(``INVALID_RESPONSE``). The source of a decision grant and where an actor's
party was bound from are kept as the server sent them. The RPC serves no
register input: the client has no wrapper that opens, delegates, proposes,
answers, rules or takes over.
"""

from __future__ import annotations

import copy
import json
from pathlib import Path
from typing import Any

import pytest

from meerkat import (
    WORK_REGISTER_REFUSAL_CODES,
    MeerkatClient,
    MeerkatError,
    WorkActorRecord,
    WorkDecisionGrant,
    WorkDecisionInterpretation,
    WorkDecisionTrace,
    WorkDelegationRead,
    WorkMemberSeat,
    WorkOwnerKey,
    WorkRegisterReadback,
    WorkRulingException,
    decision_trace_by_id,
    operative_work_rulings,
    parse_work_register_readback,
    parse_work_register_refusal,
    work_register,
    work_register_refusal,
    work_ruling_by_id,
)

INCARNATION = "0190a7c8-1111-4222-8333-444455556666"
WORK_ID = "work_01a22f26-03b3-7462-bdbc-90f00ab7efd4"
CHILD_WORK_ID = "work_01a22f26-03b5-7b0c-9f3d-2f1c5a7e9b10"
RESPONSIBILITY_ID = "resp_01a22f26-03b4-708c-980b-9eb8ff77b8ee"
PARENT_RESPONSIBILITY_ID = "resp_01a22f26-03b2-7c1e-8a4d-6b0f3e5d7c92"
CHILD_RESPONSIBILITY_ID = "resp_01a22f26-03b5-7b0c-9f3d-2f1c6c8d0e21"
FIRST_PROPOSAL_ID = "proposal_01a22f26-03b4-708c-980b-9eb965b9ebee"
SECOND_PROPOSAL_ID = "proposal_01a22f26-03b4-708c-980b-9ebb225e7c32"
FIRST_RULING_ID = "ruling_01a22f26-03b4-708c-980b-9eba72063ce7"
SECOND_RULING_ID = "ruling_01a22f26-03b4-708c-980b-9ebc9348c3c8"

# What the server says with the two refusals the read answers.
ACTOR_REQUIRED_TEXT = "a register input needs the actor the host bound"
NOT_FOUND_TEXT = "no such responsibility for this caller"

_REPO_ROOT = Path(__file__).resolve().parents[3]
_WIRE_TYPES = _REPO_ROOT / "artifacts" / "schemas" / "wire-types.json"


def member(name: str, generation: int) -> dict[str, Any]:
    return {
        "key": {"id": f"mob/alpha/agent/{name}", "kind": "agent"},
        "kind": "local",
        "seat": {"member_generation": generation, "mob_incarnation": INCARNATION},
    }


def member_party(name: str, generation: int) -> dict[str, Any]:
    """The party `member(name, generation)` as the SDK reads it."""
    return {
        "kind": "local",
        "key": WorkOwnerKey(kind="agent", id=f"mob/alpha/agent/{name}"),
        "seat": WorkMemberSeat(
            mob_incarnation=INCARNATION, member_generation=generation
        ),
    }


def actor(name: str, generation: int) -> dict[str, Any]:
    return {"party": member(name, generation), "source": "mob_member"}


def grant() -> dict[str, Any]:
    return {
        "reference": "grant-release-chair",
        "source": {"kind": "host_declaration", "reference": "mob-definition/alpha"},
    }


def readback() -> dict[str, Any]:
    """A readback as the server wrote it for the responsible party (the
    liaison): the chair, the decider the host bound, ruled twice, and its
    second ruling replaced the first. Nothing was delegated, and the server
    leaves out an empty list, so there is no ``delegated``."""
    return {
        "operative": [
            {
                "ruling": {
                    "affects": [WORK_ID],
                    "decider": actor("chair", 5),
                    "exceptions": [{"text": "The notes may follow on Tuesday."}],
                    "grant": grant(),
                    "id": SECOND_RULING_ID,
                    "proposal": SECOND_PROPOSAL_ID,
                    "responsibility": RESPONSIBILITY_ID,
                    "ruled_at": "2026-12-01T01:09:10.196887837Z",
                    "scope": ["release.cut"],
                    "state": "operative",
                    "statement": "Cut on Monday.",
                    "supersedes": FIRST_RULING_ID,
                    "verdict": "approved",
                }
            }
        ],
        "proposals": [
            {
                "affects": [WORK_ID],
                "created_at": "2026-12-01T01:09:10.196706305Z",
                "id": FIRST_PROPOSAL_ID,
                "proposer": actor("liaison", 3),
                "proposer_role": "responsible",
                "question": "Cut on Friday?",
                "responsibility": RESPONSIBILITY_ID,
                "ruling": FIRST_RULING_ID,
                "scope": ["release.cut"],
                "state": "ruled",
            },
            {
                "affects": [WORK_ID],
                "created_at": "2026-12-01T01:09:10.196849820Z",
                "id": SECOND_PROPOSAL_ID,
                "proposer": actor("liaison", 3),
                "proposer_role": "responsible",
                "question": "Cut on Monday instead?",
                "responsibility": RESPONSIBILITY_ID,
                "ruling": SECOND_RULING_ID,
                "scope": ["release.cut"],
                "state": "ruled",
            },
        ],
        "reader_role": "responsible",
        "responsibility": {
            "created_at": "2026-12-01T01:09:10.196410361Z",
            "decider": {
                "at": "2026-12-01T01:09:10.196643240Z",
                "bound_by": actor("liaison", 3),
                "grant": grant(),
                "party": member("chair", 5),
                "scope": ["release.cut"],
            },
            "id": RESPONSIBILITY_ID,
            "namespace": "default",
            "participants": [
                {
                    "at": "2026-12-01T01:09:10.196534016Z",
                    "named_by": actor("liaison", 3),
                    "party": member("reviewer", 1),
                    "role": "consulted",
                }
            ],
            "realm_id": "realm-a",
            "responsible": member("liaison", 3),
            "state": "held",
            "updated_at": "2026-12-01T01:09:10.196887837Z",
            "version": 7,
            "work": WORK_ID,
        },
        "superseded": [
            {
                "ruling": {
                    "affects": [WORK_ID],
                    "decider": actor("chair", 5),
                    "exceptions": [{"text": "Not while the audit is open."}],
                    "grant": grant(),
                    "id": FIRST_RULING_ID,
                    "proposal": FIRST_PROPOSAL_ID,
                    "responsibility": RESPONSIBILITY_ID,
                    "ruled_at": "2026-12-01T01:09:10.196788178Z",
                    "scope": ["release.cut"],
                    "state": "superseded",
                    "statement": "Cut on Friday.",
                    "superseded_by": SECOND_RULING_ID,
                    "verdict": "approved",
                }
            }
        ],
    }


def fuller_readback() -> dict[str, Any]:
    """The readback with every part the schema names and the base document
    has none of: a delegation, a ruling made on the responsibility above
    (it carries ``inherited_from`` beside ``ruling``), an open proposal with
    an answer, an exception about one work item, the party that delegated
    the responsibility, its parent and an earlier responsible party."""
    document = readback()
    document["delegated"] = [
        {
            "responsibility": CHILD_RESPONSIBILITY_ID,
            "responsible": member("reviewer", 1),
            "work": CHILD_WORK_ID,
        }
    ]
    inherited = copy.deepcopy(document["operative"][0])
    inherited["inherited_from"] = PARENT_RESPONSIBILITY_ID
    inherited["ruling"]["responsibility"] = PARENT_RESPONSIBILITY_ID
    inherited["ruling"]["exceptions"] = [
        {"text": "The child item ships a day later.", "work": CHILD_WORK_ID}
    ]
    del inherited["ruling"]["supersedes"]
    document["operative"].append(inherited)
    document["proposals"].append(
        {
            "affects": [WORK_ID],
            "answers": [
                {
                    "at": "2026-12-01T01:10:00Z",
                    "by": actor("reviewer", 1),
                    "role": "consulted",
                    "text": "Tuesday suits the reviewers.",
                }
            ],
            "created_at": "2026-12-01T01:09:30Z",
            "id": "proposal_01a22f26-03b6-7d2e-8c11-0a9b8c7d6e5f",
            "proposer": actor("reviewer", 1),
            "proposer_role": "consulted",
            "question": "Move the notes to Tuesday?",
            "responsibility": RESPONSIBILITY_ID,
            "scope": ["release.cut"],
            "state": "open",
        }
    )
    document["responsibility"]["parent"] = PARENT_RESPONSIBILITY_ID
    document["responsibility"]["delegated_by"] = actor("director", 2)
    document["responsibility"]["predecessors"] = [
        {"party": member("liaison", 2), "until": "2026-11-30T09:00:00Z"}
    ]
    return document


def altered(document: dict[str, Any], path: tuple[Any, ...], value: Any) -> dict[str, Any]:
    target: Any = document
    for step in path[:-1]:
        target = target[step]
    target[path[-1]] = value
    return document


def fake_client(
    results: dict[str, Any],
) -> tuple[MeerkatClient, list[tuple[str, dict[str, Any]]]]:
    client = MeerkatClient()
    calls: list[tuple[str, dict[str, Any]]] = []

    async def fake_request(method: str, params: dict[str, Any]) -> Any:
        calls.append((method, params))
        result = results[method]
        if isinstance(result, BaseException):
            raise result
        return copy.deepcopy(result)

    client._request = fake_request  # type: ignore[assignment]
    return client, calls


@pytest.mark.asyncio
async def test_read_sends_the_one_name_and_reads_the_readback() -> None:
    client, calls = fake_client({"workgraph/register/read": readback()})

    by_id = await client.read_workgraph_register(responsibility_id=RESPONSIBILITY_ID)
    by_work = await client.read_workgraph_register(work_id=WORK_ID)

    assert calls == [
        ("workgraph/register/read", {"responsibility_id": RESPONSIBILITY_ID}),
        ("workgraph/register/read", {"work_id": WORK_ID}),
    ]
    assert by_id == by_work
    read = by_id
    assert isinstance(read, WorkRegisterReadback)
    assert read.reader_role == "responsible"

    responsibility = read.responsibility
    assert (responsibility.id, responsibility.work) == (RESPONSIBILITY_ID, WORK_ID)
    assert (responsibility.state, responsibility.version) == ("held", 7)
    assert (responsibility.realm_id, responsibility.namespace) == ("realm-a", "default")
    # The parties are read whole.
    assert responsibility.responsible == member_party("liaison", 3)
    assert responsibility.responsible["key"].id == "mob/alpha/agent/liaison"
    assert responsibility.parent is None and responsibility.delegated_by is None
    assert responsibility.predecessors is None
    assert responsibility.participants is not None
    (participant,) = responsibility.participants
    assert (participant.role, participant.party) == (
        "consulted",
        member_party("reviewer", 1),
    )
    assert participant.named_by == WorkActorRecord(
        party=member_party("liaison", 3), source="mob_member"
    )
    decider = responsibility.decider
    assert decider is not None
    assert decider.party == member_party("chair", 5)
    assert decider.scope == ["release.cut"]
    # The grant's source is the host's own statement, kept as it was sent.
    assert decider.grant == WorkDecisionGrant(
        reference="grant-release-chair",
        source={"kind": "host_declaration", "reference": "mob-definition/alpha"},
    )

    assert read.operative is not None and read.superseded is not None
    (standing,) = read.operative
    assert standing.inherited_from is None
    assert (standing.ruling.id, standing.ruling.state) == (SECOND_RULING_ID, "operative")
    assert (standing.ruling.verdict, standing.ruling.statement) == (
        "approved",
        "Cut on Monday.",
    )
    assert standing.ruling.exceptions == [
        WorkRulingException(text="The notes may follow on Tuesday.")
    ]
    assert standing.ruling.supersedes == FIRST_RULING_ID
    assert standing.ruling.decider.party == member_party("chair", 5)
    (replaced,) = read.superseded
    assert (replaced.ruling.id, replaced.ruling.state) == (FIRST_RULING_ID, "superseded")
    assert replaced.ruling.superseded_by == SECOND_RULING_ID

    assert read.proposals is not None
    assert [(proposal.id, proposal.state, proposal.ruling) for proposal in read.proposals] == [
        (FIRST_PROPOSAL_ID, "ruled", FIRST_RULING_ID),
        (SECOND_PROPOSAL_ID, "ruled", SECOND_RULING_ID),
    ]
    assert read.proposals[0].proposer_role == "responsible"
    assert read.proposals[0].answers is None
    # The server left out the empty list.
    assert read.delegated is None


def test_action_query_keeps_scope_and_inherited_rejections() -> None:
    data = fuller_readback()
    ruling = data["operative"][1]["ruling"]
    ruling.update(
        verdict="rejected",
        affects=[WORK_ID, CHILD_WORK_ID],
        scope=["release.notes", "release.cut"],
    )
    snapshot = parse_work_register_readback(data)
    assert snapshot.operative
    assert (
        operative_work_rulings(snapshot, work_id=WORK_ID, topic="release.cut")
        == snapshot.operative
    )
    assert operative_work_rulings(
        snapshot, work_id=CHILD_WORK_ID, topic="release.cut"
    ) == [snapshot.operative[1]]
    assert not operative_work_rulings(snapshot, work_id=WORK_ID, topic="release")
    del data["operative"]
    assert not operative_work_rulings(
        parse_work_register_readback(data), work_id=WORK_ID, topic="release.cut"
    )


def test_history_keeps_the_superseded_decision_and_its_original_grant() -> None:
    data = readback()
    original = data["superseded"][0]["ruling"]
    original["decider"] = actor("chair", 4)
    original["grant"]["reference"] = "grant-previous-chair"
    snapshot = parse_work_register_readback(data)
    assert snapshot.superseded and snapshot.operative

    row = work_ruling_by_id(snapshot, FIRST_RULING_ID)
    assert row is snapshot.superseded[0]
    assert row.ruling.superseded_by == SECOND_RULING_ID
    assert row.ruling.decider == WorkActorRecord(
        party=member_party("chair", 4), source="mob_member"
    )
    assert row.ruling.grant == WorkDecisionGrant(
        reference="grant-previous-chair", source=grant()["source"]
    )
    assert row.ruling.statement == "Cut on Friday."
    assert row.ruling.exceptions == [
        WorkRulingException(text="Not while the audit is open.")
    ]
    assert work_ruling_by_id(snapshot, SECOND_RULING_ID) is snapshot.operative[0]
    assert (
        operative_work_rulings(snapshot, work_id=WORK_ID, topic="release.cut")
        == snapshot.operative
    )


@pytest.mark.parametrize(
    ("state", "ruling_id", "proposal_id"),
    [
        ("operative", SECOND_RULING_ID, SECOND_PROPOSAL_ID),
        ("superseded", FIRST_RULING_ID, FIRST_PROPOSAL_ID),
    ],
)
def test_history_keeps_inherited_rejections(
    state: str, ruling_id: str, proposal_id: str
) -> None:
    data = readback()
    data["responsibility"]["parent"] = PARENT_RESPONSIBILITY_ID
    data["responsibility"]["delegated_by"] = actor("director", 2)
    del data["proposals"]
    for inherited in (data["operative"][0], data["superseded"][0]):
        inherited["inherited_from"] = PARENT_RESPONSIBILITY_ID
        inherited["ruling"]["responsibility"] = PARENT_RESPONSIBILITY_ID
        for exception in inherited["ruling"]["exceptions"]:
            exception["work"] = WORK_ID
    data[state][0]["ruling"].update(
        verdict="rejected",
        statement="Reject the release cut while the audit is open.",
        exceptions=[{"work": WORK_ID, "text": "Security fixes may still ship."}],
    )
    snapshot = parse_work_register_readback(data)
    row = work_ruling_by_id(snapshot, ruling_id)
    assert row is not None
    assert row.inherited_from == PARENT_RESPONSIBILITY_ID
    assert row.ruling.responsibility == PARENT_RESPONSIBILITY_ID
    assert row.ruling.proposal == proposal_id
    assert row.ruling.state == state
    assert row.ruling.verdict == "rejected"
    assert row.ruling.statement == "Reject the release cut while the audit is open."
    assert row.ruling.exceptions == [
        WorkRulingException(work=WORK_ID, text="Security fixes may still ship.")
    ]


def test_history_requires_the_exact_row_even_when_another_ruling_names_it() -> None:
    data = readback()
    del data["superseded"]
    snapshot = parse_work_register_readback(data)
    assert work_ruling_by_id(snapshot, FIRST_RULING_ID) is None
    assert work_ruling_by_id(snapshot, SECOND_RULING_ID[:-1]) is None
    del data["operative"]
    assert (
        work_ruling_by_id(parse_work_register_readback(data), SECOND_RULING_ID) is None
    )


@pytest.mark.parametrize("state", ["operative", "superseded"])
def test_history_refuses_duplicate_ids_within_a_list(state: str) -> None:
    data = readback()
    data[state].append(copy.deepcopy(data[state][0]))
    snapshot = parse_work_register_readback(data)
    assert work_ruling_by_id(snapshot, data[state][0]["ruling"]["id"]) is None


def test_history_refuses_duplicate_ids_across_lists() -> None:
    data = readback()
    data["superseded"][0]["ruling"]["id"] = SECOND_RULING_ID
    assert (
        work_ruling_by_id(parse_work_register_readback(data), SECOND_RULING_ID) is None
    )


def test_trace_keeps_the_agent_decision_distinct_from_the_discussion() -> None:
    data = readback()
    original = data["superseded"][0]["ruling"]
    original["reason"] = "The audit window closes before the weekend."
    original["grant"]["source"] = {
        "kind": "principal",
        "key": {"kind": "principal", "id": "operator"},
    }
    data["proposals"][0]["answers"] = [
        {
            "at": "2026-12-01T01:09:10.196750000Z",
            "by": actor("reviewer", 1),
            "role": "consulted",
            "text": "I would wait until Monday.",
            "interpretation": dict(_READING, quote="Friday"),
        }
    ]
    snapshot = parse_work_register_readback(data)
    assert snapshot.superseded and snapshot.proposals
    trace = decision_trace_by_id(snapshot, FIRST_RULING_ID)
    assert isinstance(trace, WorkDecisionTrace)
    assert trace.decision is snapshot.superseded[0]
    assert trace.decision.ruling.decider.party == member_party("chair", 5)
    assert trace.decision.ruling.grant.source == original["grant"]["source"]
    assert trace.decision.ruling.reason == original["reason"]
    assert trace.proposal is snapshot.proposals[0]
    assert trace.proposal.answers and trace.proposal.answers[0].interpretation
    assert trace.proposal.answers[0].interpretation.quote == "Friday"
    current = decision_trace_by_id(snapshot, SECOND_RULING_ID)
    assert current and current.proposal is snapshot.proposals[1]
    assert current.decision.ruling.reason is None


@pytest.mark.parametrize(
    ("path", "value"),
    [
        (("operative", 0, "inherited_from"), PARENT_RESPONSIBILITY_ID),
        (("operative", 0, "ruling", "responsibility"), PARENT_RESPONSIBILITY_ID),
        (("proposals", 1, "responsibility"), PARENT_RESPONSIBILITY_ID),
        (("proposals", 1, "state"), "open"),
        (("proposals", 1, "ruling"), FIRST_RULING_ID),
        (("proposals", 0, "id"), SECOND_PROPOSAL_ID),
        (("proposals", 1, "id"), FIRST_PROPOSAL_ID),
        (("proposals",), None),
    ],
)
def test_trace_omits_an_unproven_source(path: tuple[Any, ...], value: Any) -> None:
    snapshot = parse_work_register_readback(altered(readback(), path, value))
    trace = decision_trace_by_id(snapshot, SECOND_RULING_ID)
    assert snapshot.operative and trace
    assert trace.decision is snapshot.operative[0]
    assert trace.proposal is None


def test_trace_requires_a_unique_exact_ruling() -> None:
    data = readback()
    data["superseded"][0]["ruling"]["id"] = SECOND_RULING_ID
    snapshot = parse_work_register_readback(data)
    assert decision_trace_by_id(snapshot, FIRST_RULING_ID) is None
    assert decision_trace_by_id(snapshot, SECOND_RULING_ID) is None


def test_every_part_the_schema_names_is_read() -> None:
    read = parse_work_register_readback(fuller_readback())

    assert read.delegated == [
        WorkDelegationRead(
            responsibility=CHILD_RESPONSIBILITY_ID,
            work=CHILD_WORK_ID,
            responsible=member_party("reviewer", 1),
        )
    ]
    assert read.operative is not None
    own, inherited = read.operative
    assert own.inherited_from is None
    assert inherited.inherited_from == PARENT_RESPONSIBILITY_ID
    assert inherited.ruling.responsibility == PARENT_RESPONSIBILITY_ID
    assert inherited.ruling.exceptions == [
        WorkRulingException(text="The child item ships a day later.", work=CHILD_WORK_ID)
    ]
    assert read.proposals is not None
    pending = read.proposals[-1]
    assert (pending.state, pending.ruling, pending.proposer_role) == (
        "open",
        None,
        "consulted",
    )
    assert pending.answers is not None
    (said,) = pending.answers
    assert (said.role, said.text) == ("consulted", "Tuesday suits the reviewers.")
    assert said.by.party == member_party("reviewer", 1)
    assert said.interpretation is None
    assert own.ruling.reason is None
    responsibility = read.responsibility
    assert responsibility.parent == PARENT_RESPONSIBILITY_ID
    assert responsibility.delegated_by is not None
    assert responsibility.delegated_by.party == member_party("director", 2)
    assert responsibility.predecessors is not None
    assert responsibility.predecessors[0].party == member_party("liaison", 2)
    assert responsibility.predecessors[0].until == "2026-11-30T09:00:00Z"


@pytest.mark.parametrize(
    "names",
    [
        {},
        {"responsibility_id": RESPONSIBILITY_ID, "work_id": WORK_ID},
    ],
    ids=["neither", "both"],
)
@pytest.mark.asyncio
async def test_a_read_that_names_both_or_neither_is_refused_and_sends_nothing(
    names: dict[str, str],
) -> None:
    client, calls = fake_client({"workgraph/register/read": readback()})

    with pytest.raises(ValueError):
        await client.read_workgraph_register(**names)

    assert calls == []


@pytest.mark.parametrize(
    ("code", "text"),
    [
        ("actor_required", ACTOR_REQUIRED_TEXT),
        ("responsibility_not_found", NOT_FOUND_TEXT),
    ],
)
@pytest.mark.asyncio
async def test_a_refused_read_carries_its_typed_refusal(code: str, text: str) -> None:
    """A plain ``rkat-rpc`` binds no party and refuses ``actor_required``; a
    responsibility the bound party takes no part in is refused
    ``responsibility_not_found``, exactly as one that does not exist."""
    refused_call = MeerkatError(
        "-32602", text, details={"work_register_refusal": {"code": code}}
    )
    client, calls = fake_client({"workgraph/register/read": refused_call})

    with pytest.raises(MeerkatError) as refused:
        await client.read_workgraph_register(work_id=WORK_ID)

    assert work_register_refusal(refused.value) == {"code": code}
    assert calls == [("workgraph/register/read", {"work_id": WORK_ID})]


# One row for each closed vocabulary, at each place the readback holds it.
_PARTICIPANT = ("responsibility", "participants", 0)
_DECIDER = ("responsibility", "decider")
_RULING = ("operative", 0, "ruling")
_ANSWER = ("proposals", 2, "answers", 0)
_INTERPRETATION = (*_ANSWER, "interpretation")
_READING = {
    "quote": "the notes to Tuesday",
    "strength": "uncertain",
    "certainty": "low",
    "duration": "unspecified",
    "context": "  The reviewers meet on Tuesday.\nNo deadline was given.  ",
}


@pytest.mark.parametrize(
    "reading",
    [
        _READING,
        dict(_READING, strength="permission", certainty="high", duration="standing"),
        dict(_READING, strength="request", certainty="medium", duration="once"),
    ],
)
def test_an_interpretation_belongs_to_the_answer_and_decides_nothing(
    reading: dict[str, Any],
) -> None:
    data = altered(fuller_readback(), _INTERPRETATION, reading)
    snapshot = parse_work_register_readback(data)
    assert snapshot.proposals
    proposal = snapshot.proposals[-1]
    assert proposal.state == "open" and proposal.ruling is None
    assert proposal.answers
    (answer,) = proposal.answers
    assert answer.by.party == member_party("reviewer", 1)
    assert answer.text == "Tuesday suits the reviewers."
    assert answer.interpretation == WorkDecisionInterpretation(**reading)


def test_decider_reasons_stay_with_their_own_rulings() -> None:
    data = readback()
    data["superseded"][0]["ruling"]["reason"] = "  The audit was due Friday.\n"
    data["operative"][0]["ruling"]["reason"] = "The audit moved to Monday."
    snapshot = parse_work_register_readback(data)
    previous = work_ruling_by_id(snapshot, FIRST_RULING_ID)
    current = work_ruling_by_id(snapshot, SECOND_RULING_ID)
    assert previous and current
    assert previous.ruling.reason == "  The audit was due Friday.\n"
    assert current.ruling.reason == "The audit moved to Monday."
    assert current.ruling.statement == "Cut on Monday."
    assert current.ruling.verdict == "approved"


@pytest.mark.parametrize("field", _READING)
def test_an_interpretation_requires_every_field(field: str) -> None:
    reading = _without(_READING, field)
    data = altered(fuller_readback(), _INTERPRETATION, reading)
    with pytest.raises(MeerkatError) as refused:
        parse_work_register_readback(data)
    assert refused.value.code == "INVALID_RESPONSE"
    assert field in str(refused.value)


@pytest.mark.parametrize(
    "reading",
    [
        "Tuesday",
        dict(_READING, quote=4),
        dict(_READING, quote=" "),
        dict(_READING, quote="Tuesday suits the reviewers."),
        dict(_READING, context=None),
        dict(_READING, context="\t "),
        dict(_READING, strength="approved"),
        dict(_READING, certainty="sure"),
        dict(_READING, duration="forever"),
        dict(_READING, verdict="approved"),
    ],
)
def test_malformed_interpretations_fail_the_read(reading: Any) -> None:
    data = altered(fuller_readback(), _INTERPRETATION, reading)
    with pytest.raises(MeerkatError) as refused:
        parse_work_register_readback(data)
    assert refused.value.code == "INVALID_RESPONSE"
    assert "interpretation" in str(refused.value)


CLOSED_VALUE_ROWS: list[tuple[str, tuple[Any, ...], str]] = [
    ("reader_role", ("reader_role",), "auditor"),
    ("participant_role", (*_PARTICIPANT, "role"), "observer"),
    ("proposer_role", ("proposals", 2, "proposer_role"), "auditor"),
    ("answer_role", (*_ANSWER, "role"), "auditor"),
    ("responsibility_state", ("responsibility", "state"), "released"),
    ("proposal_state", ("proposals", 0, "state"), "shelved"),
    ("operative_ruling_state", (*_RULING, "state"), "levitating"),
    ("superseded_ruling_state", ("superseded", 0, "ruling", "state"), "levitating"),
    ("ruling_verdict", (*_RULING, "verdict"), "deferred"),
    ("responsible_kind", ("responsibility", "responsible", "kind"), "stranger"),
    ("decider_kind", (*_DECIDER, "party", "kind"), "stranger"),
    ("decider_bound_by_kind", (*_DECIDER, "bound_by", "party", "kind"), "stranger"),
    ("participant_kind", (*_PARTICIPANT, "party", "kind"), "stranger"),
    ("participant_named_by_kind", (*_PARTICIPANT, "named_by", "party", "kind"), "stranger"),
    ("delegated_by_kind", ("responsibility", "delegated_by", "party", "kind"), "stranger"),
    ("predecessor_kind", ("responsibility", "predecessors", 0, "party", "kind"), "stranger"),
    ("ruling_decider_kind", (*_RULING, "decider", "party", "kind"), "stranger"),
    ("proposer_kind", ("proposals", 0, "proposer", "party", "kind"), "stranger"),
    ("answer_by_kind", (*_ANSWER, "by", "party", "kind"), "stranger"),
    ("delegated_responsible_kind", ("delegated", 0, "responsible", "kind"), "stranger"),
]


@pytest.mark.parametrize(
    ("path", "value"),
    [(path, value) for _, path, value in CLOSED_VALUE_ROWS],
    ids=[name for name, _, _ in CLOSED_VALUE_ROWS],
)
@pytest.mark.asyncio
async def test_a_readback_with_an_unknown_closed_value_fails_the_read(
    path: tuple[Any, ...], value: str
) -> None:
    document = altered(fuller_readback(), path, value)

    client, _ = fake_client({"workgraph/register/read": document})
    with pytest.raises(MeerkatError) as refused:
        await client.read_workgraph_register(responsibility_id=RESPONSIBILITY_ID)

    assert refused.value.code == "INVALID_RESPONSE"
    # The value was refused as one this SDK does not know, by name.
    assert "unsupported" in str(refused.value)
    assert repr(value) in str(refused.value)


@pytest.mark.parametrize(
    ("path", "value", "said"),
    [
        (("operative", 0, "ruling", "state"), "superseded", "listed as operative"),
        (("superseded", 0, "ruling", "state"), "operative", "listed as superseded"),
        (("superseded", 0, "ruling", "superseded_by"), None, "superseded_by"),
        (
            ("operative", 0, "ruling", "superseded_by"),
            "ruling_01a22f26-03b4-708c-980b-9ebc9348c3c9",
            "must not name superseded_by",
        ),
    ],
    ids=[
        "superseded_ruling_listed_operative",
        "operative_ruling_listed_superseded",
        "superseded_ruling_names_no_replacement",
        "operative_ruling_names_a_replacement",
    ],
)
def test_a_ruling_is_held_to_the_list_it_is_in(
    path: tuple[Any, ...], value: Any, said: str
) -> None:
    """A known state in the wrong list is as wrong as an unknown one: what
    stands and what was replaced are never read as each other."""
    document = altered(readback(), path, value)

    with pytest.raises(MeerkatError) as refused:
        parse_work_register_readback(document)

    assert refused.value.code == "INVALID_RESPONSE"
    assert said in str(refused.value)


def test_a_superseded_ruling_with_no_replacement_field_fails_the_read() -> None:
    document = readback()
    del document["superseded"][0]["ruling"]["superseded_by"]

    with pytest.raises(MeerkatError) as refused:
        parse_work_register_readback(document)

    assert refused.value.code == "INVALID_RESPONSE"
    assert "superseded_by" in str(refused.value)


def _without(document: dict[str, Any], key: str) -> dict[str, Any]:
    return {name: value for name, value in document.items() if name != key}


@pytest.mark.parametrize(
    "broken",
    [
        None,
        [],
        _without(readback(), "responsibility"),
        _without(readback(), "reader_role"),
        altered(readback(), ("responsibility", "version"), "7"),
        altered(readback(), ("responsibility", "responsible"), "liaison"),
        altered(readback(), ("responsibility", "participants"), {}),
        altered(readback(), ("operative",), {}),
        altered(readback(), ("operative", 0), {"state": "operative"}),
        altered(readback(), ("operative", 0, "ruling", "scope"), "release.cut"),
        altered(readback(), ("operative", 0, "ruling", "grant"), "grant-release-chair"),
        altered(readback(), ("operative", 0, "ruling", "grant", "source"), "host"),
        altered(readback(), ("operative", 0, "ruling", "exceptions", 0), "none"),
        altered(readback(), (*_RULING, "reason"), 42),
        altered(readback(), (*_RULING, "reason"), " \n"),
        altered(readback(), ("proposals", 0, "affects"), [7]),
        altered(readback(), ("proposals", 0, "proposer"), "liaison"),
    ],
    ids=[
        "null",
        "list",
        "no_responsibility",
        "no_reader_role",
        "text_version",
        "text_party",
        "participants_object",
        "operative_object",
        "entry_without_ruling",
        "text_scope",
        "text_grant",
        "text_grant_source",
        "text_exception",
        "numeric_reason",
        "blank_reason",
        "number_in_affects",
        "text_proposer",
    ],
)
def test_a_malformed_readback_fails_the_read(broken: Any) -> None:
    with pytest.raises(MeerkatError) as refused:
        parse_work_register_readback(broken)
    assert refused.value.code == "INVALID_RESPONSE"


def test_a_readback_keeps_the_hosts_own_words_this_sdk_does_not_know() -> None:
    """The source of a grant and where an actor's party was bound from are
    the host's statements, not vocabularies this SDK closes: a kind added
    later does not fail the read and is kept as it was sent."""
    document = readback()
    later_source = {"kind": "a_source_added_later", "ticket": "CHG-1"}
    document["operative"][0]["ruling"]["grant"]["source"] = later_source
    document["responsibility"]["decider"]["grant"]["source"] = {
        "kind": "principal",
        "key": {"kind": "principal", "id": "ops"},
    }
    document["operative"][0]["ruling"]["decider"]["source"] = "a_source_added_later"
    document["operative"][0]["ruling"]["scope"] = ["release.cut", "a.topic.added.later"]

    read = parse_work_register_readback(document)

    assert read.operative is not None
    ruling = read.operative[0].ruling
    assert ruling.grant.source == later_source
    assert ruling.decider.source == "a_source_added_later"
    assert ruling.scope == ["release.cut", "a.topic.added.later"]
    assert read.responsibility.decider is not None
    assert read.responsibility.decider.grant.source == {
        "kind": "principal",
        "key": {"kind": "principal", "id": "ops"},
    }


def test_a_refusal_reads_typed_from_the_error_data() -> None:
    stale = MeerkatError(
        "-32602",
        "stale",
        details={
            "work_register_refusal": {
                "code": "stale_register_version",
                "expected": 6,
                "current": 7,
            }
        },
    )
    assert work_register_refusal(stale) == {
        "code": "stale_register_version",
        "expected": 6,
        "current": 7,
    }

    # An error that carries no register refusal is not one.
    assert work_register_refusal(MeerkatError("-32602", "plain")) is None
    assert work_register_refusal(MeerkatError("-32020", "x", details={"kind": "y"})) is None
    assert (
        work_register_refusal(
            MeerkatError(
                "-32602", "x", details={"work_order_refusal": {"code": "actor_required"}}
            )
        )
        is None
    )
    assert work_register_refusal(MeerkatError("-32603", "the server's fault")) is None
    assert work_register_refusal(ValueError("not an rpc error")) is None


@pytest.mark.parametrize(
    "refusal",
    [
        {"code": "invented_code"},
        {"code": "responsibility_not_found_v2"},
        {"code": "order_not_found"},
        {"code": 7},
        {},
        "actor_required",
        {"code": "stale_register_version"},
        {"code": "stale_register_version", "expected": 6},
        {"code": "stale_register_version", "expected": "6", "current": 7},
    ],
    ids=[
        "unknown_code",
        "unknown_code_like_a_known_one",
        "a_work_order_code",
        "code_not_text",
        "no_code",
        "not_an_object",
        "stale_without_versions",
        "stale_without_current",
        "stale_with_text_version",
    ],
)
def test_a_refusal_outside_the_closed_vocabulary_is_an_error_never_another_code(
    refusal: Any,
) -> None:
    """The refusal vocabulary is closed: a code this SDK does not know is
    neither dropped (read as no refusal) nor read as another."""
    with pytest.raises(MeerkatError) as refused:
        parse_work_register_refusal(refusal)
    assert refused.value.code == "INVALID_RESPONSE"

    error = MeerkatError("-32602", "refused", details={"work_register_refusal": refusal})
    with pytest.raises(MeerkatError) as refused:
        work_register_refusal(error)
    assert refused.value.code == "INVALID_RESPONSE"


def _consts(schema: dict[str, Any]) -> set[str]:
    return {variant["const"] for variant in schema["oneOf"]}


def test_the_refusal_codes_are_the_schemas_closed_vocabulary() -> None:
    """The codes this SDK accepts are exactly the tags of the emitted refusal
    schema, and each of them reads."""
    wire = json.loads(_WIRE_TYPES.read_text(encoding="utf-8"))
    tags = {
        variant["properties"]["code"]["const"]
        for variant in wire["WireWorkRegisterRefusal"]["oneOf"]
    }
    assert WORK_REGISTER_REFUSAL_CODES == tags
    assert len(tags) == 19
    assert {"actor_required", "responsibility_not_found"} <= WORK_REGISTER_REFUSAL_CODES
    fields = {"stale_register_version": {"expected": 6, "current": 7}}
    for code in sorted(WORK_REGISTER_REFUSAL_CODES):
        refusal = {"code": code, **fields.get(code, {})}
        assert parse_work_register_refusal(refusal) == refusal
        error = MeerkatError("-32602", "refused", details={"work_register_refusal": refusal})
        assert work_register_refusal(error) == refusal


def test_the_closed_vocabularies_are_the_schemas() -> None:
    """Every vocabulary the reader holds closed is the emitted schema's, and
    the base document uses only values of them."""
    wire = json.loads(_WIRE_TYPES.read_text(encoding="utf-8"))
    defs = wire["WorkRegisterReadback"]["$defs"]
    assert work_register.WORK_REGISTER_ROLES == _consts(defs["WorkRegisterRole"])
    assert work_register.WORK_PARTICIPANT_ROLES == _consts(defs["WorkParticipantRole"])
    assert work_register.WORK_RESPONSIBILITY_STATES == _consts(
        defs["WorkResponsibilityState"]
    )
    assert work_register.WORK_PROPOSAL_STATES == _consts(defs["WorkProposalState"])
    assert work_register.WORK_DECISION_STRENGTHS == _consts(
        defs["WorkDecisionStrength"]
    )
    assert work_register.WORK_DECISION_CERTAINTIES == _consts(
        defs["WorkDecisionCertainty"]
    )
    assert work_register.WORK_DECISION_DURATIONS == _consts(
        defs["WorkDecisionDuration"]
    )
    assert work_register.WORK_RULING_STATES == _consts(defs["WorkRulingState"])
    assert work_register.WORK_VERDICTS == _consts(defs["WorkVerdict"])
    assert work_register.WORK_RULING_STATES == {"operative", "superseded"}
    for role in sorted(work_register.WORK_REGISTER_ROLES):
        document = altered(readback(), ("reader_role",), role)
        assert parse_work_register_readback(document).reader_role == role


def test_the_client_has_no_register_input_wrapper() -> None:
    """The public RPC serves register history and fresh citations only."""
    register_methods = sorted(
        name for name in dir(MeerkatClient)
        if "workgraph_register" in name or "workgraph_instruction" in name
    )
    assert register_methods == ["cite_workgraph_instruction", "read_workgraph_register"]


def citation() -> tuple[dict[str, str], dict[str, Any]]:
    import hashlib

    words = "  Keep café labels.\nDo not send.  "
    approval = readback()["operative"][0]["ruling"]
    del approval["exceptions"]
    request = {
        "responsibility_id": RESPONSIBILITY_ID,
        "proposal_id": SECOND_PROPOSAL_ID,
        "ruling_id": SECOND_RULING_ID,
        "work_id": WORK_ID,
        "topic": "release.cut",
        "namespace": "release",
        "key": "notes",
    }
    return request, {
        "session_id": "0190a7c8-0000-7000-8000-000000000001",
        "namespace": "release",
        "key": "notes",
        "revision": "18446744073709551615",
        "original_speaker": "unavailable",
        "content_sha256": "sha256:" + hashlib.sha256(words.encode()).hexdigest(),
        "body_bytes": len(words.encode()),
        "words": words,
        "approval": approval,
        "proposed_by": {
            "party": {"kind": "local", "key": {"id": "office", "kind": "principal"}},
            "source": "host_principal",
        },
    }


@pytest.mark.asyncio
async def test_citation_rechecks_the_exact_words_and_ruling() -> None:
    request, doc = citation()
    client, calls = fake_client({"workgraph/register/cite": doc})
    result = await client.cite_workgraph_instruction(**request)
    assert calls == [("workgraph/register/cite", request)]
    assert result.words == doc["words"] != result.approval.statement
    assert result.body_bytes == len(result.words.encode())
    assert result.revision == doc["revision"]
    assert result.original_speaker == "unavailable"


@pytest.mark.asyncio
@pytest.mark.parametrize(
    ("path", "value"),
    [
        (("session_id",), "not-a-session"),
        (("approval", "grant", "reference"), ""),
        (("approval", "responsibility"), PARENT_RESPONSIBILITY_ID),
        (("approval", "proposal"), FIRST_PROPOSAL_ID),
        (("approval", "id"), FIRST_RULING_ID),
        (("approval", "state"), "superseded"),
        (("approval", "superseded_by"), FIRST_RULING_ID),
        (("approval", "exceptions"), [{"text": "Except today."}]),
        (("approval", "verdict"), "rejected"),
        (("approval", "scope"), ["another.topic"]),
        (("approval", "affects"), [WORK_ID, CHILD_WORK_ID]),
        (("proposed_by", "source"), "mob_member"),
        (("proposed_by", "party", "key", "kind"), "agent"),
        (("original_speaker",), "office"),
        (("namespace",), "ops"),
        (("key",), "today"),
        (("revision",), "18446744073709551616"),
        (("revision",), "0"),
        (("words",), "Keep labels."),
        (("body_bytes",), 1),
        (("content_sha256",), "sha256:" + "0" * 64),
    ],
)
async def test_citation_refuses_mismatched_authority_or_text(
    path: tuple[str, ...], value: Any
) -> None:
    request, doc = citation()
    client, _ = fake_client({"workgraph/register/cite": altered(doc, path, value)})
    with pytest.raises(MeerkatError) as exc:
        await client.cite_workgraph_instruction(**request)
    assert exc.value.code == "INVALID_RESPONSE"
