"""Responsibility register reads and keyed inputs.

The responsibility register records who answers for a piece of work and what
stands decided about it: the responsible party and the parties before it,
what was delegated, who is consulted or informed, who may decide, the
proposals put to the decider and its rulings. The server binds the caller
for history reads, citations and keyed inputs. A party reads the
responsibilities it takes part in. A plain ``rkat-rpc`` binds no party and
refuses ``actor_required``. The register is unstable and may change in any
release.

A readback is checked on read.

- **Closed.** The reader's role, the role of each participant, proposer and
  answer, the ``state`` of the responsibility, of each proposal and of each
  ruling, a ruling's ``verdict``, the strength, certainty and duration of
  an answer's interpretation, the ``kind`` of every party and the
  ``code`` of a refusal: a value this SDK does not know fails the read
  (``INVALID_RESPONSE``). These say who answers, who decided and what
  stands, so none is ever read as another. The lists are held to their
  names too: an entry of ``operative`` is an operative ruling, and an entry
  of ``superseded`` is a superseded one that names the ruling that replaced
  it.
- **Kept as sent.** The source of a decision grant and where an actor's
  party was bound from are the host's own words: a value this SDK does not
  know is kept, so a newer server never fails a reader over them. Scopes,
  affected work, statements, reasons, exceptions and answer texts are
  kept verbatim. An interpretation belongs to the answer that supplied
  it. The SDK never infers one from the text.
"""

from __future__ import annotations

import hashlib
import re
from dataclasses import dataclass
from itertools import chain
from typing import Any, cast

from .generated.types import (
    PrincipalRef,
    WireWorkRegisterRefusal,
    WorkActorRecord,
    WorkAdmission,
    WorkDeciderBinding,
    WorkDecisionCertainty,
    WorkDecisionDuration,
    WorkDecisionGrant,
    WorkDecisionIdentity,
    WorkDecisionInterpretation,
    WorkDecisionStrength,
    WorkDecisionTerms,
    WorkDelegationRead,
    WorkOwnerKey,
    WorkOwnerKind,
    WorkParticipant,
    WorkParticipantRole,
    WorkProposal,
    WorkProposalAnswer,
    WorkProposalState,
    WorkRegisterCitation,
    WorkRegisterCiteParams,
    WorkRegisterOutcome,
    WorkRegisterReadback,
    WorkRegisterReceipt,
    WorkRegisterRefusalCode,
    WorkRegisterRole,
    WorkRegisterStep,
    WorkResponsibility,
    WorkResponsibilityState,
    WorkResponsibilityTenure,
    WorkRuling,
    WorkRulingException,
    WorkRulingRead,
    WorkRulingRevocation,
    WorkRulingSpend,
    WorkRulingState,
    WorkVerdict,
)
from .work_orders import (
    _closed,
    _count,
    _invalid,
    _literal_values,
    _object,
    _optional_string,
    _string,
    parse_work_order_party,
)

#: How a party takes part in a responsibility, as the server's closed vocabulary.
WORK_REGISTER_ROLES: frozenset[str] = _literal_values(WorkRegisterRole)
#: The roles a participant is named in, as the server's closed vocabulary.
WORK_PARTICIPANT_ROLES: frozenset[str] = _literal_values(WorkParticipantRole)
#: Every state of a responsibility, as the server's closed vocabulary.
WORK_RESPONSIBILITY_STATES: frozenset[str] = _literal_values(WorkResponsibilityState)
#: Every state of a proposal, as the server's closed vocabulary.
WORK_PROPOSAL_STATES: frozenset[str] = _literal_values(WorkProposalState)
#: The three closed vocabularies of a proposal answer's interpretation.
WORK_DECISION_STRENGTHS: frozenset[str] = _literal_values(WorkDecisionStrength)
WORK_DECISION_CERTAINTIES: frozenset[str] = _literal_values(WorkDecisionCertainty)
WORK_DECISION_DURATIONS: frozenset[str] = _literal_values(WorkDecisionDuration)
#: Every state of a ruling, as the server's closed vocabulary.
WORK_RULING_STATES: frozenset[str] = _literal_values(WorkRulingState)
#: Every verdict of a ruling, as the server's closed vocabulary.
WORK_VERDICTS: frozenset[str] = _literal_values(WorkVerdict)
#: Every refusal code a caller may see, as the server's closed vocabulary.
WORK_REGISTER_REFUSAL_CODES: frozenset[str] = _literal_values(WorkRegisterRefusalCode)
WORK_REGISTER_STEPS: frozenset[str] = _literal_values(WorkRegisterStep)
_OWNER_KINDS = _literal_values(WorkOwnerKind)


