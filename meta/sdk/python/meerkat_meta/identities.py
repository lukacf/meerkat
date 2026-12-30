"""Long-term agents from host code (``meta/identity/*``).

A long-term agent is a durable, named member of the mob: it keeps its own
conversation and memory across restarts and is addressed by name. An agent
made at run time is the same kind of agent as one the host's configuration
declares, and every agent is read and changed through the same calls:
:attr:`MetaRuntime.identities <meerkat_meta.runtime.MetaRuntime.identities>`
(an :class:`~meerkat_meta.runtime.IdentitiesHandle`) has one call per host
method.

Writes: ``create`` (1 to 256 agents, all or nothing), ``update``,
``archive``, ``unarchive``, ``remove``, ``adopt``, ``settle_preparation``,
``withdraw`` and ``changes_hold``. Reads: ``list``, ``get``, ``operation``,
``directory``, ``plan``, ``tools`` and ``launch_preview`` (what the next
start of the mob would do with each agent, :class:`LaunchPreview`). A read
never wakes an agent.

Requests are spelled once, here, as every surface writes them: a create
names ``agents: [{name, profile, ...}]`` (:class:`AgentSpec`), a change of
one agent names it ``name``, and a refusal's ``field`` is a path into that
request (``agents[1].name``, ``set.labels``, ``peers_add[0]``).

A change answers one typed outcome:

- :class:`IdentityDone`: the change committed;
- :class:`IdentityPendingDecision`: a person must decide. This is a normal
  answer, not an error: nothing but the decision is written, and the same
  ``request_id`` and request return the same state. Read the operation
  later with ``identities.operation(operation_id=outcome.operation_id)``;
- :class:`IdentityPendingPreparation`: committed, not usable until the
  host has prepared the agent and settled it (``settle_preparation``);
- a refusal raises :class:`~meerkat_meta.errors.IdentityRefusedError`, the
  one error of the family, with the typed ``kind``, ``field`` and
  ``detail``. Only ``operation`` answers a refusal as a value
  (:class:`IdentityRefused`): the operation it read ended with one.

Vocabulary: refusal kinds
(:data:`~meerkat_meta.errors.IDENTITY_REFUSAL_KINDS`), the outcome tokens
(:data:`IDENTITY_OUTCOMES`), an instruction outcome's kinds and reasons
(:data:`INSTRUCTION_OUTCOME_KINDS`, :data:`INSTRUCTION_NEXT_SESSION_REASONS`),
a seat (:data:`AGENT_SEATS`) and the reasons a tool may not be added to an
agent or handed back (:data:`AGENT_TOOL_REASONS`) are closed: a new value is
a breaking change, and each set is checked against the gateway's own. So are
a launch preview's words and reasons (:data:`LAUNCH_CHANGE_KINDS`,
:data:`LAUNCH_CHANGE_REASONS`, :data:`LAUNCH_SESSION_STATES`,
:data:`LAUNCH_SESSION_REASONS`). A
gateway newer than this SDK may still send one this SDK does not list: it
reaches you as its token, never as an exception. Advisory values (an
agent's ``readiness``, a change's ``state``, a provenance's ``entered`` and
consent, a directory verdict, the ``cause`` of a profile the directory
refuses and the ``kind`` of its requester, a plan's ``outcome`` and
``change``, an agent's ``addressability`` and ``runtime_mode_override`` as
read back, the ``effect`` on an agent's schedules) are open: a value this
SDK does not know is kept as the gateway sent it.
"""

from __future__ import annotations

import dataclasses
from dataclasses import dataclass
from typing import Any, ClassVar, Literal, Mapping, Sequence, Union
import unicodedata

from .errors import ContractMismatchError, IdentityRefusal

__all__ = [
    "AGENT_SEATS",
    "AGENT_TOOL_REASONS",
    "DISPLAY_GROUP_LABEL",
    "IDENTITY_CHANGES",
    "IDENTITY_OUTCOMES",
    "INSTRUCTION_NEXT_SESSION_REASONS",
    "INSTRUCTION_OUTCOME_KINDS",
    "LAUNCH_CHANGE_KINDS",
    "LAUNCH_CHANGE_REASONS",
    "LAUNCH_SESSION_REASONS",
    "LAUNCH_SESSION_STATES",
    "AgentDirectoryPage",
    "AgentOutcome",
    "AgentPage",
    "AgentProvenance",
    "AgentRecord",
    "AgentRef",
    "AgentSet",
    "AgentSpec",
    "AgentSummary",
    "AgentToolActive",
    "AgentToolChoice",
    "AgentToolEntry",
    "AgentToolResolved",
    "AgentToolSwitchable",
    "AgentToolUnit",
    "AgentToolUsable",
    "AgentToolsChangeRefusal",
    "AgentToolsPage",
    "CreateAgents",
    "DirectoryPeer",
    "DirectoryProfile",
    "DirectoryRequester",
    "IdentityChangePlan",
    "IdentityChangeRequest",
    "IdentityChangeResult",
    "IdentityChangesHold",
    "IdentityDone",
    "IdentityOperation",
    "IdentityOperationUnknown",
    "IdentityOutcome",
    "IdentityPendingDecision",
    "IdentityPendingPreparation",
    "IdentityRefusal",
    "IdentityRefused",
    "IdentityWithdrawn",
    "InstructionOutcome",
    "LaunchChange",
    "LaunchPreview",
    "LaunchPreviewAgent",
    "LaunchRole",
    "LaunchSession",
    "ScheduleRef",
    "SchedulesFollowed",
    "SourceEvidence",
    "UpdateAgent",
    "identity_outcome_from_dict",
]

#: The outcome tokens of a change, a closed vocabulary.
IDENTITY_OUTCOMES: frozenset[str] = frozenset(
    {"done", "pending_decision", "pending_preparation", "refused"}
)
#: What became of an update's instructions change, a closed vocabulary
#: (:attr:`InstructionOutcome.kind`).
INSTRUCTION_OUTCOME_KINDS: frozenset[str] = frozenset(
    {
        "applies_at_next_run",
        "applies_after_compaction",
        "applies_at_next_session",
        "unchanged",
    }
)
#: Why an instructions change applies only when the agent next starts
#: afresh, a closed vocabulary (:attr:`InstructionOutcome.reason`).
INSTRUCTION_NEXT_SESSION_REASONS: frozenset[str] = frozenset(
    {
        "prepared_authorization_required",
        "slot_limit_exceeded",
        "active_set_budget_exceeded",
        "lowering_unavailable",
        "body_too_large",
        "record_unavailable",
    }
)
#: Whether the agent a create committed is seated, a closed vocabulary
#: (:attr:`AgentOutcome.seat`).
AGENT_SEATS: frozenset[str] = frozenset({"seated", "owed"})
#: Why a tool may not be added to an agent, or handed back by it, a closed
#: vocabulary (:attr:`AgentToolChoice.reason`). A save of a single tool is
#: refused in the same words: most of the tokens name the ``feature`` of its
#: ``unsupported`` refusal, and ``access_denied`` is a refusal's kind.
#: ``no_access_configuration`` and ``tool_given_by_profile`` are said by the
#: read alone: a save that names a tool the profile gives is not refused,
#: the name is left out.
#:
#: ``access_denied`` on an entry has three meanings, and the page says which
#: (:attr:`AgentToolsPage.change_refusal`, its ``kind``): the caller's
#: surface refuses it a change of the agent's tools (``access_denied``, or
#: another kind of the surface's, such as ``approval_unavailable``); the
#: host's identity policy does not give the change (``change_denied``); the
#: agent is one its host configures (``owner_read_only``).
AGENT_TOOL_REASONS: frozenset[str] = frozenset(
    {
        "tool_choices_not_taken_by_this_build",
        "access_denied",
        "no_access_configuration",
        "tool_grant_required",
        "tool_family_has_no_table",
        "tool_given_by_profile",
        "tool_not_offered_by_host",
        "tool_held_by_a_member",
        "tool_overrides_of_a_placed_agent",
        "tool_overrides_by_an_agent",
    }
)
#: The changes of the family, as ``plan`` names them.
IDENTITY_CHANGES: tuple[str, ...] = (
    "create",
    "update",
    "archive",
    "unarchive",
    "remove",
    "adopt",
)


# ---------------------------------------------------------------------------
# Requests
# ---------------------------------------------------------------------------


