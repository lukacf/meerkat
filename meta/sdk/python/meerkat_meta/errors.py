"""Typed error hierarchy for Meta SDK."""
from __future__ import annotations

import dataclasses
from typing import TYPE_CHECKING, Any, Mapping, Protocol

if TYPE_CHECKING:
    from ._transport import TransportTermination

# JSON-RPC error code returned by `meta/mob_events/{query,subscribe}` and
# the `/meta/mob_events/stream` SSE route when the caller's `after_seq`
# is past the current ledger frontier.
MOB_EVENTS_STALE_CURSOR_CODE: int = -32010
CAPABILITY_UNAVAILABLE_CODE: int = -32004
# `meta/query_events` refuses a cursor its event log cannot serve, instead of
# answering it short. ``data.kind`` says which way: rows the query could have
# selected were dropped after its ``after_seq``, or (with
# ``require_complete`` and no cursor) before the first row kept
# (``event_log_history_trimmed``); or ``after_seq`` is past the newest row,
# so the cursor is not of this log (``event_log_cursor_ahead``).
EVENT_LOG_CURSOR_REFUSED_CODE: int = -32063
EVENT_LOG_HISTORY_TRIMMED_KIND: str = "event_log_history_trimmed"
EVENT_LOG_CURSOR_AHEAD_KIND: str = "event_log_cursor_ahead"
# A send named the registered row its input was authored from
# (``expected_spec_digest``) and the identity's registered row is no longer
# that row. Checked before delivery: nothing was submitted.
REGISTERED_SPEC_CHANGED_CODE: int = -32006
MEMORY_BACKEND_UNAVAILABLE_CODE: int = -32012
CONSOLE_TIMELINE_REPLAY_UNAVAILABLE_CODE: int = -32013
# Fail-closed storage refusal at gateway startup (meta/init): file-name
# twins the storage layout refuses to pick between, a store that failed to
# open where the silent fallback used to be, or a state-root creation
# failure. The message carries the remediation (the storage doctor, or the
# explicit ephemeral declaration).
STORAGE_RESOLUTION_CODE: int = -32014
# A saved delivery scope no longer matches the identity's binding: nothing
# was submitted and nothing was retargeted (`meta/dispatch` with
# `expected_scope`).
STALE_DELIVERY_SCOPE_CODE: int = -32007
# An ordinary request sent before meta/init settled: the stdio gateway
# refuses it at once instead of queueing it behind startup (a provider
# callback awaiting it during init would wait on itself).
INIT_IN_PROGRESS_CODE: int = -32018
# Mob composition provenance refusal at gateway startup (meta/init): the
# persistent mob storage's recorded composition cannot be proven to match the
# launch. The error data carries the refusal's ``kind`` and, where it has
# them, the diverged ``fields``.
COMPOSITION_PROVENANCE_CODE: int = -32019
# meerkat's typed refusal for a member whose runtime registration must be
# reloaded before it accepts work (`meta/force_cancel_member`). The error
# data carries ``kind = MEMBER_RELOAD_REQUIRED_KIND`` and names the member
# and the repair, ``required_action = "reload_member_registration"``.
MEMBER_RELOAD_REQUIRED_CODE: int = -32029
MEMBER_RELOAD_REQUIRED_KIND: str = "mob_member_reload_required"
# ``meta/run_flow`` refused its ``role_targets`` (JSON-RPC invalid params,
# ``-32602``). The error data carries meerkat's typed refusal:
# ``{"kind": FLOW_ROLE_TARGETS_REFUSED_KIND, "flow_id", "refusal": {"kind", ...}}``.
FLOW_ROLE_TARGETS_REFUSED_KIND: str = "flow_role_targets_refused"
# ``meta/run_flow`` refused an ``idempotency_key`` already used with other
# activation params or another binding (``-32602``). The error data is
# ``{"kind": FLOW_RUN_IDEMPOTENCY_CONFLICT_KIND, "run_id", "flow_id"}``.
FLOW_RUN_IDEMPOTENCY_CONFLICT_KIND: str = "flow_run_idempotency_conflict"
# ``meta/prune_member_system_rows`` refused a row it names (JSON-RPC invalid
# params, ``-32602``); nothing was written. The error data is
# ``{"kind": SYSTEM_ROW_PRUNE_REFUSED_KIND, "index", "cause"}``.
SYSTEM_ROW_PRUNE_REFUSED_KIND: str = "system_row_prune_refused"
# The refusal causes, a closed vocabulary: a new cause is a breaking change.
SYSTEM_ROW_PRUNE_REFUSAL_CAUSES: frozenset[str] = frozenset(
    {
        "out_of_bounds",
        "duplicate_index",
        "not_a_system_row",
        "prompt_version_row",
        "instruction_activation_row",
        "operator_instruction_entry_row",
        "digest_mismatch",
        "before_operator_instruction_entry",
    }
)
# ``meta/prune_member_system_rows`` refused a stale ``expected_parent_revision``
# (JSON-RPC invalid params, ``-32602``); nothing was written. The error data is
# ``{"kind": TRANSCRIPT_REVISION_CONFLICT_KIND, "expected", "actual"}``.
TRANSCRIPT_REVISION_CONFLICT_KIND: str = "transcript_revision_conflict"
# ``meta/tool_grants/*`` refused a request (JSON-RPC invalid params,
# ``-32602``); nothing was granted or revoked. The error data is
# ``{"kind": TOOL_GRANT_REQUEST_REFUSED_KIND, "tool_grant_request_refusal": {"kind", ...}}``.
TOOL_GRANT_REQUEST_REFUSED_KIND: str = "tool_grant_request_refused"
# The grant request refusal kinds, a closed vocabulary: a new kind is a
# breaking change.
TOOL_GRANT_REQUEST_REFUSAL_KINDS: frozenset[str] = frozenset(
    {
        "subject_unknown",
        "target_not_gated",
        "server_not_installed",
        "no_live_grant",
        "invalid_wait",
        "invalid_window",
        "empty_target",
        "not_found",
        "invalid_decision_ref",
        "invalid_page_limit",
    }
)
# ``meta/gating/decide`` refused a request for an open question set or alert
# that is at fault in one field (JSON-RPC invalid params, ``-32602``);
# nothing was decided or recorded, and the same ``pending_id`` takes the
# corrected request. The error data is
# ``{"kind": DECISION_FIELD_INVALID_KIND, "field": {"name", ...}, "reason"}``.
DECISION_FIELD_INVALID_KIND: str = "decision_field_invalid"
# The fields such a refusal names, a closed vocabulary: a new field is a
# breaking change. ``answer`` is one entry of ``answers`` and carries the
# ``question_id`` it answers.
DECISION_FIELD_NAMES: frozenset[str] = frozenset(
    {
        "decision",
        "presented_digest",
        "answers",
        "answer",
        "approver_id",
        "reason",
    }
)
# The rules a named field breaks, a closed vocabulary: a new rule is a
# breaking change.
DECISION_FIELD_REASONS: frozenset[str] = frozenset(
    {
        "required",
        "malformed",
        "not_accepted",
        "no_answers",
        "unknown_question",
        "repeated_question",
        "unanswered_given",
        "unknown_choice",
        "free_text_not_allowed",
        "empty_free_text",
        "free_text_too_long",
    }
)
# ``meta/realm_mcp/*`` refused a request (JSON-RPC invalid params,
# ``-32602``); nothing was written. The error data is
# ``{"kind": REALM_MCP_REFUSED_KIND, "realm_mcp_refusal": {"kind", ...}}``.
REALM_MCP_REFUSED_KIND: str = "realm_mcp_refused"
# The realm MCP refusal kinds, a closed vocabulary: a new kind is a breaking
# change.
REALM_MCP_REFUSAL_KINDS: frozenset[str] = frozenset(
    {
        "no_document",
        "server_exists",
        "server_not_found",
        "generation_conflict",
        "invalid_server",
        "invalid_secret_update",
        "definition_changed",
        "still_current",
    }
)
# The realm's document or its credential owner could not be held now, or
# the launch's credential store did not open (``-32004``); nothing was
# written.
REALM_MCP_UNAVAILABLE_KIND: str = "realm_mcp_unavailable"
# A realm MCP write began and its result is not known (``-32603``).
REALM_MCP_OUTCOME_UNKNOWN_KIND: str = "realm_mcp_outcome_unknown"
# A command for a member host was sent and what the host did with it is not
# known; the mob's actor has stopped (``-32602``).
MOB_HOST_OUTCOME_UNCERTAIN_KIND: str = "mob_host_command_outcome_uncertain"
# The refusal kinds, a closed vocabulary: a new kind is a breaking change.
FLOW_ROLE_TARGET_REFUSAL_KINDS: frozenset[str] = frozenset(
    {
        "role_not_in_flow",
        "role_unbound",
        "quorum_exceeds_bound_set",
        "not_a_member",
        "role_mismatch",
        "not_active",
    }
)
# WorkGraph service not configured on the runtime.
WORKGRAPH_UNAVAILABLE_CODE: int = -32041
# WorkGraph CAS/revision conflict on a mutation (stale `expected_revision`).
WORKGRAPH_CONFLICT_CODE: int = -32042
# Identity lifecycle refusals. Core's mob machine and journal hold an
# identity's session and generation; these codes carry Core's typed answers.
# The identity's durable session cannot be resumed: Core reports it archived
# and not revivable, or its durable authority contradictory. Final; nothing
# was spawned.
IDENTITY_UNRESUMABLE_CODE: int = -32051
# Core's member history, or the session resume, could not be read right now.
# Retryable; nothing was spawned.
IDENTITY_HISTORY_UNAVAILABLE_CODE: int = -32052
# The identity is managed by a host intent declaration in Core, so Meta's
# lifecycle verbs refuse it.
IDENTITY_HOST_ADOPTED_CODE: int = -32053
# Mob announcements (``meta/mob_announcements/*``). Every refusal's data
# carries ``kind``; an unknown kind keeps its family's class.
# Mob announcements are not enabled on this gateway.
MOB_ANNOUNCEMENTS_UNAVAILABLE_CODE: int = -32044
# A conflicting or stale request: other content under a source key, a stale
# revision or cursor version, a reused operation id, a batch that moved.
ANNOUNCEMENT_CONFLICT_CODE: int = -32045
# A requested start frontier lies before what a mob retains or beyond its head.
ANNOUNCEMENT_FRONTIER_CODE: int = -32046
# A typed refusal (``kind`` names it).
ANNOUNCEMENT_REFUSED_CODE: int = -32047
# The named subscription, delivery, source or mob does not exist here.
ANNOUNCEMENT_NOT_FOUND_CODE: int = -32048
# The long-term agent family (``meta/identity/*``) refused a request; nothing
# of it was written. Every refusal of the family rides this one code, and the
# error data is the typed refusal: ``{"kind", "field"?, "retryable",
# "detail", ...the kind's own members}``. Params the gateway cannot read are
# this error too, with kind ``invalid_request``, never JSON-RPC invalid
# params: problem ``malformed`` for an unknown member or a wrong type,
# ``empty`` for a change without its ``request_id``. One refusal
# is not the family's: a candidate launch refuses every writer before the
# family is reached, with the gateway-wide ``-32047`` and data ``kind``
# ``candidate_launch``.
IDENTITY_REFUSED_CODE: int = -32058
# The identity refusal kinds, a closed vocabulary: a new kind is a breaking
# change. It is the gateway's own list (``IdentityRefusalKind``), and the SDK
# suite fails when the two differ.
IDENTITY_REFUSAL_KINDS: frozenset[str] = frozenset(
    {
        # Profile.
        "profile_unknown",
        "profile_not_allowed",
        "privileged_field",
        "grant_revoked",
        # Request data.
        "reserved_key",
        "authority_field_needs_approval",
        "authority_field_invalid",
        "text_too_large",
        "consequences_unavailable",
        "invalid_request",
        # Name.
        "invalid_name",
        "name_taken",
        # Peers.
        "peer_not_allowed",
        "peer_unknown",
        # Policy.
        "batch_too_large",
        "validation_refused",
        "change_denied",
        "unsupported",
        # Agents and operations.
        "identity_unknown",
        "self_change_refused",
        "private_requester",
        "stale_spec",
        "operation_reused",
        "owner_read_only",
        "not_adoptable",
        "not_archived",
        "owns_mobs",
        "declared_apply_open",
        "admission_unsettled",
        "predecessor_mismatch",
        "import_refused",
        "purge_refused",
        "preparation_not_pending",
        "preparation_mismatch",
        "construction_open",
        "stale_attempt",
        "not_constructed",
        "construction_required",
        "activation_pending",
        # Decisions.
        "approval_unavailable",
        "decision_open",
        "subject_widened",
        "decision_closed",
        "decision_not_found",
        # Decide side.
        "evidence_required",
        "subject_changed",
        "presentation_incomplete",
        "requester_cannot_decide",
        "approver_not_eligible",
        "decided_before_presentation",
        # Admission.
        "changes_held",
        "host_preparation_pending",
        "candidate_launch",
        "identity_member",
        "storage_unsupported",
        "mob_not_running",
        "purged",
        "construction_refused",
    }
)
# A hosting call (``meta/mobs/*``) refused a request of its own; nothing of
# it was done. The error data is the typed refusal: ``{"kind", "mob_id",
# "retryable", "detail"}``.
MOB_HOSTING_REFUSED_CODE: int = -32059
# The hosting refusal kinds, a closed vocabulary: a new kind is a breaking
# change. ``mob_exists``: a create under an id a mob of this host has,
# loaded or not. ``invalid_mob_id``: a create whose definition names an id no
# mob of this host can have. ``default_mob``: a destroy, a redefinition, a
# stop or a resume of the mob the launch names. ``mob_not_stopped``: a
# redefinition of a mob that is not stopped (a definition is changed on a
# stopped mob). ``mob_busy``: a redefinition of a stopped mob that does not
# close for the change; the one kind with ``retryable`` true, and its detail
# ends with ``held: `` and one closed word for each thing held (``work``,
# ``roster``, ``owner``), or the word ``unanswered``.
MOB_HOSTING_REFUSAL_KINDS: frozenset[str] = frozenset(
    {"mob_exists", "invalid_mob_id", "default_mob", "mob_not_stopped", "mob_busy"}
)
# An exchange call (``meta/workgraph/exchanges/*``) was refused or failed.
# The error data is ``{"kind", "detail", ...the kind's own members}``.
WORK_ORDER_EXCHANGE_REFUSED_CODE: int = -32060
# The kinds of an exchange error this SDK knows. Every kind but
# ``exchange_outcome_not_known`` says that nothing changed.
# ``exchange_apply_refused``: the apply was refused (``refusal`` says why).
# ``exchange_declaration_invalid``: the declaration's text does not read.
# ``exchange_declaration_unreadable``: the stored declaration cannot be read
# by this release, and nothing is applied over it.
# ``exchange_candidate_launch``: a candidate launch applies nothing.
# ``exchange_records_keep_nothing``: the host's records would not keep a
# declaration applied at run time; declare it at launch.
# ``exchange_not_recorded``: the declaration could not be recorded; nothing
# changed, and the gateway makes no apply of it by itself. An apply the
# gateway still owes for an earlier declaration stays owed.
# ``exchange_outcome_not_known``: the record was written with an outcome
# that is not known; the rows in ``pending`` answer unknown until a
# declaration is applied again. Where an apply's record write, or the swap
# after it, ended so, the gateway makes that apply again by
# itself, one attempt each pass; it stays owed until an attempt answers or
# is refused for what the declaration is, or until an operator's apply
# answers or ends with no known outcome itself (which takes its place).
# An operator's apply that is refused, or that answers that nothing was
# recorded, leaves it owed. The kind is also answered where the apply
# ended by a fault before anything was marked: nothing is owed then, and
# the declaration is applied again by the caller.
# ``exchange_seats_not_known``: the apply could not read the seat of a
# member the declaration names, or of a member of a mob whose every member
# a row lets offer (``mob`` and ``member`` say which), or the gateway could
# not read a mob's set at that moment (``mob`` alone); nobody was marked,
# and the same declaration can be applied again.
WORK_ORDER_EXCHANGE_ERROR_KINDS: frozenset[str] = frozenset(
    {
        "exchange_apply_refused",
        "exchange_declaration_invalid",
        "exchange_declaration_unreadable",
        "exchange_candidate_launch",
        "exchange_records_keep_nothing",
        "exchange_not_recorded",
        "exchange_outcome_not_known",
        "exchange_seats_not_known",
    }
)
# Why an apply was refused (``refusal`` of ``exchange_apply_refused``):
# the declaration's revision is lower than the applied one, it has the
# applied revision and other content, it puts a new row in force while
# too many withdrawn rows would stand after it, or it holds a row whose
# other mob is another gateway's, which the gateway does not serve
# (``route_not_served``).
WORK_ORDER_EXCHANGE_APPLY_REFUSALS: frozenset[str] = frozenset(
    {"older_revision", "other_content", "too_many_withdrawn", "route_not_served"}
)
# An order call (``meta/workgraph/orders/*``) was refused by Core's order
# service; nothing of it was written. One number for every refusal: the
# error data is ``{"kind", ...the refusal's own fields}`` and ``kind`` is
# Core's refusal code.
WORK_ORDER_REFUSED_CODE: int = -32061
# Core's refusal codes, as this SDK knows them. The list is Core's and may
# gain codes: a code this SDK does not list is still the refusal, with its
# token in ``kind`` and ``known_kind`` false.
WORK_ORDER_REFUSAL_KINDS: frozenset[str] = frozenset(
    {
        "actor_required",
        "not_intended_acceptor",
        "not_offerer",
        "not_holder",
        "stale_order_version",
        "order_state_mismatch",
        "offer_expired",
        "item_revision_moved",
        "old_owner_mismatch",
        "old_owner_lease_expired",
        "item_not_transferable",
        "acceptor_not_seated",
        "parent_not_held",
        "order_pending",
        "order_held",
        "order_close_required",
        "evidence_required",
        "evidence_unknown",
        "attention_target_occupied",
        "authority_not_live",
        "authority_fence_unsupported",
        "protocol_unsupported",
        "custody_stays_local",
        "counterpart_decides",
        "order_not_found",
        "operation_not_served",
        "authority_not_installed",
        "authority_not_known",
    }
)
# A wake Core holds until an operator acts rides JSON-RPC's internal-error
# code with structured data; the data ``kind`` names the hold.
IDENTITY_WAKE_HELD_KINDS: frozenset[str] = frozenset(
    {
        "mob_member_session_repair_required",
        "mob_member_session_resume_held",
        "identity_role_migration_refused",
    }
)