def _strings(data: dict[str, Any], key: str, context: str) -> list[str]:
    value = data.get(key)
    if not isinstance(value, list) or not all(
        isinstance(entry, str) for entry in value
    ):
        raise _invalid(context, f"{key} must be a list of strings")
    return value


def _entries(data: dict[str, Any], key: str, context: str) -> list[Any] | None:
    """A list the server leaves out when it is empty: ``None`` when absent."""
    value = data.get(key)
    if value is None:
        return None
    if not isinstance(value, list):
        raise _invalid(context, f"{key} must be a list")
    return value


def _actor(value: Any, context: str) -> WorkActorRecord:
    """The party that made an input. Its party is read whole, with its kind
    closed; where the host bound it from is kept as it was sent."""
    data = _object(value, context)
    return WorkActorRecord(
        party=parse_work_order_party(data.get("party"), f"{context}.party"),
        source=cast(Any, _string(data, "source", context)),
    )


def _terms(source: dict[str, Any], context: str) -> WorkDecisionTerms:
    """A participant's interpretation can never fill in missing grant terms."""
    terms = _object(source.get("terms"), context)
    subject = _object(terms.get("subject"), context)
    _nonblank(subject, "id", context)
    if subject.get("kind") not in ("agent", "profile", "mob", "household", "topic"):
        raise _invalid(context, "unknown decision subject")
    expires = _optional_string(terms, "expires_at", context)
    review = _optional_string(terms, "review_at", context)
    authority = _object(terms.get("authority"), context)
    kind = authority.get("kind")
    if kind == "person":
        identity = _object(authority.get("identity"), context)
        person = _object(identity.get("principal"), context)
        qualification = _object(person.get("qualification"), context)
        if person.get("kind") != "human" or qualification.get("kind") != "qualified":
            raise _invalid(context, "expected a qualified human")
        _nonblank(qualification, "trust_domain_id", context)
        principal = PrincipalRef(
            kind="human",
            id=_nonblank(person, "id", context),
            qualification=cast(Any, qualification),
        )
        authority = {**authority, "identity": WorkDecisionIdentity(principal=principal)}
    elif kind == "host_declaration":
        if source["kind"] != "host_declaration_with_terms":
            raise _invalid(context, "expected a host declaration")
    elif kind == "delegated_agent":
        _nonblank(authority, "grant_ends_at", context)
    elif kind == "agent_convention":
        if not (review or expires):
            raise _invalid(context, "an agent convention needs a deadline")
    else:
        raise _invalid(context, "unsupported decision authority")
    return WorkDecisionTerms(
        authority=cast(Any, authority),
        subject=cast(Any, subject),
        duration=_closed(
            terms.get("duration"), frozenset({"once", "standing"}), "duration", context
        ),
        expires_at=expires,
        review_at=review,
    )


def _grant(value: Any, context: str) -> WorkDecisionGrant:
    """Keep unknown host sources intact. Decode explicit grant terms in full."""
    data = _object(value, context)
    source = _object(data.get("source"), f"{context}.source")
    if source.get("kind") in ("principal_with_terms", "host_declaration_with_terms"):
        source = {**source, "terms": _terms(source, f"{context}.source.terms")}
        if source["kind"] == "principal_with_terms":
            source["key"] = WorkOwnerKey.from_wire(source.get("key"))
        else:
            _nonblank(source, "reference", context)
    return WorkDecisionGrant(
        reference=_string(data, "reference", context),
        source=cast(Any, source),
    )


def _participant(value: Any, context: str) -> WorkParticipant:
    data = _object(value, context)
    return WorkParticipant(
        party=parse_work_order_party(data.get("party"), f"{context}.party"),
        role=_closed(data.get("role"), WORK_PARTICIPANT_ROLES, "role", context),
        named_by=_actor(data.get("named_by"), f"{context}.named_by"),
        at=_string(data, "at", context),
    )