def _request_id(request_id: Any) -> str:
    if not isinstance(request_id, str) or not request_id.strip():
        raise ValueError(
            "request_id is required: host code names each change, so that the "
            "same id and request return the same state"
        )
    return request_id


@dataclass(frozen=True)
class SourceEvidence:
    """Host-attested evidence of where a request came from. Recorded with
    the change, never authority."""

    attestor: str
    subject: str
    source_ref: str
    observed_at_ms: int

    def to_dict(self) -> dict[str, Any]:
        return {
            "attestor": self.attestor,
            "subject": self.subject,
            "source_ref": self.source_ref,
            "observed_at_ms": self.observed_at_ms,
        }


def _envelope(
    params: dict[str, Any],
    proposer: str | None,
    source_evidence: SourceEvidence | None,
) -> dict[str, Any]:
    if proposer is not None:
        params["proposer"] = proposer
    if source_evidence is not None:
        params["source_evidence"] = source_evidence.to_dict()
    return params


#: The legacy display group label. Hosts may use this label for access
#: decisions. Prefer presentation_group for display-only grouping.
DISPLAY_GROUP_LABEL = "group"


#: The six characters trimmed from a display group's ends, the same in the
#: TypeScript SDK: space, tab, line feed, carriage return, vertical tab and
#: form feed.
_OUTER_SPACE = " \t\n\r\x0b\x0c"


def _display_group(value: Any, where: str) -> str:
    """A display group as it is sent: a text, trimmed of spaces, tabs and
    line breaks at its ends, not empty, and without a control character
    (the gateway's rule for a label's value)."""
    if not isinstance(value, str):
        raise ValueError(f"{where} is a text")
    group = value.strip(_OUTER_SPACE)
    if not group:
        raise ValueError(f"{where} is not empty")
    if any(unicodedata.category(character) == "Cc" for character in group):
        raise ValueError(f"{where} holds no control character")
    return group


def _presentation_group(value: Any, where: str) -> str:
    group = _display_group(value, where)
    if group.isspace():
        raise ValueError(f"{where} must contain more than whitespace")
    return group


def _read_presentation_group(value: Any, what: str) -> str | None:
    if value is None:
        return None
    try:
        return _presentation_group(value, "presentation_group")
    except ValueError as exc:
        raise ContractMismatchError(f"invalid presentation_group in {what}") from exc


def _labels_with_display_group(
    labels: Mapping[str, str] | None, display_group: Any, where: str
) -> dict[str, str]:
    """``labels`` with the display group under its label. A ``group`` label
    that names another group beside the field is refused: name the group
    once. The label is compared trimmed, as the field is sent."""
    merged = dict(labels or {})
    if display_group is None:
        return merged
    group = _display_group(display_group, where)
    named = merged.get(DISPLAY_GROUP_LABEL)
    if named is not None and not (isinstance(named, str) and named.strip(_OUTER_SPACE) == group):
        raise ValueError(
            f"{where} and the label {DISPLAY_GROUP_LABEL!r} name two display groups; name one"
        )
    merged[DISPLAY_GROUP_LABEL] = group
    return merged


@dataclass(frozen=True)
class AgentSpec:
    """One agent of a create.

    ``name`` is unique in the mob and never available again once the agent
    is removed. ``profile`` gives the default model, tools and skills.
    ``model`` requests a specific model ID for this agent, subject to host
    policy. Omit it to inherit the profile's model. Optional: ``display_name``;
    ``instructions``, its standing brief; ``context``, descriptive and never
    authority; ``labels``; ``first_message``, its first turn, run once (text,
    or a list of content blocks); ``peers``, the agents it can message, by
    name (agents of the mob, or other agents of the same create);
    ``addressability``, who reaches it (``addressable``, which leaving it
    out means, or ``internal_only``); ``runtime_mode_override``, how it runs
    (``autonomous_host`` or ``turn_driven``; left out, as its profile says).
    The last two are the members and values of a roster row, with the same
    meaning. Prefer ``presentation_group`` to group agents in the Console
    without changing labels. The legacy ``display_group`` helper writes
    the ``group`` label, which may participate in access policy. Both
    fields can be set independently. A supplied ``labels["group"]`` must
    agree with ``display_group`` when using that helper.
    """

    name: str
    profile: str
    display_name: str | None = None
    instructions: Sequence[str] = ()
    context: Any | None = None
    labels: Mapping[str, str] = dataclasses.field(default_factory=dict)
    first_message: str | Sequence[Mapping[str, Any]] | None = None
    peers: Sequence[str] = ()
    addressability: str | None = None
    runtime_mode_override: str | None = None
    display_group: str | None = None
    model: str | None = None
    presentation_group: str | None = None

    def to_dict(self) -> dict[str, Any]:
        agent: dict[str, Any] = {"name": self.name, "profile": self.profile}
        if self.display_name is not None:
            agent["display_name"] = self.display_name
        if self.presentation_group is not None:
            agent["presentation_group"] = _presentation_group(
                self.presentation_group, "presentation_group"
            )
        if self.instructions:
            agent["instructions"] = list(self.instructions)
        if self.context is not None:
            agent["context"] = self.context
        labels = _labels_with_display_group(self.labels, self.display_group, "display_group")
        if labels:
            agent["labels"] = labels
        if self.first_message is not None:
            agent["first_message"] = (
                self.first_message
                if isinstance(self.first_message, str)
                else [dict(block) for block in self.first_message]
            )
        if self.peers:
            agent["peers"] = list(self.peers)
        if self.addressability is not None:
            agent["addressability"] = self.addressability
        if self.runtime_mode_override is not None:
            agent["runtime_mode_override"] = self.runtime_mode_override
        if self.model is not None:
            if not isinstance(self.model, str) or not self.model.strip():
                raise ValueError("model must be a non-empty string")
            agent["model"] = self.model
        return agent


@dataclass(frozen=True)
class CreateAgents:
    """A create of 1 to 256 agents, all or nothing. They may name each other
    as peers."""

    agents: Sequence[AgentSpec]
    request_id: str
    proposer: str | None = None
    source_evidence: SourceEvidence | None = None

    change: ClassVar[str] = "create"

    def to_dict(self) -> dict[str, Any]:
        return _envelope(
            {
                "request_id": _request_id(self.request_id),
                "agents": [agent.to_dict() for agent in self.agents],
            },
            self.proposer,
            self.source_evidence,
        )


@dataclass(frozen=True)
class AgentSet:
    """What an update sets. A member left ``None`` is unchanged.

    ``instructions`` and ``context`` are replaced whole. ``labels`` sets each
    key it names and keeps the agent's other labels; ``labels_remove`` names
    keys to remove. A reserved label the agent carries (one of Meta's own,
    or one the policy reserves, that its configuration gave it before its
    adoption) stays through an update that does not name it; an update that
    would change or remove it is refused ``reserved_key`` at ``set.labels``,
    the removal of one of Meta's own labels at ``set.labels_remove``. A
    label change reaches the agent's member at once while
    the member is idle, on the same conversation; a member that held work
    then takes it at a retry of the update, at its next update or at its
    next seat. ``profile`` moves the agent to that profile's model and
    tools, on the same conversation. ``addressability`` and
    ``runtime_mode_override`` take the values they take on a create
    (:class:`AgentSpec`); an update sets a runtime mode and cannot return
    the agent to its profile's. Use ``presentation_group`` to change
    Console grouping or ``clear_presentation_group=True`` to clear it.
    Both leave labels alone. The legacy ``display_group`` and
    ``clear_display_group`` helpers set or remove the ``group`` label
    independently. Choose at most one action per field.
    """

    display_name: str | None = None
    instructions: Sequence[str] | None = None
    context: Any | None = None
    labels: Mapping[str, str] | None = None
    labels_remove: Sequence[str] = ()
    profile: str | None = None
    addressability: str | None = None
    runtime_mode_override: str | None = None
    display_group: str | None = None
    clear_display_group: bool = False
    presentation_group: str | None = None
    clear_presentation_group: bool = False

    def to_dict(self) -> dict[str, Any]:
        changes: dict[str, Any] = {}
        if self.display_name is not None:
            changes["display_name"] = self.display_name
        if self.instructions is not None:
            changes["instructions"] = list(self.instructions)
        if self.context is not None:
            changes["context"] = self.context
        if not isinstance(self.clear_presentation_group, bool):
            raise TypeError("set.clear_presentation_group must be a boolean")
        if self.clear_presentation_group:
            if self.presentation_group is not None:
                raise ValueError("set.presentation_group and set.clear_presentation_group conflict")
            changes["clear_presentation_group"] = True
        elif self.presentation_group is not None:
            changes["presentation_group"] = _presentation_group(
                self.presentation_group, "set.presentation_group"
            )
        labels = None if self.labels is None else dict(self.labels)
        labels_remove = list(self.labels_remove)
        if self.clear_display_group:
            if self.display_group is not None:
                raise ValueError("set.display_group is set or cleared, not both")
            if labels is not None and DISPLAY_GROUP_LABEL in labels:
                raise ValueError(
                    f"set.clear_display_group removes the label {DISPLAY_GROUP_LABEL!r} that set.labels sets"
                )
            if DISPLAY_GROUP_LABEL not in labels_remove:
                labels_remove.append(DISPLAY_GROUP_LABEL)
        elif self.display_group is not None:
            if DISPLAY_GROUP_LABEL in labels_remove:
                raise ValueError(
                    f"set.display_group sets the label {DISPLAY_GROUP_LABEL!r} that set.labels_remove removes"
                )
            labels = _labels_with_display_group(labels, self.display_group, "set.display_group")
        if labels is not None:
            changes["labels"] = labels
        if labels_remove:
            changes["labels_remove"] = labels_remove
        if self.profile is not None:
            changes["profile"] = self.profile
        if self.addressability is not None:
            changes["addressability"] = self.addressability
        if self.runtime_mode_override is not None:
            changes["runtime_mode_override"] = self.runtime_mode_override
        return changes


