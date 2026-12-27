"""Keyed responsibility inputs and retained decision history."""

from __future__ import annotations

from dataclasses import asdict

import pytest

from meerkat import (
    WORK_REGISTER_STEPS,
    MeerkatError,
    WorkDecisionInterpretation,
    WorkOwnerKey,
    WorkRegisterInput,
    WorkRegisterReceipt,
    WorkRulingException,
    WorkRulingRevocation,
    WorkRulingSpend,
    decision_trace_by_id,
    operative_work_rulings,
    parse_work_register_readback,
    work_register_refusal,
    work_ruling_by_id,
)

from .test_work_register_wrappers import (
    CHILD_RESPONSIBILITY_ID,
    CHILD_WORK_ID,
    FIRST_RULING_ID,
    PARENT_RESPONSIBILITY_ID,
    RESPONSIBILITY_ID,
    SECOND_PROPOSAL_ID,
    SECOND_RULING_ID,
    WORK_ID,
    actor,
    altered,
    fake_client,
    grant,
    readback,
)

METHOD = "workgraph/register/input"
KEY = "release-2026-12/proposal-1"
AT = "2026-12-02T01:09:10Z"
TARGET = {"kind": "local", "key": {"kind": "principal", "id": "chair"}}
SCOPE = ["release.cut"]
ON = {"responsibility_id": RESPONSIBILITY_ID, "expected_version": 7}
RULING = {**ON, "ruling_id": SECOND_RULING_ID}
INPUTS = {
    "open": {"work_id": WORK_ID},
    "delegate": {**ON, "child_work_id": CHILD_WORK_ID, "to": TARGET},
    "name": {**ON, "participant": TARGET, "role": "consulted"},
    "bind_decider": {**ON, "scope": SCOPE, "decider": TARGET},
    "propose": {
        **ON,
        "scope": SCOPE,
        "affects": [WORK_ID],
        "question": "Cut on Monday?",
    },
    "answer": {
        **ON,
        "proposal_id": SECOND_PROPOSAL_ID,
        "text": "My reading.",
        "interpretation": {
            "quote": "Monday",
            "context": "This release",
            "duration": "once",
            "strength": "preference",
            "certainty": "medium",
        },
    },
    "rule": {
        **ON,
        "proposal_id": SECOND_PROPOSAL_ID,
        "verdict": "approved",
        "statement": "Cut on Monday.",
        "reason": "  Café opens.\n",
        "exceptions": [{"text": "Keep the draft."}],
        "supersedes": FIRST_RULING_ID,
    },
    "revoke": {**RULING, "reason": "The launch was postponed."},
    "delete": {**RULING, "reason": "Closed for audit."},
    "spend": {**RULING, "action_id": "ship-12"},
    "take_over": {"work_id": WORK_ID, "expected_version": 7},
}


def receipt(step):
    row = {
        "responsibility_id": RESPONSIBILITY_ID,
        "responsibility_version": 1 if step == "open" else 8,
        "step": step,
        "identity": {"key": KEY, "request_digest": "v1:sha256:" + "a" * 64},
        "at": AT,
    }
    if step == "delegate":
        row["child_id"] = CHILD_RESPONSIBILITY_ID
    if step in ("propose", "answer", "rule", "revoke", "delete", "spend"):
        row["proposal_id"] = SECOND_PROPOSAL_ID
    if step in ("rule", "revoke", "delete", "spend"):
        row["ruling_id"] = SECOND_RULING_ID
    if step == "rule":
        row["supersedes"] = FIRST_RULING_ID
    return row


@pytest.mark.asyncio
@pytest.mark.parametrize("outcome", ["committed", "replayed"])
@pytest.mark.parametrize("step", sorted(INPUTS))
async def test_every_step_sends_one_keyed_input_and_reads_its_original_receipt(
    step, outcome
):
    assert WORK_REGISTER_STEPS == INPUTS.keys()
    response = {"outcome": outcome, "receipt": receipt(step)}
    client, calls = fake_client({METHOD: response})
    request = {"step": step, **INPUTS[step]}
    if step == "rule":
        request["exceptions"] = [WorkRulingException(text="Keep the draft.")]
    if step == "answer":
        request["interpretation"] = WorkDecisionInterpretation(
            **request["interpretation"]
        )
    if step == "bind_decider":
        request["decider"] = {
            "kind": "local",
            "key": WorkOwnerKey(kind="principal", id="chair"),
        }
    result = await client.submit_workgraph_register_input(input_key=KEY, input=request)
    assert calls == [
        (METHOD, {"input_key": KEY, "input": {"step": step, **INPUTS[step]}})
    ]
    assert result["outcome"] == outcome
    assert isinstance(result["receipt"], WorkRegisterReceipt)
    assert {
        k: v for k, v in asdict(result["receipt"]).items() if v is not None
    } == receipt(step)