def _decider(value: Any, context: str) -> WorkDeciderBinding:
    data = _object(value, context)
    return WorkDeciderBinding(
        party=parse_work_order_party(data.get("party"), f"{context}.party"),
        scope=_strings(data, "scope", context),
        grant=_grant(data.get("grant"), f"{context}.grant"),
        bound_by=_actor(data.get("bound_by"), f"{context}.bound_by"),
        at=_string(data, "at", context),
    )


def _tenure(value: Any, context: str) -> WorkResponsibilityTenure:
    data = _object(value, context)
    return WorkResponsibilityTenure(
        party=parse_work_order_party(data.get("party"), f"{context}.party"),
        until=_string(data, "until", context),
    )


def _responsibility(value: Any, context: str) -> WorkResponsibility:
    data = _object(value, context)
    participants = _entries(data, "participants", context)
    predecessors = _entries(data, "predecessors", context)
    return WorkResponsibility(
        id=_string(data, "id", context),
        realm_id=_string(data, "realm_id", context),
        namespace=_string(data, "namespace", context),
        version=_count(data, "version", context),
        work=_string(data, "work", context),
        state=_closed(data.get("state"), WORK_RESPONSIBILITY_STATES, "state", context),
        responsible=parse_work_order_party(
            data.get("responsible"), f"{context}.responsible"
        ),
        created_at=_string(data, "created_at", context),
        updated_at=_string(data, "updated_at", context),
        parent=_optional_string(data, "parent", context),
        delegated_by=(
            None
            if data.get("delegated_by") is None
            else _actor(data["delegated_by"], f"{context}.delegated_by")
        ),
        predecessors=(
            None
            if predecessors is None
            else [
                _tenure(entry, f"{context}.predecessors[{index}]")
                for index, entry in enumerate(predecessors)
            ]
        ),
        participants=(
            None
            if participants is None
            else [
                _participant(entry, f"{context}.participants[{index}]")
                for index, entry in enumerate(participants)
            ]
        ),
        decider=(
            None
            if data.get("decider") is None
            else _decider(data["decider"], f"{context}.decider")
        ),
    )


def _nonblank(data: dict[str, Any], key: str, context: str) -> str:
    value = _string(data, key, context)
    if not value.strip():
        raise _invalid(context, f"{key} must not be blank")
    return value


def _version(data: dict[str, Any], context: str) -> int:
    version = _count(data, "responsibility_version", context)
    if not 0 < version < 2**64:
        raise _invalid(context, "invalid responsibility version")
    return version


def _text(value: Any) -> bool:
    return (
        isinstance(value, str)
        and bool(value.strip())
        and not re.search(r"[\ud800-\udfff]", value)
    )


def _designation(target: Any) -> bool:
    if not isinstance(target, dict):
        return False
    if target.get("kind") == "counterpart":
        return (
            target.keys() == {"kind", "exchange", "party_ref"}
            and _text(target["exchange"])
            and _text(target["party_ref"])
        )
    key = target.get("key")
    return (
        target.keys() == {"kind", "key"}
        and target["kind"] == "local"
        and isinstance(key, dict)
        and key.keys() == {"kind", "id"}
        and _text(key["id"])
        and _text(key["kind"])
        and key["kind"] in _OWNER_KINDS
    )


def _valid_field(name: str, value: Any) -> bool:
    if name in ("to", "participant", "decider"):
        return _designation(value)
    if name in ("scope", "affects"):
        return (
            isinstance(value, list)
            and (name == "affects" or bool(value))
            and all(map(_text, value))
        )
    if name == "expected_version":
        return type(value) is int and 0 <= value < 2**64
    if name == "interpretation":
        return value is None or (
            isinstance(value, dict)
            and value.keys()
            == {"quote", "context", "strength", "certainty", "duration"}
            and all(map(_text, value.values()))
            and value["strength"] in WORK_DECISION_STRENGTHS
            and value["certainty"] in WORK_DECISION_CERTAINTIES
            and value["duration"] in WORK_DECISION_DURATIONS
        )
    if name == "exceptions":
        return isinstance(value, list) and all(
            isinstance(e, dict)
            and e.keys() <= {"work", "text"}
            and _text(e.get("text"))
            and (e.get("work") is None or _text(e["work"]))
            for e in value
        )
    if not _text(value):
        return False
    if name == "action_id":
        return value == value.strip()
    if name == "role":
        return value in WORK_PARTICIPANT_ROLES
    if name == "verdict":
        return value in WORK_VERDICTS
    return True