@dataclass(frozen=True)
class UpdateAgent:
    """An update of one agent.

    ``expected_spec_digest`` is the agent's ``spec_digest`` as you read it
    (``get`` or ``list``): an agent that changed meanwhile refuses
    ``stale_spec`` with the current one. There is one spec digest on every
    surface, the digest of the agent's record: the same value in ``list``,
    ``get``, a change's outcome and ``stale_spec``'s ``current_digest``.
    """

    name: str
    expected_spec_digest: str
    request_id: str
    set: AgentSet = dataclasses.field(default_factory=AgentSet)
    peers_add: Sequence[str] = ()
    peers_remove: Sequence[str] = ()
    proposer: str | None = None
    source_evidence: SourceEvidence | None = None

    change: ClassVar[str] = "update"

    def to_dict(self) -> dict[str, Any]:
        params: dict[str, Any] = {
            "request_id": _request_id(self.request_id),
            "name": self.name,
            "expected_spec_digest": self.expected_spec_digest,
            "set": self.set.to_dict(),
        }
        if self.peers_add:
            params["peers_add"] = list(self.peers_add)
        if self.peers_remove:
            params["peers_remove"] = list(self.peers_remove)
        return _envelope(params, self.proposer, self.source_evidence)


@dataclass(frozen=True)
class AgentRef:
    """A change of one agent as a whole: its archive, its unarchive, its
    removal or its adoption.

    ``expected_spec_digest`` is the agent's ``spec_digest`` as you read it
    (``get`` or ``list``). There is one spec digest on every surface, the
    digest of the agent's record: the same value in ``list``, ``get``, a
    change's outcome and ``stale_spec``'s ``current_digest``. An adoption
    does not change it.
    """

    name: str
    expected_spec_digest: str
    request_id: str
    proposer: str | None = None
    source_evidence: SourceEvidence | None = None

    def to_dict(self) -> dict[str, Any]:
        return _envelope(
            {
                "request_id": _request_id(self.request_id),
                "name": self.name,
                "expected_spec_digest": self.expected_spec_digest,
            },
            self.proposer,
            self.source_evidence,
        )


#: A change as ``plan`` takes it.
IdentityChangeRequest = Union[CreateAgents, UpdateAgent, AgentRef]


def _operation_ref(request_id: str | None, operation_id: str | None) -> dict[str, Any]:
    """An operation, named by your own request's ``request_id`` or by the
    ``operation_id`` an outcome named: exactly one."""
    if (request_id is None) == (operation_id is None):
        raise ValueError("name exactly one of request_id and operation_id")
    if request_id is not None:
        return {"request_id": request_id}
    return {"operation_id": operation_id}


def _plan_params(change: str, request: IdentityChangeRequest) -> dict[str, Any]:
    if change not in IDENTITY_CHANGES:
        raise ValueError(f"change is one of {', '.join(IDENTITY_CHANGES)}")
    expected: type = (
        CreateAgents
        if change == "create"
        else UpdateAgent
        if change == "update"
        else AgentRef
    )
    if not isinstance(request, expected):
        raise ValueError(f"a planned {change} is a {expected.__name__}")
    params = request.to_dict()
    params["change"] = change
    return params


def _settle_preparation_params(name: str, request_id: str) -> dict[str, Any]:
    """The params of a settle: the agent and the caller's id of the
    operation, and nothing else (the gateway accepts no other member)."""
    return {"name": name, "request_id": _request_id(request_id)}


# ---------------------------------------------------------------------------
# Answers
# ---------------------------------------------------------------------------


def _object(raw: Any, what: str) -> dict[str, Any]:
    if not isinstance(raw, dict):
        raise ContractMismatchError(f"{what} must be an object, got {type(raw).__name__}")
    return raw


def _required(raw: Mapping[str, Any], key: str, kind: type | tuple[type, ...], what: str) -> Any:
    value = raw.get(key)
    if isinstance(value, bool) and kind is not bool:
        value = None
    if not isinstance(value, kind):
        raise ContractMismatchError(f"{what} has no {key}")
    return value


def _optional(raw: Mapping[str, Any], key: str, kind: type | tuple[type, ...]) -> Any:
    value = raw.get(key)
    if isinstance(value, bool) and kind is not bool:
        return None
    return value if isinstance(value, kind) else None


def _strings(raw: Any) -> tuple[str, ...]:
    if not isinstance(raw, list):
        return ()
    return tuple(item for item in raw if isinstance(item, str))


@dataclass(frozen=True)
class ScheduleRef:
    """One schedule, as an answer names it: its id, and its name when it
    has one."""

    schedule_id: str
    name: str | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> ScheduleRef:
        what = "a schedule"
        data = _object(raw, what)
        return cls(
            schedule_id=_required(data, "schedule_id", str, what),
            name=_optional(data, "name", str),
        )


@dataclass(frozen=True)
class SchedulesFollowed:
    """An agent's schedules as a change of the agent leaves them or, in a
    plan, would leave them.

    The schedules that target an agent follow three changes, so that no
    schedule keeps firing at an agent that takes no delivery: an archive
    pauses its Active schedules, an unarchive resumes exactly the schedules
    that were paused that way (one somebody paused by name stays paused),
    and a removal ends every one. ``effect`` says which (advisory; today
    ``paused``, ``resumed``, ``ended``), ``count`` how many and
    ``schedules`` which, as they stand after the change: after an archive
    the schedules that are paused for the agent, after an unarchive the
    agent's schedules that are active (one somebody resumed by name while
    the agent was archived included), after a removal the ended ones. A
    schedule somebody paused by name is on neither of the first two lists.
    ``incomplete`` is ``True`` when a schedule could not be read or
    changed: the same request asked again follows the rest.

    ``effect`` and ``count`` are told to every caller of the change. The
    list is the host's: the stdio gateway, which this SDK calls, gives it,
    and the Console gives it to a caller that administers the runtime
    (``runtime.admin``). An agent that asks for the change through its
    tools, and any other Console caller, is answered without the list,
    since a schedule that targets an agent may be anybody's. An answer
    without the list reads here as an empty ``schedules``, and ``count``
    still says how many: do not take the list's length for the count.
    """

    effect: str
    count: int
    schedules: tuple[ScheduleRef, ...] = ()
    incomplete: bool = False

    @classmethod
    def from_dict(cls, raw: Any) -> SchedulesFollowed:
        what = "an agent's schedules"
        data = _object(raw, what)
        schedules = data.get("schedules")
        return cls(
            effect=_required(data, "effect", str, what),
            count=_required(data, "count", int, what),
            schedules=tuple(
                ScheduleRef.from_dict(schedule)
                for schedule in (schedules if isinstance(schedules, list) else [])
            ),
            incomplete=data.get("incomplete") is True,
        )


