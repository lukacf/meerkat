/**
 * Typed error hierarchy for the Meta SDK.
 *
 * @example
 * ```ts
 * import { RpcError, MetaError } from "@rkat/meta-sdk";
 *
 * try {
 *   await handle.status();
 * } catch (err) {
 *   if (err instanceof RpcError) {
 *     console.error(`RPC ${err.method} failed: code=${err.code}`);
 *   }
 * }
 * ```
 */

import type { TransportTermination } from "./transport.js";

// -- Base error -----------------------------------------------------------

/** Base exception for all Meta SDK errors. */
export class MetaError extends Error {
  constructor(message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = "MetaError";
  }
}

/** The kind of {@link DecideInsideToolCallbackError}. */
export const DECIDE_INSIDE_TOOL_CALLBACK_KIND = "decide_inside_tool_callback";

/**
 * A durable decision's decide was called while this SDK serves a host tool
 * callback. An agent's tool call must never become the operator's (or an
 * attested person's) decision, so `decisionsDecide` refuses before anything
 * is sent. Decide from the host's own code, outside the tool's handler.
 */
export class DecideInsideToolCallbackError extends MetaError {
  readonly kind = DECIDE_INSIDE_TOOL_CALLBACK_KIND;

  constructor() {
    super(
      "meta/decisions/decide is refused inside a host tool callback: an " +
        "agent's tool call never decides a durable decision",
    );
    this.name = "DecideInsideToolCallbackError";
  }
}

// -- Transport errors -----------------------------------------------------

/** Raised when the transport layer fails (subprocess died, connection refused, etc.). */
export class TransportError extends MetaError {
  constructor(message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = "TransportError";
  }
}

/**
 * The SDK stopped waiting for `meta/init` before it settled.
 *
 * Thrown when the init request was written but no settlement arrived: the
 * acceptance was lost, the reader failed, the gateway exited, or the
 * caller's init deadline ran out. The gateway may have changed native state
 * (owner publication, identities, schedules) before it stopped, so this is
 * never reported as a refusal and never retried automatically. `initId`
 * correlates with the gateway's progress notifications; `lastPhase` is the
 * last `meta/init_progress` phase seen (`null` when none arrived); `reason`
 * names what ended the wait.
 */
export class InitOutcomeUnknownError extends MetaError {
  constructor(
    readonly initId: string,
    readonly lastPhase: string | null,
    readonly reason: string,
  ) {
    super(
      `meta/init outcome unknown (init_id=${initId}, last phase: ${lastPhase ?? "none"}): ` +
        `${reason}; native state may have changed`,
    );
    this.name = "InitOutcomeUnknownError";
  }
}

/**
 * The transport's reader stopped, so no response can arrive any more.
 *
 * Rejects every request still waiting when the gateway closes its stdout,
 * and every later request on the same gateway process. A failed write to the
 * gateway's stdin (the gateway closed its input or is gone) and a failed
 * read of its stdout reject the same way: nothing can be asked of that
 * process any more. `reason` names what ended the reader. A request written
 * before the reader stopped may still have been executed by the gateway.
 */
export class TransportReaderFailedError extends TransportError {
  constructor(readonly reason: string) {
    super(`transport reader stopped: ${reason}`);
    this.name = "TransportReaderFailedError";
  }
}

/**
 * The gateway process exited while a process it started still held its
 * stdout, so the reader never saw that stdout end.
 *
 * Rejects every request still waiting once a short grace after the exit has
 * passed, instead of leaving it to its request timeout. `exitCode` and
 * `signal` are the exit as Node reported it. As with any reader failure, a
 * request written before the exit may still have been executed.
 */
export class GatewayChildEndedError extends TransportReaderFailedError {
  constructor(
    reason: string,
    readonly exitCode: number | null,
    readonly signal: string | null,
  ) {
    super(reason);
    this.name = "GatewayChildEndedError";
  }
}

/**
 * A host-composed gateway transport refused to respawn its gateway process.
 *
 * A transport built by a gateway transport factory, or one with its own
 * `startAsync()`, finishes a trusted host startup that a plain respawn would
 * skip. Once its process is gone, requests fail with this error until the
 * runtime reconnects, which builds and starts the transport again.
 */
export class GatewayRestartRefusedError extends TransportError {
  constructor(readonly reason: string) {
    super(`host-composed gateway transport will not respawn: ${reason}; reconnect the runtime`);
    this.name = "GatewayRestartRefusedError";
  }
}

/**
 * The cleanup of a runtime's gateway transport, reached through that same
 * runtime: `shutdown()` retries its retained stop (bounded per call) and
 * `lastTermination()` reads what the last stop observed.
 */
export interface GatewayCleanup {
  shutdown(): Promise<void>;
  lastTermination(): TransportTermination | null;
}

/**
 * A runtime's startup failed and the stop of the gateway transport it made
 * then rejected, so the runtime keeps that transport until a stop fulfils.
 * The rejection is not proof that the gateway process still runs: a process
 * can exit while its transport's own cleanup fails, and
 * `cleanup.lastTermination()` tells what the stop observed.
 *
 * `startupError` (also the `cause`) is the startup failure exactly as it is
 * thrown when the stop fulfils; `cleanupError` is the stop's rejection,
 * exactly as thrown. `cleanup` reaches the same runtime even when
 * `MetaBuilder.build()` returned none; its `shutdown()` retries that stop.
 * A startup failure whose stop fulfilled throws its original error unchanged.
 */
export class GatewayStartupCleanupError extends TransportError {
  constructor(
    readonly startupError: unknown,
    readonly cleanupError: unknown,
    readonly cleanup: GatewayCleanup,
  ) {
    // A fixed message but for the startup failure's type name: formatting
    // either failure can itself throw (an object without a prototype, a
    // throwing `message` getter) and would lose the cleanup this error
    // carries.
    super(
      `gateway startup failed (${failureTypeName(startupError)}) and the stop of its ` +
        "gateway transport was rejected (see startupError and cleanupError)",
      { cause: startupError },
    );
    this.name = "GatewayStartupCleanupError";
  }
}

/**
 * The name a failure carries, read without formatting the failure: an
 * Error's `name` (its class's, or one the instance was given), and the
 * `typeof` of any other value or of an Error whose `name` cannot be read.
 */
function failureTypeName(failure: unknown): string {
  try {
    if (failure instanceof Error) {
      // Read once: an accessor may answer differently on each read.
      const name: unknown = failure.name;
      if (typeof name === "string" && name !== "") {
        return name;
      }
    }
  } catch {
    // An unreadable name: the kind of value is named instead.
  }
  return typeof failure;
}

// -- RPC errors -----------------------------------------------------------

/** Raised when a JSON-RPC call returns an error response. */
export class RpcError extends MetaError {
  constructor(
    readonly code: number,
    message: string,
    readonly requestId: string,
    readonly method: string,
    /** Optional structured payload from the JSON-RPC `error.data` field. */
    readonly data?: unknown,
  ) {
    super(message);
    this.name = "RpcError";
  }
}

/**
 * JSON-RPC error code returned when the caller's `after_seq` is past the
 * current ledger frontier. Returned by `meta/mob_events/{query,subscribe}`
 * and the `/meta/mob_events/stream` SSE route (HTTP 410 Gone).
 */
export const MOB_EVENTS_STALE_CURSOR_CODE = -32010 as const;
export const CAPABILITY_UNAVAILABLE_CODE = -32004 as const;
/**
 * `meta/query_events` refuses a cursor its event log cannot serve, instead
 * of answering it short. `data.kind` says which way: rows the query could
 * have selected were dropped after its `after_seq`, or (with
 * `require_complete` and no cursor) before the first row kept
 * ({@link EVENT_LOG_HISTORY_TRIMMED_KIND}); or `after_seq` is past the newest
 * row, so the cursor is not of this log ({@link EVENT_LOG_CURSOR_AHEAD_KIND}).
 */
export const EVENT_LOG_CURSOR_REFUSED_CODE = -32063 as const;
export const EVENT_LOG_HISTORY_TRIMMED_KIND = "event_log_history_trimmed" as const;
export const EVENT_LOG_CURSOR_AHEAD_KIND = "event_log_cursor_ahead" as const;
/**
 * A send named the registered row its input was authored from
 * (`expectedSpecDigest`) and the identity's registered row is no longer that
 * row. Checked before delivery: nothing was submitted.
 */
export const REGISTERED_SPEC_CHANGED_CODE = -32006 as const;
export const MEMORY_BACKEND_UNAVAILABLE_CODE = -32012 as const;
export const CONSOLE_TIMELINE_REPLAY_UNAVAILABLE_CODE = -32013 as const;
/**
 * Fail-closed storage refusal at gateway startup (`meta/init`): file-name
 * twins the storage layout refuses to pick between, a store that failed to
 * open where the silent fallback used to be, or a state-root creation
 * failure. The message carries the remediation (the storage doctor, or the
 * explicit ephemeral declaration).
 */
export const STORAGE_RESOLUTION_CODE = -32014 as const;
/**
 * An ordinary request sent before `meta/init` settled: the stdio gateway
 * refuses it at once instead of queueing it behind startup (a provider
 * callback awaiting it during init would wait on itself).
 */
export const INIT_IN_PROGRESS_CODE = -32018 as const;
/**
 * Mob composition provenance refusal at gateway startup (`meta/init`): the
 * persistent mob storage's recorded composition cannot be proven to match
 * the launch. The error data carries the refusal's `kind` and, where it has
 * them, the diverged `fields`.
 */
export const COMPOSITION_PROVENANCE_CODE = -32019 as const;
/**
 * meerkat's typed refusal for a member whose runtime registration must be
 * reloaded before it accepts work (`meta/force_cancel_member`). The error data
 * carries `kind: MEMBER_RELOAD_REQUIRED_KIND` and names the member and the
 * repair, `required_action: "reload_member_registration"`.
 */
export const MEMBER_RELOAD_REQUIRED_CODE = -32029 as const;
/** The `data.kind` of meerkat's reload-required refusal. */
export const MEMBER_RELOAD_REQUIRED_KIND = "mob_member_reload_required" as const;
/**
 * `meta/run_flow` refused its `roleTargets` (JSON-RPC invalid params,
 * `-32602`). The error data carries meerkat's typed refusal:
 * `{kind: FLOW_ROLE_TARGETS_REFUSED_KIND, flow_id, refusal: {kind, ...}}`.
 */
export const FLOW_ROLE_TARGETS_REFUSED_KIND = "flow_role_targets_refused" as const;
/**
 * `meta/run_flow` refused an `idempotency_key` already used with other
 * activation params or another binding (`-32602`). The error data is
 * `{kind: FLOW_RUN_IDEMPOTENCY_CONFLICT_KIND, run_id, flow_id}`.
 */
export const FLOW_RUN_IDEMPOTENCY_CONFLICT_KIND = "flow_run_idempotency_conflict" as const;
/**
 * `meta/prune_member_system_rows` refused a row it names (JSON-RPC invalid
 * params, `-32602`); nothing was written. The error data is
 * `{kind: SYSTEM_ROW_PRUNE_REFUSED_KIND, index, cause}`.
 */
export const SYSTEM_ROW_PRUNE_REFUSED_KIND = "system_row_prune_refused" as const;
/** The prune refusal causes, a closed vocabulary: a new cause is a breaking change. */
export const SYSTEM_ROW_PRUNE_REFUSAL_CAUSES: ReadonlySet<string> = new Set([
  "out_of_bounds",
  "duplicate_index",
  "not_a_system_row",
  "prompt_version_row",
  "instruction_activation_row",
  "operator_instruction_entry_row",
  "digest_mismatch",
  "before_operator_instruction_entry",
]);
/**
 * `meta/prune_member_system_rows` refused a stale `expected_parent_revision`
 * (JSON-RPC invalid params, `-32602`); nothing was written. The error data is
 * `{kind: TRANSCRIPT_REVISION_CONFLICT_KIND, expected, actual}`.
 */
export const TRANSCRIPT_REVISION_CONFLICT_KIND = "transcript_revision_conflict" as const;
/**
 * `meta/tool_grants/*` refused a request (JSON-RPC invalid params, `-32602`);
 * nothing was granted or revoked. The error data is
 * `{kind: TOOL_GRANT_REQUEST_REFUSED_KIND, tool_grant_request_refusal: {kind, ...}}`.
 */
