"""Meta SDK calls of the long-term agent family (``meta/identity/*``).

Each call sends its method with exactly the params it names, in the one
spelling every surface writes (a create names ``agents: [{name, ...}]`` flat,
a change of one agent names it ``name``); each answer is typed; an outcome
is one of ``done``, ``pending_decision``, ``pending_preparation`` and
``refused``; every refusal is the one typed error, whose kinds are a closed
vocabulary mirrored from the gateway's; and an advisory value this SDK does
not know is kept as the gateway sent it.
"""

import asyncio
import dataclasses
import re
from pathlib import Path

import pytest

from meerkat_meta.errors import ContractMismatchError, RpcError
from meerkat_meta.runtime import MetaRuntime, _rpc_error_from_payload

DIGEST = "sha256:" + "a" * 64
NEXT_DIGEST = "sha256:" + "b" * 64
OPERATION_ID = "host." + "c" * 32 + ".req-1"
DECISION_ID = "decision:" + "d" * 64

_IDENTITY_CREATION = (
    Path(__file__).resolve().parents[3]
    / "crates"
    / "meerkat-meta"
    / "src"
    / "identity_creation"
)


class ScriptedTransport:
    """Records each request and answers it from a script: a result, or a
    JSON-RPC error, per method."""

    def __init__(self, results=None, errors=None):
        self.calls: list[tuple[str, dict]] = []
        self.request_timeout = 60.0
        self._results = dict(results or {})
        self._errors = dict(errors or {})

    def send_sync(self, request):
        method = request["method"]
        self.calls.append((method, request.get("params")))
        if method in self._errors:
            return {
                "jsonrpc": "2.0",
                "id": request.get("id"),
                "error": self._errors[method],
            }
        return {
            "jsonrpc": "2.0",
            "id": request.get("id"),
            "result": self._results.get(method, {}),
        }

    async def send_async(self, request, *, timeout=None):
        return self.send_sync(request)

    def is_running(self):
        return True

    def start(self):
        pass

    def stop(self):
        pass

    def set_callback_handler(self, handler):
        pass


def make_identities(results=None, errors=None):
    from meerkat_meta.agent_builder import CallbackDispatcher
    from meerkat_meta.runtime import IdentitiesHandle

    transport = ScriptedTransport(results=results, errors=errors)
    runtime = MetaRuntime.__new__(MetaRuntime)
    runtime._config = None
    runtime._transport = transport
    runtime._running = True
    runtime._rust_http_base = None
    runtime._lifecycle_lock = asyncio.Lock()
    runtime._shutdown_task = None
    runtime._dispatcher = CallbackDispatcher()
    return IdentitiesHandle(runtime), transport


def summary(name="scout", **overrides):
    row = {
        "name": name,
        "profile": "researcher",
        "spec_digest": DIGEST,
        "archived": False,
        "readiness": "dormant",
    }
    row.update(overrides)
    return row


def done(*agents, operation_id=OPERATION_ID):
    return {"outcome": "done", "operation_id": operation_id, "agents": list(agents)}


# ---------------------------------------------------------------------------
# Request spelling: one golden per call
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_adopt_get_list_and_operation_send_their_params():
    identities, transport = make_identities(
        results={
            "meta/identity/adopt": done({"name": "scout", "state": "committed"}),
            "meta/identity/get": summary(instructions=[], labels={}, peers=[]),
            "meta/identity/list": {"agents": []},
            "meta/identity/operation": done({"name": "scout", "state": "committed"}),
        }
    )
    await identities.adopt("scout", expected_spec_digest=DIGEST, request_id="req-1")
    await identities.get("scout")
    await identities.list()
    await identities.list(profile="researcher", include_archived=True, after="scout")
    await identities.operation(request_id="req-1")
    await identities.operation(operation_id=OPERATION_ID)
    assert transport.calls == [
        (
            "meta/identity/adopt",
            {"request_id": "req-1", "name": "scout", "expected_spec_digest": DIGEST},
        ),
        ("meta/identity/get", {"name": "scout"}),
        ("meta/identity/list", {"include_archived": False}),
        (
            "meta/identity/list",
            {"profile": "researcher", "include_archived": True, "after": "scout"},
        ),
        ("meta/identity/operation", {"request_id": "req-1"}),
        ("meta/identity/operation", {"operation_id": OPERATION_ID}),
    ]


@pytest.mark.asyncio
async def test_create_names_its_agents_flat_by_name():
    from meerkat_meta import AgentSpec, SourceEvidence

    identities, transport = make_identities(
        results={"meta/identity/create": done({"name": "scout", "state": "committed"})}
    )
    await identities.create(
        [
            AgentSpec(
                name="scout",
                profile="researcher",
                display_name="Scout",
                instructions=["Find sources.", "Cite each one."],
                context={"team": "research"},
                labels={"area": "research"},
                first_message="Introduce yourself.",
                peers=["editor"],
            ),
            AgentSpec(name="editor", profile="writer"),
        ],
        request_id="req-create",
        proposer="planner",
        source_evidence=SourceEvidence(
            attestor="host",
            subject="ticket-7",
            source_ref="tracker:7",
            observed_at_ms=1_900_000_000_000,
        ),
    )
    assert transport.calls == [
        (
            "meta/identity/create",
            {
                "request_id": "req-create",
                "agents": [
                    {
                        "name": "scout",
                        "profile": "researcher",
                        "display_name": "Scout",
                        "instructions": ["Find sources.", "Cite each one."],
                        "context": {"team": "research"},
                        "labels": {"area": "research"},
                        "first_message": "Introduce yourself.",
                        "peers": ["editor"],
                    },
                    {"name": "editor", "profile": "writer"},
                ],
                "proposer": "planner",
                "source_evidence": {
                    "attestor": "host",
                    "subject": "ticket-7",
                    "source_ref": "tracker:7",
                    "observed_at_ms": 1_900_000_000_000,
                },
            },
        )
    ]


@pytest.mark.asyncio
async def test_update_names_the_agent_what_it_sets_and_its_peers():
    from meerkat_meta import AgentSet

    identities, transport = make_identities(
        results={"meta/identity/update": done({"name": "scout", "state": "committed"})}
    )
    await identities.update(
        "scout",
        expected_spec_digest=DIGEST,
        request_id="req-update",
        set=AgentSet(
            display_name="Scout II",
            instructions=["Find primary sources."],
            context={"team": "research"},
            labels={"area": "archives"},
            labels_remove=["trial"],
            profile="senior-researcher",
        ),
        peers_add=["librarian"],
        peers_remove=["editor"],
    )
    await identities.update("scout", expected_spec_digest=DIGEST, request_id="req-noop")
    assert transport.calls == [
        (
            "meta/identity/update",
            {
                "request_id": "req-update",
                "name": "scout",
                "expected_spec_digest": DIGEST,
                "set": {
                    "display_name": "Scout II",
                    "instructions": ["Find primary sources."],
                    "context": {"team": "research"},
                    "labels": {"area": "archives"},
                    "labels_remove": ["trial"],
                    "profile": "senior-researcher",
                },
                "peers_add": ["librarian"],
                "peers_remove": ["editor"],
            },
        ),
        (
            "meta/identity/update",
            {
                "request_id": "req-noop",
                "name": "scout",
                "expected_spec_digest": DIGEST,
                "set": {},
            },
        ),
    ]


@pytest.mark.asyncio
@pytest.mark.parametrize("change", ["archive", "unarchive", "remove", "adopt"])
async def test_a_change_of_one_agent_names_it_and_the_spec_it_read(change):
    from meerkat_meta import SourceEvidence

    method = f"meta/identity/{change}"
    identities, transport = make_identities(
        results={method: done({"name": "scout", "state": "committed"})}
    )
    call = getattr(identities, change)
    await call("scout", expected_spec_digest=DIGEST, request_id="req-1")
    await call(
        "scout",
        expected_spec_digest=DIGEST,
        request_id="req-2",
        proposer="planner",
        source_evidence=SourceEvidence(
            attestor="host", subject="s", source_ref="r", observed_at_ms=7
        ),
    )
    assert transport.calls == [
        (method, {"request_id": "req-1", "name": "scout", "expected_spec_digest": DIGEST}),
        (
            method,
            {
                "request_id": "req-2",
                "name": "scout",
                "expected_spec_digest": DIGEST,
                "proposer": "planner",
                "source_evidence": {
                    "attestor": "host",
                    "subject": "s",
                    "source_ref": "r",
                    "observed_at_ms": 7,
                },
            },
        ),
    ]