def _schedules(data: Mapping[str, Any]) -> SchedulesFollowed | None:
    schedules = data.get("schedules")
    return SchedulesFollowed.from_dict(schedules) if schedules is not None else None


@dataclass(frozen=True)
class InstructionOutcome:
    """What became of an update's instructions change.

    The new text is in the agent's record at once, whatever the outcome, and
    earlier instructions are never rewritten. When it reaches the agent is
    what the outcome says.

    ``kind`` is one of :data:`INSTRUCTION_OUTCOME_KINDS`:
    ``applies_at_next_run`` (the answer on every model that takes a system
    instruction; a run that starts within moments of the change may still
    use the earlier instructions); ``applies_after_compaction`` (answered by
    an earlier gateway only, for an agent whose model takes new
    instructions only at the head of what it reads: there the change waits
    for a compaction at the start of a run, which a short conversation may
    never reach, and a reset of the agent brings it into effect and gives
    the agent's conversation up; the gateway now answers
    ``applies_at_next_run`` for such an agent);
    ``applies_at_next_session`` (the change does not reach the agent as it
    runs now and applies when it next starts afresh, for ``reason``, one of
    :data:`INSTRUCTION_NEXT_SESSION_REASONS`); ``unchanged``.

    The instruction status read (``MetaRuntime.instruction_status``) is the
    authority for whether a change is in effect: the agent's slot reads
    ``pending`` until it is, then ``effective``.
    """

    kind: str
    reason: str | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> InstructionOutcome:
        data = _object(raw, "an instruction outcome")
        return cls(
            kind=_required(data, "kind", str, "an instruction outcome"),
            reason=_optional(data, "reason", str),
        )


@dataclass(frozen=True)
class AgentOutcome:
    """One agent of a committed change.

    ``state`` says what the change did to it (advisory; today ``committed``,
    ``pending_preparation``, ``archiving``, ``archived``, ``restored``,
    ``retiring``, ``removed``). ``spec_digest`` is its spec digest after the
    change, what its next change names as ``expected_spec_digest``; absent
    for a removed agent. ``seat`` is on a create's outcome only, one of
    :data:`AGENT_SEATS`: ``owed`` means the agent is committed and durable
    and its first message did not start; it is seated without a restart at
    its next delivery. ``instructions`` is on an update's outcome only.
    ``schedules`` says how the agent's schedules stand after the change
    (:class:`SchedulesFollowed`). When the host connects schedules, each
    archive, unarchive or removal that still applies reports its own
    attempt. A removal retry counts schedules ended on that pass.

    ``seat`` and ``session_id`` say how the agent stands when the outcome is
    answered: a replay of the request, and a later ``operation`` read,
    answer today's session, and no ``seat`` once the agent is neither seated
    nor owed its seat (it was archived or removed since). An ``operation``
    read does not run or report a schedule attempt. Compare retries by
    ``operation_id`` and each agent's ``state`` and ``spec_digest``.
    """

    name: str
    state: str
    spec_digest: str | None = None
    spec_revision: int | None = None
    session_id: str | None = None
    seat: str | None = None
    instructions: InstructionOutcome | None = None
    schedules: SchedulesFollowed | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> AgentOutcome:
        data = _object(raw, "an agent outcome")
        instructions = data.get("instructions")
        return cls(
            name=_required(data, "name", str, "an agent outcome"),
            state=_required(data, "state", str, "an agent outcome"),
            spec_digest=_optional(data, "spec_digest", str),
            spec_revision=_optional(data, "spec_revision", int),
            session_id=_optional(data, "session_id", str),
            seat=_optional(data, "seat", str),
            instructions=(
                InstructionOutcome.from_dict(instructions)
                if instructions is not None
                else None
            ),
            schedules=_schedules(data),
        )


def _agent_outcomes(data: Mapping[str, Any]) -> tuple[AgentOutcome, ...]:
    agents = data.get("agents")
    if not isinstance(agents, list):
        raise ContractMismatchError("a committed outcome has no agents")
    return tuple(AgentOutcome.from_dict(agent) for agent in agents)


@dataclass(frozen=True)
class IdentityDone:
    """The change committed. ``agents`` are the agents it changed, in the
    order the request names them."""

    operation_id: str
    agents: tuple[AgentOutcome, ...] = ()

    outcome: ClassVar[Literal["done"]] = "done"


@dataclass(frozen=True)
class IdentityPendingDecision:
    """A decision is held for the change: a person must decide it.

    Nothing else is written. The same ``request_id`` and request return this
    state again, so do not repeat the change under a new id. Read what
    became of it with ``identities.operation(operation_id=...)``;
    ``deadline_ms`` is when the decision expires (UNIX ms).
    """

    operation_id: str
    decision_id: str
    deadline_ms: int

    outcome: ClassVar[Literal["pending_decision"]] = "pending_decision"


@dataclass(frozen=True)
class IdentityPendingPreparation:
    """The change committed, and at least one of its agents is not usable
    yet: the host prepares what the agent needs first.

    A create answers it for an agent of a profile whose preparation the
    launch's policy names ``required``. Such an agent reads
    ``readiness`` ``preparation_pending``, takes no delivery (a retryable
    refusal), runs nothing and wakes nothing. Prepare what it needs, then
    call ``identities.settle_preparation(name, request_id=...)``: the agent
    is seated dormant and its first message, if it has one, runs once. A
    host that cannot prepare an agent leaves it pending, or removes it.
    """

    operation_id: str
    agents: tuple[AgentOutcome, ...] = ()

    outcome: ClassVar[Literal["pending_preparation"]] = "pending_preparation"


@dataclass(frozen=True)
class IdentityRefused:
    """The change was refused: nothing of it was written. A change call
    raises this as :class:`~meerkat_meta.errors.IdentityRefusedError`; only
    ``operation`` answers it as a value."""

    refusal: IdentityRefusal

    outcome: ClassVar[Literal["refused"]] = "refused"


@dataclass(frozen=True)
class IdentityOperationUnknown:
    """No change committed under the operation and no decision is held for
    it: it was never asked, or it was refused. Asking it commits it at most
    once. ``operation_id`` is the operation the read named."""

    operation_id: str

    outcome: ClassVar[Literal["unknown"]] = "unknown"


#: The typed outcome of a change.
IdentityOutcome = Union[
    IdentityDone, IdentityPendingDecision, IdentityPendingPreparation, IdentityRefused
]
#: What a change call returns: every outcome but a refusal, which it raises.
IdentityChangeResult = Union[
    IdentityDone, IdentityPendingDecision, IdentityPendingPreparation
]
#: What ``operation`` answers.
IdentityOperation = Union[IdentityOutcome, IdentityOperationUnknown]


def identity_outcome_from_dict(raw: Any) -> IdentityOutcome:
    """The typed outcome of a change, from the gateway's answer.

    Raises :class:`~meerkat_meta.errors.ContractMismatchError` for an answer
    that is no outcome this SDK reads: an outcome token outside
    :data:`IDENTITY_OUTCOMES`, or an outcome without its members.
    """
    data = _object(raw, "an identity outcome")
    token = data.get("outcome")
    if token == "done":
        return IdentityDone(
            operation_id=_required(data, "operation_id", str, "a done outcome"),
            agents=_agent_outcomes(data),
        )
    if token == "pending_decision":
        what = "a pending_decision outcome"
        return IdentityPendingDecision(
            operation_id=_required(data, "operation_id", str, what),
            decision_id=_required(data, "decision_id", str, what),
            deadline_ms=_required(data, "deadline_ms", int, what),
        )
    if token == "pending_preparation":
        return IdentityPendingPreparation(
            operation_id=_required(
                data, "operation_id", str, "a pending_preparation outcome"
            ),
            agents=_agent_outcomes(data),
        )
    if token == "refused":
        refusal = IdentityRefusal.from_dict(data)
        if refusal is None:
            raise ContractMismatchError("a refused outcome has no kind")
        return IdentityRefused(refusal=refusal)
    raise ContractMismatchError(
        f"identity outcome {token!r} is none this SDK reads "
        f"({', '.join(sorted(IDENTITY_OUTCOMES))})"
    )