export const TOOL_GRANT_REQUEST_REFUSED_KIND = "tool_grant_request_refused" as const;
/** The grant request refusal kinds, a closed vocabulary: a new kind is a breaking change. */
export const TOOL_GRANT_REQUEST_REFUSAL_KINDS: ReadonlySet<string> = new Set([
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
]);
/**
 * `meta/gating/decide` refused a request for an open question set or alert
 * that is at fault in one field (JSON-RPC invalid params, `-32602`); nothing
 * was decided or recorded, and the same `pending_id` takes the corrected
 * request. The error data is
 * `{kind: DECISION_FIELD_INVALID_KIND, field: {name, ...}, reason}`.
 */
export const DECISION_FIELD_INVALID_KIND = "decision_field_invalid" as const;
const DECISION_FIELD_NAME_TOKENS = [
  "decision",
  "presented_digest",
  "answers",
  "answer",
  "approver_id",
  "reason",
] as const;
/** One field such a refusal names. */
export type DecisionFieldName = (typeof DECISION_FIELD_NAME_TOKENS)[number];
/**
 * The fields such a refusal names, a closed vocabulary: a new field is a
 * breaking change. `answer` is one entry of `answers` and carries the
 * `question_id` it answers.
 */
export const DECISION_FIELD_NAMES: ReadonlySet<string> = new Set(DECISION_FIELD_NAME_TOKENS);
const DECISION_FIELD_REASON_TOKENS = [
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
] as const;
/** One rule a named field breaks. */
export type DecisionFieldReason = (typeof DECISION_FIELD_REASON_TOKENS)[number];
/** The rules a named field breaks, a closed vocabulary: a new rule is a breaking change. */
export const DECISION_FIELD_REASONS: ReadonlySet<string> = new Set(DECISION_FIELD_REASON_TOKENS);
/**
 * `meta/realm_mcp/*` refused a request (JSON-RPC invalid params, `-32602`);
 * nothing was written. The error data is
 * `{kind: REALM_MCP_REFUSED_KIND, realm_mcp_refusal: {kind, ...}}`.
 */
export const REALM_MCP_REFUSED_KIND = "realm_mcp_refused" as const;
/** The realm MCP refusal kinds, a closed vocabulary: a new kind is a breaking change. */
export const REALM_MCP_REFUSAL_KINDS: ReadonlySet<string> = new Set([
  "no_document",
  "server_exists",
  "server_not_found",
  "generation_conflict",
  "invalid_server",
  "invalid_secret_update",
  "definition_changed",
  "still_current",
]);
/**
 * The realm's document or its credential owner could not be held now, or the
 * launch's credential store did not open (`-32004`); nothing was written.
 */
export const REALM_MCP_UNAVAILABLE_KIND = "realm_mcp_unavailable" as const;
/** A realm MCP write began and its result is not known (`-32603`). */
export const REALM_MCP_OUTCOME_UNKNOWN_KIND = "realm_mcp_outcome_unknown" as const;
/**
 * A command for a member host was sent and what the host did with it is not
 * known; the mob's actor has stopped (`-32602`).
 */
export const MOB_HOST_OUTCOME_UNCERTAIN_KIND = "mob_host_command_outcome_uncertain" as const;
/** The refusal kinds, a closed vocabulary: a new kind is a breaking change. */
export const FLOW_ROLE_TARGET_REFUSAL_KINDS: ReadonlySet<string> = new Set([
  "role_not_in_flow",
  "role_unbound",
  "quorum_exceeds_bound_set",
  "not_a_member",
  "role_mismatch",
  "not_active",
]);
/** WorkGraph service not configured on this runtime (memory-backend-unavailable pattern). */
export const WORKGRAPH_UNAVAILABLE_CODE = -32041 as const;
/**
 * A saved delivery scope no longer matches the identity's binding
 * (`meta/dispatch` with `expected_scope`): nothing was submitted and
 * nothing was retargeted.
 */
export const STALE_DELIVERY_SCOPE_CODE = -32007 as const;
/** WorkGraph CAS/revision conflict — refetch the item/binding's current revision and retry. */
export const WORKGRAPH_CONFLICT_CODE = -32042 as const;
/**
 * The identity's durable session cannot be resumed: Core reports it archived
 * and not revivable, or its durable authority contradictory. Final; nothing
 * was spawned. Core's mob machine and journal hold an identity's session and
 * generation, and the identity codes carry Core's typed answers.
 */
export const IDENTITY_UNRESUMABLE_CODE = -32051 as const;
/**
 * Core's member history, or the session resume, could not be read right now.
 * Retryable; nothing was spawned.
 */
export const IDENTITY_HISTORY_UNAVAILABLE_CODE = -32052 as const;
/**
 * The identity is managed by a host intent declaration in Core, so Meta's
 * lifecycle verbs refuse it.
 */
export const IDENTITY_HOST_ADOPTED_CODE = -32053 as const;
/**
 * A wake Core holds until an operator acts rides JSON-RPC's internal-error
 * code with structured data; the data `kind` names the hold.
 */
export const IDENTITY_WAKE_HELD_KINDS: ReadonlySet<string> = new Set([
  "mob_member_session_repair_required",
  "mob_member_session_resume_held",
  "identity_role_migration_refused",
]);

/**
 * The long-term agent family (`meta/identity/*`) refused a request; nothing
 * of it was written. Every refusal of the family rides this one code, and
 * the error data is the typed refusal: `{kind, field?, retryable, detail,
 * ...the kind's own members}`. Params the gateway cannot read are this
 * error too, with kind `invalid_request`, never JSON-RPC invalid params:
 * problem `malformed` for an unknown member or a wrong type, `empty` for a
 * change without its `request_id`. One refusal is not the family's: a
 * candidate launch refuses every writer before the family is reached, with
 * the gateway-wide `-32047` and data `kind` `candidate_launch`.
 */
export const IDENTITY_REFUSED_CODE = -32058 as const;
/**
 * The identity refusal kinds, a closed vocabulary: a new kind is a breaking
 * change. It is the gateway's own list (`IdentityRefusalKind`), and the SDK
 * suite fails when the two differ.
 */
export const IDENTITY_REFUSAL_KIND_TOKENS = [
  // Profile.
  "profile_unknown",
  "profile_not_allowed",
  "privileged_field",
  "grant_revoked",
  // Request data.
  "reserved_key",
  "authority_field_needs_approval",
  "authority_field_invalid",
  "text_too_large",
  "consequences_unavailable",
  "invalid_request",
  // Name.
  "invalid_name",
  "name_taken",
  // Peers.
  "peer_not_allowed",
  "peer_unknown",
  // Policy.
  "batch_too_large",
  "validation_refused",
  "change_denied",
  "unsupported",
  // Agents and operations.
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
  // Decisions.
  "approval_unavailable",
  "decision_open",
  "subject_widened",
  "decision_closed",
  "decision_not_found",
  // Decide side.
  "evidence_required",
  "subject_changed",
  "presentation_incomplete",
  "requester_cannot_decide",
  "approver_not_eligible",
  "decided_before_presentation",
  // Admission.
  "changes_held",
  "host_preparation_pending",
  "candidate_launch",
  "identity_member",
  "storage_unsupported",
  "mob_not_running",
  "purged",
  "construction_refused",
] as const;
/** One kind of the closed identity refusal vocabulary. */
export type IdentityRefusalKind = (typeof IDENTITY_REFUSAL_KIND_TOKENS)[number];
/** The identity refusal kinds, as a set. */
export const IDENTITY_REFUSAL_KINDS: ReadonlySet<string> = new Set(
  IDENTITY_REFUSAL_KIND_TOKENS,
);
/** Whether `kind` is one of {@link IDENTITY_REFUSAL_KINDS}. */
export function isIdentityRefusalKind(kind: string): kind is IdentityRefusalKind {
  return IDENTITY_REFUSAL_KINDS.has(kind);
}

/**
 * Mob announcements (`meta/mob_announcements/*`) are not enabled on this
 * gateway. Every announcement refusal's data carries `kind`; an unknown kind
 * keeps its family's class.
 */
export const MOB_ANNOUNCEMENTS_UNAVAILABLE_CODE = -32044 as const;
/**
 * A conflicting or stale announcement request: other content under a source
 * key, a stale revision or cursor version, a reused operation id, a batch
 * that moved.
 */
export const ANNOUNCEMENT_CONFLICT_CODE = -32045 as const;
/** A requested start frontier lies before what a mob retains or beyond its head. */
export const ANNOUNCEMENT_FRONTIER_CODE = -32046 as const;
/** A typed mob announcement refusal; `kind` names it. */
export const ANNOUNCEMENT_REFUSED_CODE = -32047 as const;
/** The named subscription, delivery, source or mob does not exist here. */
export const ANNOUNCEMENT_NOT_FOUND_CODE = -32048 as const;

/**
 * Raised when the caller passes an `after_seq` past the current ledger
 * frontier. The server's `error.data` payload carries `after_cursor` and
 * `latest_cursor` — use the latter to rewind and resume.
 */
export class MobEventsStaleError extends RpcError {
  constructor(
    message: string,
    readonly afterCursor: number,
    readonly latestCursor: number,
    requestId: string,
    method: string,
    data?: unknown,
  ) {
    super(MOB_EVENTS_STALE_CURSOR_CODE, message, requestId, method, data);
    this.name = "MobEventsStaleError";
  }

  /**
   * Reify a generic {@link RpcError} with code `-32010` into the typed
   * form. Reads `after_cursor` / `latest_cursor` from the JSON-RPC
   * `error.data` payload; missing fields fall back to `0`.
   */
  static fromRpcError(err: RpcError): MobEventsStaleError {
    const payload =
      typeof err.data === "object" && err.data !== null
        ? (err.data as Record<string, unknown>)
        : {};
    const afterCursor = Number(payload.after_cursor ?? 0);
    const latestCursor = Number(payload.latest_cursor ?? 0);
    return new MobEventsStaleError(
      err.message,
      Number.isFinite(afterCursor) ? afterCursor : 0,
      Number.isFinite(latestCursor) ? latestCursor : 0,
      err.requestId,
      err.method,
      err.data,
    );
  }
}

/**
 * The cursor a `-32063` refusal names to read on with: the gateway's
 * `data.resume_after_seq`, or, for data without the member, what the
 * gateway would name (one below the oldest row kept; none for a log that
 * holds no row).
 */
function namedResumeAfterSeq(data: unknown, earliestRetainedSeq: number): number | undefined {
  const derived = earliestRetainedSeq > 0 ? earliestRetainedSeq - 1 : undefined;
  if (typeof data !== "object" || data === null || !("resume_after_seq" in data)) {
    return derived;
  }
  const named = (data as Record<string, unknown>).resume_after_seq;
  if (named === null) return undefined;
  return typeof named === "number" && Number.isInteger(named) && named >= 0 ? named : derived;
}

/**
 * Raised by `queryEvents` when the event log refuses the query's cursor
 * instead of answering it short (`-32063`).
 *
 * One of its two subclasses is raised: {@link EventLogHistoryTrimmedError}
 * when rows are missing, and {@link EventLogCursorAheadError} when the
 * cursor is not of this log. Test for this class
 * ({@link isEventLogCursorRefusedError}) to handle both the same way: pass
 * `resumeAfterSeq` as the next query's `afterSeq`.
 *
 * `afterSeq` is the query's cursor (0 for a query that had none),
 * `earliestRetainedSeq` and `latestSeq` are the oldest and the newest row
 * the log holds (0 when it holds none), and `resumeAfterSeq` is the cursor
 * the gateway names to read on with: one below the oldest row the log
 * holds, so the next query starts at that row, or `undefined` when the log
 * holds no row, which means: send no `afterSeq`. A query with it is not
 * refused again unless further rows were dropped meanwhile.
 */
export class EventLogCursorRefusedError extends RpcError {
  /** The `afterSeq` to read on with; `undefined`: send none. */
  readonly resumeAfterSeq: number | undefined;

  constructor(
    message: string,
    readonly afterSeq: number,
    readonly earliestRetainedSeq: number,
    readonly latestSeq: number,
    requestId: string,
    method: string,
    data?: unknown,
  ) {
    super(EVENT_LOG_CURSOR_REFUSED_CODE, message, requestId, method, data);
    this.name = "EventLogCursorRefusedError";
    this.resumeAfterSeq = namedResumeAfterSeq(data, earliestRetainedSeq);
  }