def check_work_register_input(input_key: str, request: Any) -> None:
    """Reject an unrecognized step, misplaced fields or caller-supplied host facts."""
    if (
        not _text(input_key)
        or input_key.strip() != input_key
        or len(input_key.encode()) > 512
        or re.search(r"[\x00-\x1f\x7f-\x9f]", input_key)
    ):
        raise ValueError("invalid register input key")
    step = request.get("step") if isinstance(request, dict) else None
    if not isinstance(step, str) or step not in WORK_REGISTER_STEPS:
        raise ValueError("unknown register step")
    required = {
        "open": {"work_id"},
        "delegate": {"child_work_id", "to"},
        "name": {"participant", "role"},
        "bind_decider": {"decider", "scope"},
        "propose": {"scope", "question"},
        "answer": {"proposal_id", "text"},
        "rule": {"proposal_id", "verdict", "statement"},
        "revoke": {"ruling_id", "reason"},
        "delete": {"ruling_id", "reason"},
        "spend": {"ruling_id", "action_id"},
        "take_over": {"work_id"},
    }[step] | {"step"}
    optional = {
        "propose": {"affects"},
        "answer": {"interpretation"},
        "rule": {"reason", "exceptions", "supersedes"},
    }.get(step, set())
    if step != "open":
        required.add("expected_version")
        if step != "take_over":
            required.add("responsibility_id")
    if not required <= request.keys() <= required | optional:
        raise ValueError(f"invalid fields for register step {step}")
    for name, value in request.items():
        if value is None and name in optional and name in ("reason", "supersedes"):
            continue
        if not _valid_field(name, value):
            raise ValueError(f"invalid {name} for register step {step}")


def parse_work_register_outcome(
    value: Any, input_key: str, request: dict[str, Any]
) -> WorkRegisterOutcome:
    """Bind the original receipt to the submitted key, step, version and IDs."""
    context = "WorkRegisterOutcome"
    data = _object(value, context)
    outcome = data.get("outcome")
    if outcome == "conflict":
        # A conflict names the step that owns the key, which may differ.
        if data.get("input_key") != input_key or data.keys() != {
            "outcome",
            "input_key",
            "step",
        }:
            raise _invalid(context, "inconsistent key conflict")
        return {
            "outcome": "conflict",
            "input_key": input_key,
            "step": _closed(data.get("step"), WORK_REGISTER_STEPS, "step", context),
        }
    if outcome not in ("committed", "replayed") or data.keys() != {
        "outcome",
        "receipt",
    }:
        raise _invalid(context, "unsupported outcome")
    raw = _object(data.get("receipt"), "WorkRegisterReceipt")
    identity = _object(raw.get("identity"), "WorkAdmission")
    step = _closed(raw.get("step"), WORK_REGISTER_STEPS, "step", context)
    version = _version(raw, context)
    digest = _string(identity, "request_digest", context)
    if (
        raw.keys()
        - {
            "responsibility_id",
            "responsibility_version",
            "step",
            "identity",
            "at",
            "child_id",
            "proposal_id",
            "ruling_id",
            "supersedes",
        }
        or identity.keys() != {"key", "request_digest"}
        or identity.get("key") != input_key
        or not re.fullmatch("v1:sha256:[0-9a-f]{64}", digest)
        or step != request.get("step")
        or version != request.get("expected_version", 0) + 1
        or any(
            request[key] != raw.get(key)
            for key in ("responsibility_id", "proposal_id", "ruling_id")
            if key in request
        )
        or request.get("supersedes") != raw.get("supersedes")
    ):
        raise _invalid(context, "receipt does not match the register input")
    ruling = step in {"rule", "revoke", "delete", "spend"}
    for key, expected in (
        ("child_id", step == "delegate"),
        ("proposal_id", ruling or step in {"propose", "answer"}),
        ("ruling_id", ruling),
    ):
        if (raw.get(key) is not None) != expected:
            raise _invalid(context, f"inconsistent {key} for step {step}")
        if expected:
            _nonblank(raw, key, context)
    receipt = WorkRegisterReceipt(
        responsibility_id=_nonblank(raw, "responsibility_id", context),
        responsibility_version=version,
        step=step,
        child_id=raw.get("child_id"),
        proposal_id=raw.get("proposal_id"),
        ruling_id=raw.get("ruling_id"),
        supersedes=_optional_string(raw, "supersedes", context),
        identity=WorkAdmission(key=input_key, request_digest=digest),
        at=_nonblank(raw, "at", context),
    )
    return cast(WorkRegisterOutcome, {"outcome": outcome, "receipt": receipt})