@dataclass(frozen=True)
class AgentProvenance:
    """How, when and at whose request an agent came to exist. Recorded and
    shown; nothing reads it for a decision.

    ``entered`` is advisory (today ``created``, ``adopted``, ``imported``).
    ``requester_kind`` is the kind of requester that asked (``agent``,
    ``host``, ``human``) and ``requester`` who: an agent's name, a host
    surface, or a person's principal key. ``consent`` is the consent the
    change committed under, as the gateway sent it; :attr:`consent_form`
    is its form (advisory; today ``allowed``, ``notified``, ``decided``,
    ``imported``).
    """

    entered: str
    requester_kind: str
    requester: str
    at_ms: int
    consent: Mapping[str, Any] = dataclasses.field(default_factory=dict)

    @property
    def consent_form(self) -> str | None:
        form = self.consent.get("form")
        return form if isinstance(form, str) else None

    @classmethod
    def from_dict(cls, raw: Any) -> AgentProvenance:
        what = "an agent's provenance"
        data = _object(raw, what)
        consent = data.get("consent")
        return cls(
            entered=_required(data, "entered", str, what),
            requester_kind=_required(data, "requester_kind", str, what),
            requester=_required(data, "requester", str, what),
            at_ms=_required(data, "at_ms", int, what),
            consent=dict(consent) if isinstance(consent, dict) else {},
        )


def _summary_members(data: Mapping[str, Any], what: str) -> dict[str, Any]:
    provenance = data.get("provenance")
    return {
        "presentation_group": _read_presentation_group(data.get("presentation_group"), what),
        "name": _required(data, "name", str, what),
        "profile": _required(data, "profile", str, what),
        "spec_digest": _required(data, "spec_digest", str, what),
        "archived": _required(data, "archived", bool, what),
        "readiness": _required(data, "readiness", str, what),
        "display_name": _optional(data, "display_name", str),
        "spec_revision": _optional(data, "spec_revision", int),
        "provenance": (
            AgentProvenance.from_dict(provenance) if provenance is not None else None
        ),
        "open_operations": _strings(data.get("open_operations")),
        "addressability": _optional(data, "addressability", str),
        "runtime_mode_override": _optional(data, "runtime_mode_override", str),
        "roster_listing_superseded": data.get("roster_listing_superseded") is True,
    }


@dataclass(frozen=True)
class AgentSummary:
    """One agent as a list names it. Every agent of the mob is listed the
    same way, whoever asked for it and by whatever route it came to exist.

    ``spec_digest`` is what a change names as ``expected_spec_digest``.
    ``readiness`` says where its member stands (advisory; today ``dormant``,
    ``live``, ``broken``, ``preparation_pending``, ``retiring``,
    ``unseated``). ``open_operations`` are the ids of the operations open
    for it: its create while it waits for its host's preparation (until the
    settle), and each change of it that is held for a person's decision or
    approved and not yet carried out; empty when nothing is open. Read one
    with ``identities.operation(operation_id=...)``. ``addressability`` and
    ``runtime_mode_override`` read back what a create or an update set,
    each only when it is not the default: ``addressability`` is
    ``internal_only`` or ``None`` (the agent is addressable), and
    ``runtime_mode_override`` is ``None`` for an agent that runs as its
    profile says. ``roster_listing_superseded`` is ``True`` when the host's
    roster lists this name while the agent is served from its record (an
    adopted agent whose roster still lists it, for one): the roster's entry
    for the name is not applied, and a change of the agent is a change of
    its record. The gateway writes it only when it is so.
    ``presentation_group`` is the display-only group, or ``None`` if absent.
    """

    name: str
    profile: str
    spec_digest: str
    archived: bool
    readiness: str
    display_name: str | None = None
    spec_revision: int | None = None
    provenance: AgentProvenance | None = None
    open_operations: tuple[str, ...] = ()
    addressability: str | None = None
    runtime_mode_override: str | None = None
    roster_listing_superseded: bool = False
    # Keep the positional fields of the derived AgentRecord in their original slots.
    presentation_group: str | None = dataclasses.field(default=None, kw_only=True)

    @classmethod
    def from_dict(cls, raw: Any) -> AgentSummary:
        what = "an agent"
        return cls(**_summary_members(_object(raw, what), what))


@dataclass(frozen=True)
class AgentRecord(AgentSummary):
    """One agent in full: what a list says of it, and the rest of what a
    create or an update may set, under the names they set it by.
    ``model`` is the configured model ID. ``model_override`` is the ID
    selected explicitly, or ``None`` when the gateway omits it.
    ``presentation_group`` reads the display-only group independently of
    the legacy ``group`` label."""

    instructions: tuple[str, ...] = ()
    context: Any | None = None
    labels: Mapping[str, str] = dataclasses.field(default_factory=dict)
    peers: tuple[str, ...] = ()
    model: str | None = None
    model_override: str | None = None

    @property
    def display_group(self) -> str | None:
        """The trimmed legacy ``group`` label, or ``None`` if absent or blank."""
        group = self.labels.get(DISPLAY_GROUP_LABEL)
        if not isinstance(group, str):
            return None
        return group.strip(_OUTER_SPACE) or None

    @classmethod
    def from_dict(cls, raw: Any) -> AgentRecord:
        what = "an agent record"
        data = _object(raw, what)
        labels = data.get("labels")
        return cls(
            **_summary_members(data, what),
            instructions=_strings(data.get("instructions")),
            context=data.get("context"),
            labels=dict(labels) if isinstance(labels, dict) else {},
            peers=_strings(data.get("peers")),
            model=_optional(data, "model", str),
            model_override=_optional(data, "model_override", str),
        )


@dataclass(frozen=True)
class AgentPage:
    """A page of the mob's agents, in one stable order. ``next`` is the
    name to read the next page after (``list(after=page.next)``), which
    continues that order; ``None`` on the last page. Do not rely on the
    order being alphabetical."""

    agents: tuple[AgentSummary, ...] = ()
    next: str | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> AgentPage:
        data = _object(raw, "an agent page")
        agents = data.get("agents")
        if not isinstance(agents, list):
            raise ContractMismatchError("an agent page has no agents")
        return cls(
            agents=tuple(AgentSummary.from_dict(agent) for agent in agents),
            next=_optional(data, "next", str),
        )


@dataclass(frozen=True)
class DirectoryProfile:
    """One profile of the directory, with what the host's rules give a
    create of an agent of it.

    ``verdict`` is advisory (today ``allowed``; ``needs_decision``, with the
    ``lines`` the decision shows; ``not_allowed``).

    ``cause`` on a ``not_allowed`` entry explains the refusal for an
    unlisted name without authority labels. Advisory; today ``no_rule``
    (no rule covers that create, so the default denies it), ``rule_denies``
    (a rule denies it), ``approval_unavailable`` (the rules ask for a person for
    the create, by a rule that covers it or by the default where none does,
    and nobody can be named for this caller) and
    ``no_policy`` (the launch gives no identity policy, or a disabled one).
    ``None`` on every other entry, and from a gateway that does not send
    it. A gateway gives a profile's entry no ``reason``.

    ``model`` is the inherited model ID. ``model_choices`` lists explicit
    choices, not permission to create an agent. An absent list reads as ``None``.
    """

    profile: str
    verdict: str
    lines: tuple[str, ...] = ()
    reason: str | None = None
    model: str | None = None
    model_choices: tuple[str, ...] | None = None
    cause: str | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> DirectoryProfile:
        what = "a directory profile"
        data = _object(raw, what)
        choices = data.get("model_choices")
        return cls(
            profile=_required(data, "profile", str, what),
            verdict=_required(data, "verdict", str, what),
            lines=_strings(data.get("lines")),
            reason=_optional(data, "reason", str),
            model=_optional(data, "model", str),
            model_choices=_strings(choices) if isinstance(choices, list) else None,
            cause=_optional(data, "cause", str),
        )