@pytest.mark.asyncio
async def test_withdraw_changes_hold_and_directory_send_their_params():
    identities, transport = make_identities(
        results={
            "meta/identity/withdraw": {
                "operation_id": OPERATION_ID,
                "decision_id": DECISION_ID,
            },
            "meta/identity/changes_hold": {"held": True},
            "meta/identity/directory": {"profiles": [], "peers": []},
        }
    )
    await identities.withdraw(operation_id=OPERATION_ID)
    await identities.withdraw(request_id="req-1")
    await identities.changes_hold(True, reason="deploy window")
    await identities.changes_hold(False)
    await identities.directory()
    await identities.directory(query="res", after="researcher")
    assert transport.calls == [
        ("meta/identity/withdraw", {"operation_id": OPERATION_ID}),
        ("meta/identity/withdraw", {"request_id": "req-1"}),
        ("meta/identity/changes_hold", {"held": True, "reason": "deploy window"}),
        ("meta/identity/changes_hold", {"held": False}),
        ("meta/identity/directory", {}),
        ("meta/identity/directory", {"query": "res", "after": "researcher"}),
    ]


@pytest.mark.asyncio
async def test_plan_sends_the_change_it_plans():
    from meerkat_meta import AgentRef, AgentSpec, CreateAgents, UpdateAgent

    plan = {
        "outcome": "require_approval",
        "change": "adopt",
        "approver_id": "team:owners",
        "timeout_ms": 600_000,
        "request_digest": DIGEST,
        "subject_digest": NEXT_DIGEST,
        "rendering": "adopt scout",
    }
    identities, transport = make_identities(results={"meta/identity/plan": plan})
    await identities.plan(
        "adopt", AgentRef(name="scout", expected_spec_digest=DIGEST, request_id="req-1")
    )
    await identities.plan(
        "create",
        CreateAgents(
            agents=[AgentSpec(name="scout", profile="researcher")], request_id="req-2"
        ),
    )
    await identities.plan(
        "update",
        UpdateAgent(name="scout", expected_spec_digest=DIGEST, request_id="req-3"),
    )
    assert transport.calls == [
        (
            "meta/identity/plan",
            {
                "change": "adopt",
                "request_id": "req-1",
                "name": "scout",
                "expected_spec_digest": DIGEST,
            },
        ),
        (
            "meta/identity/plan",
            {
                "change": "create",
                "request_id": "req-2",
                "agents": [{"name": "scout", "profile": "researcher"}],
            },
        ),
        (
            "meta/identity/plan",
            {
                "change": "update",
                "request_id": "req-3",
                "name": "scout",
                "expected_spec_digest": DIGEST,
                "set": {},
            },
        ),
    ]


@pytest.mark.asyncio
async def test_a_call_that_cannot_be_spelled_sends_nothing():
    from meerkat_meta import AgentRef, CreateAgents

    identities, transport = make_identities()
    with pytest.raises(ValueError):
        await identities.operation()
    with pytest.raises(ValueError):
        await identities.operation(request_id="req-1", operation_id=OPERATION_ID)
    with pytest.raises(ValueError):
        await identities.withdraw()
    with pytest.raises(ValueError):
        await identities.withdraw(request_id="req-1", operation_id=OPERATION_ID)
    with pytest.raises(ValueError):
        await identities.plan(
            "rename", AgentRef(name="scout", expected_spec_digest=DIGEST, request_id="r")
        )
    with pytest.raises(ValueError):
        await identities.plan("adopt", CreateAgents(agents=[], request_id="r"))
    # Host code names each change: a blank or missing request id is not sent.
    for request_id in ("", "  ", None):
        with pytest.raises(ValueError):
            await identities.adopt(
                "scout", expected_spec_digest=DIGEST, request_id=request_id
            )
        with pytest.raises(ValueError):
            await identities.create([], request_id=request_id)
    assert transport.calls == []


# ---------------------------------------------------------------------------
# Typed answers
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_identity_family_round_trip():
    from meerkat_meta import (
        AgentOutcome,
        AgentPage,
        AgentProvenance,
        AgentRecord,
        AgentSummary,
        IdentityDone,
    )

    record = summary(
        display_name="Scout",
        spec_revision=3,
        provenance={
            "entered": "adopted",
            "requester_kind": "host",
            "requester": "stdio",
            "at_ms": 1_900_000_000_000,
            "consent": {"form": "allowed"},
        },
        open_operations=[OPERATION_ID],
        instructions=["Find sources."],
        context={"team": "research"},
        labels={"area": "research"},
        peers=["editor"],
    )
    identities, _ = make_identities(
        results={
            "meta/identity/get": record,
            "meta/identity/list": {
                "agents": [summary(), summary("editor", archived=True, readiness="unseated")],
                "next": "editor",
            },
            "meta/identity/adopt": done(
                {
                    "name": "scout",
                    "state": "committed",
                    "spec_digest": NEXT_DIGEST,
                    "spec_revision": 1,
                    "session_id": "session-1",
                }
            ),
            "meta/identity/operation": done(
                {"name": "scout", "state": "committed", "spec_digest": NEXT_DIGEST}
            ),
        }
    )

    read = await identities.get("scout")
    assert read == AgentRecord(
        name="scout",
        profile="researcher",
        spec_digest=DIGEST,
        archived=False,
        readiness="dormant",
        display_name="Scout",
        spec_revision=3,
        provenance=AgentProvenance(
            entered="adopted",
            requester_kind="host",
            requester="stdio",
            at_ms=1_900_000_000_000,
            consent={"form": "allowed"},
        ),
        open_operations=(OPERATION_ID,),
        instructions=("Find sources.",),
        context={"team": "research"},
        labels={"area": "research"},
        peers=("editor",),
    )
    assert read.provenance.consent_form == "allowed"

    page = await identities.list()
    assert page == AgentPage(
        agents=(
            AgentSummary(
                name="scout",
                profile="researcher",
                spec_digest=DIGEST,
                archived=False,
                readiness="dormant",
            ),
            AgentSummary(
                name="editor",
                profile="researcher",
                spec_digest=DIGEST,
                archived=True,
                readiness="unseated",
            ),
        ),
        next="editor",
    )

    adopted = await identities.adopt(
        "scout", expected_spec_digest=read.spec_digest, request_id="req-1"
    )
    assert adopted == IdentityDone(
        operation_id=OPERATION_ID,
        agents=(
            AgentOutcome(
                name="scout",
                state="committed",
                spec_digest=NEXT_DIGEST,
                spec_revision=1,
                session_id="session-1",
            ),
        ),
    )
    assert adopted.outcome == "done"

    again = await identities.operation(operation_id=adopted.operation_id)
    assert isinstance(again, IdentityDone)
    assert again.agents[0].spec_digest == NEXT_DIGEST


def test_each_outcome_is_parsed_to_its_type():
    from meerkat_meta import (
        AgentOutcome,
        IdentityDone,
        IdentityPendingDecision,
        IdentityPendingPreparation,
        IdentityRefused,
        InstructionOutcome,
        identity_outcome_from_dict,
    )

    assert identity_outcome_from_dict(
        {
            "outcome": "done",
            "operation_id": OPERATION_ID,
            "agents": [
                {"name": "scout", "state": "committed", "seat": "seated"},
                {"name": "editor", "state": "committed", "seat": "owed"},
            ],
        }
    ) == IdentityDone(
        operation_id=OPERATION_ID,
        agents=(
            AgentOutcome(name="scout", state="committed", seat="seated"),
            AgentOutcome(name="editor", state="committed", seat="owed"),
        ),
    )

    held = identity_outcome_from_dict(
        {
            "outcome": "pending_decision",
            "operation_id": OPERATION_ID,
            "decision_id": DECISION_ID,
            "deadline_ms": 1_900_000_600_000,
        }
    )
    assert held == IdentityPendingDecision(
        operation_id=OPERATION_ID,
        decision_id=DECISION_ID,
        deadline_ms=1_900_000_600_000,
    )
    assert held.outcome == "pending_decision"

    preparing = identity_outcome_from_dict(
        {
            "outcome": "pending_preparation",
            "operation_id": OPERATION_ID,
            "agents": [{"name": "scout", "state": "pending_preparation"}],
        }
    )
    assert preparing == IdentityPendingPreparation(
        operation_id=OPERATION_ID,
        agents=(AgentOutcome(name="scout", state="pending_preparation"),),
    )

    refused = identity_outcome_from_dict(
        {
            "outcome": "refused",
            "kind": "stale_spec",
            "field": "expected_spec_digest",
            "retryable": False,
            "detail": "The agent changed since you read it.",
            "current_digest": NEXT_DIGEST,
            "current_revision": 4,
        }
    )
    assert isinstance(refused, IdentityRefused)
    assert refused.outcome == "refused"
    assert refused.refusal.kind == "stale_spec"
    assert refused.refusal.field == "expected_spec_digest"
    assert refused.refusal.retryable is False
    assert refused.refusal.detail == "The agent changed since you read it."
    assert refused.refusal.details == {
        "current_digest": NEXT_DIGEST,
        "current_revision": 4,
    }

    for kind, reason in [
        ("applies_at_next_run", None),
        ("applies_after_compaction", None),
        ("unchanged", None),
        ("applies_at_next_session", "prepared_authorization_required"),
        ("applies_at_next_session", "slot_limit_exceeded"),
        ("applies_at_next_session", "active_set_budget_exceeded"),
        ("applies_at_next_session", "lowering_unavailable"),
        ("applies_at_next_session", "body_too_large"),
        ("applies_at_next_session", "record_unavailable"),
    ]:
        instructions = {"kind": kind}
        if reason is not None:
            instructions["reason"] = reason
        updated = identity_outcome_from_dict(
            {
                "outcome": "done",
                "operation_id": OPERATION_ID,
                "agents": [
                    {"name": "scout", "state": "committed", "instructions": instructions}
                ],
            }
        )
        assert updated.agents[0].instructions == InstructionOutcome(kind=kind, reason=reason)