@pytest.mark.asyncio
async def test_conflict_returns_step_that_owns_the_key_and_refusal_preserves_versions():
    request: WorkRegisterInput = {"step": "open", "work_id": WORK_ID}
    conflict = {"outcome": "conflict", "input_key": KEY, "step": "propose"}
    client, _ = fake_client({METHOD: conflict})
    assert (
        await client.submit_workgraph_register_input(input_key=KEY, input=request)
        == conflict
    )
    stale = {"code": "stale_register_version", "expected": 7, "current": 8}
    error = MeerkatError("-32602", "stale", details={"work_register_refusal": stale})
    client, _ = fake_client({METHOD: error})
    with pytest.raises(MeerkatError) as raised:
        await client.submit_workgraph_register_input(
            input_key=KEY, input={"step": "spend", **INPUTS["spend"]}
        )
    assert work_register_refusal(raised.value) == stale


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "change",
    [
        {"step": "new_step"},
        {"actor": actor("chair", 5)},
        {"grant": grant()},
        {"expected_version": True},
        {"expected_version": 2**64},
        {"expected_version": -1},
        {"scope": []},
        {"scope": ["   "]},
        {"decider": {"kind": "local", "key": {"kind": "unknown", "id": "chair"}}},
        {"decider": {**TARGET, "seat": {"member_generation": 3}}},
    ],
)
async def test_bad_inputs_never_reach_transport(change):
    client, calls = fake_client({})
    request = {"step": "bind_decider", **INPUTS["bind_decider"], **change}
    with pytest.raises(ValueError):
        await client.submit_workgraph_register_input(input_key=KEY, input=request)
    assert calls == []


@pytest.mark.asyncio
@pytest.mark.parametrize("key", ["", " key", "line\nbreak", "ö" * 257])
async def test_a_key_is_never_trimmed_or_truncated(key):
    client, calls = fake_client({})
    with pytest.raises(ValueError):
        await client.submit_workgraph_register_input(
            input_key=key, input={"step": "open", "work_id": WORK_ID}
        )
    assert not calls


@pytest.mark.asyncio
@pytest.mark.parametrize(
    ("path", "value"),
    [
        (("outcome",), "queued"),
        (("input_key",), KEY),
        (("receipt", "actor"), actor("chair", 5)),
        (("receipt", "identity", "key"), "other"),
        (("receipt", "identity", "request_digest"), ""),
        (("receipt", "step"), "answer"),
        (("receipt", "responsibility_version"), True),
        (("receipt", "responsibility_version"), 9),
        (("receipt", "responsibility_id"), CHILD_RESPONSIBILITY_ID),
        (("receipt", "proposal_id"), None),
        (("receipt", "ruling_id"), None),
        (("receipt", "child_id"), CHILD_RESPONSIBILITY_ID),
        (("receipt", "supersedes"), None),
    ],
)
async def test_receipt_must_match_the_input(path, value):
    response = altered(
        {"outcome": "committed", "receipt": receipt("rule")}, path, value
    )
    client, _ = fake_client({METHOD: response})
    with pytest.raises(MeerkatError) as error:
        await client.submit_workgraph_register_input(
            input_key=KEY, input={"step": "rule", **INPUTS["rule"]}
        )
    assert error.value.code == "INVALID_RESPONSE"


def audit(version=8):
    return {
        "actor": actor("chair", 5),
        "grant": grant(),
        "at": AT,
        "responsibility_version": version,
    }