@dataclass(frozen=True)
class DirectoryPeer:
    """One agent of the directory, with what the host's rules give listing
    it as a peer: ``verdict`` and ``lines`` as on a
    :class:`DirectoryProfile`, and the rule's ``reason`` on an entry that is
    ``not_allowed`` when the rule gives one. ``roster_listing_superseded``
    is as on an :class:`AgentSummary`."""

    name: str
    profile: str
    verdict: str
    display_name: str | None = None
    lines: tuple[str, ...] = ()
    reason: str | None = None
    roster_listing_superseded: bool = False

    @classmethod
    def from_dict(cls, raw: Any) -> DirectoryPeer:
        what = "a directory peer"
        data = _object(raw, what)
        return cls(
            name=_required(data, "name", str, what),
            profile=_required(data, "profile", str, what),
            verdict=_required(data, "verdict", str, what),
            display_name=_optional(data, "display_name", str),
            lines=_strings(data.get("lines")),
            reason=_optional(data, "reason", str),
            roster_listing_superseded=data.get("roster_listing_superseded") is True,
        )


@dataclass(frozen=True)
class DirectoryRequester:
    """Who the caller of a directory read is for the host's rules: what a
    rule's ``requester`` selects the caller by.

    ``kind`` is advisory (today ``agent``, ``host``, ``human``). ``surface``
    is the host's surface (``rpc`` for a host on the stdio gateway, which is
    what this SDK is; ``console`` for the Console); ``None`` for an agent
    and for a person. It names neither the agent nor the person.
    """

    kind: str
    surface: str | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> DirectoryRequester:
        what = "a directory requester"
        data = _object(raw, what)
        return cls(
            kind=_required(data, "kind", str, what),
            surface=_optional(data, "surface", str),
        )


@dataclass(frozen=True)
class AgentDirectoryPage:
    """A page of what the caller may name in a create or an update: the
    mob's profiles, and the agents it may list as peers. ``next`` is the
    name to read the next page after; ``None`` on the last page.

    ``requester`` is who the caller is for the host's rules
    (:class:`DirectoryRequester`); ``None`` from a gateway that does not
    send it. For ``no_rule``, the default denies a create by this caller
    with an unlisted name and no authority labels. A rule may still match
    this caller for a particular name."""

    profiles: tuple[DirectoryProfile, ...] = ()
    peers: tuple[DirectoryPeer, ...] = ()
    next: str | None = None
    requester: DirectoryRequester | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> AgentDirectoryPage:
        data = _object(raw, "a directory page")
        profiles = data.get("profiles")
        peers = data.get("peers")
        requester = data.get("requester")
        return cls(
            profiles=tuple(
                DirectoryProfile.from_dict(entry)
                for entry in (profiles if isinstance(profiles, list) else [])
            ),
            peers=tuple(
                DirectoryPeer.from_dict(entry)
                for entry in (peers if isinstance(peers, list) else [])
            ),
            next=_optional(data, "next", str),
            requester=(
                DirectoryRequester.from_dict(requester) if requester is not None else None
            ),
        )


@dataclass(frozen=True)
class IdentityChangePlan:
    """The plan of a change: the outcome and the rendering it would get.
    Nothing is held and nothing is written.

    ``outcome`` is what the host's rules give it (advisory; today ``allow``
    and ``require_approval``); a change they deny is refused, not planned.
    ``change`` is the change class whose rule decided (advisory).
    ``tools_outcome`` is on the plan of a change of a class that also
    changes or carries an agent's tools: what the host's rules for a change
    of tools gave by themselves (advisory, the vocabulary of ``outcome``);
    ``outcome`` is then the stricter of the two. It is ``None`` on a plan
    with no tools in it and on the plan of an update of tools alone, whose
    ``change`` is ``tools`` and whose ``outcome`` is that answer.
    ``approver_id`` is who decides, when the outcome names one.
    ``subject_digest`` is the digest of ``rendering``, the text a decider
    would be shown, whole: it is what a decision would bind. ``schedules``
    is on the plan of an archive, an unarchive and a removal: the schedules
    the change would take with it (:class:`SchedulesFollowed`), as they are
    when the plan is made; it is no part of the rendering.
    ``roster_listing_superseded`` is ``True`` when the host's roster lists
    the agent the change names while the agent is served from its record,
    so the change is of the record alone; the gateway writes it only when
    it is so.
    """

    outcome: str
    change: str
    timeout_ms: int
    request_digest: str
    subject_digest: str
    rendering: str
    approver_id: str | None = None
    schedules: SchedulesFollowed | None = None
    roster_listing_superseded: bool = False
    tools_outcome: str | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> IdentityChangePlan:
        what = "a change plan"
        data = _object(raw, what)
        return cls(
            outcome=_required(data, "outcome", str, what),
            change=_required(data, "change", str, what),
            timeout_ms=_required(data, "timeout_ms", int, what),
            request_digest=_required(data, "request_digest", str, what),
            subject_digest=_required(data, "subject_digest", str, what),
            rendering=_required(data, "rendering", str, what),
            approver_id=_optional(data, "approver_id", str),
            schedules=_schedules(data),
            roster_listing_superseded=data.get("roster_listing_superseded") is True,
            tools_outcome=_optional(data, "tools_outcome", str),
        )


@dataclass(frozen=True)
class IdentityWithdrawn:
    """A withdrawn change: its decision ended, and nothing was written."""

    operation_id: str
    decision_id: str

    @classmethod
    def from_dict(cls, raw: Any) -> IdentityWithdrawn:
        what = "a withdrawal"
        data = _object(raw, what)
        return cls(
            operation_id=_required(data, "operation_id", str, what),
            decision_id=_required(data, "decision_id", str, what),
        )


@dataclass(frozen=True)
class IdentityChangesHold:
    """Whether the mob's changes of agents are held now."""

    held: bool

    @classmethod
    def from_dict(cls, raw: Any) -> IdentityChangesHold:
        what = "a changes hold"
        return cls(held=_required(_object(raw, what), "held", bool, what))


# ---------------------------------------------------------------------------
# An agent's tools (``meta/identity/tools``)
# ---------------------------------------------------------------------------


def _tools_read_params(name: str | None, profile: str | None) -> dict[str, Any]:
    """The params of the tools read: the agent, a profile alone, or the
    agent as it would stand on a profile. At least one is named."""
    if name is None and profile is None:
        raise ValueError("name the agent, a profile, or both")
    params: dict[str, Any] = {}
    if name is not None:
        params["name"] = name
    if profile is not None:
        params["profile"] = profile
    return params


@dataclass(frozen=True)
class AgentToolChoice:
    """Whether one tool may be added to an agent, or handed back by it, by
    the caller that read the page.

    ``reason`` says why not, one of :data:`AGENT_TOOL_REASONS`. It is
    ``None`` where ``allowed`` is ``True``, and it may be ``None`` where
    ``allowed`` is ``False`` too: a tool the agent's record already holds,
    or whose family the record enables, is not added again and reads
    ``allowed`` ``False`` with no reason. A hand-back speaks for the
    caller's right at the read: it is allowed on every entry, also one the
    record holds nothing for, and the reasons a tool is not added
    (``tool_given_by_profile``, ``tool_family_has_no_table``,
    ``tool_grant_required``, ``tool_not_offered_by_host``) never sit on it.
    For current availability, check the entry's ``active`` and ``usable``
    on a page that names a live session.

    Where the caller may not change the agent's tools at all, both choices
    of every entry read that one reason, in place of any other.
    ``access_denied`` is the reason of every such case that has no token of
    its own: the caller's surface refuses it, the host's identity policy
    does not give it this change, or the agent is one its host configures.
    Which of them it is, and so what a person can do about it, is said by
    the page (:attr:`AgentToolsPage.change_refusal`, its ``kind``), not by
    the entry. The cases that have a token read it:
    ``no_access_configuration`` (the host lists no administrator),
    ``tool_choices_not_taken_by_this_build`` and
    ``tool_overrides_of_a_placed_agent``.

    A person adds a tool with the right to assign that tool (the action
    ``agent.tools.assign:<tool name>`` of the host's access rules) and
    ``agent.tool_grants.manage`` on the agent; handing a tool back takes
    ``agent.tool_grants.manage`` alone.

    The vocabulary is closed, and a gateway newer than this SDK may still
    send a token this SDK does not list: it is kept as its token and
    :attr:`known_reason` is false. Treat such an entry as not allowed for a
    reason you do not know.
    """

    allowed: bool
    reason: str | None = None

    @property
    def known_reason(self) -> bool:
        """Whether ``reason`` is one of :data:`AGENT_TOOL_REASONS`. ``False``
        where there is no reason."""
        return self.reason in AGENT_TOOL_REASONS

    @classmethod
    def from_dict(cls, raw: Any, what: str = "a tool choice") -> AgentToolChoice:
        data = _object(raw, what)
        return cls(
            allowed=_required(data, "allowed", bool, what),
            reason=_optional(data, "reason", str),
        )