def test_an_answer_that_is_no_outcome_is_a_contract_mismatch():
    from meerkat_meta import identity_outcome_from_dict

    for answer in (
        None,
        [],
        {},
        {"outcome": "reviewed", "operation_id": OPERATION_ID},
        {"outcome": "done", "agents": []},
        {"outcome": "done", "operation_id": OPERATION_ID},
        {"outcome": "pending_preparation", "operation_id": OPERATION_ID},
        {"outcome": "done", "operation_id": OPERATION_ID, "agents": [{"state": "committed"}]},
        {"outcome": "pending_decision", "operation_id": OPERATION_ID},
        {
            "outcome": "pending_decision",
            "operation_id": OPERATION_ID,
            "decision_id": DECISION_ID,
            "deadline_ms": True,
        },
        {"outcome": "refused"},
    ):
        with pytest.raises(ContractMismatchError):
            identity_outcome_from_dict(answer)


@pytest.mark.asyncio
async def test_a_held_decision_is_an_answer_and_the_operation_is_read_later():
    from meerkat_meta import (
        IdentityDone,
        IdentityOperationUnknown,
        IdentityPendingDecision,
        IdentityRefused,
    )

    held = {
        "outcome": "pending_decision",
        "operation_id": OPERATION_ID,
        "decision_id": DECISION_ID,
        "deadline_ms": 1_900_000_600_000,
    }
    identities, transport = make_identities(
        results={"meta/identity/adopt": held, "meta/identity/operation": held}
    )
    outcome = await identities.adopt(
        "scout", expected_spec_digest=DIGEST, request_id="req-1"
    )
    assert isinstance(outcome, IdentityPendingDecision)
    assert outcome.decision_id == DECISION_ID
    later = await identities.operation(operation_id=outcome.operation_id)
    assert later == outcome
    assert transport.calls[-1] == (
        "meta/identity/operation",
        {"operation_id": OPERATION_ID},
    )

    identities, _ = make_identities(
        results={
            "meta/identity/operation": done({"name": "scout", "state": "committed"})
        }
    )
    assert isinstance(await identities.operation(request_id="req-1"), IdentityDone)

    identities, _ = make_identities(
        results={
            "meta/identity/operation": {
                "outcome": "unknown",
                "operation_id": OPERATION_ID,
            }
        }
    )
    unknown = await identities.operation(request_id="req-never-asked")
    assert unknown == IdentityOperationUnknown(operation_id=OPERATION_ID)
    assert unknown.outcome == "unknown"
    assert unknown.operation_id == OPERATION_ID

    # A refusal an operation ended with is what the read answers: the read
    # itself succeeded, so nothing is raised.
    identities, _ = make_identities(
        results={
            "meta/identity/operation": {
                "outcome": "refused",
                "kind": "decision_closed",
                "state": "denied",
                "retryable": False,
                "detail": "The decision has ended: ask again.",
            }
        }
    )
    ended = await identities.operation(operation_id=OPERATION_ID)
    assert isinstance(ended, IdentityRefused)
    assert ended.refusal.kind == "decision_closed"
    assert ended.refusal.details == {"state": "denied"}

    # An unknown operation names the operation it read.
    identities, _ = make_identities(
        results={"meta/identity/operation": {"outcome": "unknown"}}
    )
    with pytest.raises(ContractMismatchError):
        await identities.operation(request_id="req-2")


@pytest.mark.asyncio
async def test_withdraw_changes_hold_directory_and_plan_answers_are_typed():
    from meerkat_meta import (
        AgentDirectoryPage,
        AgentRef,
        DirectoryPeer,
        DirectoryProfile,
        IdentityChangePlan,
        IdentityChangesHold,
        IdentityWithdrawn,
    )

    plan = {
        "outcome": "require_approval",
        "change": "adopt",
        "approver_id": "team:owners",
        "timeout_ms": 600_000,
        "request_digest": DIGEST,
        "subject_digest": NEXT_DIGEST,
        "rendering": "adopt scout",
    }
    identities, _ = make_identities(
        results={
            "meta/identity/withdraw": {
                "operation_id": OPERATION_ID,
                "decision_id": DECISION_ID,
            },
            "meta/identity/changes_hold": {"held": True},
            "meta/identity/directory": {
                "profiles": [
                    {"profile": "researcher", "verdict": "allowed"},
                    {
                        "profile": "operator",
                        "verdict": "needs_decision",
                        "lines": ["An operator can run shell commands."],
                    },
                    {"profile": "admin", "verdict": "not_allowed", "reason": "host only"},
                ],
                "peers": [
                    {
                        "name": "editor",
                        "display_name": "Editor",
                        "profile": "writer",
                        "verdict": "not_allowed",
                    }
                ],
                "next": "editor",
            },
            "meta/identity/plan": plan,
        }
    )
    assert await identities.withdraw(operation_id=OPERATION_ID) == IdentityWithdrawn(
        operation_id=OPERATION_ID, decision_id=DECISION_ID
    )
    assert await identities.changes_hold(True) == IdentityChangesHold(held=True)
    assert await identities.directory() == AgentDirectoryPage(
        profiles=(
            DirectoryProfile(profile="researcher", verdict="allowed"),
            DirectoryProfile(
                profile="operator",
                verdict="needs_decision",
                lines=("An operator can run shell commands.",),
            ),
            DirectoryProfile(profile="admin", verdict="not_allowed", reason="host only"),
        ),
        peers=(
            DirectoryPeer(
                name="editor",
                profile="writer",
                verdict="not_allowed",
                display_name="Editor",
            ),
        ),
        next="editor",
    )
    assert await identities.plan(
        "adopt", AgentRef(name="scout", expected_spec_digest=DIGEST, request_id="r")
    ) == IdentityChangePlan(
        outcome="require_approval",
        change="adopt",
        timeout_ms=600_000,
        request_digest=DIGEST,
        subject_digest=NEXT_DIGEST,
        rendering="adopt scout",
        approver_id="team:owners",
    )


async def _directory_read_of(answer):
    """The directory page the SDK reads from ``answer``."""
    identities, _ = make_identities(results={"meta/identity/directory": answer})
    return await identities.directory()


@pytest.mark.asyncio
async def test_the_directory_says_why_a_profile_is_refused_and_who_asks():
    """A profile's entry that is ``not_allowed`` says why (``cause``), and
    the page says who the host's rules read the caller as (``requester``)."""
    from meerkat_meta import AgentDirectoryPage, DirectoryProfile, DirectoryRequester

    assert await _directory_read_of(
        {
            "requester": {"kind": "host", "surface": "rpc"},
            "profiles": [
                {"profile": "researcher", "verdict": "allowed"},
                {"profile": "writer", "verdict": "not_allowed", "cause": "no_rule"},
                {"profile": "operator", "verdict": "not_allowed", "cause": "rule_denies"},
                {
                    "profile": "auditor",
                    "verdict": "not_allowed",
                    "cause": "approval_unavailable",
                },
            ],
            "peers": [],
        }
    ) == AgentDirectoryPage(
        profiles=(
            DirectoryProfile(profile="researcher", verdict="allowed"),
            DirectoryProfile(profile="writer", verdict="not_allowed", cause="no_rule"),
            DirectoryProfile(profile="operator", verdict="not_allowed", cause="rule_denies"),
            DirectoryProfile(
                profile="auditor", verdict="not_allowed", cause="approval_unavailable"
            ),
        ),
        requester=DirectoryRequester(kind="host", surface="rpc"),
    )

    # A person has no surface, and a launch without an identity policy says
    # that of every profile.
    page = await _directory_read_of(
        {
            "requester": {"kind": "human"},
            "profiles": [{"profile": "writer", "verdict": "not_allowed", "cause": "no_policy"}],
            "peers": [],
        }
    )
    assert page.requester == DirectoryRequester(kind="human")
    assert page.requester.surface is None
    assert page.profiles[0].cause == "no_policy"