def _interpretation(
    value: Any, context: str, question: str
) -> WorkDecisionInterpretation:
    data = _object(value, context)
    if data.keys() - {"quote", "strength", "certainty", "duration", "context"}:
        raise _invalid(context, "unexpected interpretation field")
    quote = _nonblank(data, "quote", context)
    if quote not in question:
        raise _invalid(context, "quote must be an exact passage from the proposal")
    return WorkDecisionInterpretation(
        quote=quote,
        strength=_closed(
            data.get("strength"), WORK_DECISION_STRENGTHS, "strength", context
        ),
        certainty=_closed(
            data.get("certainty"), WORK_DECISION_CERTAINTIES, "certainty", context
        ),
        duration=_closed(
            data.get("duration"), WORK_DECISION_DURATIONS, "duration", context
        ),
        context=_nonblank(data, "context", context),
    )


def _answer(value: Any, context: str, question: str) -> WorkProposalAnswer:
    data = _object(value, context)
    return WorkProposalAnswer(
        by=_actor(data.get("by"), f"{context}.by"),
        role=_closed(data.get("role"), WORK_REGISTER_ROLES, "role", context),
        text=_string(data, "text", context),
        at=_string(data, "at", context),
        interpretation=(
            None
            if data.get("interpretation") is None
            else _interpretation(
                data["interpretation"], f"{context}.interpretation", question
            )
        ),
    )


def _proposal(value: Any, context: str) -> WorkProposal:
    data = _object(value, context)
    answers = _entries(data, "answers", context)
    question = _string(data, "question", context)
    return WorkProposal(
        id=_string(data, "id", context),
        responsibility=_string(data, "responsibility", context),
        proposer=_actor(data.get("proposer"), f"{context}.proposer"),
        proposer_role=_closed(
            data.get("proposer_role"), WORK_REGISTER_ROLES, "proposer role", context
        ),
        scope=_strings(data, "scope", context),
        affects=_strings(data, "affects", context),
        question=question,
        state=_closed(data.get("state"), WORK_PROPOSAL_STATES, "state", context),
        created_at=_string(data, "created_at", context),
        answers=(
            None
            if answers is None
            else [
                _answer(entry, f"{context}.answers[{index}]", question)
                for index, entry in enumerate(answers)
            ]
        ),
        ruling=_optional_string(data, "ruling", context),
    )


def _exception(value: Any, context: str) -> WorkRulingException:
    data = _object(value, context)
    return WorkRulingException(
        text=_string(data, "text", context),
        work=_optional_string(data, "work", context),
    )


def _withdrawal(
    data: dict[str, Any], key: str, context: str
) -> WorkRulingRevocation | None:
    if data.get(key) is None:
        return None
    context = f"{context}.{key}"
    row = _object(data[key], context)
    return WorkRulingRevocation(
        actor=_actor(row.get("actor"), f"{context}.actor"),
        grant=_grant(row.get("grant"), f"{context}.grant"),
        reason=_nonblank(row, "reason", context),
        at=_nonblank(row, "at", context),
        responsibility_version=_version(row, context),
    )