class MetaError(Exception):
    """Base exception for all Meta SDK errors."""


#: The kind of :class:`DecideInsideToolCallbackError`.
DECIDE_INSIDE_TOOL_CALLBACK_KIND = "decide_inside_tool_callback"


class DecideInsideToolCallbackError(MetaError):
    """A durable decision's decide was called while this SDK serves a host
    tool callback.

    An agent's tool call must never become the operator's (or an attested
    person's) decision, so ``decisions_decide`` refuses before anything is
    sent. Decide from the host's own code, outside the tool's handler.
    """

    kind = DECIDE_INSIDE_TOOL_CALLBACK_KIND

    def __init__(self) -> None:
        super().__init__(
            "meta/decisions/decide is refused inside a host tool callback: an "
            "agent's tool call never decides a durable decision"
        )


class TransportError(MetaError):
    """Raised when the transport layer fails (subprocess died, connection refused, etc.)."""


class TransportReaderFailedError(TransportError):
    """The transport's reader stopped, so no response can arrive any more.

    Raised to every request still waiting when the gateway closes its stdout
    or the reader thread fails, and to every later request on the same
    gateway process. ``reason`` names what ended the reader. A request that
    was written before the reader stopped may still have been executed by
    the gateway.
    """

    def __init__(self, reason: str):
        self.reason = reason
        super().__init__(f"transport reader stopped: {reason}")


class GatewayChildEndedError(TransportReaderFailedError):
    """The transport's gateway child can no longer take requests.

    Raised to every request admitted after the child's lifetime ended, and
    never answered by starting a replacement: a request does not start an
    uninitialized gateway. Call ``start()`` (or ``shutdown()`` then
    ``connect()`` on a runtime) to replace it deliberately.

    ``reason`` is the first cause recorded for this child (its stdout closed,
    its reader failed, it was replaced, or the transport was stopped); a later
    stop does not relabel it. ``exit_code`` is the process exit status when
    the exit was observed and ``None`` when it was not: a failed channel does
    not prove that the process exited or was reaped. ``stop_requested`` says
    whether the caller has asked the transport to stop. As with any reader
    failure, a request written before the end may still have been executed.
    """

    def __init__(
        self,
        reason: str,
        *,
        exit_code: int | None = None,
        stop_requested: bool = False,
    ):
        super().__init__(reason)
        self.exit_code = exit_code
        self.stop_requested = stop_requested


class GatewayCleanup(Protocol):
    """The cleanup of a runtime's gateway transport, reached through that runtime.

    ``shutdown()`` joins its stop while it runs or retries a failed one
    (bounded per call), and ``last_termination`` reads what the last stop
    observed. A failed startup hands it over as
    ``GatewayStartupCleanupError.cleanup``, or, for a cancelled or interrupted
    startup, as the ``gateway_cleanup`` attribute of the exception that
    propagates; the stop may still be running then (see
    ``MetaRuntime.connect()``).
    """

    async def shutdown(self) -> None: ...

    @property
    def last_termination(self) -> TransportTermination | None: ...