  /**
   * Reify a `-32063` {@link RpcError} into the typed form its `data.kind`
   * names. A kind this SDK does not list returns `null`: the error stays
   * the plain {@link RpcError}.
   */
  static fromRpcError(err: RpcError): EventLogCursorRefusedError | null {
    const payload =
      typeof err.data === "object" && err.data !== null
        ? (err.data as Record<string, unknown>)
        : {};
    const seq = (key: string): number => {
      const value = payload[key];
      return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : 0;
    };
    const fields = [
      err.message,
      seq("after_seq"),
      seq("earliest_retained_seq"),
      seq("latest_seq"),
      err.requestId,
      err.method,
      err.data,
    ] as const;
    if (payload.kind === EVENT_LOG_HISTORY_TRIMMED_KIND) {
      return new EventLogHistoryTrimmedError(...fields);
    }
    if (payload.kind === EVENT_LOG_CURSOR_AHEAD_KIND) {
      return new EventLogCursorAheadError(...fields);
    }
    return null;
  }
}

/**
 * Rows the query could have selected are no longer kept.
 *
 * The event log keeps its newest rows within its limits. A reader whose
 * `afterSeq` lies before a dropped row of its selection has lost rows, and
 * is told so here. So is a query sent with `requireComplete` and no cursor
 * when rows of its selection were dropped (`afterSeq` is then 0).
 * `resumeAfterSeq` is one below the oldest row kept: a query with it reads
 * on from that row.
 */
export class EventLogHistoryTrimmedError extends EventLogCursorRefusedError {
  constructor(
    message: string,
    afterSeq: number,
    earliestRetainedSeq: number,
    latestSeq: number,
    requestId: string,
    method: string,
    data?: unknown,
  ) {
    super(message, afterSeq, earliestRetainedSeq, latestSeq, requestId, method, data);
    this.name = "EventLogHistoryTrimmedError";
  }
}

/**
 * The query's `afterSeq` is past the newest row of the event log.
 *
 * The cursor is not of this log: it was kept from a gateway process that has
 * since stopped, for one, and the rows that process logged after it are
 * gone. `resumeAfterSeq` reads every row this log holds: one below its
 * oldest row, or `undefined` (send no `afterSeq`) while it holds no row.
 */
export class EventLogCursorAheadError extends EventLogCursorRefusedError {
  constructor(
    message: string,
    afterSeq: number,
    earliestRetainedSeq: number,
    latestSeq: number,
    requestId: string,
    method: string,
    data?: unknown,
  ) {
    super(message, afterSeq, earliestRetainedSeq, latestSeq, requestId, method, data);
    this.name = "EventLogCursorAheadError";
  }
}

// -- Capability errors ----------------------------------------------------

/** Raised when a requested capability is not available on the runtime. */
export class CapabilityUnavailableError extends RpcError {
  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(CAPABILITY_UNAVAILABLE_CODE, message, requestId, method, data);
    this.name = "CapabilityUnavailableError";
  }
}

/**
 * A send's `expectedSpecDigest` no longer names the identity's registered
 * row. The gateway checks it under the identity's lifecycle lock before
 * delivery, so nothing was submitted.
 */
export class RegisteredSpecChangedError extends RpcError {
  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(REGISTERED_SPEC_CHANGED_CODE, message, requestId, method, data);
    this.name = "RegisteredSpecChangedError";
  }
}

/**
 * Raised when a scoped dispatch's saved delivery scope no longer matches.
 * Nothing was submitted and the delivery was not retargeted to the
 * identity's current binding. `mismatch` names the atom that moved:
 * `runtime_id`, `generation`, `lease_fencing_token`, `member` or
 * `member_binding` (the member's session, incarnation or fence, or the
 * mob's incarnation). Recover an earlier attempt under the same scope with
 * `recoverDelivery`, never by redispatching to a fresh scope.
 */
export class StaleScopeError extends RpcError {
  readonly mismatch: string | null;

  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(STALE_DELIVERY_SCOPE_CODE, message, requestId, method, data);
    this.name = "StaleScopeError";
    const mismatch =
      data !== null && typeof data === "object"
        ? (data as Record<string, unknown>).mismatch
        : undefined;
    this.mismatch = typeof mismatch === "string" ? mismatch : null;
  }
}

export class MemoryBackendUnavailableError extends RpcError {
  constructor(
    message: string,
    requestId: string,
    method: string,
    data?: unknown,
  ) {
    super(MEMORY_BACKEND_UNAVAILABLE_CODE, message, requestId, method, data);
    this.name = "MemoryBackendUnavailableError";
  }
}

export class ConsoleTimelineReplayUnavailableError extends RpcError {
  constructor(
    message: string,
    requestId: string,
    method: string,
    data?: unknown,
  ) {
    super(CONSOLE_TIMELINE_REPLAY_UNAVAILABLE_CODE, message, requestId, method, data);
    this.name = "ConsoleTimelineReplayUnavailableError";
  }
}

/**
 * The gateway's storage cannot serve this call.
 *
 * At start the refusals are deliberate (storage-unification fail-closed
 * posture): file-name twins (e.g. `sessions.sqlite3` beside `sessions.db`)
 * the layout will not pick between, a session/runtime/blob/metadata/console
 * store that failed to open where older gateways silently fell back to
 * in-memory, or an uncreatable state root. The message names the
 * remediation: run the storage doctor (`meta/storage/doctor`) for twins, fix
 * the database file, or declare the ephemeral choice explicitly (e.g.
 * `runtimeStore.memory()`).
 *
 * After `storage-migrate-native`, the gateway's first boot carries out the
 * migration's first-boot manifest, and `kind` names its refusals:
 * - `"first_boot_manifest_unreadable"`: the manifest at `path` cannot be
 *   read, so no identity wakes;
 * - `"first_boot_row_refused"`: Core contradicts the manifest row for
 *   `identity` (`rowKind`, `manifestSession` and `coreSession` say how), so
 *   that identity's wakes and sends are refused;
 * - `"first_boot_row_pending"`: `operation` (`"reset"`, `"delete_identity"`
 *   or a delivery verb) waits until the row for `identity` is carried out.
 *   `waitingFor` says what it waits for, and `remedy` what to do:
 *   `"add_to_roster"` (no roster lists the identity) or `"wake_identity"`
 *   (the roster lists it and its row waits to be carried out). Retryable.
 *
 * A send, a dispatch or a member mutation by a name the gateway has not
 * registered whose record Core cannot read (written by a newer release, or
 * contradicted by the mob's journal) is refused for good with `kind`
 * `"identity_name_unreadable"`, the name in `identity` and `remedy`
 * `"repair_or_upgrade"`: repair the mob's store, or run a release that reads
 * the record.
 *
 * `retryable` is `true` only when the gateway says so. The other fields are
 * `null` when the gateway did not send them; the full refusal stays
 * available as `data`.
 */
export class StorageResolutionError extends RpcError {
  readonly kind: string | null;
  readonly identity: string | null;
  readonly rowKind: string | null;
  readonly manifestSession: string | null;
  readonly coreSession: string | null;
  readonly operation: string | null;
  readonly path: string | null;
  readonly waitingFor: string | null;
  readonly remedy: string | null;
  readonly retryable: boolean;

  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(STORAGE_RESOLUTION_CODE, message, requestId, method, data);
    this.name = "StorageResolutionError";
    this.kind = dataString(data, "kind");
    this.identity = dataString(data, "identity");
    this.rowKind = dataString(data, "row_kind");
    this.manifestSession = dataString(data, "manifest_session");
    this.coreSession = dataString(data, "core_session");
    this.operation = dataString(data, "operation");
    this.path = dataString(data, "path");
    this.waitingFor = dataString(data, "waiting_for");
    this.remedy = dataString(data, "remedy");
    this.retryable =
      typeof data === "object" &&
      data !== null &&
      (data as Record<string, unknown>).retryable === true;
  }
}

/**
 * An ordinary request reached the gateway before `meta/init` settled. The
 * gateway serves ordinary requests only after init settles and refuses
 * earlier ones at once; startup provider callbacks must not issue ordinary
 * runtime RPCs on the runtime that is starting.
 */
export class InitInProgressError extends RpcError {
  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(INIT_IN_PROGRESS_CODE, message, requestId, method, data);
    this.name = "InitInProgressError";
  }
}

/**
 * The kinds of composition provenance refusal the gateway sends. A newer
 * gateway may send a kind not listed here, so `kind` is typed to admit any
 * string.
 */
export type CompositionProvenanceRefusalKind =
  | "divergent"
  | "candidate_divergent"
  | "created_by_rehearsal"
  | "missing"
  | "unreadable"
  | "malformed"
  | "unsupported_version"
  | "not_recorded"
  | "unproven_storage";

/**
 * Raised when the gateway refuses to start over the mob's composition
 * provenance.
 *
 * A persistent mob storage records the composition it was created for, and a
 * launch whose composition cannot be proven to match it is refused before the
 * mob actuates. The message names the remedy. `kind` names the refusal:
 *
 * - `"divergent"`: the supplied definition differs from the one recorded for
 *   the storage (revert the change, or move the stored definition with
 *   `MetaBuilder.declareSpecUpdate(expectedRevision)`);
 * - `"candidate_divergent"`: a candidate launch supplied a definition that
 *   differs from the stored one it would boot. Only a gateway launched with
 *   `runtime_options.mob_composition.authority = "candidate"` raises it,
 *   which this builder never sends; the gateway option
 *   `runtime_options.mob_composition.candidate_definition = "stored"`
 *   acknowledges the stored definition;
 * - `"created_by_rehearsal"`: the storage was created by a launch that did
 *   not speak for the durable composition;
 * - `"unreadable"`, `"malformed"`, `"unsupported_version"` or
 *   `"not_recorded"`: the provenance record beside the storage is unusable,
 *   or could not be written;
 * - `"missing"`: no provenance record beside non-empty storage. The gateway
 *   does not raise it today (an authoritative launch adopts and records the
 *   definition instead); library callers can see it;
 * - `"unproven_storage"`: non-empty storage with nothing declared about it.
 *
 * `kind` is `null` when the gateway sent no refusal data. `fields` lists the
 * diverged definition fields as dotted paths (`profiles.lead.tools.deny`);
 * it is empty unless the kind is `divergent` or `candidate_divergent`. The
 * full refusal stays available as `data`.
 */
export class CompositionProvenanceError extends RpcError {
  readonly kind: CompositionProvenanceRefusalKind | (string & {}) | null;
  readonly fields: readonly string[];

  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(COMPOSITION_PROVENANCE_CODE, message, requestId, method, data);
    this.name = "CompositionProvenanceError";
    const refusal =
      typeof data === "object" && data !== null && !Array.isArray(data)
        ? (data as Record<string, unknown>)
        : {};
    this.kind = typeof refusal.kind === "string" ? refusal.kind : null;
    this.fields = Array.isArray(refusal.fields)
      ? refusal.fields.filter((field): field is string => typeof field === "string")
      : [];
  }
}

/**
 * Raised when a member needs a runtime reload before it accepts work.
 *
 * `meta/force_cancel_member` answers meerkat's typed refusal (code `-32029`,
 * data `kind` `"mob_member_reload_required"`) for a member whose runtime
 * registration cannot serve work. Both must match; any other `-32029` answer
 * stays a plain `RpcError`. `memberId` and
 * `reason` come from the refusal's data, and `requiredAction` names meerkat's
 * repair, `"reload_member_registration"`. Each is `null` when the gateway sent
 * no such field; the full refusal stays available as `data`.
 */
export class MemberReloadRequiredError extends RpcError {
  readonly memberId: string | null;
  readonly reason: string | null;
  readonly requiredAction: string | null;

  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(MEMBER_RELOAD_REQUIRED_CODE, message, requestId, method, data);
    this.name = "MemberReloadRequiredError";
    const refusal =
      typeof data === "object" && data !== null && !Array.isArray(data)
        ? (data as Record<string, unknown>)
        : {};
    this.memberId = typeof refusal.member_id === "string" ? refusal.member_id : null;
    this.reason = typeof refusal.reason === "string" ? refusal.reason : null;
    this.requiredAction =
      typeof refusal.required_action === "string" ? refusal.required_action : null;
  }
}

/**
 * `meta/run_flow` refused its `roleTargets`; no run started.
 *
 * The gateway answers invalid params (`-32602`) with data `kind`
 * `"flow_role_targets_refused"`; both must match, and any other `-32602`
 * answer stays a plain {@link RpcError}. `flowId` names the flow, and
 * `refusal` is meerkat's typed refusal: its `kind` is one of
 * {@link FLOW_ROLE_TARGET_REFUSAL_KINDS} (`role_not_in_flow`, `role_unbound`,
 * `quorum_exceeds_bound_set`, `not_a_member`, `role_mismatch`, `not_active`)
 * beside the role, member and other fields that kind names. `refusalKind` is
 * that `kind`, `null` when the gateway sent none.
 */