def _spend(value: Any, context: str) -> WorkRulingSpend | None:
    if value is None:
        return None
    row = _object(value, context)
    return WorkRulingSpend(
        actor=_actor(row.get("actor"), f"{context}.actor"),
        grant=_grant(row.get("grant"), f"{context}.grant"),
        action_id=_nonblank(row, "action_id", context),
        at=_nonblank(row, "at", context),
        responsibility_version=_version(row, context),
    )


def _ruling(value: Any, context: str) -> WorkRuling:
    data = _object(value, context)
    exceptions = _entries(data, "exceptions", context)
    ruling = WorkRuling(
        id=_string(data, "id", context),
        responsibility=_string(data, "responsibility", context),
        proposal=_string(data, "proposal", context),
        decider=_actor(data.get("decider"), f"{context}.decider"),
        grant=_grant(data.get("grant"), f"{context}.grant"),
        scope=_strings(data, "scope", context),
        affects=_strings(data, "affects", context),
        verdict=_closed(data.get("verdict"), WORK_VERDICTS, "verdict", context),
        statement=_string(data, "statement", context),
        reason=(
            None if data.get("reason") is None else _nonblank(data, "reason", context)
        ),
        state=_closed(data.get("state"), WORK_RULING_STATES, "state", context),
        ruled_at=_string(data, "ruled_at", context),
        exceptions=(
            None
            if exceptions is None
            else [
                _exception(entry, f"{context}.exceptions[{index}]")
                for index, entry in enumerate(exceptions)
            ]
        ),
        supersedes=_optional_string(data, "supersedes", context),
        superseded_by=_optional_string(data, "superseded_by", context),
        revocation=_withdrawal(data, "revocation", context),
        deletion=_withdrawal(data, "deletion", context),
        spend=_spend(data.get("spend"), f"{context}.spend"),
    )
    # A soft deletion preserves the earlier history. No other state can
    # carry more than one transition, including in a fresh citation.
    history = {
        state
        for state, record in (
            ("superseded", ruling.superseded_by),
            ("revoked", ruling.revocation),
            ("spent", ruling.spend),
        )
        if record is not None
    }
    if ruling.state == "operative" and ruling.superseded_by is not None:
        raise _invalid(context, "an operative ruling must not name superseded_by")
    if ruling.state == "superseded" and not ruling.superseded_by:
        raise _invalid(context, "a superseded ruling must name superseded_by")
    if ruling.state == "deleted":
        if ruling.deletion is None or len(history) > 1:
            raise _invalid(context, "inconsistent deletion history")
    elif ruling.deletion is not None or history != (
        set() if ruling.state == "operative" else {ruling.state}
    ):
        raise _invalid(context, "ruling state disagrees with its history")
    return ruling


def _rulings(
    data: dict[str, Any], key: str, context: str
) -> list[WorkRulingRead] | None:
    """Lapse is a read-time classification. The stored state stays operative."""
    entries = _entries(data, key, context)
    if entries is None:
        return None
    rulings: list[WorkRulingRead] = []
    for index, entry in enumerate(entries):
        where = f"{context}.{key}[{index}]"
        read = _object(entry, where)
        raw = _object(read.get("ruling"), f"{where}.ruling")
        state = _closed(raw.get("state"), WORK_RULING_STATES, "state", where)
        if state != ("operative" if key == "lapsed" else key):
            raise _invalid(where, f"a ruling in state {state!r} is listed as {key}")
        ruling = _ruling(raw, f"{where}.ruling")
        rulings.append(
            WorkRulingRead(
                ruling=ruling,
                inherited_from=_optional_string(read, "inherited_from", where),
            )
        )
    return rulings


def _delegation(value: Any, context: str) -> WorkDelegationRead:
    data = _object(value, context)
    return WorkDelegationRead(
        responsibility=_string(data, "responsibility", context),
        work=_string(data, "work", context),
        responsible=parse_work_order_party(
            data.get("responsible"), f"{context}.responsible"
        ),
    )