class GatewayStartupCleanupError(TransportError):
    """A runtime's startup failed and the stop of the gateway transport it
    made then failed, so the runtime keeps that transport until a stop
    succeeds.

    The failure is not proof that the gateway process still runs: a process
    can exit while its transport's own cleanup fails, and
    ``cleanup.last_termination`` tells what the stop observed.
    ``startup_error`` (also the ``__cause__``) is the startup failure exactly
    as it is raised when the stop succeeds; ``cleanup_error`` is the stop's
    failure exactly as raised, an exception group included. ``cleanup``
    reaches the same runtime even when ``MetaBuilder.build()`` returned none;
    its ``shutdown()`` retries that stop. A startup failure whose stop
    succeeded raises its own exception unchanged. A cancelled or interrupted
    startup is never wrapped: while its stop has not succeeded, the exception
    that propagates carries the same cleanup as ``gateway_cleanup`` (see
    ``MetaRuntime.connect()``).
    """

    def __init__(
        self,
        startup_error: BaseException,
        cleanup_error: BaseException,
        cleanup: GatewayCleanup,
    ):
        self.startup_error = startup_error
        self.cleanup_error = cleanup_error
        self.cleanup = cleanup
        # A fixed message but for the startup failure's type name:
        # formatting either failure can itself raise (a failing ``__str__``)
        # and would lose the cleanup this error carries.
        super().__init__(
            f"gateway startup failed ({_type_name(startup_error)}) and the stop "
            "of its gateway transport failed (see startup_error and cleanup_error)"
        )


def _type_name(failure: BaseException) -> str:
    """The name of ``failure``'s class, read without formatting ``failure``."""
    try:
        name = type(failure).__name__
    except Exception:
        return "an unnamed type"
    # A plain string only: a string subclass can format itself as it likes.
    return name if type(name) is str else "an unnamed type"


class GatewayChildPendingError(TransportError):
    """A stop of an adopted gateway child did not observe the child's exit.

    Raised by ``AdoptedGatewayTransport.stop()`` (and so by
    ``MetaRuntime.shutdown()``) when the host's ``wait_process`` reported the
    exit still pending for the whole bounded wait, or failed other than with a
    timeout (then it is the ``__cause__``). The host's retirement was
    requested; the transport keeps the child's observation, and a later
    ``stop()`` observes it again without requesting the retirement twice.
    ``child_exit`` is the transport's record, with ``state == "pending"``. It
    says nothing about the host's own cleanup, which the SDK never awaits.
    """

    def __init__(self, child_exit: Any):
        self.child_exit = child_exit
        super().__init__(
            "the adopted gateway child's exit is still pending after the bounded "
            "wait; the host's retirement was requested"
        )


class GatewayTransportConflictError(MetaError, ValueError):
    """A host gateway transport cannot be used for this start.

    Raised before anything is handed over, so the host keeps the child and
    its pipes untouched: two host transports were configured (one given to
    ``MetaRuntime(config, transport)`` and one through
    ``MetaBuilder.gateway_transport()``), or the host transport was already
    started, stopped or handed its child (an adopted gateway transport takes
    its child once and never starts, reconnects to or replays another).
    """


class InitOutcomeUnknownError(MetaError):
    """The SDK stopped waiting for ``meta/init`` before it settled.

    Raised when the init request was written but no settlement arrived: the
    acceptance was lost, the reader failed, the gateway exited, or the
    caller's init deadline ran out. The gateway may have changed native state
    (owner publication, identities, schedules) before it stopped, so this
    is never reported as a refusal and never retried automatically.
    ``init_id`` correlates with the gateway's progress notifications;
    ``last_phase`` is the last ``meta/init_progress`` phase seen (``None``
    when none arrived); ``reason`` names what ended the wait.
    """

    def __init__(self, init_id: str, last_phase: str | None, reason: str):
        self.init_id = init_id
        self.last_phase = last_phase
        self.reason = reason
        phase = last_phase or "none"
        super().__init__(
            f"meta/init outcome unknown (init_id={init_id}, last phase: {phase}): "
            f"{reason}; native state may have changed"
        )


class RpcError(MetaError):
    """Raised when a JSON-RPC call returns an error response."""

    def __init__(
        self,
        code: int,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(message)
        self.code = code
        self.request_id = request_id
        self.method = method
        self.data = data


class MobEventsStaleError(RpcError):
    """Raised when the caller passes an ``after_seq`` past the current ledger frontier.

    The server's structured ``data`` payload carries ``after_cursor`` and
    ``latest_cursor``. Use ``latest_cursor`` to rewind and resume.
    """

    def __init__(
        self,
        message: str,
        *,
        after_cursor: int,
        latest_cursor: int,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            MOB_EVENTS_STALE_CURSOR_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.after_cursor = after_cursor
        self.latest_cursor = latest_cursor

    @classmethod
    def from_rpc_error(cls, err: RpcError) -> MobEventsStaleError:
        """Reify a generic ``RpcError`` with code ``-32010`` into the typed form.

        Reads ``after_cursor`` / ``latest_cursor`` from ``err.data`` (the
        JSON-RPC ``error.data`` payload). Missing fields fall back to ``0``.
        """
        payload = err.data if isinstance(err.data, dict) else {}
        return cls(
            str(err),
            after_cursor=int(payload.get("after_cursor", 0)),
            latest_cursor=int(payload.get("latest_cursor", 0)),
            request_id=err.request_id,
            method=err.method,
            data=err.data,
        )


class EventLogCursorRefusedError(RpcError):
    """Raised by ``query_events`` when the event log refuses the query's
    cursor instead of answering it short (``-32063``).

    One of its two subclasses is raised:
    :class:`EventLogHistoryTrimmedError` when rows are missing, and
    :class:`EventLogCursorAheadError` when the cursor is not of this log.
    Catch this class to handle both the same way: pass
    ``resume_after_seq`` as the next query's ``after_seq``.

    ``after_seq`` is the query's cursor (0 for a query that had none),
    ``earliest_retained_seq`` and ``latest_seq`` are the oldest and the
    newest row the log holds (0 when it holds none), and
    ``resume_after_seq`` is the cursor the gateway names to read on with:
    one below the oldest row the log holds, so the next query starts at
    that row, or ``None`` when the log holds no row, which means: send no
    ``after_seq``. A query with it is not refused again unless further rows
    were dropped meanwhile.
    """

    def __init__(
        self,
        message: str,
        *,
        after_seq: int,
        earliest_retained_seq: int,
        latest_seq: int,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            EVENT_LOG_CURSOR_REFUSED_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.after_seq = after_seq
        self.earliest_retained_seq = earliest_retained_seq
        self.latest_seq = latest_seq
        # What the gateway names in ``data.resume_after_seq``; without the
        # key, what it would name.
        self.resume_after_seq: int | None = (
            earliest_retained_seq - 1 if earliest_retained_seq > 0 else None
        )

    @classmethod
    def from_rpc_error(cls, err: RpcError) -> EventLogCursorRefusedError | None:
        """Reify a ``-32063`` :class:`RpcError` into the typed form its
        ``data.kind`` names. A kind this SDK does not list returns ``None``:
        the error stays the plain :class:`RpcError`.
        """
        payload = err.data if isinstance(err.data, dict) else {}
        kinds: dict[Any, type[EventLogCursorRefusedError]] = {
            EVENT_LOG_HISTORY_TRIMMED_KIND: EventLogHistoryTrimmedError,
            EVENT_LOG_CURSOR_AHEAD_KIND: EventLogCursorAheadError,
        }
        typed = kinds.get(payload.get("kind"))
        if typed is None:
            return None

        def is_seq(value: Any) -> bool:
            return isinstance(value, int) and not isinstance(value, bool) and value >= 0

        def seq(key: str) -> int:
            value = payload.get(key, 0)
            return value if is_seq(value) else 0

        refused = typed(
            str(err),
            after_seq=seq("after_seq"),
            earliest_retained_seq=seq("earliest_retained_seq"),
            latest_seq=seq("latest_seq"),
            request_id=err.request_id,
            method=err.method,
            data=err.data,
        )
        if "resume_after_seq" in payload:
            named = payload["resume_after_seq"]
            if named is None or is_seq(named):
                refused.resume_after_seq = named
        return refused


class EventLogHistoryTrimmedError(EventLogCursorRefusedError):
    """Rows the query could have selected are no longer kept.

    The event log keeps its newest rows within its limits. A reader whose
    ``after_seq`` lies before a dropped row of its selection has lost rows,
    and is told so here. So is a query sent with ``require_complete=True``
    and no cursor when rows of its selection were dropped (``after_seq`` is
    then 0). ``resume_after_seq`` is one below the oldest row kept: a query
    with it reads on from that row.
    """


class EventLogCursorAheadError(EventLogCursorRefusedError):
    """The query's ``after_seq`` is past the newest row of the event log.

    The cursor is not of this log: it was kept from a gateway process that
    has since stopped, for one, and the rows that process logged after it
    are gone. ``resume_after_seq`` reads every row this log holds: one
    below its oldest row, or ``None`` (send no ``after_seq``) while it
    holds no row.
    """


class CapabilityUnavailableError(RpcError):
    """Raised when a requested capability is not available on the runtime."""

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            CAPABILITY_UNAVAILABLE_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )


class RegisteredSpecChangedError(RpcError):
    """Raised when a send's ``expected_spec_digest`` no longer names the
    identity's registered row.

    The gateway checks the registered row under the identity's lifecycle
    lock before delivery, so nothing was submitted. Read the current row with
    :meth:`MetaRuntime.registered_spec`, re-check the selection, and author
    the input again.
    """

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            REGISTERED_SPEC_CHANGED_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )


class StaleScopeError(RpcError):
    """Raised when a scoped dispatch's saved delivery scope no longer matches.

    Nothing was submitted and the delivery was not retargeted to the
    identity's current binding. ``mismatch`` names the atom that moved:
    ``runtime_id``, ``generation``, ``lease_fencing_token``, ``member`` or
    ``member_binding`` (the member's session, incarnation or fence, or the
    mob's incarnation). An earlier attempt under the same scope is recovered
    with ``recover_delivery``, never by redispatching to a fresh scope.
    """

    def __init__(
        self,
        message: str,
        *,
        mismatch: str | None = None,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            STALE_DELIVERY_SCOPE_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.mismatch = mismatch


class MemoryBackendUnavailableError(RpcError):
    """Raised when the configured memory backend cannot serve a request."""

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            MEMORY_BACKEND_UNAVAILABLE_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )


class ConsoleTimelineReplayUnavailableError(RpcError):
    """Raised when a console timeline cursor cannot be replayed."""

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            CONSOLE_TIMELINE_REPLAY_UNAVAILABLE_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )


class StorageResolutionError(RpcError):
    """The gateway's storage cannot serve this call.

    At start the refusals are deliberate (storage-unification fail-closed
    posture): file-name twins (e.g. ``sessions.sqlite3`` beside
    ``sessions.db``) the layout will not pick between, a
    session/runtime/blob/metadata/console store that failed to open where
    older gateways silently fell back to in-memory, or an uncreatable state
    root. The message names the remediation: run the storage doctor
    (``meta/storage/doctor``) for twins, fix the database file, or declare
    the ephemeral choice explicitly (e.g. ``runtime_store.memory()``).

    After ``storage-migrate-native``, the gateway's first boot carries out
    the migration's first-boot manifest, and ``kind`` names its refusals:

    - ``"first_boot_manifest_unreadable"``: the manifest at ``path`` cannot
      be read, so no identity wakes;
    - ``"first_boot_row_refused"``: Core contradicts the manifest row for
      ``identity`` (``row_kind``, ``manifest_session`` and
      ``core_session`` say how), so that identity's wakes and sends are
      refused;
    - ``"first_boot_row_pending"``: ``operation`` (``"reset"``,
      ``"delete_identity"`` or a delivery verb) waits until the row for
      ``identity`` is carried out. ``waiting_for`` says what it waits for,
      and ``remedy`` what to do: ``"add_to_roster"`` (no roster lists the
      identity) or ``"wake_identity"`` (the roster lists it and its row waits
      to be carried out). Retryable.

    A send, a dispatch or a member mutation by a name the gateway has not
    registered whose record Core cannot read (written by a newer release, or
    contradicted by the mob's journal) is refused for good with
    ``kind`` ``"identity_name_unreadable"``, the name in ``identity`` and
    ``remedy`` ``"repair_or_upgrade"``: repair the mob's store, or run a
    release that reads the record.

    ``retryable`` is ``True`` only when the gateway says so. The other
    fields are ``None`` when the gateway did not send them; the full
    refusal stays available as ``data``.
    """

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            STORAGE_RESOLUTION_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.kind = _data_str(data, "kind")
        self.identity = _data_str(data, "identity")
        self.row_kind = _data_str(data, "row_kind")
        self.manifest_session = _data_str(data, "manifest_session")
        self.core_session = _data_str(data, "core_session")
        self.operation = _data_str(data, "operation")
        self.path = _data_str(data, "path")
        self.waiting_for = _data_str(data, "waiting_for")
        self.remedy = _data_str(data, "remedy")
        self.retryable = isinstance(data, dict) and data.get("retryable") is True


class InitInProgressError(RpcError):
    """An ordinary request reached the gateway before ``meta/init`` settled.

    The gateway serves ordinary requests only after init settles and refuses
    earlier ones at once. A startup provider callback (roster, topology,
    session builder, customizer) must not issue ordinary runtime RPCs on the
    runtime that is starting.
    """

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            INIT_IN_PROGRESS_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )


class CompositionProvenanceError(RpcError):
    """Raised when the gateway refuses to start over the mob's composition provenance.

    A persistent mob storage records the composition it was created for, and
    a launch whose composition cannot be proven to match it is refused before
    the mob actuates. The message names the remedy. ``kind`` names the
    refusal:

    - ``"divergent"``: the supplied definition differs from the one recorded
      for the storage (revert the change, or move the stored definition with
      ``MetaBuilder.declare_spec_update(expected_revision=...)``);
    - ``"candidate_divergent"``: a candidate launch supplied a definition that
      differs from the stored one it would boot. Only a gateway launched with
      ``runtime_options.mob_composition.authority = "candidate"`` raises it,
      which this builder never sends; the gateway option
      ``runtime_options.mob_composition.candidate_definition = "stored"``
      acknowledges the stored definition;
    - ``"created_by_rehearsal"``: the storage was created by a launch that did
      not speak for the durable composition;
    - ``"unreadable"``, ``"malformed"``, ``"unsupported_version"`` or
      ``"not_recorded"``: the provenance record beside the storage is
      unusable, or could not be written;
    - ``"missing"``: no provenance record beside non-empty storage. The
      gateway does not raise it today (an authoritative launch adopts and
      records the definition instead); library callers can see it;
    - ``"unproven_storage"``: non-empty storage with nothing declared about it.

    ``kind`` is ``None`` when the gateway sent no refusal data, and may be a
    kind newer than this list. ``fields`` lists the diverged definition fields
    as dotted paths (``profiles.lead.tools.deny``); it is empty unless the
    kind is ``divergent`` or ``candidate_divergent``. The full refusal stays
    available as ``data``.
    """

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            COMPOSITION_PROVENANCE_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        refusal = data if isinstance(data, dict) else {}
        kind = refusal.get("kind")
        self.kind: str | None = kind if isinstance(kind, str) else None
        fields = refusal.get("fields")
        self.fields: list[str] = (
            [field for field in fields if isinstance(field, str)]
            if isinstance(fields, list)
            else []
        )


class MemberReloadRequiredError(RpcError):
    """Raised when a member needs a runtime reload before it accepts work.

    ``meta/force_cancel_member`` answers meerkat's typed refusal (code
    ``-32029``, data ``kind`` ``"mob_member_reload_required"``) for a member
    whose runtime registration cannot serve work. Both must match; any other
    ``-32029`` answer stays a plain :class:`RpcError`.
    ``member_id`` and ``reason`` come from the refusal's data, and
    ``required_action`` names meerkat's repair,
    ``"reload_member_registration"``. Each is ``None`` when the gateway sent
    no such field; the full refusal stays available as ``data``.
    """

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            MEMBER_RELOAD_REQUIRED_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        refusal = data if isinstance(data, dict) else {}
        member_id = refusal.get("member_id")
        self.member_id: str | None = member_id if isinstance(member_id, str) else None
        reason = refusal.get("reason")
        self.reason: str | None = reason if isinstance(reason, str) else None
        required_action = refusal.get("required_action")
        self.required_action: str | None = (
            required_action if isinstance(required_action, str) else None
        )


class FlowRoleTargetsRefusedError(RpcError):
    """Raised when ``meta/run_flow`` refused its ``role_targets``; no run started.

    The gateway answers invalid params (``-32602``) with data ``kind``
    ``"flow_role_targets_refused"``; both must match, and any other
    ``-32602`` answer stays a plain :class:`RpcError`. ``flow_id`` names the
    flow, and ``refusal`` is meerkat's typed refusal: its ``kind`` is one of
    :data:`FLOW_ROLE_TARGET_REFUSAL_KINDS` (``role_not_in_flow``,
    ``role_unbound``, ``quorum_exceeds_bound_set``, ``not_a_member``,
    ``role_mismatch``, ``not_active``) beside the role, member and other
    fields that kind names. ``refusal_kind`` is that ``kind``, ``None`` when
    the gateway sent none.
    """

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            -32602,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        payload = data if isinstance(data, dict) else {}
        flow_id = payload.get("flow_id")
        self.flow_id: str | None = flow_id if isinstance(flow_id, str) else None
        refusal = payload.get("refusal")
        self.refusal: dict[str, Any] = dict(refusal) if isinstance(refusal, dict) else {}
        kind = self.refusal.get("kind")
        self.refusal_kind: str | None = kind if isinstance(kind, str) else None


class SystemRowPruneRefusedError(RpcError):
    """Raised when ``meta/prune_member_system_rows`` refused a row it names;
    nothing was written.

    The gateway answers invalid params (``-32602``) with data ``kind``
    ``"system_row_prune_refused"``; both must match, and any other ``-32602``
    answer stays a plain :class:`RpcError`. ``index`` is the refused row's
    index and ``cause`` one of :data:`SYSTEM_ROW_PRUNE_REFUSAL_CAUSES`
    (``None`` when the gateway sent none). A ``digest_mismatch`` means the
    transcript changed since your history read: read it again.
    """

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            -32602,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.index = _data_int(data, "index")
        self.cause = _data_str(data, "cause")


class TranscriptRevisionConflictError(RpcError):
    """Raised when ``meta/prune_member_system_rows`` refused a stale
    ``expected_parent_revision``; nothing was written.

    The gateway answers invalid params (``-32602``) with data ``kind``
    ``"transcript_revision_conflict"``; both must match, and any other
    ``-32602`` answer stays a plain :class:`RpcError`. ``expected`` is the
    revision you passed and ``actual`` the session's current one (each
    ``None`` when the gateway sent none). The transcript changed since you
    read it, because a turn ran or another edit committed: read the member
    history again before you name rows or a revision.
    """

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            -32602,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.expected = _data_str(data, "expected")
        self.actual = _data_str(data, "actual")


class ToolGrantRequestRefusedError(RpcError):
    """Raised when a ``meta/tool_grants/*`` request was refused; nothing changed.

    The gateway answers invalid params (``-32602``) with data ``kind``
    ``"tool_grant_request_refused"``; both must match, and any other
    ``-32602`` answer stays a plain :class:`RpcError`. ``refusal`` is
    Meerkat's typed refusal: its ``kind`` is one of
    :data:`TOOL_GRANT_REQUEST_REFUSAL_KINDS` (for example
    ``subject_unknown``, ``target_not_gated``, ``invalid_window`` or
    ``not_found`` with its ``grant_id``). ``refusal_kind`` is that ``kind``,
    ``None`` when the gateway sent none.
    """

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            -32602,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        payload = data if isinstance(data, dict) else {}
        refusal = payload.get("tool_grant_request_refusal")
        self.refusal: dict[str, Any] = dict(refusal) if isinstance(refusal, dict) else {}
        kind = self.refusal.get("kind")
        self.refusal_kind: str | None = kind if isinstance(kind, str) else None