export class FlowRoleTargetsRefusedError extends RpcError {
  readonly flowId: string | null;
  readonly refusal: Readonly<Record<string, unknown>>;
  readonly refusalKind: string | null;

  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(-32602, message, requestId, method, data);
    this.name = "FlowRoleTargetsRefusedError";
    const payload =
      typeof data === "object" && data !== null && !Array.isArray(data)
        ? (data as Record<string, unknown>)
        : {};
    this.flowId = typeof payload.flow_id === "string" ? payload.flow_id : null;
    const refusal = payload.refusal;
    this.refusal =
      typeof refusal === "object" && refusal !== null && !Array.isArray(refusal)
        ? { ...(refusal as Record<string, unknown>) }
        : {};
    this.refusalKind =
      typeof this.refusal.kind === "string" ? this.refusal.kind : null;
  }
}

/**
 * `meta/prune_member_system_rows` refused a row it names; nothing was
 * written.
 *
 * The gateway answers invalid params (`-32602`) with data `kind`
 * `"system_row_prune_refused"`; both must match, and any other `-32602`
 * answer stays a plain {@link RpcError}. `index` is the refused row's index
 * and `cause` one of {@link SYSTEM_ROW_PRUNE_REFUSAL_CAUSES}, each `null`
 * when the gateway sent none. A `digest_mismatch` means the transcript
 * changed since your history read: read it again.
 */
export class SystemRowPruneRefusedError extends RpcError {
  readonly index: number | null;
  readonly cause: string | null;

  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(-32602, message, requestId, method, data);
    this.name = "SystemRowPruneRefusedError";
    const payload =
      typeof data === "object" && data !== null && !Array.isArray(data)
        ? (data as Record<string, unknown>)
        : {};
    this.index = typeof payload.index === "number" ? payload.index : null;
    this.cause = typeof payload.cause === "string" ? payload.cause : null;
  }
}

/**
 * `meta/prune_member_system_rows` refused a stale `expected_parent_revision`;
 * nothing was written.
 *
 * The gateway answers invalid params (`-32602`) with data `kind`
 * `"transcript_revision_conflict"`; both must match, and any other `-32602`
 * answer stays a plain {@link RpcError}. `expected` is the revision you
 * passed and `actual` the session's current one, each `null` when the
 * gateway sent none. The transcript changed since you read it, because a
 * turn ran or another edit committed: read the member history again before
 * you name rows or a revision.
 */
export class TranscriptRevisionConflictError extends RpcError {
  readonly expected: string | null;
  readonly actual: string | null;

  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(-32602, message, requestId, method, data);
    this.name = "TranscriptRevisionConflictError";
    const payload =
      typeof data === "object" && data !== null && !Array.isArray(data)
        ? (data as Record<string, unknown>)
        : {};
    this.expected = typeof payload.expected === "string" ? payload.expected : null;
    this.actual = typeof payload.actual === "string" ? payload.actual : null;
  }
}

/**
 * A `meta/tool_grants/*` request was refused; nothing changed.
 *
 * The gateway answers invalid params (`-32602`) with data `kind`
 * `"tool_grant_request_refused"`; both must match, and any other `-32602`
 * answer stays a plain {@link RpcError}. `refusal` is Meerkat's typed
 * refusal: its `kind` is one of {@link TOOL_GRANT_REQUEST_REFUSAL_KINDS} (for
 * example `subject_unknown`, `target_not_gated`, `invalid_window` or
 * `not_found` with its `grant_id`). `refusalKind` is that `kind`, `null` when
 * the gateway sent none.
 */
export class ToolGrantRequestRefusedError extends RpcError {
  readonly refusal: Record<string, unknown>;
  readonly refusalKind: string | null;

  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(-32602, message, requestId, method, data);
    this.name = "ToolGrantRequestRefusedError";
    const payload =
      typeof data === "object" && data !== null && !Array.isArray(data)
        ? (data as Record<string, unknown>)
        : {};
    const refusal = payload.tool_grant_request_refusal;
    this.refusal =
      typeof refusal === "object" && refusal !== null && !Array.isArray(refusal)
        ? { ...(refusal as Record<string, unknown>) }
        : {};
    this.refusalKind = typeof this.refusal.kind === "string" ? this.refusal.kind : null;
  }
}

/**
 * What a `decision_field_invalid` refusal names: the field at fault, one of
 * {@link DECISION_FIELD_NAMES}; for `answer`, one entry of `answers`, the
 * question that entry answers (`null` for every other field); and the rule
 * the field breaks, one of {@link DECISION_FIELD_REASONS}.
 */
export interface DecisionFieldRefusal {
  readonly field: DecisionFieldName;
  readonly questionId: string | null;
  readonly reason: DecisionFieldReason;
}

/**
 * What `data` names; `null` unless it is of kind `decision_field_invalid`
 * and names a field and a rule of this SDK's vocabularies (an `answer` with
 * the question it answers).
 */
export function parseDecisionFieldRefusal(data: unknown): DecisionFieldRefusal | null {
  if (typeof data !== "object" || data === null || Array.isArray(data)) return null;
  const payload = data as Record<string, unknown>;
  if (payload.kind !== DECISION_FIELD_INVALID_KIND) return null;
  const named = payload.field;
  if (typeof named !== "object" || named === null || Array.isArray(named)) return null;
  const { name, question_id: answered } = named as Record<string, unknown>;
  const reason = payload.reason;
  if (typeof name !== "string" || !DECISION_FIELD_NAMES.has(name)) return null;
  if (typeof reason !== "string" || !DECISION_FIELD_REASONS.has(reason)) return null;
  if (name === "answer" && typeof answered !== "string") return null;
  return {
    field: name as DecisionFieldName,
    questionId: name === "answer" ? (answered as string) : null,
    reason: reason as DecisionFieldReason,
  };
}

/**
 * `meta/gating/decide` refused a request for an open question set or alert
 * that is at fault in one field. Nothing was decided or recorded: the
 * decision is as it was held, and the same `pending_id` takes the corrected
 * request.
 *
 * The gateway answers invalid params (`-32602`) with data `kind`
 * `"decision_field_invalid"`, the field (`field`, an object tagged by `name`)
 * and the rule the field breaks (`reason`). `field` is the name of the field
 * at fault, one of {@link DECISION_FIELD_NAMES}; for `answer`, one entry of
 * `answers`, `questionId` is the question that entry answers, and it is
 * `null` for every other field. `reason` is the rule, one of
 * {@link DECISION_FIELD_REASONS}. `refusal` holds the three.
 *
 * Both vocabularies are closed, and this error is raised only for a field
 * and a rule of them. An answer that names a field or a rule this SDK does
 * not list, as a later gateway may, stays a plain {@link RpcError} with the
 * gateway's `data` kept, as does any other `-32602` answer.
 *
 * A decision that is no longer open, and a caller who may not decide, are
 * refused in their own ways and name no field: this error says the decision
 * was open when the gateway read the request.
 */
export class DecisionFieldInvalidError extends RpcError {
  readonly field: DecisionFieldName;
  readonly questionId: string | null;
  readonly reason: DecisionFieldReason;

  constructor(
    message: string,
    readonly refusal: DecisionFieldRefusal,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(-32602, message, requestId, method, data);
    this.name = "DecisionFieldInvalidError";
    this.field = refusal.field;
    this.questionId = refusal.questionId;
    this.reason = refusal.reason;
  }
}

/**
 * Why a request of the long-term agent family was refused.
 *
 * `kind` is one of {@link IDENTITY_REFUSAL_KINDS}
 * ({@link IdentityRefusalKind}). `field` is the request field the refusal
 * concerns, as a path into the request as the wire names it
 * (`agents[1].name`, `set.labels`, `peers_add[0]`, `name`); `null` for the
 * request as a whole. `detail` says what was wrong and what to send
 * instead, in one sentence. `retryable` says whether the same request may
 * succeed later unchanged (`null` when the gateway did not say). `details`
 * holds the kind's own members, under the wire's names: for example
 * `current_digest` and `current_revision` for `stale_spec`, `by` for
 * `name_taken`, `reason` for `not_adoptable`, `change` for `change_denied`.
 *
 * The vocabulary is closed, and a gateway newer than this SDK may still send
 * a kind this SDK does not list. It reaches you as the same type with its
 * token in `kind` and `knownKind` false: handle it as a refusal you do not
 * know, by `retryable` and `detail`.
 */
export interface IdentityRefusal {
  readonly kind: IdentityRefusalKind | (string & {});
  /** Whether `kind` is one of {@link IDENTITY_REFUSAL_KINDS}. */
  readonly knownKind: boolean;
  readonly field: string | null;
  readonly detail: string | null;
  readonly retryable: boolean | null;
  readonly details: Readonly<Record<string, unknown>>;
}

/** The members of a refusal that are not the kind's own details. */
const IDENTITY_REFUSAL_MEMBERS: ReadonlySet<string> = new Set([
  "kind",
  "field",
  "detail",
  "retryable",
  "outcome",
]);

/**
 * The refusal `data` carries; `null` unless it is an object whose `kind` is
 * text.
 */
export function parseIdentityRefusal(data: unknown): IdentityRefusal | null {
  if (typeof data !== "object" || data === null || Array.isArray(data)) return null;
  const payload = data as Record<string, unknown>;
  const kind = payload.kind;
  if (typeof kind !== "string") return null;
  const details: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(payload)) {
    if (!IDENTITY_REFUSAL_MEMBERS.has(key)) details[key] = value;
  }
  return {
    kind,
    knownKind: IDENTITY_REFUSAL_KINDS.has(kind),
    field: typeof payload.field === "string" ? payload.field : null,
    detail: typeof payload.detail === "string" ? payload.detail : null,
    retryable: typeof payload.retryable === "boolean" ? payload.retryable : null,
    details,
  };
}

/**
 * The long-term agent family (`meta/identity/*`) refused a request; nothing
 * of it was written.
 *
 * This is the one refusal error of the family: every call of
 * `MetaRuntime.identities` rejects with it for every refusal. The gateway
 * answers {@link IDENTITY_REFUSED_CODE} with the typed refusal as the error
 * data; both must match, and any other answer stays a plain
 * {@link RpcError}. `refusal` is the {@link IdentityRefusal}; `kind`,
 * `knownKind`, `field`, `detail`, `retryable` and `details` read it, and
 * `detail` is the error's message when the gateway sent no sentence. A kind
 * newer than this SDK is still this error, with its token in `kind` and
 * `knownKind` false. Params the gateway cannot read are this error with
 * kind `invalid_request`.
 *
 * One refusal is not this error: on a candidate launch every write of the
 * family is refused before the family is reached, with the gateway-wide
 * `-32047`, which keeps the class the SDK gives that code
 * ({@link AnnouncementRefusedError}, `kind` `candidate_launch`).
 */
export class IdentityRefusedError extends RpcError {
  readonly kind: IdentityRefusalKind | (string & {});
  readonly knownKind: boolean;
  readonly field: string | null;
  readonly detail: string;
  readonly retryable: boolean | null;
  readonly details: Readonly<Record<string, unknown>>;

  constructor(
    message: string,
    readonly refusal: IdentityRefusal,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(IDENTITY_REFUSED_CODE, message, requestId, method, data);
    this.name = "IdentityRefusedError";
    this.kind = refusal.kind;
    this.knownKind = refusal.knownKind;
    this.field = refusal.field;
    this.detail = refusal.detail ?? message;
    this.retryable = refusal.retryable;
    this.details = refusal.details;
  }
}

/**
 * A hosting call (`meta/mobs/*`) refused a request of its own; nothing of it
 * was done. The error data is the typed refusal: `{kind, mob_id, retryable,
 * detail}`.
 */
export const MOB_HOSTING_REFUSED_CODE = -32059 as const;
/**
 * The hosting refusal kinds, a closed vocabulary: a new kind is a breaking
 * change. `mob_exists`: a create under an id a mob of this host has, loaded
 * or not. `invalid_mob_id`: a create whose definition names an id no mob of
 * this host can have. `default_mob`: a destroy, a redefinition, a stop or a
 * resume of the mob the launch names. `mob_not_stopped`: a redefinition of
 * a mob that is not stopped (a definition is changed on a stopped mob).
 * `mob_busy`: a redefinition of a stopped mob that does not close for the
 * change; the one kind with `retryable` true, and its detail ends with
 * `held: ` and one closed word for each thing held (`work`, `roster`,
 * `owner`), or the word `unanswered`.
 */