@pytest.mark.asyncio
async def test_a_directory_without_a_cause_or_a_requester_reads_as_before():
    """A gateway older than the two members sends neither: the page has no
    ``requester`` and a refused profile no ``cause``."""
    page = await _directory_read_of(
        {
            "profiles": [{"profile": "writer", "verdict": "not_allowed"}],
            "peers": [{"name": "editor", "profile": "writer", "verdict": "not_allowed"}],
        }
    )
    assert page.requester is None
    assert page.profiles[0].cause is None
    assert page.profiles[0].reason is None


@pytest.mark.asyncio
async def test_a_cause_or_a_requester_kind_this_sdk_does_not_know_is_kept():
    """Both are advisory: a value newer than this SDK reaches the caller as
    the gateway sent it."""
    page = await _directory_read_of(
        {
            "requester": {"kind": "service", "surface": "batch", "tenant": "north"},
            "profiles": [
                {"profile": "writer", "verdict": "not_allowed", "cause": "quota_reached"}
            ],
            "peers": [],
        }
    )
    assert (page.requester.kind, page.requester.surface) == ("service", "batch")
    assert page.profiles[0].cause == "quota_reached"


@pytest.mark.asyncio
async def test_a_requester_that_names_no_kind_is_a_contract_mismatch():
    """A ``requester`` the gateway sends is an object with its ``kind``."""
    for requester in ("host", {"surface": "rpc"}, {"kind": 7}):
        with pytest.raises(ContractMismatchError):
            await _directory_read_of({"requester": requester, "profiles": [], "peers": []})


# ---------------------------------------------------------------------------
# Refusals: one error type, a closed vocabulary
# ---------------------------------------------------------------------------


def refusal_error(kind, **members):
    from meerkat_meta.errors import IDENTITY_REFUSED_CODE

    data = {"kind": kind}
    data.update(members)
    return {"code": IDENTITY_REFUSED_CODE, "message": f"refused: {kind}", "data": data}


def test_every_refusal_kind_is_the_one_typed_error():
    from meerkat_meta import IDENTITY_REFUSAL_KINDS, IdentityRefusedError

    assert len(IDENTITY_REFUSAL_KINDS) == 58
    for kind in sorted(IDENTITY_REFUSAL_KINDS):
        error = _rpc_error_from_payload(
            refusal_error(
                kind,
                field="agents[1].name",
                retryable=False,
                detail="What was wrong, and what to send instead.",
            ),
            request_id="1",
            method="meta/identity/create",
        )
        assert type(error) is IdentityRefusedError, kind
        assert isinstance(error, RpcError)
        assert error.kind == kind
        assert error.known_kind is True
        assert error.field == "agents[1].name"
        assert error.detail == "What was wrong, and what to send instead."
        assert error.retryable is False
        assert error.details == {}
        assert error.refusal.kind == kind
        assert error.method == "meta/identity/create"


def test_a_refusal_carries_its_kinds_details_and_whether_it_is_retryable():
    from meerkat_meta import IdentityRefusedError

    stale = _rpc_error_from_payload(
        refusal_error(
            "stale_spec",
            field="expected_spec_digest",
            retryable=False,
            detail="The agent changed since you read it.",
            current_digest=NEXT_DIGEST,
            current_revision=4,
        ),
        request_id="1",
        method="meta/identity/update",
    )
    assert isinstance(stale, IdentityRefusedError)
    assert stale.details == {"current_digest": NEXT_DIGEST, "current_revision": 4}
    assert stale.retryable is False

    held = _rpc_error_from_payload(
        refusal_error("changes_held", retryable=True, detail="Retry later."),
        request_id="2",
        method="meta/identity/adopt",
    )
    assert isinstance(held, IdentityRefusedError)
    assert held.retryable is True
    assert held.field is None

    # A gateway that sends neither: the detail is the error's message, and
    # whether a retry may succeed is not known.
    bare = _rpc_error_from_payload(
        refusal_error("owner_read_only"), request_id="3", method="meta/identity/update"
    )
    assert isinstance(bare, IdentityRefusedError)
    assert bare.detail == "refused: owner_read_only"
    assert bare.retryable is None


def test_only_the_family_code_with_a_kind_is_an_identity_refusal():
    from meerkat_meta import IdentityRefusedError
    from meerkat_meta.errors import IDENTITY_REFUSED_CODE

    assert IDENTITY_REFUSED_CODE == -32058
    other_code = _rpc_error_from_payload(
        {"code": -32602, "message": "Invalid params", "data": {"kind": "name_taken"}},
        request_id="1",
        method="meta/identity/create",
    )
    assert not isinstance(other_code, IdentityRefusedError)
    for data in (None, "name_taken", {}, {"kind": 7}):
        no_kind = _rpc_error_from_payload(
            {"code": IDENTITY_REFUSED_CODE, "message": "refused", "data": data},
            request_id="2",
            method="meta/identity/create",
        )
        assert not isinstance(no_kind, IdentityRefusedError)
        assert isinstance(no_kind, RpcError)


def test_an_archived_agents_refusal_is_the_gateway_wide_error_with_its_data():
    """A send to an archived agent, and a schedule that would target one,
    are refused ``identity_archived`` on the gateway-wide ``-32603``. It is
    no kind of the family: the closed vocabulary stays as it is, and the
    caller reads the kind, the agent and the remedy from the error's
    data."""
    from meerkat_meta import IDENTITY_REFUSAL_KINDS, IdentityRefusedError

    data = {
        "kind": "identity_archived",
        "identity": "scout",
        "remedy": "unarchive_identity",
        "retryable": False,
    }
    error = _rpc_error_from_payload(
        {"code": -32603, "message": "identity scout is archived", "data": data},
        request_id="1",
        method="meta/delivery/send",
    )
    assert isinstance(error, RpcError)
    assert not isinstance(error, IdentityRefusedError)
    assert error.code == -32603
    assert error.data == data
    assert "identity_archived" not in IDENTITY_REFUSAL_KINDS
    assert len(IDENTITY_REFUSAL_KINDS) == 58


def test_params_the_gateway_cannot_read_are_the_same_typed_error():
    """Params that do not parse (an unknown member, a wrong type) are refused
    ``invalid_request`` with problem ``malformed`` and no field on the
    family's code, and a change without its ``request_id`` with problem
    ``empty`` at ``request_id``: never as JSON-RPC invalid params."""
    from meerkat_meta import IdentityRefusedError

    for field, problem in ((None, "malformed"), ("request_id", "empty")):
        members = {"field": field} if field is not None else {}
        error = _rpc_error_from_payload(
            refusal_error(
                "invalid_request",
                retryable=False,
                detail="What was wrong, and what to send instead.",
                problem=problem,
                **members,
            ),
            request_id="1",
            method="meta/identity/adopt",
        )
        assert isinstance(error, IdentityRefusedError)
        assert error.kind == "invalid_request"
        assert error.field == field
        assert error.details == {"problem": problem}


def test_a_candidate_launch_refuses_a_change_with_the_gateway_wide_error():
    """A candidate launch refuses every writer before the family is reached,
    with the gateway-wide ``-32047`` and ``kind`` ``candidate_launch``: it
    keeps the class the SDK gives that code, and is not the family's error."""
    from meerkat_meta import AnnouncementRefusedError, IdentityRefusedError

    error = _rpc_error_from_payload(
        {
            "code": -32047,
            "message": "meta/identity/adopt is refused: this gateway is a candidate launch",
            "data": {"kind": "candidate_launch"},
        },
        request_id="1",
        method="meta/identity/adopt",
    )
    assert isinstance(error, AnnouncementRefusedError)
    assert not isinstance(error, IdentityRefusedError)
    assert error.kind == "candidate_launch"


def test_a_kind_newer_than_this_sdk_is_still_the_typed_error():
    from meerkat_meta import IDENTITY_REFUSAL_KINDS, IdentityRefusedError

    error = _rpc_error_from_payload(
        refusal_error("quota_exceeded", field="agents", retryable=True, quota=3),
        request_id="1",
        method="meta/identity/create",
    )
    assert isinstance(error, IdentityRefusedError)
    assert error.kind == "quota_exceeded"
    assert error.kind not in IDENTITY_REFUSAL_KINDS
    assert error.known_kind is False
    assert error.field == "agents"
    assert error.retryable is True
    assert error.details == {"quota": 3}