class DecisionFieldInvalidError(RpcError):
    """Raised when ``meta/gating/decide`` refused a request for an open
    question set or alert that is at fault in one field.

    Nothing was decided or recorded: the decision is as it was held, and the
    same ``pending_id`` takes the corrected request.

    The gateway answers invalid params (``-32602``) with data ``kind``
    ``"decision_field_invalid"``, the field (``field``, an object tagged by
    ``name``) and the rule the field breaks (``reason``). ``field`` is the
    name of the field at fault, one of :data:`DECISION_FIELD_NAMES`; for
    ``answer``, one entry of ``answers``, ``question_id`` is the question
    that entry answers, and it is ``None`` for every other field. ``reason``
    is the rule, one of :data:`DECISION_FIELD_REASONS`.

    Both vocabularies are closed, and this error is raised only for a field
    and a rule of them. An answer that names a field or a rule this SDK does
    not list, as a later gateway may, stays a plain :class:`RpcError` with
    the gateway's ``data`` kept, as does any other ``-32602`` answer.

    A decision that is no longer open, and a caller who may not decide, are
    refused in their own ways and name no field: this error says the decision
    was open when the gateway read the request.
    """

    def __init__(
        self,
        message: str,
        *,
        field: str,
        reason: str,
        question_id: str | None = None,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            -32602,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.field: str = field
        self.question_id: str | None = question_id
        self.reason: str = reason

    @classmethod
    def from_rpc_error(cls, err: RpcError) -> DecisionFieldInvalidError | None:
        """The typed form of ``err``; ``None`` unless it is an invalid params
        answer (``-32602``) whose data is of kind ``decision_field_invalid``
        and names a field and a rule of this SDK's vocabularies (an
        ``answer`` with the question it answers)."""
        data = err.data
        if err.code != -32602 or not isinstance(data, dict):
            return None
        if data.get("kind") != DECISION_FIELD_INVALID_KIND:
            return None
        named = data.get("field")
        reason = data.get("reason")
        if not isinstance(named, dict):
            return None
        name = named.get("name")
        if not isinstance(name, str) or name not in DECISION_FIELD_NAMES:
            return None
        if not isinstance(reason, str) or reason not in DECISION_FIELD_REASONS:
            return None
        question_id: str | None = None
        if name == "answer":
            answered = named.get("question_id")
            if not isinstance(answered, str):
                return None
            question_id = answered
        return cls(
            str(err),
            field=name,
            reason=reason,
            question_id=question_id,
            request_id=err.request_id,
            method=err.method,
            data=data,
        )


# The members of a refusal that are not the kind's own details.
_IDENTITY_REFUSAL_MEMBERS: frozenset[str] = frozenset(
    {"kind", "field", "detail", "retryable", "outcome"}
)


@dataclasses.dataclass(frozen=True)
class IdentityRefusal:
    """Why a request of the long-term agent family was refused.

    ``kind`` is one of :data:`IDENTITY_REFUSAL_KINDS`. ``field`` is the
    request field the refusal concerns, as a path into the request as you
    wrote it (``agents[1].name``, ``set.labels``, ``peers_add[0]``,
    ``name``); ``None`` for the request as a whole. ``detail`` says what was
    wrong and what to send instead, in one sentence. ``retryable`` says
    whether the same request may succeed later unchanged (``None`` when the
    gateway did not say). ``details`` holds the kind's own members: for
    example ``current_digest`` and ``current_revision`` for ``stale_spec``,
    ``by`` for ``name_taken``, ``reason`` for ``not_adoptable``, ``change``
    for ``change_denied``.

    The vocabulary is closed, and a gateway newer than this SDK may still
    send a kind this SDK does not list. It reaches you as the same type with
    its token in ``kind`` and :attr:`known_kind` false: handle it as a
    refusal you do not know, by ``retryable`` and ``detail``.
    """

    kind: str
    field: str | None = None
    detail: str | None = None
    retryable: bool | None = None
    details: Mapping[str, Any] = dataclasses.field(default_factory=dict)

    @property
    def known_kind(self) -> bool:
        """Whether ``kind`` is one of :data:`IDENTITY_REFUSAL_KINDS`."""
        return self.kind in IDENTITY_REFUSAL_KINDS

    @classmethod
    def from_dict(cls, data: Any) -> IdentityRefusal | None:
        """The refusal ``data`` carries; ``None`` unless it is an object
        whose ``kind`` is text."""
        if not isinstance(data, dict):
            return None
        kind = data.get("kind")
        if not isinstance(kind, str):
            return None
        field = data.get("field")
        detail = data.get("detail")
        retryable = data.get("retryable")
        return cls(
            kind=kind,
            field=field if isinstance(field, str) else None,
            detail=detail if isinstance(detail, str) else None,
            retryable=retryable if isinstance(retryable, bool) else None,
            details={
                key: value
                for key, value in data.items()
                if key not in _IDENTITY_REFUSAL_MEMBERS
            },
        )


class IdentityRefusedError(RpcError):
    """Raised when the long-term agent family (``meta/identity/*``) refused
    a request; nothing of it was written.

    This is the one refusal error of the family: every call of
    ``MetaRuntime.identities`` raises it for every refusal. The gateway
    answers :data:`IDENTITY_REFUSED_CODE` with the typed refusal as the
    error data; both must match, and any other answer stays a plain
    :class:`RpcError`. ``refusal`` is the :class:`IdentityRefusal`;
    ``kind``, ``field``, ``detail``, ``retryable`` and ``details`` read it.
    ``kind`` is one of :data:`IDENTITY_REFUSAL_KINDS`; a kind newer than
    this SDK is still this error, with its token in ``kind`` and
    ``known_kind`` false. Params the gateway cannot read are this error with
    kind ``invalid_request``.

    One refusal is not this error: on a candidate launch every write of the
    family is refused before the family is reached, with the gateway-wide
    ``-32047``, which keeps the class the SDK gives that code
    (:class:`AnnouncementRefusedError`, ``kind`` ``candidate_launch``).
    """

    def __init__(
        self,
        message: str,
        *,
        refusal: IdentityRefusal,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            IDENTITY_REFUSED_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.refusal = refusal

    @property
    def kind(self) -> str:
        return self.refusal.kind

    @property
    def known_kind(self) -> bool:
        return self.refusal.known_kind

    @property
    def field(self) -> str | None:
        return self.refusal.field

    @property
    def detail(self) -> str:
        """What was wrong and what to send instead: the refusal's sentence,
        or the error's message when the gateway sent none."""
        return self.refusal.detail if self.refusal.detail is not None else str(self)

    @property
    def retryable(self) -> bool | None:
        return self.refusal.retryable

    @property
    def details(self) -> Mapping[str, Any]:
        return self.refusal.details


# The members of a hosting refusal that are not the kind's own details.
_MOB_HOSTING_REFUSAL_MEMBERS: frozenset[str] = frozenset(
    {"kind", "mob_id", "retryable", "detail"}
)


@dataclasses.dataclass(frozen=True)
class MobHostingRefusal:
    """Why a hosting call (``meta/mobs/*``) was refused.

    ``kind`` is one of :data:`MOB_HOSTING_REFUSAL_KINDS`. ``mob_id`` is the
    mob the refusal is about. ``detail`` says what was wrong, in one
    sentence. ``retryable`` says whether the same request may succeed later
    unchanged (``None`` when the gateway did not say). ``details`` holds any
    other member the gateway sent.

    The vocabulary is closed, and a gateway newer than this SDK may still
    send a kind this SDK does not list. It reaches you as the same type with
    its token in ``kind`` and :attr:`known_kind` false: handle it as a
    refusal you do not know, by ``retryable`` and ``detail``.
    """

    kind: str
    mob_id: str | None = None
    detail: str | None = None
    retryable: bool | None = None
    details: Mapping[str, Any] = dataclasses.field(default_factory=dict)

    @property
    def known_kind(self) -> bool:
        """Whether ``kind`` is one of :data:`MOB_HOSTING_REFUSAL_KINDS`."""
        return self.kind in MOB_HOSTING_REFUSAL_KINDS

    @classmethod
    def from_dict(cls, data: Any) -> MobHostingRefusal | None:
        """The refusal ``data`` carries; ``None`` unless it is an object
        whose ``kind`` is text."""
        if not isinstance(data, dict):
            return None
        kind = data.get("kind")
        if not isinstance(kind, str):
            return None
        mob_id = data.get("mob_id")
        detail = data.get("detail")
        retryable = data.get("retryable")
        return cls(
            kind=kind,
            mob_id=mob_id if isinstance(mob_id, str) else None,
            detail=detail if isinstance(detail, str) else None,
            retryable=retryable if isinstance(retryable, bool) else None,
            details={
                key: value
                for key, value in data.items()
                if key not in _MOB_HOSTING_REFUSAL_MEMBERS
            },
        )


class MobHostingRefusedError(RpcError):
    """Raised when a hosting call (``meta/mobs/*``) was refused; nothing of
    it was done.

    This is the one refusal error of those calls: ``MetaRuntime.mobs``
    raises it for each of their own refusals. The gateway answers
    :data:`MOB_HOSTING_REFUSED_CODE` with the typed refusal as the error
    data; both must match, and any other answer stays a plain
    :class:`RpcError`. ``refusal`` is the :class:`MobHostingRefusal`;
    ``kind``, ``mob_id``, ``detail``, ``retryable`` and ``details`` read it.
    ``kind`` is one of :data:`MOB_HOSTING_REFUSAL_KINDS`; a kind newer than
    this SDK is still this error, with its token in ``kind`` and
    ``known_kind`` false.

    Other answers of those calls keep the form they have elsewhere: a mob
    the host does not have is a plain :class:`RpcError` (``-32602``, data
    ``kind`` ``foreign_mob_target``), and a mob definition that does not
    parse is JSON-RPC invalid params.
    """

    def __init__(
        self,
        message: str,
        *,
        refusal: MobHostingRefusal,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            MOB_HOSTING_REFUSED_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.refusal = refusal

    @property
    def kind(self) -> str:
        return self.refusal.kind

    @property
    def known_kind(self) -> bool:
        return self.refusal.known_kind

    @property
    def mob_id(self) -> str | None:
        return self.refusal.mob_id

    @property
    def detail(self) -> str:
        """What was wrong: the refusal's sentence, or the error's message
        when the gateway sent none."""
        return self.refusal.detail if self.refusal.detail is not None else str(self)

    @property
    def retryable(self) -> bool | None:
        return self.refusal.retryable

    @property
    def details(self) -> Mapping[str, Any]:
        return self.refusal.details


@dataclasses.dataclass(frozen=True)
class WorkOrderRefusal:
    """Why Core's order service refused an order call
    (``meta/workgraph/orders/*``).

    ``kind`` is Core's refusal code, one of :data:`WORK_ORDER_REFUSAL_KINDS`.
    ``details`` holds the refusal's own fields under the wire's names: for
    example ``order_id``, ``expected`` and ``current`` for
    ``stale_order_version``; ``order_id``, ``state``, ``version`` and
    ``holder`` for ``order_state_mismatch``; ``order_id`` for
    ``order_not_found``; none for ``authority_not_live``.

    The list of codes is Core's and may gain codes. A code this SDK does
    not list reaches you as the same type with its token in ``kind`` and
    :attr:`known_kind` false: it is never an exception of another type and
    never read as a code this SDK knows. Decide by ``kind`` and
    ``details``; the error's message is for display only.
    """

    kind: str
    details: Mapping[str, Any] = dataclasses.field(default_factory=dict)

    @property
    def known_kind(self) -> bool:
        """Whether ``kind`` is one of :data:`WORK_ORDER_REFUSAL_KINDS`."""
        return self.kind in WORK_ORDER_REFUSAL_KINDS

    @classmethod
    def from_dict(cls, data: Any) -> WorkOrderRefusal | None:
        """The refusal ``data`` carries; ``None`` unless it is an object
        whose ``kind`` is text."""
        if not isinstance(data, dict):
            return None
        kind = data.get("kind")
        if not isinstance(kind, str):
            return None
        return cls(
            kind=kind,
            details={key: value for key, value in data.items() if key != "kind"},
        )


class WorkOrderRefusedError(RpcError):
    """Raised when Core's order service refused an order call
    (``meta/workgraph/orders/*``); nothing of it was written.

    This is the one refusal error of those calls. The gateway answers
    :data:`WORK_ORDER_REFUSED_CODE` with the refusal as the error data;
    both must match, and any other answer stays a plain :class:`RpcError`.
    ``refusal`` is the :class:`WorkOrderRefusal`; ``kind``, ``known_kind``
    and ``details`` read it. A kind this SDK does not list is still this
    error.

    Every failure on the acceptor's side of a new offer is one answer,
    ``authority_not_live``, whatever its cause: a name no member holds, a
    member no apply of the exchange declaration has reached, a member the
    caller may not see. Why a declared member takes no offer is read on the
    host's side, with ``workgraph_exchanges_get``.

    ``authority_not_known`` is another answer and says nothing about either
    party: the host could not read, at that moment, what the call stands on
    (a mob it has not loaded and cannot read, a load in flight). Nothing
    was written and no key was recorded: the same call with the same
    ``operation_key`` may be made again. A call made while the mob's
    roster is being changed (for example, a member is being placed or
    retired) can be answered so: an offer, for one, is admitted under the
    same key once the change is over. So can an offer or an accept where
    the host could not read a member's seat or how the member stands under
    the exchange declaration, and an offer to a member of a mob while an
    apply that names a new acceptor in that mob is being recorded.

    A key that was already recorded with other content is not a refusal:
    it is the outcome ``conflict``. Params the gateway cannot read are
    JSON-RPC invalid params (``-32602``), and a WorkGraph failure that is
    no refusal keeps its own code with data ``kind`` ``workgraph_error``:
    both stay plain :class:`RpcError`.
    """

    def __init__(
        self,
        message: str,
        *,
        refusal: WorkOrderRefusal,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            WORK_ORDER_REFUSED_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.refusal = refusal

    @property
    def kind(self) -> str:
        return self.refusal.kind

    @property
    def known_kind(self) -> bool:
        return self.refusal.known_kind

    @property
    def details(self) -> Mapping[str, Any]:
        return self.refusal.details


# The members of an exchange error's data that are not the kind's own.
_WORK_ORDER_EXCHANGE_ERROR_MEMBERS: frozenset[str] = frozenset({"kind", "detail"})


class WorkOrderExchangeError(RpcError):
    """Raised when an exchange call (``meta/workgraph/exchanges/*``) was
    refused or failed.

    The gateway answers :data:`WORK_ORDER_EXCHANGE_REFUSED_CODE` with data
    whose ``kind`` says which; both must match, and any other answer stays
    a plain :class:`RpcError`. ``kind`` is one of
    :data:`WORK_ORDER_EXCHANGE_ERROR_KINDS`; a kind this SDK does not list
    is still this error, with its token in ``kind`` and ``known_kind``
    false. ``detail`` is the gateway's sentence (the error's message when
    it sent none), for display only. ``details`` holds the kind's own
    members under the wire's names.

    Three kinds have a class of their own:
    :class:`WorkOrderExchangeApplyRefusedError` (``exchange_apply_refused``),
    :class:`WorkOrderExchangeOutcomeNotKnownError`
    (``exchange_outcome_not_known``) and
    :class:`WorkOrderExchangeSeatsNotKnownError`
    (``exchange_seats_not_known``). Every known kind but the second says
    that nothing changed.
    """

    def __init__(
        self,
        message: str,
        *,
        kind: str,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            WORK_ORDER_EXCHANGE_REFUSED_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.kind = kind

    @property
    def known_kind(self) -> bool:
        """Whether ``kind`` is one of :data:`WORK_ORDER_EXCHANGE_ERROR_KINDS`."""
        return self.kind in WORK_ORDER_EXCHANGE_ERROR_KINDS

    @property
    def detail(self) -> str:
        detail = self.data.get("detail") if isinstance(self.data, dict) else None
        return detail if isinstance(detail, str) else str(self)

    @property
    def details(self) -> Mapping[str, Any]:
        if not isinstance(self.data, dict):
            return {}
        return {
            key: value
            for key, value in self.data.items()
            if key not in _WORK_ORDER_EXCHANGE_ERROR_MEMBERS
        }


class WorkOrderExchangeApplyRefusedError(WorkOrderExchangeError):
    """Raised when an apply of an exchange declaration was refused
    (``kind`` ``exchange_apply_refused``); nothing changed.

    ``refusal`` says why, one of
    :data:`WORK_ORDER_EXCHANGE_APPLY_REFUSALS`: ``older_revision`` (the
    declaration's revision is lower than the applied one) and
    ``other_content`` (it has the applied revision and other content), both
    with ``applied_revision``; ``too_many_withdrawn`` (it puts a new row in
    force while too many withdrawn rows would stand), with ``withdrawn``;
    ``route_not_served`` (it holds a row whose other mob is another
    gateway's, which the gateway does not serve), with ``pair``, the id
    of the first such row. A refusal this SDK does not list is kept as
    the gateway sent it, with ``known_refusal`` false; ``None`` when the
    gateway sent none.
    """

    @property
    def refusal(self) -> str | None:
        refusal = self.data.get("refusal") if isinstance(self.data, dict) else None
        return refusal if isinstance(refusal, str) else None

    @property
    def known_refusal(self) -> bool:
        """Whether ``refusal`` is one of
        :data:`WORK_ORDER_EXCHANGE_APPLY_REFUSALS`."""
        return self.refusal in WORK_ORDER_EXCHANGE_APPLY_REFUSALS

    @property
    def applied_revision(self) -> int | None:
        return _whole_number(self.data, "applied_revision")

    @property
    def withdrawn(self) -> int | None:
        return _whole_number(self.data, "withdrawn")

    @property
    def pair(self) -> str | None:
        """The id of the row a ``route_not_served`` refusal names;
        ``None`` for every other refusal."""
        pair = self.data.get("pair") if isinstance(self.data, dict) else None
        return pair if isinstance(pair, str) else None


class WorkOrderExchangeOutcomeNotKnownError(WorkOrderExchangeError):
    """Raised when an apply's record was written with an outcome that is
    not known (``kind`` ``exchange_outcome_not_known``): the record may
    hold what was written.

    ``pending`` lists the rows the apply changes or removes, each
    ``{"pair": id, "generation": n}``: they answer unknown until a
    declaration is applied again, which reads the record first. Apply the
    declaration again; do not read this as "nothing changed".
    """

    @property
    def pending(self) -> tuple[Mapping[str, Any], ...]:
        pending = self.data.get("pending") if isinstance(self.data, dict) else None
        if not isinstance(pending, list):
            return ()
        return tuple(dict(row) for row in pending if isinstance(row, dict))


class WorkOrderExchangeSeatsNotKnownError(WorkOrderExchangeError):
    """Raised when an apply could not read the seat of a member its
    declaration names, or of a member of a mob whose every member a row
    lets offer (``kind`` ``exchange_seats_not_known``); nothing changed
    and nobody was marked.

    ``mob`` and ``member`` name the member whose seat could not be read;
    ``member`` can be a name the declaration does not hold. Each is
    ``None`` when the gateway sent none. ``member`` is ``None`` beside a
    ``mob`` where the gateway could not read that mob's set at that moment:
    that is a fact of the mob, and no member's seat was read. The same
    declaration can be applied again.
    """

    @property
    def mob(self) -> str | None:
        mob = self.data.get("mob") if isinstance(self.data, dict) else None
        return mob if isinstance(mob, str) else None

    @property
    def member(self) -> str | None:
        member = self.data.get("member") if isinstance(self.data, dict) else None
        return member if isinstance(member, str) else None


def _whole_number(data: Any, member: str) -> int | None:
    value = data.get(member) if isinstance(data, dict) else None
    if isinstance(value, bool) or not isinstance(value, int):
        return None
    return value


def work_order_exchange_error_from_rpc(
    message: str,
    *,
    request_id: str = "",
    method: str = "",
    data: Any | None = None,
) -> WorkOrderExchangeError | None:
    """The typed exchange error for the data of a
    :data:`WORK_ORDER_EXCHANGE_REFUSED_CODE` answer; ``None`` unless the
    data is an object whose ``kind`` is text. The class is chosen by
    ``kind`` alone; the message is never read."""
    if not isinstance(data, dict):
        return None
    kind = data.get("kind")
    if not isinstance(kind, str):
        return None
    error_class: type[WorkOrderExchangeError] = WorkOrderExchangeError
    if kind == "exchange_apply_refused":
        error_class = WorkOrderExchangeApplyRefusedError
    elif kind == "exchange_outcome_not_known":
        error_class = WorkOrderExchangeOutcomeNotKnownError
    elif kind == "exchange_seats_not_known":
        error_class = WorkOrderExchangeSeatsNotKnownError
    return error_class(message, kind=kind, request_id=request_id, method=method, data=data)


class RealmMcpRefusedError(RpcError):
    """Raised when a ``meta/realm_mcp/*`` request was refused; nothing was written.

    The stdio gateway answers invalid params (``-32602``) with data ``kind``
    ``"realm_mcp_refused"``; both must match, and any other ``-32602``
    answer stays a plain :class:`RpcError`. ``refusal`` is the typed
    refusal: its ``kind`` is one of :data:`REALM_MCP_REFUSAL_KINDS` (for
    example ``generation_conflict`` with ``expected`` and ``current``, or
    ``definition_changed``). ``refusal_kind`` is that ``kind``, ``None`` when
    the gateway sent none. A secret value never appears in it.
    """

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            -32602,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        payload = data if isinstance(data, dict) else {}
        refusal = payload.get("realm_mcp_refusal")
        self.refusal: dict[str, Any] = dict(refusal) if isinstance(refusal, dict) else {}
        kind = self.refusal.get("kind")
        self.refusal_kind: str | None = kind if isinstance(kind, str) else None


class RealmMcpUnavailableError(CapabilityUnavailableError):
    """Raised when a ``meta/realm_mcp/*`` write could not be made now.

    The installation realm's config document or its credential owner could
    not be held (retry), or the launch's provider credential store did not
    open (the secret methods). Nothing was written. ``-32004`` with data
    ``kind`` ``"realm_mcp_unavailable"``.
    """


class RealmMcpOutcomeUnknownError(RpcError):
    """Raised when a ``meta/realm_mcp/*`` write began and its result is unknown.

    Read ``meta/realm_mcp/servers`` again after an install; repeat the same
    ``set_secret`` or ``remove_secret``, which settles it. ``-32603`` with
    data ``kind`` ``"realm_mcp_outcome_unknown"``.
    """

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            -32603,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )


class MobHostOutcomeUncertainError(RpcError):
    """Raised when a bind or a revoke of a member host was sent and what the
    host did with it is not known.

    The host took the request and no answer the mob can settle on came back:
    none within the wait, or one that does not settle it. It is not a
    refusal: the host may have carried the command out. Meerkat does not
    guess, so the mob's actor has stopped and the mob takes no further
    change until the gateway is started again. ``-32602`` with data ``kind``
    ``"mob_host_command_outcome_uncertain"``; both must match, and any other
    ``-32602`` answer stays a plain :class:`RpcError`.

    ``command`` is the command whose outcome is not known (``"bind_host"``,
    ``"revoke_host"`` or ``"rebind_host"``; a word this SDK does not know is
    kept as it came) and ``host_id`` the host it was for, each ``None`` when
    the gateway sent none. ``actor_stopped`` is true when the gateway said
    that the mob's actor stopped.
    """

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            -32602,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        payload = data if isinstance(data, dict) else {}
        command = payload.get("command")
        self.command: str | None = command if isinstance(command, str) else None
        host_id = payload.get("host_id")
        self.host_id: str | None = host_id if isinstance(host_id, str) else None
        self.actor_stopped: bool = payload.get("actor_stopped") is True


class FlowRunIdempotencyConflictError(RpcError):
    """Raised when ``meta/run_flow`` refused an ``idempotency_key`` that
    already admitted a run with other activation params or another binding.

    The first run stands and no second run was admitted. The gateway answers
    invalid params (``-32602``) with data ``kind``
    ``"flow_run_idempotency_conflict"``; both must match, and any other
    ``-32602`` answer stays a plain :class:`RpcError`. ``run_id`` names the
    run the key admitted and ``flow_id`` its flow, each ``None`` when the
    gateway sent no such field.
    """

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            -32602,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        payload = data if isinstance(data, dict) else {}
        run_id = payload.get("run_id")
        self.run_id: str | None = run_id if isinstance(run_id, str) else None
        flow_id = payload.get("flow_id")
        self.flow_id: str | None = flow_id if isinstance(flow_id, str) else None


class FlowRoleTargetsNotAppliedError(MetaError):
    """Raised when ``meta/run_flow`` started a run without echoing the
    ``role_targets`` it was sent.

    A gateway that does not echo the binding may have run the flow
    role-wide, so the SDK asked it to cancel the run before raising.
    ``run_id`` names the run, ``requested`` is the binding sent, ``echoed``
    the response's ``role_targets`` (``None`` when absent), and
    ``cancel_error`` the error the cancel raised, ``None`` when it was
    accepted (when it is set, the run may still be running).
    """

    def __init__(
        self,
        message: str,
        *,
        run_id: str,
        requested: dict[str, list[str]],
        echoed: Any,
        cancel_error: BaseException | None = None,
    ):
        super().__init__(message)
        self.run_id = run_id
        self.requested = requested
        self.echoed = echoed
        self.cancel_error = cancel_error


class WorkGraphUnavailableError(RpcError):
    """Raised when the WorkGraph service is not configured on the runtime."""

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            WORKGRAPH_UNAVAILABLE_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )


class WorkGraphConflictError(RpcError):
    """Raised on a WorkGraph CAS/revision conflict.

    The server's structured ``data`` payload carries ``detail`` (the
    upstream WorkGraph error message). Callers should refetch the item's or
    binding's current ``revision`` and retry.
    """

    def __init__(
        self,
        message: str,
        *,
        detail: str | None = None,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            WORKGRAPH_CONFLICT_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.detail = detail

    @classmethod
    def from_rpc_error(cls, err: RpcError) -> WorkGraphConflictError:
        """Reify a generic ``RpcError`` with code ``-32042`` into the typed form."""
        payload = err.data if isinstance(err.data, dict) else {}
        return cls(
            str(err),
            detail=payload.get("detail"),
            request_id=err.request_id,
            method=err.method,
            data=err.data,
        )


def _data_str(data: Any | None, key: str) -> str | None:
    value = data.get(key) if isinstance(data, dict) else None
    return value if isinstance(value, str) else None


def _data_int(data: Any | None, key: str) -> int | None:
    value = data.get(key) if isinstance(data, dict) else None
    return value if isinstance(value, int) and not isinstance(value, bool) else None


def _data_dict(data: Any | None, key: str) -> dict[str, Any] | None:
    value = data.get(key) if isinstance(data, dict) else None
    return value if isinstance(value, dict) else None


class IdentityUnresumableError(RpcError):
    """The identity's durable session cannot be resumed. The refusal is final.

    Core still holds the identity's history, but cannot resume the session
    it names (``reason`` is ``"archived_not_revivable"`` or
    ``"contradictory_durable_authority"``; a newer reason is kept as sent).
    Nothing was spawned, and a retry ends the same way. The remedy
    (``remedy``, ``"delete_identity"``) starts the identity on a fresh
    session. ``identity``, ``session_id``, ``reason`` and ``remedy`` are
    ``None`` when the gateway sent no refusal data; the full refusal stays
    available as ``data``.
    """

    retryable = False

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            IDENTITY_UNRESUMABLE_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.identity = _data_str(data, "identity")
        self.session_id = _data_str(data, "session_id")
        self.reason = _data_str(data, "reason")
        self.remedy = _data_str(data, "remedy")


class IdentityHistoryUnavailableError(RpcError):
    """Core's member history or the session resume could not be read right now.

    Retryable: nothing was spawned and the identity's history is untouched,
    so the same call can be retried. ``kind`` is
    ``"identity_history_unavailable"`` when Core's history read failed,
    ``"identity_wake_retryable"`` when the wake failed transiently (resuming
    ``session_id``, or starting fresh when ``session_id`` is ``None``), or
    ``"identity_session_absent"`` when a delivery reached a member whose
    session ``session_id`` Core holds no durable copy of: nothing was
    delivered, and Core settles the member; deliver again. A failed read of
    the whole roster's history names no ``identity``. ``kind`` is
    ``"governed_input_held"`` when every bind of a governed send answered
    "not now" until its door's budget ended: nothing was submitted, and the
    same input may be sent again (``data`` carries the condition, the wait
    and the input id).
    ``kind``, ``identity`` and ``session_id`` are ``None`` when the gateway
    did not send them.
    """

    retryable = True

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            IDENTITY_HISTORY_UNAVAILABLE_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.kind = _data_str(data, "kind")
        self.identity = _data_str(data, "identity")
        self.session_id = _data_str(data, "session_id")


class IdentityHostAdoptedError(RpcError):
    """The identity is managed by a host intent declaration in Core.

    Core holds intent for the identity (the host adopted it), so Meta's
    lifecycle verbs refuse to act on it; the host's reconciler owns it.
    ``identity`` is ``None`` when the gateway did not send it.
    """

    retryable = False

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            IDENTITY_HOST_ADOPTED_CODE,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.identity = _data_str(data, "identity")


class IdentityWakeHeldError(RpcError):
    """The identity's wake is held until an operator acts.

    Core kept the identity's session and its content but will not resume it
    on its own, and a retry ends the same way. The identity reads
    ``dormant`` and its status carries the refusal. ``kind`` names the hold:

    - ``"mob_member_session_repair_required"``: the session's committed
      document fails Core's audited-endpoint check; ``operator_path`` lists
      the repair, then ``meta/reload_member``;
    - ``"mob_member_session_resume_held"``: Core holds the session's resume;
      ``durable_resume_hold`` or ``resume_unavailable_reason`` names why;
    - ``"identity_role_migration_refused"``: the roster changed the
      identity's profile without a declared role migration.

    ``kind``, ``identity``, ``session_id``, ``durable_resume_hold`` and
    ``resume_unavailable_reason`` are ``None`` when the gateway did not send
    them; the full refusal stays available as ``data``.
    """

    retryable = False

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            -32603,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.kind = _data_str(data, "kind")
        self.identity = _data_str(data, "identity")
        self.session_id = _data_str(data, "session_id")
        self.durable_resume_hold = _data_str(data, "durable_resume_hold")
        self.resume_unavailable_reason = _data_str(data, "resume_unavailable_reason")
        operator_path = data.get("operator_path") if isinstance(data, dict) else None
        self.operator_path: list[str] = (
            [step for step in operator_path if isinstance(step, str)]
            if isinstance(operator_path, list)
            else []
        )


class _AnnouncementError(RpcError):
    """A ``meta/mob_announcements/*`` refusal with its typed ``kind``.

    ``kind`` is the refusal's ``data.kind`` as sent, a newer one included, or
    ``None`` when the gateway sent none. The full refusal stays available as
    ``data``.
    """

    _code: int = 0

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(
            self._code,
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
        self.kind = _data_str(data, "kind")


class MobAnnouncementsUnavailableError(_AnnouncementError):
    """Mob announcements are not enabled on this gateway (``-32044``)."""

    _code = MOB_ANNOUNCEMENTS_UNAVAILABLE_CODE


class AnnouncementConflictError(_AnnouncementError):
    """A conflicting or stale announcement request (``-32045``).

    ``kind`` is ``"announcement_conflict"`` (other content under the source
    key), ``"stale_revision"``, ``"operation_reused"``, ``"batch_moved"`` or
    ``"source_version_conflict"``. A source's stale revision and version
    conflict raise the subclasses, which carry the source's current position;
    read it again and retry from there.
    """

    _code = ANNOUNCEMENT_CONFLICT_CODE


class SourceStaleRevisionError(AnnouncementConflictError):
    """A source change or step named a revision that is no longer current.

    Carries the source's ``current_revision``, ``current_version`` (its
    cursor version), ``generation`` and ``cursor``.
    """

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(message, request_id=request_id, method=method, data=data)
        self.current_revision = _data_int(data, "current_revision")
        self.current_version = _data_int(data, "current_version")
        self.generation = _data_int(data, "generation")
        self.cursor = _data_dict(data, "cursor")


class SourceVersionConflictError(AnnouncementConflictError):
    """A collector step named a cursor version that is no longer current.

    Another step committed first. Carries the source's ``current_version``,
    ``cursor``, ``state`` and ``revision``.
    """

    def __init__(
        self,
        message: str,
        *,
        request_id: str = "",
        method: str = "",
        data: Any | None = None,
    ):
        super().__init__(message, request_id=request_id, method=method, data=data)
        self.current_version = _data_int(data, "current_version")
        self.cursor = _data_dict(data, "cursor")
        self.state = _data_str(data, "state")
        self.revision = _data_int(data, "revision")


class AnnouncementFrontierError(_AnnouncementError):
    """A start frontier outside a mob's announcements (``-32046``).

    ``kind`` is ``"gap"`` (before what the mob retains) or
    ``"frontier_beyond_head"``.
    """

    _code = ANNOUNCEMENT_FRONTIER_CODE


class AnnouncementRefusedError(_AnnouncementError):
    """A typed mob announcement refusal (``-32047``); ``kind`` names it."""

    _code = ANNOUNCEMENT_REFUSED_CODE


class AnnouncementNotFoundError(_AnnouncementError):
    """The named subscription, delivery, source or mob does not exist here
    (``-32048``)."""

    _code = ANNOUNCEMENT_NOT_FOUND_CODE


def announcement_error_from_rpc(
    code: int,
    message: str,
    *,
    request_id: str = "",
    method: str = "",
    data: Any | None = None,
) -> RpcError | None:
    """The typed mob announcement error for ``code``, or ``None`` when the
    code is not one of the family's."""
    kind = _data_str(data, "kind")
    cls: type[_AnnouncementError]
    if code == MOB_ANNOUNCEMENTS_UNAVAILABLE_CODE:
        cls = MobAnnouncementsUnavailableError
    elif code == ANNOUNCEMENT_CONFLICT_CODE:
        cls = AnnouncementConflictError
        if kind == "source_version_conflict":
            cls = SourceVersionConflictError
        elif kind == "stale_revision" and _data_int(data, "current_version") is not None:
            # A source's stale revision carries its cursor position; a
            # subscription's carries only the current revision.
            cls = SourceStaleRevisionError
    elif code == ANNOUNCEMENT_FRONTIER_CODE:
        cls = AnnouncementFrontierError
    elif code == ANNOUNCEMENT_REFUSED_CODE:
        cls = AnnouncementRefusedError
    elif code == ANNOUNCEMENT_NOT_FOUND_CODE:
        cls = AnnouncementNotFoundError
    else:
        return None
    return cls(message, request_id=request_id, method=method, data=data)


class ContractMismatchError(MetaError):
    """Raised when the gateway and this SDK do not speak the same contract.

    That is the case when their contract versions are incompatible, and when
    an answer or a callback is not in a form this SDK reads (a result
    without a part it must have, a member of another kind). When raised
    while reading a gateway answer, the request was sent. It can also
    reject a stored value with an unknown contract version without sending
    a request.

    A finish-by mutation may already have committed. When the response has
    a valid item identity and revision, read ``returned_item_id`` with
    ``workgraph_get`` before deciding what to do next; do not repeat create.
    """

    def __init__(
        self,
        *args: object,
        returned_item_id: str | None = None,
        returned_item_revision: int | None = None,
    ) -> None:
        super().__init__(*args)
        self.returned_item_id = returned_item_id
        self.returned_item_revision = returned_item_revision


class NotConnectedError(MetaError):
    """Raised when an operation requires a connected runtime but none is available."""


class WaitEndedError(MetaError):
    """A server-side wait ended, typed, before what it waited for happened.

    ``outcome`` is the gateway's token: ``run_failed`` (a run on the identity
    failed or was cancelled during the wait), ``broken`` (the identity is
    parked Broken), ``retiring`` (retiring, retired or being deleted),
    ``identity_gone`` (no longer registered) or ``shutting_down`` (the
    gateway is shutting down). Tolerate future values.

    ``admission`` is the send/dispatch result when a ``*_and_wait`` call
    raised this after its delivery was admitted, else ``None``.
    """

    admission: Any = None

    def __init__(self, identity: str, outcome: str, detail: str = ""):
        message = f"wait on identity {identity!r} ended: {outcome}"
        super().__init__(f"{message} ({detail})" if detail else message)
        self.identity = identity
        self.outcome = outcome


class CompletionCursorUnavailableError(MetaError, RuntimeError):
    """The identity reports no completion cursor, so there is no completion
    to wait for.

    Raised by the cursor-driven waits (``wait_for_completion``,
    ``wait_for_output`` without ``turn=``, ``wait_for_output_containing``)
    when the handle names a live alias with no identity authority, or the
    gateway predates the completion contract. Wait on a turn ticket instead:
    send or dispatch with ``track_turn=True`` and pass the ticket as
    ``wait_for_output(turn=...)`` / ``wait_for_turn``.

    Subclasses ``RuntimeError``, which these waits raised before.
    """

    def __init__(self, identity: str, detail: str):
        super().__init__(f"identity {identity!r} reports no completion cursor; {detail}")
        self.identity = identity


class TurnFailedError(MetaError):
    """The turn a ticket names ran and failed (``meta/turn_result`` state
    ``failed``). ``reason`` carries the runtime's typed detail. ``admission``
    is the send/dispatch result when a ``*_and_wait`` call raised this, else
    ``None``."""

    admission: Any = None

    def __init__(self, identity: str, ticket: str, reason: str):
        super().__init__(f"turn {ticket} of identity {identity!r} failed: {reason}")
        self.identity = identity
        self.ticket = ticket
        self.reason = reason


class TurnUnknownError(MetaError):
    """The gateway knows no turn with this ticket for this identity: it was
    never admitted there, belongs to another identity, aged out, or the
    gateway restarted since. Never guessed in either direction. ``admission``
    is the send/dispatch result when a ``*_and_wait`` call raised this after
    its delivery was admitted, else ``None``: the delivery was admitted, so do
    not redispatch it because its ticket is no longer known."""

    admission: Any = None

    def __init__(self, identity: str, ticket: str):
        super().__init__(
            f"no turn {ticket} is known for identity {identity!r} (never admitted "
            "there, aged out, or the gateway restarted)"
        )
        self.identity = identity
        self.ticket = ticket


class TurnNotDeliveredError(MetaError):
    """A ``track_turn`` delivery was NOT delivered at all
    (``turn_unavailable.code == "not_delivered"``: the gateway has no session
    bridge, or the identity has no bound runtime). Nothing ran and there is no
    turn to wait for, so retrying is safe, unlike a failed or unknown turn.
    ``admission`` is the send/dispatch result that reported it."""

    admission: Any = None

    def __init__(self, identity: str, operation: str, code: str, reason: str):
        super().__init__(
            f"{operation} for identity {identity!r} was not delivered ({code}: {reason}); "
            "there is no turn to wait for"
        )
        self.identity = identity
        self.operation = operation
        self.code = code
        self.reason = reason


class TurnTrackingUnavailableError(MetaError):
    """A ``*_and_wait`` call made with ``require_attribution=True`` could not
    track its delivery's own turn, so it refused to wait identity-wide.

    The delivery was ADMITTED: the work was handed to the identity and will
    run, or already ran. Keep ``admission`` (the full send/dispatch result)
    and do not redispatch it. ``code`` and ``reason`` carry the typed
    ``turn_unavailable`` reason (``autonomous_host``, ``runtime_refused``,
    ...), or are ``None`` when the gateway predates turn tickets. Without
    ``require_attribution`` the call waits identity-wide instead and returns
    a non-attributed result."""

    def __init__(
        self,
        identity: str,
        operation: str,
        admission: Any,
        code: str | None,
        reason: str | None,
    ):
        detail = f"{code}: {reason}" if code is not None else "no turn ticket returned"
        super().__init__(
            f"{operation} for identity {identity!r} was admitted but its turn "
            f"cannot be tracked ({detail}); the admission result is retained, "
            "do not redispatch"
        )
        self.identity = identity
        self.operation = operation
        self.admission = admission
        self.code = code
        self.reason = reason


class PostAdmissionObservationError(MetaError):
    """Observing an ADMITTED delivery's turn failed for a transport or RPC
    reason (the gateway did not answer the wait), and retrying that exact
    observation ran out of the caller's deadline.

    The turn may still run, or may already have completed. ``admission`` is
    the full send/dispatch result and ``ticket`` names the turn (``None``
    only on the opt-in identity-wide fallback). Read the turn later with
    ``wait_for_turn(ticket)`` or ``turn_result(ticket)``; never redispatch the
    business work because of this error. ``__cause__`` is the last
    observation failure and ``attempts`` counts observation tries."""

    def __init__(
        self,
        identity: str,
        operation: str,
        admission: Any,
        ticket: str | None,
        *,
        attempts: int,
    ):
        turn = f"turn {ticket}" if ticket is not None else "its turn"
        super().__init__(
            f"{operation} for identity {identity!r} was admitted, but observing "
            f"{turn} failed after {attempts} attempt(s); the admission result is "
            "retained, do not redispatch"
        )
        self.identity = identity
        self.operation = operation
        self.admission = admission
        self.ticket = ticket
        self.attempts = attempts


class TurnWaitTimeoutError(MetaError, TimeoutError):
    """A ``*_and_wait`` call's wait did not settle by the caller's deadline.
    It is a ``TimeoutError``, so existing handlers keep working, and it
    carries ``admission`` (the send/dispatch result) and ``ticket`` (``None``
    when the delivery was untracked and the call waited identity-wide) so the
    turn can be read later instead of redispatched."""

    def __init__(
        self, identity: str, ticket: str | None, timeout: float, admission: Any,
    ):
        what = f"turn {ticket}" if ticket is not None else "the admitted delivery"
        super().__init__(
            f"{what} of identity {identity!r} did not complete within "
            f"{timeout}s; the admission result is retained, do not redispatch"
        )
        self.identity = identity
        self.ticket = ticket
        self.timeout = timeout
        self.admission = admission


class TurnOutputUnavailableError(MetaError):
    """The turn a ticket names completed, but no text of its own can be
    returned: ``status`` is ``empty`` (it committed no text),
    ``no_own_result`` (the runtime folded it into a run already in progress
    or deduplicated it onto an earlier admission) or ``unavailable`` (the
    gateway cannot report per-turn output). Raised only where a call must
    return text (``wait_for_output(turn=...)``); the turn is NOT failed, so do
    not retry it as if it were."""

    def __init__(self, identity: str, ticket: str, status: str):
        super().__init__(
            f"turn {ticket} of identity {identity!r} completed without output of "
            f"its own ({status})"
        )
        self.identity = identity
        self.ticket = ticket
        self.status = status


class TurnOutputTruncatedWarning(RuntimeWarning):
    """A ``*_and_wait`` call returned its turn's text cut at the gateway's
    bound (the text carries the runtime's truncation marker). Use
    ``wait_for_turn`` for the typed ``output_truncated`` flag."""


class TurnOutputUnavailableWarning(RuntimeWarning):
    """A ``*_and_wait`` call's turn completed without text of its own to
    return (``no_own_result`` or ``unavailable``), so it returned ``None``.
    This is not "the turn committed no text"; ``wait_for_turn`` returns the
    typed ``output_status``."""


class TurnTrackingUnavailableWarning(RuntimeWarning):
    """A ``*_and_wait`` call could not track its own turn and waited on the
    identity-wide completion cursor, which another delivery's completion can
    also satisfy, so the returned output is not attributed to the delivery
    (``AwaitedTurn.attributed`` is ``False``; ``untracked_code`` carries the
    ``turn_unavailable`` code named in the message). That is the default for
    every untracked delivery (``autonomous_host``, the default mode, among
    others) and for a gateway without tickets; ``require_attribution=True``
    raises :class:`TurnTrackingUnavailableError` instead."""