export const MOB_HOSTING_REFUSAL_KIND_TOKENS = [
  "mob_exists",
  "invalid_mob_id",
  "default_mob",
  "mob_not_stopped",
  "mob_busy",
] as const;
/** One kind of the closed hosting refusal vocabulary. */
export type MobHostingRefusalKind = (typeof MOB_HOSTING_REFUSAL_KIND_TOKENS)[number];
/** The hosting refusal kinds, as a set. */
export const MOB_HOSTING_REFUSAL_KINDS: ReadonlySet<string> = new Set(
  MOB_HOSTING_REFUSAL_KIND_TOKENS,
);
/** Whether `kind` is one of {@link MOB_HOSTING_REFUSAL_KINDS}. */
export function isMobHostingRefusalKind(kind: string): kind is MobHostingRefusalKind {
  return MOB_HOSTING_REFUSAL_KINDS.has(kind);
}

/**
 * Why a hosting call (`meta/mobs/*`) was refused.
 *
 * `kind` is one of {@link MOB_HOSTING_REFUSAL_KINDS}
 * ({@link MobHostingRefusalKind}). `mobId` is the mob the refusal is about.
 * `detail` says what was wrong, in one sentence. `retryable` says whether
 * the same request may succeed later unchanged (`null` when the gateway did
 * not say). `details` holds any other member the gateway sent, under the
 * wire's names.
 *
 * The vocabulary is closed, and a gateway newer than this SDK may still send
 * a kind this SDK does not list. It reaches you as the same type with its
 * token in `kind` and `knownKind` false: handle it as a refusal you do not
 * know, by `retryable` and `detail`.
 */
export interface MobHostingRefusal {
  readonly kind: MobHostingRefusalKind | (string & {});
  /** Whether `kind` is one of {@link MOB_HOSTING_REFUSAL_KINDS}. */
  readonly knownKind: boolean;
  readonly mobId: string | null;
  readonly detail: string | null;
  readonly retryable: boolean | null;
  readonly details: Readonly<Record<string, unknown>>;
}

/** The members of a hosting refusal that are not the kind's own details. */
const MOB_HOSTING_REFUSAL_MEMBERS: ReadonlySet<string> = new Set([
  "kind",
  "mob_id",
  "retryable",
  "detail",
]);

/**
 * The hosting refusal `data` carries; `null` unless it is an object whose
 * `kind` is text.
 */
export function parseMobHostingRefusal(data: unknown): MobHostingRefusal | null {
  if (typeof data !== "object" || data === null || Array.isArray(data)) return null;
  const payload = data as Record<string, unknown>;
  const kind = payload.kind;
  if (typeof kind !== "string") return null;
  const details: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(payload)) {
    if (!MOB_HOSTING_REFUSAL_MEMBERS.has(key)) details[key] = value;
  }
  return {
    kind,
    knownKind: MOB_HOSTING_REFUSAL_KINDS.has(kind),
    mobId: typeof payload.mob_id === "string" ? payload.mob_id : null,
    detail: typeof payload.detail === "string" ? payload.detail : null,
    retryable: typeof payload.retryable === "boolean" ? payload.retryable : null,
    details,
  };
}

/**
 * A hosting call (`meta/mobs/*`) was refused; nothing of it was done.
 *
 * This is the one refusal error of those calls: `MetaRuntime.mobs` rejects
 * with it for each of their own refusals. The gateway answers
 * {@link MOB_HOSTING_REFUSED_CODE} with the typed refusal as the error data;
 * both must match, and any other answer stays a plain {@link RpcError}.
 * `refusal` is the {@link MobHostingRefusal}; `kind`, `knownKind`, `mobId`,
 * `detail`, `retryable` and `details` read it, and `detail` is the error's
 * message when the gateway sent no sentence. A kind newer than this SDK is
 * still this error, with its token in `kind` and `knownKind` false.
 *
 * Other answers of those calls keep the form they have elsewhere: a mob the
 * host does not have is a plain {@link RpcError} (`-32602`, data `kind`
 * `foreign_mob_target`), and a mob definition that does not parse is
 * JSON-RPC invalid params.
 */
export class MobHostingRefusedError extends RpcError {
  readonly kind: MobHostingRefusalKind | (string & {});
  readonly knownKind: boolean;
  readonly mobId: string | null;
  readonly detail: string;
  readonly retryable: boolean | null;
  readonly details: Readonly<Record<string, unknown>>;

  constructor(
    message: string,
    readonly refusal: MobHostingRefusal,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(MOB_HOSTING_REFUSED_CODE, message, requestId, method, data);
    this.name = "MobHostingRefusedError";
    this.kind = refusal.kind;
    this.knownKind = refusal.knownKind;
    this.mobId = refusal.mobId;
    this.detail = refusal.detail ?? message;
    this.retryable = refusal.retryable;
    this.details = refusal.details;
  }
}

/**
 * An order call (`meta/workgraph/orders/*`) was refused by Core's order
 * service; nothing of it was written. One number for every refusal: the
 * error data is `{kind, ...the refusal's own fields}` and `kind` is Core's
 * refusal code.
 */
export const WORK_ORDER_REFUSED_CODE = -32061 as const;
/**
 * Core's refusal codes, as this SDK knows them. The list is Core's and may
 * gain codes: a code this SDK does not list is still the refusal, with its
 * token in `kind` and `knownKind` false.
 */
export const WORK_ORDER_REFUSAL_KIND_TOKENS = [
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
] as const;
/** One refusal code this SDK knows. */
export type WorkOrderRefusalKind = (typeof WORK_ORDER_REFUSAL_KIND_TOKENS)[number];
/** The refusal codes this SDK knows, as a set. */
export const WORK_ORDER_REFUSAL_KINDS: ReadonlySet<string> = new Set(
  WORK_ORDER_REFUSAL_KIND_TOKENS,
);
/** Whether `kind` is one of {@link WORK_ORDER_REFUSAL_KINDS}. */
export function isWorkOrderRefusalKind(kind: string): kind is WorkOrderRefusalKind {
  return WORK_ORDER_REFUSAL_KINDS.has(kind);
}

/**
 * Why Core's order service refused an order call
 * (`meta/workgraph/orders/*`).
 *
 * `kind` is Core's refusal code, one of {@link WORK_ORDER_REFUSAL_KINDS}.
 * `details` holds the refusal's own fields under the wire's names: for
 * example `order_id`, `expected` and `current` for `stale_order_version`;
 * `order_id`, `state`, `version` and `holder` for `order_state_mismatch`;
 * `order_id` for `order_not_found`; none for `authority_not_live`.
 *
 * The list of codes is Core's and may gain codes. A code this SDK does not
 * list reaches you as the same type with its token in `kind` and
 * `knownKind` false: it is never an error of another type and never read as
 * a code this SDK knows. Decide by `kind` and `details`; the error's
 * message is for display only.
 */
export interface WorkOrderRefusal {
  readonly kind: WorkOrderRefusalKind | (string & {});
  /** Whether `kind` is one of {@link WORK_ORDER_REFUSAL_KINDS}. */
  readonly knownKind: boolean;
  readonly details: Readonly<Record<string, unknown>>;
}

/**
 * The order refusal `data` carries; `null` unless it is an object whose
 * `kind` is text.
 */
export function parseWorkOrderRefusal(data: unknown): WorkOrderRefusal | null {
  if (typeof data !== "object" || data === null || Array.isArray(data)) return null;
  const payload = data as Record<string, unknown>;
  const kind = payload.kind;
  if (typeof kind !== "string") return null;
  const details: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(payload)) {
    if (key !== "kind") details[key] = value;
  }
  return { kind, knownKind: WORK_ORDER_REFUSAL_KINDS.has(kind), details };
}

/**
 * Core's order service refused an order call (`meta/workgraph/orders/*`);
 * nothing of it was written.
 *
 * This is the one refusal error of those calls. The gateway answers
 * {@link WORK_ORDER_REFUSED_CODE} with the refusal as the error data; both
 * must match, and any other answer stays a plain {@link RpcError}.
 * `refusal` is the {@link WorkOrderRefusal}; `kind`, `knownKind` and
 * `details` read it. A kind this SDK does not list is still this error.
 *
 * Every failure on the acceptor's side of a new offer is one answer,
 * `authority_not_live`, whatever its cause: a name no member holds, a
 * member no apply of the exchange declaration has reached, a member the
 * caller may not see. Why a declared member takes no offer is read on the
 * host's side, with `workgraphExchangesGet`.
 *
 * `authority_not_known` is another answer and says nothing about either
 * party: the host could not read, at that moment, what the call stands on
 * (a mob it has not loaded and cannot read, a load in flight). Nothing was
 * written and no key was recorded: the same call with the same
 * `operationKey` may be made again. A call made while the mob's roster is
 * being changed (for example, a member is being placed or retired) can be
 * answered so: an offer, for one, is admitted under the same key once the
 * change is over. So can an offer or an accept where the host could not
 * read a member's seat or how the member stands under the exchange
 * declaration, and an offer to a member of a mob while an apply that names
 * a new acceptor in that mob is being recorded.
 *
 * A key that was already recorded with other content is not a refusal: it
 * is the outcome `conflict`. Params the gateway cannot read are JSON-RPC
 * invalid params (`-32602`), and a WorkGraph failure that is no refusal
 * keeps its own code with data `kind` `workgraph_error`: both stay plain
 * {@link RpcError}.
 */
export class WorkOrderRefusedError extends RpcError {
  readonly kind: WorkOrderRefusalKind | (string & {});
  readonly knownKind: boolean;
  readonly details: Readonly<Record<string, unknown>>;

  constructor(
    message: string,
    readonly refusal: WorkOrderRefusal,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(WORK_ORDER_REFUSED_CODE, message, requestId, method, data);
    this.name = "WorkOrderRefusedError";
    this.kind = refusal.kind;
    this.knownKind = refusal.knownKind;
    this.details = refusal.details;
  }
}

/**
 * An exchange call (`meta/workgraph/exchanges/*`) was refused or failed. The
 * error data is `{kind, detail, ...the kind's own members}`.
 */
export const WORK_ORDER_EXCHANGE_REFUSED_CODE = -32060 as const;
/**
 * The kinds of an exchange error this SDK knows. Every kind but
 * `exchange_outcome_not_known` says that nothing changed.
 * `exchange_apply_refused`: the apply was refused (`refusal` says why).
 * `exchange_declaration_invalid`: the declaration's text does not read.
 * `exchange_declaration_unreadable`: the stored declaration cannot be read
 * by this release, and nothing is applied over it.
 * `exchange_candidate_launch`: a candidate launch applies nothing.
 * `exchange_records_keep_nothing`: the host's records would not keep a
 * declaration applied at run time; declare it at launch.
 * `exchange_not_recorded`: the declaration could not be recorded; nothing
 * changed, and the gateway makes no apply of it by itself. An apply the
 * gateway still owes for an earlier declaration stays owed.
 * `exchange_outcome_not_known`: the record was written with an outcome that
 * is not known; the rows in `pending` answer unknown until a declaration is
 * applied again. Where an apply's record write, or the swap after it, ended
 * so, the gateway makes that apply again by itself, one attempt
 * each pass; it stays owed until an attempt answers or is refused for what
 * the declaration is, or until an operator's apply answers or ends with no
 * known outcome itself (which takes its place). An operator's apply that
 * is refused, or that answers that nothing was recorded, leaves it owed.
 * The kind is also answered where the apply ended by a fault before
 * anything was marked: nothing is owed then, and the declaration is applied
 * again by the caller.
 * `exchange_seats_not_known`: the apply could not read the seat of a member
 * the declaration names, or of a member of a mob whose every member a row
 * lets offer (`mob` and `member` say which), or the gateway could not read
 * a mob's set at that moment (`mob` alone); nobody was marked, and the
 * same declaration can be applied again.
 */
export const WORK_ORDER_EXCHANGE_ERROR_KIND_TOKENS = [
  "exchange_apply_refused",
  "exchange_declaration_invalid",
  "exchange_declaration_unreadable",
  "exchange_candidate_launch",
  "exchange_records_keep_nothing",
  "exchange_not_recorded",
  "exchange_outcome_not_known",
  "exchange_seats_not_known",
] as const;
/** One kind of an exchange error this SDK knows. */
export type WorkOrderExchangeErrorKind = (typeof WORK_ORDER_EXCHANGE_ERROR_KIND_TOKENS)[number];
/** The exchange error kinds this SDK knows, as a set. */
export const WORK_ORDER_EXCHANGE_ERROR_KINDS: ReadonlySet<string> = new Set(
  WORK_ORDER_EXCHANGE_ERROR_KIND_TOKENS,
);
/**
 * Why an apply was refused (`refusal` of `exchange_apply_refused`): the
 * declaration's revision is lower than the applied one, it has the applied
 * revision and other content, it puts a new row in force while too many
 * withdrawn rows would stand after it, or it holds a row whose other mob
 * is another gateway's, which the gateway does not serve
 * (`route_not_served`).
 */