@dataclass(frozen=True)
class AgentToolEntry:
    """One tool of a family, as the tools read lists it for an agent.

    ``name`` is the tool's name, what a stored choice names. ``title`` is
    what to show for it (today the tool's name) and ``description`` says
    what it does where the gateway gives one.
    ``profile`` says whether the agent's profile gives the tool (``on``,
    ``off``, ``not_known``). ``stored`` is ``add`` where the agent's record
    adds the tool beyond its profile and ``None`` where it stores nothing
    for it: no record takes a tool away. A tool the profile gives is never
    stored: an addition that only restates the profile is left out of the
    record, and the tool reads ``tool_given_by_profile``. ``add`` and
    ``hand_back`` say whether the caller may add the tool to the agent and
    hand it back (:class:`AgentToolChoice`). On a live read, ``active``
    reports whether the model can reach this tool and ``usable`` reports
    callability. Both are ``None`` without a live observation.
    """

    name: str
    title: str
    profile: str
    add: AgentToolChoice
    hand_back: AgentToolChoice
    description: str | None = None
    stored: str | None = None
    active: AgentToolActive | None = None
    usable: AgentToolUsable | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> AgentToolEntry:
        what = "a tool entry"
        data = _object(raw, what)
        active = data.get("active")
        usable = data.get("usable")
        return cls(
            name=_required(data, "name", str, what),
            title=_required(data, "title", str, what),
            profile=_required(data, "profile", str, what),
            add=AgentToolChoice.from_dict(data.get("add"), "a tool entry's add"),
            hand_back=AgentToolChoice.from_dict(
                data.get("hand_back"), "a tool entry's hand_back"
            ),
            description=_optional(data, "description", str),
            stored=_optional(data, "stored", str),
            active=AgentToolActive.from_dict(active) if active is not None else None,
            usable=AgentToolUsable.from_dict(usable) if usable is not None else None,
        )


@dataclass(frozen=True)
class AgentToolResolved:
    """What the agent's next build mounts of one family: ``state`` (``on``,
    ``off``, ``not_known``), and ``lock``, what holds whatever the switch
    says (``None`` when nothing does)."""

    state: str
    lock: str | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> AgentToolResolved:
        what = "a tool unit's resolved"
        data = _object(raw, what)
        return cls(
            state=_required(data, "state", str, what),
            lock=_optional(data, "lock", str),
        )


@dataclass(frozen=True)
class AgentToolActive:
    """Whether the member has a tool or family mounted.

    The ``state`` is ``on``, ``off`` or ``not_known``. A live observation
    names ``live`` as its source. A family can also report ``recorded``
    with the last build time in ``as_of_ms``, or ``none``.
    """

    state: str
    source: str
    as_of_ms: int | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> AgentToolActive:
        what = "a tool unit's active"
        data = _object(raw, what)
        return cls(
            state=_required(data, "state", str, what),
            source=_required(data, "source", str, what),
            as_of_ms=_optional(data, "as_of_ms", int),
        )


@dataclass(frozen=True)
class AgentToolUsable:
    """Whether a tool or family can be called now.

    The ``state`` is ``yes``, ``no`` or ``not_known``. The optional
    ``reason`` explains a restriction when known.
    """

    state: str
    reason: str | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> AgentToolUsable:
        what = "a tool unit's usable"
        data = _object(raw, what)
        return cls(
            state=_required(data, "state", str, what),
            reason=_optional(data, "reason", str),
        )


@dataclass(frozen=True)
class AgentToolSwitchable:
    """Which switches a change by the caller may store for one family as a
    whole, and why not where one is ``False``.

    ``enable`` is answered for the caller that read the page. A person the
    access rules of a Console give the agent's tools adds single tools
    alone, and reads ``enable`` ``False`` with the reason ``access_denied``
    on every unit whose enable the family offers; a unit whose enable was
    refused already keeps its own reason. Every other caller reads what the
    family offers, and whether that caller may change the agent's tools at
    all is the page's ``can_change``. ``disable`` is ``False`` for every
    caller: no record takes a family away."""

    enable: bool
    disable: bool
    reason: str | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> AgentToolSwitchable:
        what = "a tool unit's switchable"
        data = _object(raw, what)
        return cls(
            enable=_required(data, "enable", bool, what),
            disable=_required(data, "disable", bool, what),
            reason=_optional(data, "reason", str),
        )


@dataclass(frozen=True)
class AgentToolUnit:
    """One unit of an agent's tools: a tool family (``kind`` ``family``,
    ``id`` its name).

    ``preset`` is the profile's switch for the family (``on``, ``off``,
    ``not_known``). Four states are kept apart, four facts with four
    sources: ``override`` (what the agent's record stores for the family:
    ``inherit``, ``enable``, ``disable``; ``None`` on a read of a profile
    alone), ``resolved`` (what the next build mounts), ``active`` (what the
    member has mounted now) and ``usable`` (whether it can be called now),
    the last two ``None`` on a read of a profile alone. A family is on for
    an agent only where ``active.state`` is ``on`` from a ``live`` source
    and ``usable.state`` is ``yes``. ``grants`` are the grants the family
    comes with when it is mounted and ``tools`` the family's tools the
    member has mounted; each is empty when there is none.

    A ``resolved`` ``on`` says that the agent's next build mounts the
    family, not that it mounts all of it. Where the agent's record adds
    single tools of a family its profile has off, that build mounts the
    family for those tools alone: the unit reads ``preset`` ``off``,
    ``override`` ``inherit`` and ``resolved`` ``on``, and its entries say
    which tools (``stored`` ``add``). To tell the whole family from single
    tools of it, read the entries, or ``override``.

    ``entries`` lists every tool of the family once
    (:class:`AgentToolEntry`): what the agent's profile gives, what its
    record adds, and whether the caller may add the tool or hand it back.
    The state words and the locks are advisory: a word this SDK does not
    know is kept as the gateway sent it.
    """

    kind: str
    id: str
    preset: str
    resolved: AgentToolResolved
    switchable: AgentToolSwitchable
    override: str | None = None
    active: AgentToolActive | None = None
    usable: AgentToolUsable | None = None
    grants: tuple[str, ...] = ()
    tools: tuple[str, ...] = ()
    entries: tuple[AgentToolEntry, ...] = ()

    @classmethod
    def from_dict(cls, raw: Any) -> AgentToolUnit:
        what = "a tool unit"
        data = _object(raw, what)
        active = data.get("active")
        usable = data.get("usable")
        entries = data.get("entries")
        if not isinstance(entries, list):
            raise ContractMismatchError("a tool unit has no entries")
        return cls(
            kind=_required(data, "kind", str, what),
            id=_required(data, "id", str, what),
            preset=_required(data, "preset", str, what),
            resolved=AgentToolResolved.from_dict(data.get("resolved")),
            switchable=AgentToolSwitchable.from_dict(data.get("switchable")),
            override=_optional(data, "override", str),
            active=AgentToolActive.from_dict(active) if active is not None else None,
            usable=AgentToolUsable.from_dict(usable) if usable is not None else None,
            grants=_strings(data.get("grants")),
            tools=_strings(data.get("tools")),
            entries=tuple(AgentToolEntry.from_dict(entry) for entry in entries),
        )


@dataclass(frozen=True)
class AgentToolsChangeRefusal:
    """Why a change of the agent's tools by the caller would be refused,
    whatever it stores: the ``kind`` of the refusal such a change would get,
    the ``feature`` an ``unsupported`` one names, and the ``change`` class a
    ``change_denied`` one names.

    ``kind`` is where a page says why its entries read ``access_denied``.
    It is one of the gateway's refusal kinds, kept as sent. A refusal by
    the caller's surface reads ``access_denied`` (the caller holds no right
    to this change, or the host's rules are not enforced for it: an
    administrator can make the change), ``approval_unavailable`` (the
    host's rules would hold the change for a decision, and this caller can
    ask for none: a person a Console judges by right) or
    another kind of the surface's. ``change_denied`` says that the host's
    identity policy does not give the change, to any caller it judges, and
    ``owner_read_only`` that the agent is one its host configures: it is
    changed there. Of these only ``access_denied`` is ever an entry's
    reason."""

    kind: str
    feature: str | None = None
    change: str | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> AgentToolsChangeRefusal:
        what = "a tools change refusal"
        data = _object(raw, what)
        return cls(
            kind=_required(data, "kind", str, what),
            feature=_optional(data, "feature", str),
            change=_optional(data, "change", str),
        )