def parse_work_register_citation(
    value: Any, request: WorkRegisterCiteParams
) -> WorkRegisterCitation:
    """Check the approved work, topic, slot, origin and verbatim UTF-8 bytes."""
    context = "WorkRegisterCitation"
    data = _object(value, context)
    approval = _ruling(data.get("approval"), f"{context}.approval")
    proposer = _actor(data.get("proposed_by"), f"{context}.proposed_by")
    words = _string(data, "words", context)
    try:
        body = words.encode("utf-8")
    except UnicodeEncodeError as exc:
        raise _invalid(context, "invalid UTF-8 text") from exc
    revision = _string(data, "revision", context)
    session = _string(data, "session_id", context)
    if (
        not re.fullmatch(r"[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}", session)
        or not approval.grant.reference.strip()
        or not re.fullmatch(r"[1-9][0-9]{0,19}", revision)
        or int(revision) > 2**64 - 1
        or _string(data, "namespace", context) != request.namespace
        or _string(data, "key", context) != request.key
        or _count(data, "body_bytes", context) != len(body)
        or _string(data, "content_sha256", context)
        != "sha256:" + hashlib.sha256(body).hexdigest()
        or data.get("original_speaker") != "unavailable"
        or proposer.source != "host_principal"
        or proposer.party["kind"] != "local"
        or proposer.party["key"].kind != "principal"
        or proposer.party.get("seat") is not None
        or approval.id != request.ruling_id
        or approval.proposal != request.proposal_id
        or approval.responsibility != request.responsibility_id
        or approval.affects != [request.work_id]
        or request.topic not in approval.scope
        or approval.state != "operative"
        or approval.verdict != "approved"
        or approval.superseded_by is not None
        or approval.exceptions
    ):
        raise _invalid(
            context,
            "expected current, unconditional approval of the requested instruction",
        )
    return WorkRegisterCitation(
        session_id=session,
        namespace=request.namespace,
        key=request.key,
        revision=revision,
        content_sha256=data["content_sha256"],
        body_bytes=len(body),
        words=words,
        proposed_by=proposer,
        approval=approval,
        original_speaker="unavailable",
    )


def operative_work_rulings(
    snapshot: WorkRegisterReadback, *, work_id: str, topic: str
) -> list[WorkRulingRead]:
    """Select operative rulings for one work item and exact decision topic.

    Use a fresh register read. Rows retain their order, origin, verdict and
    exceptions. This local query gives no permission to act.
    """
    return [
        row
        for row in snapshot.operative or ()
        if work_id in row.ruling.affects and topic in row.ruling.scope
    ]


def work_ruling_by_id(
    snapshot: WorkRegisterReadback, ruling_id: str
) -> WorkRulingRead | None:
    """Find a decision by exact ID in a fresh, authorized register read.

    Return the recorded row, including inherited rulings and all history,
    or ``None`` if the ID is missing or appears more than once. This history
    lookup never follows a replacement and gives no permission to act.
    """
    found: WorkRulingRead | None = None
    for row in chain(
        snapshot.operative or (),
        snapshot.superseded or (),
        snapshot.lapsed or (),
        snapshot.revoked or (),
        snapshot.spent or (),
        snapshot.deleted or (),
    ):
        if row.ruling.id == ruling_id:
            if found is not None:
                return None
            found = row
    return found


@dataclass(frozen=True)
class WorkDecisionTrace:
    """The recorded decision and any visible proposal.

    A lapsed decision retains its original state for audit. The host classifies
    it as lapsed at read time, independently of the reader's clock.
    """

    decision: WorkRulingRead
    proposal: WorkProposal | None = None
    lapsed: bool = False


def decision_trace_by_id(
    snapshot: WorkRegisterReadback, ruling_id: str
) -> WorkDecisionTrace | None:
    """Trace an exact ruling without following replacements or granting authority.

    A missing or ambiguous ruling returns ``None``. Only a unique local proposal
    that points back to the ruling can supply the discussion. Its answers
    remain separate from the decider's recorded reason.
    """
    decision = work_ruling_by_id(snapshot, ruling_id)
    if decision is None:
        return None
    trace = WorkDecisionTrace(
        decision, lapsed=any(row is decision for row in snapshot.lapsed or ())
    )
    ruling = decision.ruling
    if (
        decision.inherited_from is not None
        or ruling.responsibility != snapshot.responsibility.id
    ):
        return trace

    proposal = None
    for candidate in snapshot.proposals or ():
        if candidate.id == ruling.proposal:
            if proposal is not None:
                return trace
            proposal = candidate
    if (
        proposal is not None
        and proposal.state == "ruled"
        and proposal.responsibility == ruling.responsibility
        and proposal.ruling == ruling.id
    ):
        return WorkDecisionTrace(decision, proposal, lapsed=trace.lapsed)
    return trace