def test_an_archive_refused_while_the_agent_owns_mobs_names_them_in_its_details():
    """An archive of an agent whose session still owns mobs is refused
    ``owns_mobs``, a kind of the family: the details carry how many mobs
    there are and, for the host and an administrator, which. Every other
    caller's carry ``may_be_incomplete`` in the place of the mobs, a member
    the SDK does not name and keeps among the details."""
    from meerkat_meta import IDENTITY_REFUSAL_KINDS, IdentityRefusedError

    detail = "The agent still owns mobs: have it destroy them first. Nothing was changed."
    for members in (
        {"count": 2, "mobs": ["team-a", "team-b"]},
        {"count": 2, "may_be_incomplete": True},
    ):
        error = _rpc_error_from_payload(
            refusal_error("owns_mobs", field="name", retryable=False, detail=detail, **members),
            request_id="1",
            method="meta/identity/archive",
        )
        assert isinstance(error, IdentityRefusedError)
        assert error.kind == "owns_mobs"
        assert error.kind in IDENTITY_REFUSAL_KINDS
        assert error.known_kind is True
        assert error.field == "name"
        assert error.retryable is False
        assert error.detail == detail
        assert error.details == members


@pytest.mark.asyncio
async def test_a_refused_change_raises_the_typed_error_however_it_is_carried():
    from meerkat_meta import IdentityRefusedError

    identities, _ = make_identities(
        errors={
            "meta/identity/adopt": refusal_error(
                "not_adoptable",
                field="name",
                retryable=False,
                detail="An adoption does not take this agent, for the reason given.",
                reason="nothing_to_adopt",
            )
        }
    )
    with pytest.raises(IdentityRefusedError) as raised:
        await identities.adopt("scout", expected_spec_digest=DIGEST, request_id="r")
    assert raised.value.kind == "not_adoptable"
    assert raised.value.field == "name"
    assert raised.value.details == {"reason": "nothing_to_adopt"}

    # The same refusal carried as the change's outcome is the same error.
    identities, _ = make_identities(
        results={
            "meta/identity/adopt": {
                "outcome": "refused",
                "kind": "not_adoptable",
                "field": "name",
                "retryable": False,
                "detail": "An adoption does not take this agent, for the reason given.",
                "reason": "nothing_to_adopt",
            }
        }
    )
    with pytest.raises(IdentityRefusedError) as raised:
        await identities.adopt("scout", expected_spec_digest=DIGEST, request_id="r")
    assert raised.value.kind == "not_adoptable"
    assert raised.value.field == "name"
    assert raised.value.retryable is False
    assert raised.value.details == {"reason": "nothing_to_adopt"}
    assert raised.value.method == "meta/identity/adopt"
    assert (
        raised.value.detail
        == "An adoption does not take this agent, for the reason given."
    )

    # A read's refusal is the same error.
    identities, _ = make_identities(
        errors={
            "meta/identity/get": refusal_error(
                "identity_unknown", field="name", retryable=False, detail="No agent."
            )
        }
    )
    with pytest.raises(IdentityRefusedError) as raised:
        await identities.get("nobody")
    assert raised.value.kind == "identity_unknown"


# ---------------------------------------------------------------------------
# The closed vocabularies are the gateway's
# ---------------------------------------------------------------------------


def _rust(name):
    return (_IDENTITY_CREATION / name).read_text(encoding="utf-8")


_TOKEN_ROW = re.compile(r'^\s*[A-Z][A-Za-z]+ => "([a-z_]+)",$', flags=re.MULTILINE)


def _closed_tokens(source, type_name):
    """The wire tokens of a closed vocabulary, as the family lists them once:
    ``closed_tokens!(<type_name> { Variant => "token", ... });``.

    The listing may have a second list, ``} also { Variant => "token", ... }``:
    values of the type that write a token the first list holds already. They
    add nothing to the vocabulary, so the first list alone is returned, and a
    token of the second list that the first does not hold fails here."""
    listed = source.split(f"closed_tokens!({type_name} {{")
    assert len(listed) == 2, f"closed_tokens!({type_name}) is not listed exactly once"
    lists = listed[1].split("});", 1)[0].split("} also {")
    assert len(lists) <= 2, f"closed_tokens!({type_name}) has more than one second list"
    tokens = _TOKEN_ROW.findall(lists[0])
    assert tokens, f"closed_tokens!({type_name}) lists no token"
    assert len(tokens) == len(set(tokens)), f"{type_name}: a token is listed twice"
    for second in lists[1:]:
        for token in _TOKEN_ROW.findall(second):
            assert token in tokens, f"{type_name}: the second list adds the token {token}"
    return tokens


def test_the_reader_of_a_closed_vocabulary_takes_the_second_list_as_no_new_token():
    """The reader's own row: a second list repeats tokens of the first and
    adds none, and a second list that names a new token fails."""
    listing = (
        "closed_tokens!(Kind {\n"
        '    One => "one",\n'
        '    Two => "two",\n'
        "} also {\n"
        '    Second => "TOKEN",\n'
        "});\n"
    )
    assert _closed_tokens(listing.replace("TOKEN", "two"), "Kind") == ["one", "two"]
    with pytest.raises(AssertionError, match="the second list adds the token three"):
        _closed_tokens(listing.replace("TOKEN", "three"), "Kind")
    plain = 'closed_tokens!(Kind {\n    One => "one",\n    Two => "two",\n});\n'
    assert _closed_tokens(plain, "Kind") == ["one", "two"]
    with pytest.raises(AssertionError, match="a token is listed twice"):
        _closed_tokens(plain.replace('"two"', '"one"'), "Kind")


def test_the_refusal_kinds_are_the_gateways_closed_vocabulary():
    from meerkat_meta import IDENTITY_REFUSAL_KINDS

    tokens = _closed_tokens(_rust("refusal.rs"), "IdentityRefusalKind")
    assert len(tokens) == len(set(tokens)) == 58
    assert "owner_read_only" in tokens
    assert IDENTITY_REFUSAL_KINDS == frozenset(tokens), (
        "meerkat_meta.errors.IDENTITY_REFUSAL_KINDS and IdentityRefusalKind::token "
        "differ: a kind is added or removed in both, and the change is Breaking"
    )


def test_the_outcome_instruction_and_seat_vocabularies_are_the_gateways():
    from meerkat_meta import (
        AGENT_SEATS,
        IDENTITY_OUTCOMES,
        INSTRUCTION_NEXT_SESSION_REASONS,
        INSTRUCTION_OUTCOME_KINDS,
    )

    outcome = _rust("outcome.rs")
    assert IDENTITY_OUTCOMES == frozenset(_closed_tokens(outcome, "IdentityOutcome"))
    assert IDENTITY_OUTCOMES == {
        "done",
        "pending_decision",
        "pending_preparation",
        "refused",
    }
    assert INSTRUCTION_OUTCOME_KINDS == frozenset(
        _closed_tokens(outcome, "InstructionOutcome")
    )
    assert INSTRUCTION_OUTCOME_KINDS == {
        "applies_at_next_run",
        "applies_after_compaction",
        "applies_at_next_session",
        "unchanged",
    }
    assert INSTRUCTION_NEXT_SESSION_REASONS == frozenset(
        _closed_tokens(outcome, "InstructionNextSessionReason")
    )
    assert len(INSTRUCTION_NEXT_SESSION_REASONS) == 6
    assert AGENT_SEATS == frozenset(_closed_tokens(outcome, "AgentSeat"))
    assert AGENT_SEATS == {"seated", "owed"}


# ---------------------------------------------------------------------------
# Advisory values are tolerant
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_an_unknown_advisory_value_is_kept_raw():
    from meerkat_meta import identity_outcome_from_dict

    identities, _ = make_identities(
        results={
            "meta/identity/list": {
                "agents": [
                    summary(
                        readiness="hibernating",
                        provenance={
                            "entered": "forked",
                            "requester_kind": "service",
                            "requester": "importer",
                            "at_ms": 5,
                            "consent": {"form": "reviewed", "reviewer": "editor"},
                        },
                        badge="new",
                    )
                ],
                "total": 1,
            },
            "meta/identity/directory": {
                "profiles": [
                    {
                        "profile": "researcher",
                        "verdict": "needs_review",
                        "reviewer": "editor",
                    }
                ],
                "peers": [],
            },
        }
    )
    page = await identities.list()
    agent = page.agents[0]
    assert agent.readiness == "hibernating"
    assert agent.provenance.entered == "forked"
    assert agent.provenance.requester_kind == "service"
    assert agent.provenance.consent == {"form": "reviewed", "reviewer": "editor"}
    assert agent.provenance.consent_form == "reviewed"

    directory = await identities.directory()
    assert directory.profiles[0].verdict == "needs_review"
    assert directory.profiles[0].lines == ()
    assert directory.profiles[0].reason is None

    outcome = identity_outcome_from_dict(
        {
            "outcome": "done",
            "operation_id": OPERATION_ID,
            "agents": [{"name": "scout", "state": "hibernated", "note": "x"}],
            "notice": "kept",
        }
    )
    assert outcome.agents[0].state == "hibernated"