@dataclass(frozen=True)
class AgentToolsPage:
    """The tools of one agent, or of a profile alone: what the tools read
    answers.

    ``profile`` is the profile the units were read on. ``spec_digest`` and
    ``spec_revision`` are the agent's record's, the ones ``get`` answers and
    an update names as ``expected_spec_digest``; ``None`` on a read of a
    profile alone. ``session_id`` identifies the session that answered a
    live read. Its tools may differ from the saved revision.
    ``can_change`` says whether a change of the agent's tools
    by the caller would be judged on its content; where it is ``False``,
    ``change_refusal`` says how such a change would be refused.
    ``access_configured`` is ``False`` where nobody can add a tool until the
    host lists an administrator. ``removal`` says whether a tool can be
    taken away from what the agent's profile gives: ``not_supported``, the
    one value there is. ``units`` lists every tool family once
    (:class:`AgentToolUnit`), each with its tools as ``entries``.

    This SDK reads an agent's tools and sends no choice of them: an update
    never names the agent's stored tools, so it leaves them as they are.
    """

    profile: str
    can_change: bool
    access_configured: bool
    removal: str
    units: tuple[AgentToolUnit, ...] = ()
    spec_digest: str | None = None
    spec_revision: int | None = None
    change_refusal: AgentToolsChangeRefusal | None = None
    session_id: str | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> AgentToolsPage:
        what = "a tools page"
        data = _object(raw, what)
        units = data.get("units")
        if not isinstance(units, list):
            raise ContractMismatchError("a tools page has no units")
        refusal = data.get("change_refusal")
        return cls(
            profile=_required(data, "profile", str, what),
            can_change=_required(data, "can_change", bool, what),
            access_configured=_required(data, "access_configured", bool, what),
            removal=_required(data, "removal", str, what),
            units=tuple(AgentToolUnit.from_dict(unit) for unit in units),
            session_id=_optional(data, "session_id", str),
            spec_digest=_optional(data, "spec_digest", str),
            spec_revision=_optional(data, "spec_revision", int),
            change_refusal=(
                AgentToolsChangeRefusal.from_dict(refusal) if refusal is not None else None
            ),
        )


# ---------------------------------------------------------------------------
# The preview of the mob's next start (``meta/identity/launch_preview``)
# ---------------------------------------------------------------------------

#: What a start would do with an agent, in a word: a closed vocabulary
#: (:attr:`LaunchChange.kind`).
LAUNCH_CHANGE_KINDS: frozenset[str] = frozenset(
    {"create", "keep", "change_role", "refused", "unknown"}
)
#: Why a start would do it, a closed vocabulary (:attr:`LaunchChange.reason`):
#: the verdict the stored mob gives the agent's declaration, its refusal or
#: note of it, or the cause that kept it from deciding.
LAUNCH_CHANGE_REASONS: frozenset[str] = frozenset(
    {
        "kept",
        "seat_owed",
        "hosted_on_first_use",
        "await_held_creation",
        "preparation_pending",
        "runtime_mode_restamp",
        "role_migrate",
        "role_rotate",
        "role_migration_held",
        "lifecycle_in_flight",
        "name_held_by_worker",
        "host_adopted",
        "record_only",
        "duplicate_declaration",
        "name_removed",
        "name_unreadable",
        "owned_by_store",
        "first_boot_row_refused",
        "reserved_name",
        "undecided",
    }
)
#: Where an agent's session stands, in a word: a closed vocabulary
#: (:attr:`LaunchSession.state`).
LAUNCH_SESSION_STATES: frozenset[str] = frozenset(
    {"resumable", "fresh", "unrestorable", "unknown_until_launch"}
)
#: Why an agent's session stands there, a closed vocabulary
#: (:attr:`LaunchSession.reason`).
LAUNCH_SESSION_REASONS: frozenset[str] = frozenset(
    {
        "durable_copy_held",
        "session_never_built",
        "no_stored_session",
        "first_boot_fresh",
        "rotation",
        "durable_copy_missing",
        "member_broken",
        "no_local_session",
        "session_not_read",
        "not_decided",
    }
)


@dataclass(frozen=True)
class LaunchChange:
    """What a start would do with one agent.

    ``kind`` is the word (:data:`LAUNCH_CHANGE_KINDS`): ``create`` (the
    stored mob holds no life of the agent to continue), ``keep`` (it holds
    the agent under the role the roster names), ``change_role`` (it holds
    the agent under another role), ``refused`` (the start would refuse the
    agent) or ``unknown`` (it cannot be told before the start). ``reason``
    says why (:data:`LAUNCH_CHANGE_REASONS`) and ``detail`` says it as a
    sentence a person can read.
    """

    kind: str
    reason: str
    detail: str

    @classmethod
    def from_dict(cls, raw: Any) -> LaunchChange:
        what = "a previewed change"
        data = _object(raw, what)
        return cls(
            kind=_required(data, "kind", str, what),
            reason=_required(data, "reason", str, what),
            detail=_required(data, "detail", str, what),
        )


@dataclass(frozen=True)
class LaunchRole:
    """The role the stored mob holds an agent under (``stored``; ``None``
    where it records none or the record did not read) and the role the
    launch's roster names (``requested``)."""

    requested: str
    stored: str | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> LaunchRole:
        what = "a previewed role"
        data = _object(raw, what)
        return cls(
            requested=_required(data, "requested", str, what),
            stored=_optional(data, "stored", str),
        )


@dataclass(frozen=True)
class LaunchSession:
    """Where an agent's session stands.

    ``state`` is the word (:data:`LAUNCH_SESSION_STATES`): ``resumable``
    (a durable copy of the session the agent would continue on is held),
    ``fresh`` (the agent would start on a session with no history),
    ``unrestorable`` (the session the agent was on cannot be continued) or
    ``unknown_until_launch``. ``reason`` says why
    (:data:`LAUNCH_SESSION_REASONS`) and ``detail`` says it as a sentence.
    """

    state: str
    reason: str
    detail: str

    @classmethod
    def from_dict(cls, raw: Any) -> LaunchSession:
        what = "a previewed session"
        data = _object(raw, what)
        return cls(
            state=_required(data, "state", str, what),
            reason=_required(data, "reason", str, what),
            detail=_required(data, "detail", str, what),
        )


@dataclass(frozen=True)
class LaunchPreviewAgent:
    """One agent of a launch preview: its ``name``, what the start would do
    with it (``change``), its roles (``role``) and where its session stands
    (``session``)."""

    name: str
    change: LaunchChange
    role: LaunchRole
    session: LaunchSession

    @classmethod
    def from_dict(cls, raw: Any) -> LaunchPreviewAgent:
        what = "a previewed agent"
        data = _object(raw, what)
        return cls(
            name=_required(data, "name", str, what),
            change=LaunchChange.from_dict(data.get("change")),
            role=LaunchRole.from_dict(data.get("role")),
            session=LaunchSession.from_dict(data.get("session")),
        )


@dataclass(frozen=True)
class LaunchPreview:
    """What the next start of the mob would do with each agent the launch
    registered, read without starting anything.

    A preview promises nothing about a later start: that start decides again
    on the state it finds. It names the agents the launch's roster lists
    (and the ones served from their own records) and no other: a stored
    agent the roster no longer lists is not in it. ``identities`` is in
    name order. ``revision`` is the revision of the mob's stored definition
    the preview was read over; the Console answers it to an administrator
    only, so it is ``None`` for any other Console caller, and for a mob
    whose store holds no definition.
    """

    identities: tuple[LaunchPreviewAgent, ...] = ()
    revision: int | None = None

    @classmethod
    def from_dict(cls, raw: Any) -> LaunchPreview:
        data = _object(raw, "a launch preview")
        identities = data.get("identities")
        if not isinstance(identities, list):
            raise ContractMismatchError("a launch preview has no identities")
        return cls(
            identities=tuple(LaunchPreviewAgent.from_dict(agent) for agent in identities),
            revision=_optional(data, "revision", int),
        )