def parse_work_register_readback(value: Any) -> WorkRegisterReadback:
    """Read what a party reads of one responsibility, from its wire form.

    Fails (``INVALID_RESPONSE``) on a missing or mistyped field, on a role,
    a state, a verdict or a party ``kind`` this SDK does not know, on an
    entry of ``operative`` that is not an operative ruling or names a
    ``superseded_by``, and on an entry of ``superseded`` that is not a
    superseded one or names no ``superseded_by``. A ruling the reader has
    from a responsibility above its own carries that responsibility in
    ``inherited_from``. The source of
    a grant and where an actor's party was bound from are kept as the server
    sent them. The server leaves out an empty list: ``delegated``,
    ``operative``, ``superseded``, ``lapsed``, ``revoked``, ``spent``, ``deleted``
    and ``proposals`` (and a record's
    participants, predecessors, answers and exceptions) are ``None`` then.
    """
    context = "WorkRegisterReadback"
    data = _object(value, context)
    delegated = _entries(data, "delegated", context)
    proposals = _entries(data, "proposals", context)
    return WorkRegisterReadback(
        responsibility=_responsibility(
            data.get("responsibility"), f"{context}.responsibility"
        ),
        reader_role=_closed(
            data.get("reader_role"), WORK_REGISTER_ROLES, "reader role", context
        ),
        delegated=(
            None
            if delegated is None
            else [
                _delegation(entry, f"{context}.delegated[{index}]")
                for index, entry in enumerate(delegated)
            ]
        ),
        operative=_rulings(data, "operative", context),
        superseded=_rulings(data, "superseded", context),
        lapsed=_rulings(data, "lapsed", context),
        revoked=_rulings(data, "revoked", context),
        spent=_rulings(data, "spent", context),
        deleted=_rulings(data, "deleted", context),
        proposals=(
            None
            if proposals is None
            else [
                _proposal(entry, f"{context}.proposals[{index}]")
                for index, entry in enumerate(proposals)
            ]
        ),
    )


def parse_work_register_refusal(value: Any) -> WireWorkRegisterRefusal:
    """Read a register refusal from its wire form.

    Its ``code`` is closed: a code this SDK does not know fails the read
    (``INVALID_RESPONSE``) and is never read as another. The one refusal
    that names versions, ``stale_register_version``, carries ``expected``
    and ``current``.
    """
    context = "WireWorkRegisterRefusal"
    data = _object(value, context)
    code = _closed(
        data.get("code"), WORK_REGISTER_REFUSAL_CODES, "refusal code", context
    )
    if code == "stale_register_version":
        _count(data, "expected", context)
        _count(data, "current", context)
    return cast(WireWorkRegisterRefusal, data)


def work_register_refusal(error: BaseException) -> WireWorkRegisterRefusal | None:
    """The typed refusal of a refused register call.

    A refused ``workgraph/register/read`` carries it in
    ``error.data.work_register_refusal``, which the SDK keeps as
    ``MeerkatError.details``: ``{"code": "actor_required"}`` (the server's
    host bound no party), ``{"code": "responsibility_not_found"}`` (no
    such responsibility for this caller: one the party takes no part in,
    and every read of a server bound for a seat its member has left, is
    answered exactly as one that does not exist) or
    ``{"code": "authority_not_known"}`` (the host could not read its
    roster; nothing was read and the answer says nothing about any
    responsibility: read again). Branch on its ``code``,
    never on the error text. ``None`` for an error that carries no register
    refusal.

    The code set is closed: a refusal whose code this SDK does not know
    raises ``MeerkatError("INVALID_RESPONSE", ...)``; it is never returned
    as ``None`` and never read as another code.
    """
    details = getattr(error, "details", None)
    if not isinstance(details, dict) or "work_register_refusal" not in details:
        return None
    return parse_work_register_refusal(details["work_register_refusal"])