def test_a_closed_value_newer_than_this_sdk_is_kept_as_its_token():
    """A committed change stays readable: a seat or an instruction outcome
    this SDK does not know never turns a ``done`` answer into an exception.
    The vocabulary test is what fails."""
    from meerkat_meta import AGENT_SEATS, INSTRUCTION_OUTCOME_KINDS, identity_outcome_from_dict

    outcome = identity_outcome_from_dict(
        {
            "outcome": "done",
            "operation_id": OPERATION_ID,
            "agents": [
                {
                    "name": "scout",
                    "state": "committed",
                    "seat": "reserved",
                    "instructions": {"kind": "applies_at_next_wake", "reason": "asleep"},
                }
            ],
        }
    )
    agent = outcome.agents[0]
    assert agent.seat == "reserved" and agent.seat not in AGENT_SEATS
    assert agent.instructions.kind == "applies_at_next_wake"
    assert agent.instructions.kind not in INSTRUCTION_OUTCOME_KINDS
    assert agent.instructions.reason == "asleep"


# ---------------------------------------------------------------------------
# The launch policy
# ---------------------------------------------------------------------------

HOST_MAY_CHANGE_AGENTS = {
    "enabled": True,
    "approval": {
        "rules": [
            {
                "change": [
                    "create",
                    "descriptive",
                    "capability",
                    "peers",
                    "profile",
                    "archive",
                    "remove",
                    "adopt",
                ],
                "requester": {"kind": "host", "surface": "rpc"},
                "outcome": {"kind": "allow"},
            }
        ]
    },
}


def test_the_builder_sends_the_launch_policy_as_given():
    """Without a policy every change of the family is refused
    ``change_denied``; the builder is how an SDK host launches with one."""
    import copy

    from meerkat_meta import Meta

    def runtime_options(builder):
        return MetaRuntime(builder._config)._build_init_params()["runtime_options"]

    assert "identity_creation" not in runtime_options(Meta.builder())

    policy = copy.deepcopy(HOST_MAY_CHANGE_AGENTS)
    builder = Meta.builder()
    assert builder.identity_creation(policy) is builder
    assert runtime_options(builder)["identity_creation"] == HOST_MAY_CHANGE_AGENTS
    # The builder keeps its own copy: a later edit of the caller's object
    # does not change what the launch sends.
    policy["approval"]["rules"].clear()
    policy["enabled"] = False
    assert runtime_options(builder)["identity_creation"] == HOST_MAY_CHANGE_AGENTS

    with pytest.raises(TypeError):
        Meta.builder().identity_creation(True)


# ---------------------------------------------------------------------------
# Per-agent model selection
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "left,right",
    [
        (None, None),
        ("gpt-5.5", None),
        (None, "gpt-5.4-mini"),
        ("gpt-5.5", "gpt-5.4-mini"),
    ],
)
async def test_agent_models_in_plan_and_create(left, right):
    from meerkat_meta import AgentSpec, CreateAgents

    identities, transport = make_identities(
        results={
            "meta/identity/plan": {
                "outcome": "allow",
                "change": "create",
                "timeout_ms": 0,
                "request_digest": DIGEST,
                "subject_digest": NEXT_DIGEST,
                "rendering": "create scout and editor",
            },
            "meta/identity/create": done(
                {"name": "scout", "state": "committed"},
                {"name": "editor", "state": "committed"},
            ),
        }
    )
    agents = [
        AgentSpec("scout", "researcher", "Scout", model=left),
        AgentSpec("editor", "researcher", model=right),
    ]
    await identities.plan("create", CreateAgents(agents, request_id="r"))
    await identities.create(agents, request_id="r")
    expected = [
        {"name": "scout", "profile": "researcher", "display_name": "Scout"},
        {"name": "editor", "profile": "researcher"},
    ]
    if left is not None:
        expected[0]["model"] = left
    if right is not None:
        expected[1]["model"] = right
    assert transport.calls == [
        ("meta/identity/plan", {"change": "create", "request_id": "r", "agents": expected}),
        ("meta/identity/create", {"request_id": "r", "agents": expected}),
    ]


@pytest.mark.asyncio
@pytest.mark.parametrize("model", ["", "   ", 7])
async def test_invalid_agent_model_is_not_sent(model):
    from meerkat_meta import AgentSpec, CreateAgents

    identities, transport = make_identities()
    agents = [AgentSpec("scout", "researcher", model=model)]
    with pytest.raises(ValueError, match="model"):
        await identities.plan("create", CreateAgents(agents, request_id="r"))
    with pytest.raises(ValueError, match="model"):
        await identities.create(agents, request_id="r")
    assert not transport.calls


@pytest.mark.asyncio
async def test_agent_model_directory_distinguishes_missing_and_empty_choices():
    profiles = [
        {"profile": "legacy", "verdict": "allowed"},
        {"profile": "writer", "verdict": "allowed", "model": "gpt-5.5"},
        {"profile": "reviewer", "verdict": "allowed", "model_choices": []},
        {
            "profile": "researcher",
            "verdict": "not_allowed",
            "model": "gpt-5.5",
            "model_choices": ["gpt-5.4-mini", "gpt-5.5"],
        },
    ]
    identities, _ = make_identities(results={"meta/identity/directory": {"profiles": profiles}})
    page = await identities.directory()
    assert [(p.model, p.model_choices, p.verdict) for p in page.profiles] == [
        (None, None, "allowed"),
        ("gpt-5.5", None, "allowed"),
        (None, (), "allowed"),
        ("gpt-5.5", ("gpt-5.4-mini", "gpt-5.5"), "not_allowed"),
    ]


@pytest.mark.asyncio
async def test_agent_model_get_preserves_an_explicit_selection_only_when_reported():
    for fields in (
        {},
        {"model": "gpt-5.5"},
        {"model": "gpt-5.5", "model_override": "gpt-5.5"},
        # Decoder control: neither optional ID is a fallback for the other.
        {"model_override": "gpt-5.4-mini"},
    ):
        identities, _ = make_identities(results={"meta/identity/get": summary(**fields)})
        record = await identities.get("scout")
        assert record.model == fields.get("model")
        assert record.model_override == fields.get("model_override")


@pytest.mark.asyncio
@pytest.mark.parametrize("kind", ["change_denied", "invalid_request"])
async def test_agent_model_refusal_preserves_the_field_and_kind(kind):
    from meerkat_meta import AgentSpec, CreateAgents, IdentityRefusedError

    agents = [AgentSpec("scout", "researcher"), AgentSpec("editor", "researcher", model="gpt-5.5")]
    for verb in ("plan", "create"):
        method = f"meta/identity/{verb}"
        error = refusal_error(kind, field="agents[1].model", retryable=False)
        identities, _ = make_identities(errors={method: error})
        with pytest.raises(IdentityRefusedError) as raised:
            if verb == "plan":
                await identities.plan("create", CreateAgents(agents, request_id="r"))
            else:
                await identities.create(agents, request_id="r")
        assert raised.value.code == -32058
        assert raised.value.kind == kind
        assert raised.value.field == "agents[1].model"


def test_agent_model_choices_are_copied_as_part_of_the_host_policy():
    import copy

    from meerkat_meta import Meta

    for choices in ({}, {"researcher": ["gpt-5.5"], "writer": []}):
        policy = {"enabled": False, "model_choices": choices}
        expected = copy.deepcopy(policy)
        builder = Meta.builder().identity_creation(policy)
        choices.setdefault("researcher", []).append("gpt-5.4-mini")
        options = MetaRuntime(builder._config)._build_init_params()["runtime_options"]
        assert options["identity_creation"] == expected


# ---------------------------------------------------------------------------
# One agent model
# ---------------------------------------------------------------------------


def test_no_type_of_the_family_names_where_an_agents_record_lives():
    import meerkat_meta.identities as family

    banned = ("custody", "origin", "store_owned", "intent_managed", "declared", "created_by")
    for name in family.__all__:
        value = getattr(family, name)
        if dataclasses.is_dataclass(value):
            for field in dataclasses.fields(value):
                assert not any(word in field.name for word in banned), (name, field.name)