export const WORK_ORDER_EXCHANGE_APPLY_REFUSAL_TOKENS = [
  "older_revision",
  "other_content",
  "too_many_withdrawn",
  "route_not_served",
] as const;
/** One refusal of an apply this SDK knows. */
export type WorkOrderExchangeApplyRefusal =
  (typeof WORK_ORDER_EXCHANGE_APPLY_REFUSAL_TOKENS)[number];
/** The refusals of an apply this SDK knows, as a set. */
export const WORK_ORDER_EXCHANGE_APPLY_REFUSALS: ReadonlySet<string> = new Set(
  WORK_ORDER_EXCHANGE_APPLY_REFUSAL_TOKENS,
);

/** The members of an exchange error's data that are not the kind's own. */
const WORK_ORDER_EXCHANGE_ERROR_MEMBERS: ReadonlySet<string> = new Set(["kind", "detail"]);

function exchangeErrorData(data: unknown): Record<string, unknown> {
  return typeof data === "object" && data !== null && !Array.isArray(data)
    ? (data as Record<string, unknown>)
    : {};
}

function exchangeWholeNumber(data: unknown, member: string): number | null {
  const value = exchangeErrorData(data)[member];
  return typeof value === "number" && Number.isInteger(value) ? value : null;
}

/**
 * An exchange call (`meta/workgraph/exchanges/*`) was refused or failed.
 *
 * The gateway answers {@link WORK_ORDER_EXCHANGE_REFUSED_CODE} with data
 * whose `kind` says which; both must match, and any other answer stays a
 * plain {@link RpcError}. `kind` is one of
 * {@link WORK_ORDER_EXCHANGE_ERROR_KINDS}; a kind this SDK does not list is
 * still this error, with its token in `kind` and `knownKind` false.
 * `detail` is the gateway's sentence (the error's message when it sent
 * none), for display only. `details` holds the kind's own members under the
 * wire's names.
 *
 * Three kinds have a class of their own:
 * {@link WorkOrderExchangeApplyRefusedError} (`exchange_apply_refused`),
 * {@link WorkOrderExchangeOutcomeNotKnownError}
 * (`exchange_outcome_not_known`) and
 * {@link WorkOrderExchangeSeatsNotKnownError} (`exchange_seats_not_known`).
 * Every known kind but the second says that nothing changed.
 */
export class WorkOrderExchangeError extends RpcError {
  readonly knownKind: boolean;
  readonly detail: string;
  readonly details: Readonly<Record<string, unknown>>;

  constructor(
    message: string,
    readonly kind: WorkOrderExchangeErrorKind | (string & {}),
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(WORK_ORDER_EXCHANGE_REFUSED_CODE, message, requestId, method, data);
    this.name = "WorkOrderExchangeError";
    this.knownKind = WORK_ORDER_EXCHANGE_ERROR_KINDS.has(kind);
    const payload = exchangeErrorData(data);
    this.detail = typeof payload.detail === "string" ? payload.detail : message;
    const details: Record<string, unknown> = {};
    for (const [key, value] of Object.entries(payload)) {
      if (!WORK_ORDER_EXCHANGE_ERROR_MEMBERS.has(key)) details[key] = value;
    }
    this.details = details;
  }
}

/**
 * An apply of an exchange declaration was refused (`kind`
 * `exchange_apply_refused`); nothing changed.
 *
 * `refusal` says why, one of {@link WORK_ORDER_EXCHANGE_APPLY_REFUSALS}:
 * `older_revision` (the declaration's revision is lower than the applied
 * one) and `other_content` (it has the applied revision and other content),
 * both with `appliedRevision`; `too_many_withdrawn` (it puts a new row in
 * force while too many withdrawn rows would stand), with `withdrawn`;
 * `route_not_served` (it holds a row whose other mob is another gateway's,
 * which the gateway does not serve), with `pair`, the id of the first such
 * row. A refusal this SDK does not list is kept as the gateway sent it,
 * with `knownRefusal` false; `null` when the gateway sent none.
 */
export class WorkOrderExchangeApplyRefusedError extends WorkOrderExchangeError {
  readonly refusal: WorkOrderExchangeApplyRefusal | (string & {}) | null;
  readonly knownRefusal: boolean;
  readonly appliedRevision: number | null;
  readonly withdrawn: number | null;
  /** The id of the row a `route_not_served` refusal names; `null` otherwise. */
  readonly pair: string | null;

  constructor(
    message: string,
    kind: WorkOrderExchangeErrorKind | (string & {}),
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(message, kind, requestId, method, data);
    this.name = "WorkOrderExchangeApplyRefusedError";
    const refusal = exchangeErrorData(data).refusal;
    this.refusal = typeof refusal === "string" ? refusal : null;
    this.knownRefusal =
      this.refusal !== null && WORK_ORDER_EXCHANGE_APPLY_REFUSALS.has(this.refusal);
    this.appliedRevision = exchangeWholeNumber(data, "applied_revision");
    this.withdrawn = exchangeWholeNumber(data, "withdrawn");
    const pair = exchangeErrorData(data).pair;
    this.pair = typeof pair === "string" ? pair : null;
  }
}

/**
 * An apply's record was written with an outcome that is not known (`kind`
 * `exchange_outcome_not_known`): the record may hold what was written.
 *
 * `pending` lists the rows the apply changes or removes, each `{pair,
 * generation}`: they answer unknown until a declaration is applied again,
 * which reads the record first. Apply the declaration again; do not read
 * this as "nothing changed".
 */
export class WorkOrderExchangeOutcomeNotKnownError extends WorkOrderExchangeError {
  readonly pending: readonly Readonly<Record<string, unknown>>[];

  constructor(
    message: string,
    kind: WorkOrderExchangeErrorKind | (string & {}),
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(message, kind, requestId, method, data);
    this.name = "WorkOrderExchangeOutcomeNotKnownError";
    const pending = exchangeErrorData(data).pending;
    this.pending = (Array.isArray(pending) ? pending : [])
      .filter(
        (row): row is Record<string, unknown> =>
          typeof row === "object" && row !== null && !Array.isArray(row),
      )
      .map((row) => ({ ...row }));
  }
}

/**
 * An apply could not read the seat of a member its declaration names, or of
 * a member of a mob whose every member a row lets offer (`kind`
 * `exchange_seats_not_known`); nothing changed and nobody was marked.
 *
 * `mob` and `member` name the member whose seat could not be read; `member`
 * can be a name the declaration does not hold. Each is `null` when the
 * gateway sent none. `member` is `null` beside a `mob` where the gateway
 * could not read that mob's set at that moment: that is a fact of the mob,
 * and no member's seat was read. The same declaration can be applied again.
 */
export class WorkOrderExchangeSeatsNotKnownError extends WorkOrderExchangeError {
  readonly mob: string | null;
  readonly member: string | null;

  constructor(
    message: string,
    kind: WorkOrderExchangeErrorKind | (string & {}),
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(message, kind, requestId, method, data);
    this.name = "WorkOrderExchangeSeatsNotKnownError";
    const payload = exchangeErrorData(data);
    this.mob = typeof payload.mob === "string" ? payload.mob : null;
    this.member = typeof payload.member === "string" ? payload.member : null;
  }
}

/**
 * The typed exchange error for the data of a
 * {@link WORK_ORDER_EXCHANGE_REFUSED_CODE} answer; `null` unless the data is
 * an object whose `kind` is text. The class is chosen by `kind` alone; the
 * message is never read.
 */
export function parseWorkOrderExchangeError(
  message: string,
  requestId: string,
  method: string,
  data: unknown,
): WorkOrderExchangeError | null {
  if (typeof data !== "object" || data === null || Array.isArray(data)) return null;
  const kind = (data as Record<string, unknown>).kind;
  if (typeof kind !== "string") return null;
  if (kind === "exchange_apply_refused") {
    return new WorkOrderExchangeApplyRefusedError(message, kind, requestId, method, data);
  }
  if (kind === "exchange_outcome_not_known") {
    return new WorkOrderExchangeOutcomeNotKnownError(message, kind, requestId, method, data);
  }
  if (kind === "exchange_seats_not_known") {
    return new WorkOrderExchangeSeatsNotKnownError(message, kind, requestId, method, data);
  }
  return new WorkOrderExchangeError(message, kind, requestId, method, data);
}

/**
 * A `meta/realm_mcp/*` request was refused; nothing was written.
 *
 * The stdio gateway answers invalid params (`-32602`) with data `kind`
 * `"realm_mcp_refused"`; both must match, and any other `-32602` answer
 * stays a plain {@link RpcError}. `refusal` is the typed refusal: its `kind`
 * is one of {@link REALM_MCP_REFUSAL_KINDS} (for example
 * `generation_conflict` with `expected` and `current`, or
 * `definition_changed`). `refusalKind` is that `kind`, `null` when the
 * gateway sent none. A secret value never appears in it.
 */
export class RealmMcpRefusedError extends RpcError {
  readonly refusal: Record<string, unknown>;
  readonly refusalKind: string | null;

  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(-32602, message, requestId, method, data);
    this.name = "RealmMcpRefusedError";
    const payload =
      typeof data === "object" && data !== null && !Array.isArray(data)
        ? (data as Record<string, unknown>)
        : {};
    const refusal = payload.realm_mcp_refusal;
    this.refusal =
      typeof refusal === "object" && refusal !== null && !Array.isArray(refusal)
        ? { ...(refusal as Record<string, unknown>) }
        : {};
    this.refusalKind = typeof this.refusal.kind === "string" ? this.refusal.kind : null;
  }
}

/**
 * A `meta/realm_mcp/*` write could not be made now: the installation realm's
 * config document or its credential owner could not be held (retry), or the
 * launch's provider credential store did not open (the secret methods).
 * Nothing was written. `-32004` with data `kind` `"realm_mcp_unavailable"`.
 */
export class RealmMcpUnavailableError extends CapabilityUnavailableError {
  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(message, requestId, method, data);
    this.name = "RealmMcpUnavailableError";
  }
}

/**
 * A `meta/realm_mcp/*` write began and its result is not known: read
 * `meta/realm_mcp/servers` again after an install, and repeat the same
 * `set_secret` or `remove_secret`, which settles it. `-32603` with data
 * `kind` `"realm_mcp_outcome_unknown"`.
 */
export class RealmMcpOutcomeUnknownError extends RpcError {
  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(-32603, message, requestId, method, data);
    this.name = "RealmMcpOutcomeUnknownError";
  }
}

/**
 * A bind or a revoke of a member host was sent and what the host did with it
 * is not known.
 *
 * The host took the request and no answer the mob can settle on came back:
 * none within the wait, or one that does not settle it. It is not a refusal:
 * the host may have carried the command out. Meerkat does not guess, so the
 * mob's actor has stopped and the mob takes no further change until the
 * gateway is started again. `-32602` with data `kind`
 * `"mob_host_command_outcome_uncertain"`; both must match, and any other
 * `-32602` answer stays a plain `RpcError`.
 *
 * `command` is the command whose outcome is not known (`"bind_host"`,
 * `"revoke_host"` or `"rebind_host"`; a word this SDK does not know is kept
 * as it came) and `hostId` the host it was for, each `null` when the gateway
 * sent none. `actorStopped` is true when the gateway said that the mob's
 * actor stopped.
 */
export class MobHostOutcomeUncertainError extends RpcError {
  readonly command: string | null;
  readonly hostId: string | null;
  readonly actorStopped: boolean;

  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(-32602, message, requestId, method, data);
    this.name = "MobHostOutcomeUncertainError";
    const payload =
      typeof data === "object" && data !== null && !Array.isArray(data)
        ? (data as Record<string, unknown>)
        : {};
    this.command = typeof payload.command === "string" ? payload.command : null;
    this.hostId = typeof payload.host_id === "string" ? payload.host_id : null;
    this.actorStopped = payload.actor_stopped === true;
  }
}

/**
 * `meta/run_flow` refused an `idempotency_key` that already admitted a run
 * with other activation params or another binding; the first run stands and
 * no second run was admitted.
 *
 * The gateway answers invalid params (`-32602`) with data `kind`
 * `"flow_run_idempotency_conflict"`; both must match, and any other `-32602`
 * answer stays a plain {@link RpcError}. `runId` names the run the key
 * admitted and `flowId` its flow, each `null` when the gateway sent none.
 */