@pytest.mark.parametrize("key", ["lapsed", "revoked", "spent", "deleted"])
def test_history_keeps_inactive_decisions_and_their_audit_records(key):
    doc = readback()
    doc[key] = doc.pop("operative")
    ruling = doc[key][0]["ruling"]
    if key != "lapsed":
        ruling["state"] = key
    if key in ("revoked", "deleted"):
        ruling["revocation"] = {**audit(), "reason": "Withdraw."}
    if key == "spent":
        ruling["spend"] = {**audit(), "action_id": "ship-12"}
    if key == "deleted":
        ruling["deletion"] = {**audit(9), "reason": "Archive."}
    snapshot = parse_work_register_readback(doc)
    assert operative_work_rulings(snapshot, work_id=WORK_ID, topic=SCOPE[0]) == []
    row = work_ruling_by_id(snapshot, SECOND_RULING_ID)
    assert row is getattr(snapshot, key)[0]
    trace = decision_trace_by_id(snapshot, SECOND_RULING_ID)
    assert trace and trace.proposal and trace.proposal.id == SECOND_PROPOSAL_ID
    assert trace.lapsed is (key == "lapsed")
    if key == "lapsed":
        assert trace.decision.ruling.state == "operative"
        row.inherited_from = PARENT_RESPONSIBILITY_ID
        inherited = decision_trace_by_id(snapshot, SECOND_RULING_ID)
        assert inherited and inherited.lapsed and inherited.proposal is None
    if key in ("revoked", "deleted"):
        assert isinstance(row.ruling.revocation, WorkRulingRevocation)
        assert row.ruling.revocation.reason == "Withdraw."
    if key == "deleted":
        assert row.ruling.deletion.reason == "Archive."
    if key == "spent":
        assert isinstance(row.ruling.spend, WorkRulingSpend)
        assert row.ruling.spend.action_id == "ship-12"


@pytest.mark.parametrize(
    ("state", "fields"),
    [
        ("operative", {"revocation": {**audit(), "reason": "Withdraw."}}),
        ("revoked", {}),
        ("spent", {"spend": {**audit(), "action_id": " "}}),
        ("spent", {"spend": {**audit(True), "action_id": "ship-12"}}),
        ("deleted", {}),
        (
            "deleted",
            {
                "deletion": {**audit(9), "reason": "Archive."},
                "revocation": {**audit(), "reason": "Withdraw."},
                "spend": {**audit(), "action_id": "ship-12"},
            },
        ),
    ],
)
def test_inconsistent_ruling_history_is_invalid(state, fields):
    doc = readback()
    doc[state] = doc.pop("operative")
    doc[state][0]["ruling"].update(state=state, **fields)
    with pytest.raises(MeerkatError) as error:
        parse_work_register_readback(doc)
    assert error.value.code == "INVALID_RESPONSE"


def grant_with_terms():
    return {
        "kind": "host_declaration_with_terms",
        "reference": "host/alpha",
        "terms": {
            "duration": "once",
            "subject": {"kind": "mob", "id": "alpha"},
            "authority": {"kind": "delegated_agent", "grant_ends_at": AT},
            "expires_at": None,
            "review_at": AT,
        },
    }


def test_grant_terms_survive_a_read_as_typed_facts_separate_from_answers():
    document = readback()
    source = grant_with_terms()
    document["operative"][0]["ruling"]["grant"]["source"] = source
    snapshot = parse_work_register_readback(document)
    terms = snapshot.operative[0].ruling.grant.source["terms"]
    assert asdict(terms) == source["terms"]
    assert terms.duration == "once"
    assert terms.subject["kind"] == "mob"


def test_person_authority_keeps_its_qualified_identity_separate_from_the_issuer():
    doc = readback()
    source = grant_with_terms()
    source["kind"] = "principal_with_terms"
    del source["reference"]
    source["key"] = {"kind": "principal", "id": "issuer"}
    source["terms"]["authority"] = {
        "kind": "person",
        "identity": {
            "principal": {
                "kind": "human",
                "id": "decider",
                "qualification": {
                    "kind": "qualified",
                    "trust_domain_id": "example.test",
                },
            }
        },
    }
    doc["operative"][0]["ruling"]["grant"]["source"] = source
    snapshot = parse_work_register_readback(doc)
    result = snapshot.operative[0].ruling.grant.source
    assert result["key"].id == "issuer"
    principal = result["terms"].authority["identity"].principal
    assert principal.id == "decider"
    assert principal.qualification["trust_domain_id"] == "example.test"


@pytest.mark.parametrize(
    "changes",
    [
        {"duration": "unspecified"},
        {"subject": {"kind": "session", "id": "123"}},
        {
            "authority": {
                "kind": "person",
                "identity": {"principal": {"kind": "human", "id": "unknown"}},
            }
        },
        {"authority": {"kind": "delegated_agent"}},
        {"authority": {"kind": "agent_convention"}, "review_at": None},
        {"authority": {"kind": "non_deciding_source"}},
    ],
)
def test_explicit_decision_terms_cannot_lose_their_limits(changes):
    document = readback()
    source = grant_with_terms()
    source["terms"].update(changes)
    document["operative"][0]["ruling"]["grant"]["source"] = source
    with pytest.raises(MeerkatError) as error:
        parse_work_register_readback(document)
    assert error.value.code == "INVALID_RESPONSE"