def test_the_family_is_exported_from_the_package():
    import meerkat_meta
    import meerkat_meta.identities as family

    for name in family.__all__:
        assert getattr(meerkat_meta, name) is getattr(family, name), name
        assert name in meerkat_meta.__all__, name
    for name in ("IdentitiesHandle", "IdentityRefusedError", "IDENTITY_REFUSAL_KINDS"):
        assert name in meerkat_meta.__all__, name
    runtime = meerkat_meta.MetaRuntime(meerkat_meta.Meta.builder()._config)
    assert isinstance(runtime.identities, meerkat_meta.IdentitiesHandle)


# ---------------------------------------------------------------------------
# Who reaches an agent and how it runs; its schedules; host preparation
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_a_create_and_an_update_set_who_reaches_an_agent_and_how_it_runs():
    from meerkat_meta import AgentSet, AgentSpec

    identities, transport = make_identities(
        results={
            "meta/identity/create": done({"name": "scout", "state": "committed"}),
            "meta/identity/update": done({"name": "scout", "state": "committed"}),
        }
    )
    await identities.create(
        [
            AgentSpec(
                name="scout",
                profile="researcher",
                addressability="internal_only",
                runtime_mode_override="turn_driven",
            ),
            # An agent that names neither sends neither: it is addressable
            # and runs as its profile says.
            AgentSpec(name="editor", profile="writer"),
        ],
        request_id="req-create",
    )
    await identities.update(
        "scout",
        expected_spec_digest=DIGEST,
        request_id="req-update",
        set=AgentSet(addressability="addressable", runtime_mode_override="autonomous_host"),
    )
    assert transport.calls == [
        (
            "meta/identity/create",
            {
                "request_id": "req-create",
                "agents": [
                    {
                        "name": "scout",
                        "profile": "researcher",
                        "addressability": "internal_only",
                        "runtime_mode_override": "turn_driven",
                    },
                    {"name": "editor", "profile": "writer"},
                ],
            },
        ),
        (
            "meta/identity/update",
            {
                "request_id": "req-update",
                "name": "scout",
                "expected_spec_digest": DIGEST,
                "set": {
                    "addressability": "addressable",
                    "runtime_mode_override": "autonomous_host",
                },
            },
        ),
    ]


@pytest.mark.asyncio
async def test_get_and_list_read_back_who_reaches_an_agent_and_how_it_runs():
    identities, _ = make_identities(
        results={
            "meta/identity/get": summary(
                instructions=[],
                labels={},
                peers=[],
                addressability="internal_only",
                runtime_mode_override="turn_driven",
            ),
            "meta/identity/list": {
                "agents": [
                    summary(
                        "scout",
                        addressability="internal_only",
                        runtime_mode_override="autonomous_host",
                    ),
                    # The default is left out: an addressable agent that runs
                    # as its profile says names neither.
                    summary("editor"),
                    # A value newer than this SDK is kept as the gateway
                    # sent it.
                    summary("clerk", addressability="by_invitation"),
                ]
            },
        }
    )
    record = await identities.get("scout")
    assert (record.addressability, record.runtime_mode_override) == (
        "internal_only",
        "turn_driven",
    )
    scout, editor, clerk = (await identities.list()).agents
    assert (scout.addressability, scout.runtime_mode_override) == (
        "internal_only",
        "autonomous_host",
    )
    assert (editor.addressability, editor.runtime_mode_override) == (None, None)
    assert (clerk.addressability, clerk.runtime_mode_override) == ("by_invitation", None)


@pytest.mark.asyncio
@pytest.mark.parametrize(
    ("change", "effect", "state"),
    [("archive", "paused", "archived"), ("unarchive", "resumed", "restored"), ("remove", "ended", "removed")],
)
async def test_a_change_that_stops_or_restores_an_agent_says_what_became_of_its_schedules(
    change, effect, state
):
    from meerkat_meta import IdentityDone, ScheduleRef, SchedulesFollowed

    method = f"meta/identity/{change}"
    agent = {"name": "scout", "state": state, "spec_digest": NEXT_DIGEST}
    first_answer = done(
        dict(
            agent,
            schedules={
                "effect": effect,
                "count": 2,
                "schedules": [
                    {"schedule_id": "sch-1", "name": "nightly digest"},
                    {"schedule_id": "sch-2"},
                ],
                "incomplete": True,
            },
        )
    )
    identities, transport = make_identities(results={method: first_answer})
    first = await getattr(identities, change)(
        "scout", expected_spec_digest=DIGEST, request_id="req-1"
    )
    assert isinstance(first, IdentityDone)
    assert first.agents[0].schedules == SchedulesFollowed(
        effect=effect,
        count=2,
        schedules=(
            ScheduleRef(schedule_id="sch-1", name="nightly digest"),
            ScheduleRef(schedule_id="sch-2"),
        ),
        incomplete=True,
    )

    # A replay of the request states none: it is the first answer without
    # the schedules, so a retry is compared agent by agent, not whole.
    transport._results[method] = done(agent)
    replay = await getattr(identities, change)(
        "scout", expected_spec_digest=DIGEST, request_id="req-1"
    )
    assert replay.agents[0].schedules is None
    assert replay != first
    assert replay.operation_id == first.operation_id
    assert replay.agents[0] == dataclasses.replace(first.agents[0], schedules=None)

    # All of them were followed: `incomplete` is left out, and reads False.
    transport._results[method] = done(
        dict(agent, schedules={"effect": effect, "count": 0, "schedules": []})
    )
    none_to_follow = await getattr(identities, change)(
        "scout", expected_spec_digest=DIGEST, request_id="req-2"
    )
    assert none_to_follow.agents[0].schedules == SchedulesFollowed(
        effect=effect, count=0, schedules=(), incomplete=False
    )


@pytest.mark.asyncio
async def test_a_plan_names_the_schedules_its_change_would_take_with_it():
    from meerkat_meta import AgentRef, ScheduleRef, SchedulesFollowed

    plan = {
        "outcome": "allow",
        "change": "archive",
        "timeout_ms": 600_000,
        "request_digest": DIGEST,
        "subject_digest": NEXT_DIGEST,
        "rendering": "archive scout",
    }
    request = AgentRef(name="scout", expected_spec_digest=DIGEST, request_id="req-1")
    identities, transport = make_identities(
        results={
            "meta/identity/plan": dict(
                plan,
                schedules={
                    "effect": "paused",
                    "count": 1,
                    "schedules": [{"schedule_id": "sch-1", "name": "nightly digest"}],
                },
            )
        }
    )
    planned = await identities.plan("archive", request)
    assert planned.schedules == SchedulesFollowed(
        effect="paused",
        count=1,
        schedules=(ScheduleRef(schedule_id="sch-1", name="nightly digest"),),
        incomplete=False,
    )
    # A plan of a change that takes no schedule with it names none.
    transport._results["meta/identity/plan"] = dict(plan, change="adopt")
    assert (await identities.plan("adopt", request)).schedules is None


@pytest.mark.asyncio
@pytest.mark.parametrize(
    ("change", "effect", "state"),
    [("archive", "paused", "archived"), ("unarchive", "resumed", "restored"), ("remove", "ended", "removed")],
)
async def test_schedules_told_without_their_list_keep_the_effect_and_the_count(
    change, effect, state
):
    """The list is the host's own caller's and a Console administrator's.
    Any other caller is answered the effect and the count, with no
    ``schedules`` member inside the object: it reads as an empty list, and
    the count is the answer's own, not the list's length."""
    from meerkat_meta import AgentRef, IdentityDone, SchedulesFollowed

    told = {"effect": effect, "count": 3}
    identities, transport = make_identities(
        results={
            f"meta/identity/{change}": done(
                {"name": "scout", "state": state, "spec_digest": NEXT_DIGEST, "schedules": told}
            ),
            "meta/identity/plan": {
                "outcome": "allow",
                "change": change,
                "timeout_ms": 600_000,
                "request_digest": DIGEST,
                "subject_digest": NEXT_DIGEST,
                "rendering": f"{change} scout",
                "schedules": dict(told, incomplete=True),
            },
        }
    )
    answer = await getattr(identities, change)(
        "scout", expected_spec_digest=DIGEST, request_id="req-1"
    )
    assert isinstance(answer, IdentityDone)
    assert answer.agents[0].schedules == SchedulesFollowed(
        effect=effect, count=3, schedules=(), incomplete=False
    )
    request = AgentRef(name="scout", expected_spec_digest=DIGEST, request_id="req-1")
    planned = await identities.plan(change, request)
    assert planned.schedules == SchedulesFollowed(
        effect=effect, count=3, schedules=(), incomplete=True
    )