export class FlowRunIdempotencyConflictError extends RpcError {
  readonly runId: string | null;
  readonly flowId: string | null;

  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(-32602, message, requestId, method, data);
    this.name = "FlowRunIdempotencyConflictError";
    const payload =
      typeof data === "object" && data !== null && !Array.isArray(data)
        ? (data as Record<string, unknown>)
        : {};
    this.runId = typeof payload.run_id === "string" ? payload.run_id : null;
    this.flowId = typeof payload.flow_id === "string" ? payload.flow_id : null;
  }
}

/**
 * `meta/run_flow` started a run without echoing the `roleTargets` it was
 * sent.
 *
 * A gateway that does not echo the binding may have run the flow role-wide,
 * so the SDK asked it to cancel the run before throwing. `runId` names the
 * run, `requested` is the binding sent, `echoed` the response's
 * `role_targets` (`undefined` when absent), and `cancelError` the error the
 * cancel threw, `null` when it was accepted (when it is set, the run may
 * still be running).
 */
export class FlowRoleTargetsNotAppliedError extends MetaError {
  constructor(
    message: string,
    readonly runId: string,
    readonly requested: Readonly<Record<string, readonly string[]>>,
    readonly echoed: unknown,
    readonly cancelError: unknown = null,
  ) {
    super(message);
    this.name = "FlowRoleTargetsNotAppliedError";
  }
}

/** Raised when a `meta/workgraph/*` call is made but no WorkGraph service is configured. */
export class WorkGraphUnavailableError extends RpcError {
  constructor(
    message: string,
    requestId: string,
    method: string,
    data?: unknown,
  ) {
    super(WORKGRAPH_UNAVAILABLE_CODE, message, requestId, method, data);
    this.name = "WorkGraphUnavailableError";
  }
}

/**
 * Raised on a WorkGraph CAS/revision conflict (the caller's `expected_revision`
 * is stale). `data.detail` carries the upstream message. Refetch the item or
 * attention binding's current revision and retry.
 */
export class WorkGraphConflictError extends RpcError {
  constructor(
    message: string,
    requestId: string,
    method: string,
    data?: unknown,
  ) {
    super(WORKGRAPH_CONFLICT_CODE, message, requestId, method, data);
    this.name = "WorkGraphConflictError";
  }
}

function dataString(data: unknown, key: string): string | null {
  if (typeof data !== "object" || data === null || Array.isArray(data)) return null;
  const value = (data as Record<string, unknown>)[key];
  return typeof value === "string" ? value : null;
}

/**
 * The identity's durable session cannot be resumed. The refusal is final.
 *
 * Core still holds the identity's history, but cannot resume the session it
 * names (`reason` is `"archived_not_revivable"` or
 * `"contradictory_durable_authority"`; a newer reason is kept as sent).
 * Nothing was spawned, and a retry ends the same way. The remedy (`remedy`,
 * `"delete_identity"`) starts the identity on a fresh session. `identity`,
 * `sessionId`, `reason` and `remedy` are `null` when the gateway sent no
 * refusal data; the full refusal stays available as `data`.
 */
export class IdentityUnresumableError extends RpcError {
  readonly retryable = false;
  readonly identity: string | null;
  readonly sessionId: string | null;
  readonly reason:
    | "archived_not_revivable"
    | "contradictory_durable_authority"
    | (string & {})
    | null;
  readonly remedy: string | null;

  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(IDENTITY_UNRESUMABLE_CODE, message, requestId, method, data);
    this.name = "IdentityUnresumableError";
    this.identity = dataString(data, "identity");
    this.sessionId = dataString(data, "session_id");
    this.reason = dataString(data, "reason");
    this.remedy = dataString(data, "remedy");
  }
}

/**
 * Core's member history or the session resume could not be read right now.
 *
 * Retryable: nothing was spawned and the identity's history is untouched, so
 * the same call can be retried. `kind` is `"identity_history_unavailable"`
 * when Core's history read failed, `"identity_wake_retryable"` when the
 * wake failed transiently (resuming `sessionId`, or starting fresh when
 * `sessionId` is `null`), or `"identity_session_absent"` when a delivery
 * reached a member whose session `sessionId` Core holds no durable copy of:
 * nothing was delivered, and Core settles the member; deliver again. A failed
 * read of the whole roster's history names no `identity`. `kind` is
 * `"governed_input_held"` when every bind of a governed send answered "not
 * now" until its door's budget ended: nothing was submitted, and the same
 * input may be sent again (`data` carries the condition, the wait and the
 * input id).
 * `kind`, `identity` and `sessionId` are `null` when the gateway did not send
 * them.
 */
export class IdentityHistoryUnavailableError extends RpcError {
  readonly retryable = true;
  readonly kind: string | null;
  readonly identity: string | null;
  readonly sessionId: string | null;

  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(IDENTITY_HISTORY_UNAVAILABLE_CODE, message, requestId, method, data);
    this.name = "IdentityHistoryUnavailableError";
    this.kind = dataString(data, "kind");
    this.identity = dataString(data, "identity");
    this.sessionId = dataString(data, "session_id");
  }
}

/**
 * The identity is managed by a host intent declaration in Core.
 *
 * Core holds intent for the identity (the host adopted it), so Meta's
 * lifecycle verbs refuse to act on it; the host's reconciler owns it.
 * `identity` is `null` when the gateway did not send it.
 */
export class IdentityHostAdoptedError extends RpcError {
  readonly retryable = false;
  readonly identity: string | null;

  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(IDENTITY_HOST_ADOPTED_CODE, message, requestId, method, data);
    this.name = "IdentityHostAdoptedError";
    this.identity = dataString(data, "identity");
  }
}

/**
 * The identity's wake is held until an operator acts.
 *
 * Core kept the identity's session and its content but will not resume it on
 * its own, and a retry ends the same way. The identity reads `dormant` and
 * its status carries the refusal. `kind` names the hold:
 *
 * - `"mob_member_session_repair_required"`: the session's committed document
 *   fails Core's audited-endpoint check; `operatorPath` lists the repair, then
 *   `meta/reload_member`;
 * - `"mob_member_session_resume_held"`: Core holds the session's resume;
 *   `durableResumeHold` or `resumeUnavailableReason` names why;
 * - `"identity_role_migration_refused"`: the roster changed the identity's
 *   profile without a declared role migration.
 *
 * `kind`, `identity`, `sessionId`, `durableResumeHold` and
 * `resumeUnavailableReason` are `null` when the gateway did not send them; the
 * full refusal stays available as `data`.
 */
export class IdentityWakeHeldError extends RpcError {
  readonly retryable = false;
  readonly kind: string | null;
  readonly identity: string | null;
  readonly sessionId: string | null;
  readonly durableResumeHold: string | null;
  readonly resumeUnavailableReason: string | null;
  readonly operatorPath: readonly string[];

  constructor(
    message: string,
    requestId = "",
    method = "",
    data?: unknown,
  ) {
    super(-32603, message, requestId, method, data);
    this.name = "IdentityWakeHeldError";
    this.kind = dataString(data, "kind");
    this.identity = dataString(data, "identity");
    this.sessionId = dataString(data, "session_id");
    this.durableResumeHold = dataString(data, "durable_resume_hold");
    this.resumeUnavailableReason = dataString(data, "resume_unavailable_reason");
    const operatorPath =
      typeof data === "object" && data !== null && !Array.isArray(data)
        ? (data as Record<string, unknown>).operator_path
        : undefined;
    this.operatorPath = Array.isArray(operatorPath)
      ? operatorPath.filter((step): step is string => typeof step === "string")
      : [];
  }
}

// -- Contract errors ------------------------------------------------------

/** Raised when the SDK and runtime contract versions are incompatible. */
function dataInteger(data: unknown, key: string): number | null {
  if (typeof data !== "object" || data === null || Array.isArray(data)) return null;
  const value = (data as Record<string, unknown>)[key];
  return typeof value === "number" && Number.isInteger(value) ? value : null;
}