def test_schedules_that_are_no_schedules_are_a_contract_mismatch():
    from meerkat_meta import SchedulesFollowed

    with pytest.raises(ContractMismatchError):
        SchedulesFollowed.from_dict({"count": 1, "schedules": []})
    with pytest.raises(ContractMismatchError):
        SchedulesFollowed.from_dict({"effect": "paused", "schedules": []})
    with pytest.raises(ContractMismatchError):
        SchedulesFollowed.from_dict(
            {"effect": "paused", "count": 1, "schedules": [{"name": "nightly digest"}]}
        )
    # An effect newer than this SDK is kept as the gateway sent it.
    assert SchedulesFollowed.from_dict(
        {"effect": "moved", "count": 0, "schedules": []}
    ).effect == "moved"


@pytest.mark.asyncio
async def test_settle_preparation_names_the_agent_and_the_request():
    from meerkat_meta import IdentityDone

    identities, transport = make_identities(
        results={
            "meta/identity/settle_preparation": done(
                {
                    "name": "scout",
                    "state": "committed",
                    "spec_digest": DIGEST,
                    "spec_revision": 1,
                    "session_id": "session-1",
                    "seat": "seated",
                }
            )
        }
    )
    settled = await identities.settle_preparation("scout", request_id="settle-scout")
    assert transport.calls == [
        (
            "meta/identity/settle_preparation",
            {"name": "scout", "request_id": "settle-scout"},
        )
    ]
    assert isinstance(settled, IdentityDone)
    assert settled.operation_id == OPERATION_ID
    agent = settled.agents[0]
    assert (agent.name, agent.state, agent.seat) == ("scout", "committed", "seated")
    assert (agent.spec_digest, agent.spec_revision, agent.session_id) == (
        DIGEST,
        1,
        "session-1",
    )
    # Host code names each change: a blank or missing request id is not sent.
    for request_id in ("", "  ", None):
        with pytest.raises(ValueError):
            await identities.settle_preparation("scout", request_id=request_id)
    assert len(transport.calls) == 1


@pytest.mark.asyncio
async def test_an_agent_that_awaits_no_preparation_refuses_its_settle_typed():
    from meerkat_meta import IdentityRefusedError

    identities, _ = make_identities(
        errors={
            "meta/identity/settle_preparation": refusal_error(
                "preparation_not_pending",
                field="name",
                retryable=False,
                detail="The agent awaits no preparation.",
            )
        }
    )
    with pytest.raises(IdentityRefusedError) as refused:
        await identities.settle_preparation("scout", request_id="settle-scout")
    assert refused.value.kind == "preparation_not_pending"
    assert refused.value.known_kind is True
    assert refused.value.field == "name"
    assert refused.value.retryable is False


def test_a_status_says_when_the_roster_lists_an_agent_served_from_its_record():
    from meerkat_meta.identity_first_models import IdentityStatus

    wire = {
        "identity": "scout",
        "state": "dormant",
        "profile": "researcher",
        "addressability": "addressable",
        "labels": {},
        "intent_managed": False,
    }
    # Written only when it is so: an absent member reads False.
    plain = IdentityStatus.from_dict(wire)
    assert plain.roster_listing_superseded is False
    assert "roster_listing_superseded" not in plain.to_dict()

    superseded = IdentityStatus.from_dict(dict(wire, roster_listing_superseded=True))
    assert superseded.roster_listing_superseded is True
    assert superseded.to_dict()["roster_listing_superseded"] is True
    # Only the boolean true says so.
    assert (
        IdentityStatus.from_dict(
            dict(wire, roster_listing_superseded="true")
        ).roster_listing_superseded
        is False
    )


@pytest.mark.asyncio
async def test_get_list_the_directory_and_a_plan_say_when_the_roster_lists_an_agent():
    """``get``, ``list``, the directory and the plan of a change of one
    agent carry ``roster_listing_superseded``, written only when it is so:
    the host's roster lists the name while the agent is served from its
    record."""
    from meerkat_meta import AgentRef

    plan = {
        "outcome": "allow",
        "change": "archive",
        "timeout_ms": 600_000,
        "request_digest": DIGEST,
        "subject_digest": NEXT_DIGEST,
        "rendering": "archive scout",
    }
    peer = {"profile": "researcher", "verdict": "allowed"}
    request = AgentRef(name="scout", expected_spec_digest=DIGEST, request_id="req-1")
    identities, transport = make_identities(
        results={
            "meta/identity/get": summary(
                instructions=[], labels={}, peers=[], roster_listing_superseded=True
            ),
            "meta/identity/list": {
                "agents": [
                    summary("scout", roster_listing_superseded=True),
                    # Left out: the roster does not list it, or serves it.
                    summary("editor"),
                    # Only the boolean true says so.
                    summary("clerk", roster_listing_superseded="true"),
                ]
            },
            "meta/identity/directory": {
                "profiles": [],
                "peers": [
                    dict(peer, name="scout", roster_listing_superseded=True),
                    dict(peer, name="editor"),
                    dict(peer, name="clerk", roster_listing_superseded=1),
                ],
            },
            "meta/identity/plan": dict(plan, roster_listing_superseded=True),
        }
    )
    assert (await identities.get("scout")).roster_listing_superseded is True
    listed = (await identities.list()).agents
    assert [agent.roster_listing_superseded for agent in listed] == [True, False, False]
    peers = (await identities.directory()).peers
    assert [entry.roster_listing_superseded for entry in peers] == [True, False, False]
    assert (await identities.plan("archive", request)).roster_listing_superseded is True

    transport._results["meta/identity/get"] = summary(instructions=[], labels={}, peers=[])
    assert (await identities.get("scout")).roster_listing_superseded is False
    transport._results["meta/identity/get"] = summary(
        instructions=[], labels={}, peers=[], roster_listing_superseded=1
    )
    assert (await identities.get("scout")).roster_listing_superseded is False
    transport._results["meta/identity/plan"] = plan
    assert (await identities.plan("archive", request)).roster_listing_superseded is False
    transport._results["meta/identity/plan"] = dict(plan, roster_listing_superseded="true")
    assert (await identities.plan("archive", request)).roster_listing_superseded is False


def test_a_status_says_when_an_agent_is_archived_or_waits_for_its_host():
    from meerkat_meta.identity_first_models import IdentityStatus

    wire = {
        "identity": "scout",
        "state": "dormant",
        "profile": "researcher",
        "addressability": "addressable",
        "labels": {},
        "intent_managed": False,
    }
    # Each is written only when it is so: an absent member reads False, and
    # a seated agent's status is written as before.
    seated = IdentityStatus.from_dict(wire)
    assert (seated.archived, seated.preparation_pending) == (False, False)
    assert not {"archived", "preparation_pending"} & set(seated.to_dict())

    archived = IdentityStatus.from_dict(dict(wire, archived=True))
    assert (archived.archived, archived.preparation_pending) == (True, False)
    assert archived.to_dict()["archived"] is True
    assert "preparation_pending" not in archived.to_dict()

    waiting = IdentityStatus.from_dict(dict(wire, preparation_pending=True))
    assert (waiting.archived, waiting.preparation_pending) == (False, True)
    assert waiting.to_dict()["preparation_pending"] is True
    assert "archived" not in waiting.to_dict()

    # Only the boolean true says so.
    loose = IdentityStatus.from_dict(dict(wire, archived="true", preparation_pending=1))
    assert (loose.archived, loose.preparation_pending) == (False, False)


def test_a_status_carries_none_of_what_get_and_list_read():
    """An agent's spec digest and revision, its provenance and its open
    operations are read with ``get`` and ``list``, never on the status."""
    from meerkat_meta.identity_first_models import IdentityStatus

    read_elsewhere = {"spec_digest", "spec_revision", "provenance", "open_operations"}
    assert not read_elsewhere & {field.name for field in dataclasses.fields(IdentityStatus)}


@pytest.mark.asyncio
async def test_an_agent_with_nothing_open_names_no_operation():
    """``open_operations`` is left out when nothing is open, never sent
    empty: an agent then reads an empty tuple."""
    identities, _ = make_identities(
        results={
            "meta/identity/get": summary(instructions=[], labels={}, peers=[]),
            "meta/identity/list": {
                "agents": [summary("scout"), summary("editor", open_operations=[OPERATION_ID])]
            },
        }
    )
    assert (await identities.get("scout")).open_operations == ()
    scout, editor = (await identities.list()).agents
    assert scout.open_operations == ()
    assert editor.open_operations == (OPERATION_ID,)