function dataRecord(data: unknown, key: string): Record<string, unknown> | null {
  if (typeof data !== "object" || data === null || Array.isArray(data)) return null;
  const value = (data as Record<string, unknown>)[key];
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

/** Mob announcements are not enabled on this gateway (`-32044`). */
export class MobAnnouncementsUnavailableError extends RpcError {
  /** The refusal's `data.kind`, or `null` when the gateway sent none. */
  readonly kind: string | null;

  constructor(message: string, requestId = "", method = "", data?: unknown) {
    super(MOB_ANNOUNCEMENTS_UNAVAILABLE_CODE, message, requestId, method, data);
    this.name = "MobAnnouncementsUnavailableError";
    this.kind = dataString(data, "kind");
  }
}

/**
 * A conflicting or stale announcement request (`-32045`). `kind` is
 * `"announcement_conflict"` (other content under the source key),
 * `"stale_revision"`, `"operation_reused"`, `"batch_moved"`,
 * `"source_version_conflict"` or newer. A source's stale revision and version
 * conflict are the subclasses, which carry the source's current position;
 * read it again and retry from there.
 */
export class AnnouncementConflictError extends RpcError {
  /** The refusal's `data.kind`, or `null` when the gateway sent none. */
  readonly kind: string | null;

  constructor(message: string, requestId = "", method = "", data?: unknown) {
    super(ANNOUNCEMENT_CONFLICT_CODE, message, requestId, method, data);
    this.name = "AnnouncementConflictError";
    this.kind = dataString(data, "kind");
  }
}

/**
 * A source change or collector step named a revision that is no longer
 * current. Carries the source's current revision, cursor version, generation
 * and cursor (as sent).
 */
export class SourceStaleRevisionError extends AnnouncementConflictError {
  readonly currentRevision: number | null;
  readonly currentVersion: number | null;
  readonly generation: number | null;
  readonly cursor: Record<string, unknown> | null;

  constructor(message: string, requestId = "", method = "", data?: unknown) {
    super(message, requestId, method, data);
    this.name = "SourceStaleRevisionError";
    this.currentRevision = dataInteger(data, "current_revision");
    this.currentVersion = dataInteger(data, "current_version");
    this.generation = dataInteger(data, "generation");
    this.cursor = dataRecord(data, "cursor");
  }
}

/**
 * A collector step named a cursor version that is no longer current: another
 * step committed first. Carries the source's current version, cursor (as
 * sent), state and revision.
 */
export class SourceVersionConflictError extends AnnouncementConflictError {
  readonly currentVersion: number | null;
  readonly cursor: Record<string, unknown> | null;
  readonly state: string | null;
  readonly revision: number | null;

  constructor(message: string, requestId = "", method = "", data?: unknown) {
    super(message, requestId, method, data);
    this.name = "SourceVersionConflictError";
    this.currentVersion = dataInteger(data, "current_version");
    this.cursor = dataRecord(data, "cursor");
    this.state = dataString(data, "state");
    this.revision = dataInteger(data, "revision");
  }
}

/**
 * A start frontier outside a mob's announcements (`-32046`): `kind` is
 * `"gap"` (before what the mob retains) or `"frontier_beyond_head"`.
 */
export class AnnouncementFrontierError extends RpcError {
  /** The refusal's `data.kind`, or `null` when the gateway sent none. */
  readonly kind: string | null;

  constructor(message: string, requestId = "", method = "", data?: unknown) {
    super(ANNOUNCEMENT_FRONTIER_CODE, message, requestId, method, data);
    this.name = "AnnouncementFrontierError";
    this.kind = dataString(data, "kind");
  }
}

/** A typed mob announcement refusal (`-32047`); `kind` names it. */
export class AnnouncementRefusedError extends RpcError {
  /** The refusal's `data.kind`, or `null` when the gateway sent none. */
  readonly kind: string | null;

  constructor(message: string, requestId = "", method = "", data?: unknown) {
    super(ANNOUNCEMENT_REFUSED_CODE, message, requestId, method, data);
    this.name = "AnnouncementRefusedError";
    this.kind = dataString(data, "kind");
  }
}

/** The named subscription, delivery, source or mob does not exist here (`-32048`). */
export class AnnouncementNotFoundError extends RpcError {
  /** The refusal's `data.kind`, or `null` when the gateway sent none. */
  readonly kind: string | null;

  constructor(message: string, requestId = "", method = "", data?: unknown) {
    super(ANNOUNCEMENT_NOT_FOUND_CODE, message, requestId, method, data);
    this.name = "AnnouncementNotFoundError";
    this.kind = dataString(data, "kind");
  }
}

/**
 * The typed mob announcement error for a JSON-RPC error, or `null` when the
 * code is not one of the family's (`-32044` to `-32048`).
 */
export function parseAnnouncementRpcError(
  code: number,
  message: string,
  requestId = "",
  method = "",
  data?: unknown,
): RpcError | null {
  const kind = dataString(data, "kind");
  switch (code) {
    case MOB_ANNOUNCEMENTS_UNAVAILABLE_CODE:
      return new MobAnnouncementsUnavailableError(message, requestId, method, data);
    case ANNOUNCEMENT_CONFLICT_CODE:
      if (kind === "source_version_conflict") {
        return new SourceVersionConflictError(message, requestId, method, data);
      }
      // A source's stale revision carries its cursor position; a
      // subscription's carries only the current revision.
      if (kind === "stale_revision" && dataInteger(data, "current_version") !== null) {
        return new SourceStaleRevisionError(message, requestId, method, data);
      }
      return new AnnouncementConflictError(message, requestId, method, data);
    case ANNOUNCEMENT_FRONTIER_CODE:
      return new AnnouncementFrontierError(message, requestId, method, data);
    case ANNOUNCEMENT_REFUSED_CODE:
      return new AnnouncementRefusedError(message, requestId, method, data);
    case ANNOUNCEMENT_NOT_FOUND_CODE:
      return new AnnouncementNotFoundError(message, requestId, method, data);
    default:
      return null;
  }
}

export class ContractMismatchError extends MetaError {
  /** Read this item with workgraphGet before repeating a possibly committed create. */
  readonly returnedItemId?: string;
  readonly returnedItemRevision?: number;

  constructor(message: string, context?: {
    readonly returnedItemId?: string;
    readonly returnedItemRevision?: number;
  }) {
    super(message);
    this.name = "ContractMismatchError";
    this.returnedItemId = context?.returnedItemId;
    this.returnedItemRevision = context?.returnedItemRevision;
  }
}

// -- Connection errors ----------------------------------------------------

/** Raised when an operation requires a connected runtime but none is available. */
export class NotConnectedError extends MetaError {
  constructor(message: string) {
    super(message);
    this.name = "NotConnectedError";
  }
}

// -- Ticketed turns -------------------------------------------------------

/**
 * The turn a ticket names ran and failed (`meta/turn_result` state
 * `failed`). `reason` carries the runtime's typed detail.
 */
export class TurnFailedError extends MetaError {
  readonly identity: string;
  readonly ticket: string;
  readonly reason: string;
  /** The send/dispatch result when an `*AndWait` call threw this, else `null`. */
  admission: unknown = null;

  constructor(identity: string, ticket: string, reason: string) {
    super(`turn ${ticket} of identity ${identity} failed: ${reason}`);
    this.name = "TurnFailedError";
    this.identity = identity;
    this.ticket = ticket;
    this.reason = reason;
  }
}

/**
 * The gateway knows no turn with this ticket for this identity: never
 * admitted there, another identity's, aged out, or the gateway restarted
 * since. Never guessed in either direction.
 */
/**
 * A server-side wait ended, typed, before what it waited for happened.
 * `outcome` is the gateway's token: `run_failed` (a run failed or was
 * cancelled during the wait), `broken`, `retiring` (retiring, retired or
 * being deleted), `identity_gone` or `shutting_down`. Tolerate future values.
 */
export class WaitEndedError extends MetaError {
  readonly identity: string;
  readonly outcome: string;
  /** The send/dispatch result when an `*AndWait` call threw this, else `null`. */
  admission: unknown = null;
  /**
   * The ticket of the tracked turn the `*AndWait` call was waiting on, else
   * `null` (an untracked wait, or not thrown by an `*AndWait` call).
   */
  ticket: string | null = null;

  constructor(identity: string, outcome: string, detail = "") {
    const message = `wait on identity ${identity} ended: ${outcome}`;
    super(detail ? `${message} (${detail})` : message);
    this.name = "WaitEndedError";
    this.identity = identity;
    this.outcome = outcome;
  }
}

export class TurnUnknownError extends MetaError {
  readonly identity: string;
  readonly ticket: string;
  /**
   * The send/dispatch result when an `*AndWait` call threw this after its
   * delivery was admitted, else `null`: do not redispatch the delivery
   * because its ticket is no longer known.
   */
  admission: unknown = null;

  constructor(identity: string, ticket: string) {
    super(
      `no turn ${ticket} is known for identity ${identity} (never admitted ` +
        `there, aged out, or the gateway restarted)`,
    );
    this.name = "TurnUnknownError";
    this.identity = identity;
    this.ticket = ticket;
  }
}

/**
 * A `trackTurn` delivery was NOT delivered at all (`turnUnavailable.code ===
 * "not_delivered"`: the gateway has no session bridge, or the identity has no
 * bound runtime). Nothing ran and there is no turn to wait for, so retrying
 * is safe, unlike a failed or unknown turn.
 */
export class TurnNotDeliveredError extends MetaError {
  readonly identity: string;
  readonly operation: string;
  readonly code: string;
  readonly reason: string;
  /** The send/dispatch result that reported it, when an `*AndWait` call threw this. */
  admission: unknown = null;

  constructor(identity: string, operation: string, code: string, reason: string) {
    super(
      `${operation} for identity ${identity} was not delivered ` +
        `(${code}: ${reason}); there is no turn to wait for`,
    );
    this.name = "TurnNotDeliveredError";
    this.identity = identity;
    this.operation = operation;
    this.code = code;
    this.reason = reason;
  }
}

/**
 * An `*AndWait` call made with `requireAttribution: true` could not track its
 * delivery's own turn, so it refused to wait identity-wide.
 *
 * The delivery was ADMITTED: the work was handed to the identity and will
 * run, or already ran. Keep `admission` (the full send/dispatch result) and
 * do not redispatch it. `code` and `reason` carry the typed `turnUnavailable`
 * reason (`autonomous_host`, `runtime_refused`, ...), or are `null` when the
 * gateway predates turn tickets. Without `requireAttribution` the call waits
 * identity-wide instead and resolves a non-attributed result.
 */
export class TurnTrackingUnavailableError extends MetaError {
  readonly identity: string;
  readonly operation: string;
  readonly admission: unknown;
  readonly code: string | null;
  readonly reason: string | null;

  constructor(
    identity: string,
    operation: string,
    admission: unknown,
    code: string | null,
    reason: string | null,
  ) {
    const detail = code !== null ? `${code}: ${reason}` : "no turn ticket returned";
    super(
      `${operation} for identity ${identity} was admitted but its turn ` +
        `cannot be tracked (${detail}); the admission result is retained, ` +
        `do not redispatch`,
    );
    this.name = "TurnTrackingUnavailableError";
    this.identity = identity;
    this.operation = operation;
    this.admission = admission;
    this.code = code;
    this.reason = reason;
  }
}

/**
 * Observing an ADMITTED delivery's turn failed for a transport or RPC reason
 * (the gateway did not answer the wait), and retrying that exact observation
 * ran out of the caller's deadline.
 *
 * The turn may still run, or may already have completed. `admission` is the
 * full send/dispatch result and `ticket` names the turn (`null` only on the
 * identity-wide wait). Read the turn later with `waitForTurn(ticket)` or
 * `turnResult(ticket)`; never redispatch the business work because of this
 * error. `cause` is the last observation failure and `attempts` counts
 * observation tries.
 */
export class PostAdmissionObservationError extends MetaError {
  readonly identity: string;
  readonly operation: string;
  readonly admission: unknown;
  readonly ticket: string | null;
  readonly attempts: number;

  constructor(
    identity: string,
    operation: string,
    admission: unknown,
    ticket: string | null,
    attempts: number,
    cause: unknown,
  ) {
    const turn = ticket !== null ? `turn ${ticket}` : "its turn";
    super(
      `${operation} for identity ${identity} was admitted, but observing ` +
        `${turn} failed after ${attempts} attempt(s); the admission result is ` +
        `retained, do not redispatch`,
      { cause },
    );
    this.name = "PostAdmissionObservationError";
    this.identity = identity;
    this.operation = operation;
    this.admission = admission;
    this.ticket = ticket;
    this.attempts = attempts;
  }
}

/**
 * A ticketed turn did not settle by the caller's deadline. From an
 * `*AndWait` call it carries `admission` (the send/dispatch result) so the
 * turn can be read later instead of redispatched.
 */
export class TurnWaitTimeoutError extends MetaError {
  readonly identity: string;
  readonly ticket: string;
  readonly timeoutMs: number;
  /** The send/dispatch result when an `*AndWait` call threw this, else `null`. */
  admission: unknown = null;

  constructor(identity: string, ticket: string, timeoutMs: number) {
    super(
      `turn ${ticket} of identity ${identity} did not complete within ` +
        `${timeoutMs}ms`,
    );
    this.name = "TurnWaitTimeoutError";
    this.identity = identity;
    this.ticket = ticket;
    this.timeoutMs = timeoutMs;
  }
}

// -- Cross-module identity helpers ---------------------------------------

/**
 * Structural test for an `RpcError`. Pre-fix every site used
 * `err instanceof RpcError`, but JS class identity is module-scoped:
 * dual CJS+ESM packaging, vitest module isolation, and hoisted-vs-
 * nested workspace deps can produce two `RpcError` constructors that
 * fail `instanceof` for each other's instances. The structural check
 * survives those splits.
 */
export function isRpcError(err: unknown): err is RpcError {
  if (err instanceof RpcError) {
    return true;
  }
  if (err === null || typeof err !== "object") {
    return false;
  }
  const candidate = err as { name?: unknown; code?: unknown };
  return (
    candidate.name === "RpcError" ||
    candidate.name === "MobEventsStaleError" ||
    candidate.name === "EventLogCursorRefusedError" ||
    candidate.name === "EventLogHistoryTrimmedError" ||
    candidate.name === "EventLogCursorAheadError" ||
    candidate.name === "CapabilityUnavailableError" ||
    candidate.name === "MemoryBackendUnavailableError" ||
    candidate.name === "ConsoleTimelineReplayUnavailableError" ||
    candidate.name === "StorageResolutionError" ||
    candidate.name === "CompositionProvenanceError" ||
    candidate.name === "WorkGraphUnavailableError" ||
    candidate.name === "WorkGraphConflictError"
  ) && typeof candidate.code === "number";
}

/** Structural test for a `MobEventsStaleError`. See `isRpcError`. */
export function isMobEventsStaleError(err: unknown): err is MobEventsStaleError {
  if (err instanceof MobEventsStaleError) {
    return true;
  }
  return (
    isRpcError(err) &&
    err.code === MOB_EVENTS_STALE_CURSOR_CODE &&
    (err as { name: string }).name === "MobEventsStaleError"
  );
}

/**
 * Structural test for an {@link EventLogCursorRefusedError}, of either kind.
 * See `isRpcError`.
 */
export function isEventLogCursorRefusedError(err: unknown): err is EventLogCursorRefusedError {
  if (err instanceof EventLogCursorRefusedError) {
    return true;
  }
  if (!isRpcError(err) || err.code !== EVENT_LOG_CURSOR_REFUSED_CODE) {
    return false;
  }
  const name = (err as { name: string }).name;
  return (
    name === "EventLogCursorRefusedError" ||
    name === "EventLogHistoryTrimmedError" ||
    name === "EventLogCursorAheadError"
  );
}

/** Structural test for an {@link EventLogHistoryTrimmedError}. See `isRpcError`. */
export function isEventLogHistoryTrimmedError(err: unknown): err is EventLogHistoryTrimmedError {
  if (err instanceof EventLogHistoryTrimmedError) {
    return true;
  }
  return (
    isRpcError(err) &&
    err.code === EVENT_LOG_CURSOR_REFUSED_CODE &&
    (err as { name: string }).name === "EventLogHistoryTrimmedError"
  );
}

/** Structural test for an {@link EventLogCursorAheadError}. See `isRpcError`. */
export function isEventLogCursorAheadError(err: unknown): err is EventLogCursorAheadError {
  if (err instanceof EventLogCursorAheadError) {
    return true;
  }
  return (
    isRpcError(err) &&
    err.code === EVENT_LOG_CURSOR_REFUSED_CODE &&
    (err as { name: string }).name === "EventLogCursorAheadError"
  );
}

// -- Backward compatibility -----------------------------------------------

/** @deprecated Use {@link RpcError} instead. */
export const MetaRpcError = RpcError;
/** @deprecated Use {@link RpcError} instead. */
export type MetaRpcError = RpcError;
