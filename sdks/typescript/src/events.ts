/**
 * Typed event hierarchy for the Meerkat streaming API.
 *
 * Events form a discriminated union on the `type` field (snake_case to match
 * the wire protocol). Adapter fields use idiomatic camelCase; owner-authored
 * lifecycle identity retains its generated wire shape.
 * Missing semantic fields remain absent during parsing so partial streaming
 * payloads do not become authoritative SDK state.
 * Malformed known event payloads are preserved as `malformed_event` frames
 * instead of being coerced into typed semantic events with fabricated defaults.
 *
 * @example
 * ```ts
 * for await (const event of session.stream("Explain monads")) {
 *   switch (event.type) {
 *     case "text_delta":
 *       process.stdout.write(event.delta);
 *       break;
 *     case "tool_call_requested":
 *       console.log(`Calling ${event.name}`);
 *       break;
 *     case "turn_completed":
 *       // `usage` is absent when the provider sent no accounting for the turn.
 *       console.log(event.usage
 *         ? `Tokens: ${event.usage.inputTokens} in / ${event.usage.outputTokens} out`
 *         : "Tokens: unmeasured");
 *       break;
 *   }
 * }
 * ```
 */

import type {
  ContentBlock,
  SchemaWarning,
  SkillKey,
  SkillResolutionFailure,
} from "./types.js";
import { KNOWN_AGENT_EVENT_TYPES } from "./generated/events.js";
import { MeerkatError } from "./generated/errors.js";
import {
  parseReasoningEffortRefusal,
  parseReasoningEffortResolution,
  type ReasoningEffortRefusal,
  type ReasoningEffortResolution,
} from "./reasoning-effort.js";
import type { ConfinementRefusal } from "./generated/types.js";
import type {
  AgentErrorReport as WireAgentErrorReport,
  ContextBudgetFact,
  HookFailureReason as NativeHookFailureReason,
  LlmProviderErrorKind,
  LlmProviderErrorRetryability,
  LlmRetrySchedule,
  ModelFallbackSkipReason,
  RunInput,
  SessionLlmIdentity,
  TranscriptMessageIdentity,
} from "./generated/event_types.js";

// Owner lineage keeps the generated wire shape, including optional/null facts.
export type {
  TranscriptMessageIdentity,
  ObjectiveId,
  RunInput,
} from "./generated/event_types.js";
// Shared with the transcript-row contract (`WireSessionMessage`), so the
// generator emits them once in the wire types module.
export type {
  ConfinementRefusal,
  RealtimeMessageOrigin,
  LiveContextObservationId,
  LiveChannelId,
} from "./generated/types.js";

// ---------------------------------------------------------------------------
// Shared value types
// ---------------------------------------------------------------------------

/**
 * Provider-authored attribution and normalized input total for one LLM call.
 *
 * `provider`/`model` name the resolved model the request was actually lowered
 * to, so a `turn_completed` event attributes its own cost without a join
 * against session metadata. `presentedTokens` is the provider-normalized input
 * presented to the model for that one call, and is the value to sum across
 * turns -- `Usage.inputTokens` is not.
 */
export interface ProviderTokenAccounting {
  readonly provider: string;
  readonly model: string;
  readonly presentedTokens: number;
  readonly convention: string;
  readonly aggregation: string;
}

/**
 * Token usage. The same shape carries two different denominators.
 *
 * Per-call (`turn_completed.usage`): raw provider counters for one request,
 * plus `accounting`. For Anthropic `inputTokens` is the *uncached* input only,
 * with cache-write/cache-read input in the separate cache fields; the
 * normalized presented input is `accounting.presentedTokens`.
 *
 * Cumulative (`run_completed.usage`, `RunResult.usage`): a *session*-cumulative
 * total whose `inputTokens` is already the sum of each recorded call's presented
 * tokens, whose cache and reasoning fields are normalized sums
 * (`cacheReadTokens <= inputTokens`, `reasoningTokens <= outputTokens` on every
 * provider), and which carries no `accounting` because a session may span
 * providers and models. It is persisted
 * with the session, so on the second run of a session it already contains the
 * first run's calls.
 *
 * Do not sum the cumulative value with anything - take the latest one - and do
 * not sum per-call `inputTokens` (that undercounts on cache-heavy Anthropic
 * sessions); sum `accounting.presentedTokens` instead. Every committed
 * agent-loop call publishes a `turn_completed` row; extraction requests,
 * compaction summaries and turns that fail after the provider answered do not,
 * so the rows need not reconcile with the cumulative total.
 */
export interface Usage {
  readonly inputTokens: number;
  readonly outputTokens: number;
  readonly cacheCreationTokens?: number;
  readonly cacheReadTokens?: number;
  /** Reasoning (thinking) tokens, a subset of `outputTokens`. Absent when the
   * provider reports no separate count (Anthropic). */
  readonly reasoningTokens?: number;
  /** Absent on cumulative usage and on rows written before 0.8.22. */
  readonly accounting?: ProviderTokenAccounting;
}

/** Why an LLM turn ended. */
export type StopReason =
  | "end_turn"
  | "tool_use"
  | "max_tokens"
  | "stop_sequence"
  | "content_filter"
  | "cancelled"
  | "refusal"
  | "pause_turn"
  | "context_window_exceeded";

export type ToolCallArguments = Readonly<Record<string, unknown>>;

/** Which budget dimension triggered a warning. */
export type BudgetType = "tokens" | "time" | "tool_calls";

/** Terminal state for a completed background job. */
export type BackgroundJobTerminalStatus =
  | "completed"
  | "failed"
  | "aborted"
  | "cancelled"
  | "retired"
  | "terminated";

/** Hook lifecycle points. */
export type HookPoint =
  | "run_started"
  | "run_completed"
  | "run_failed"
  | "pre_llm_request"
  | "post_llm_response"
  | "pre_tool_execution"
  | "post_tool_execution"
  | "turn_boundary";

/** Stable identifier for a configured hook. */
export type HookId = string;

/** Machine-readable agent error class. */
export type AgentErrorClass = string;

// ---------------------------------------------------------------------------
// Scoped streaming attribution
// ---------------------------------------------------------------------------

export type StreamScopeFrame =
  | {
      readonly scope: "primary";
      readonly session_id: string;
    }
  | {
      readonly scope: "mob_member";
      readonly flow_run_id: string;
      readonly agent_identity: string;
    };

export interface ScopedAgentEvent {
  readonly type: "scoped_agent_event";
  readonly scopeId: string;
  readonly scopePath: readonly StreamScopeFrame[];
  readonly event: AgentEvent;
}

// ---------------------------------------------------------------------------
// Session lifecycle events
// ---------------------------------------------------------------------------

export interface RunStartedEvent {
  readonly type: "run_started";
  readonly sessionId: string;
  readonly input: RunInput;
  readonly identity?: TranscriptMessageIdentity;
  /**
   * How the session's reasoning effort level resolves against its route
   * at the start of the run. Absent when the session has none.
   */
  readonly reasoningEffort?: ReasoningEffortResolution;
}

export interface RunCompletedEvent {
  readonly type: "run_completed";
  readonly sessionId: string;
  readonly result: string;
  readonly structuredOutput?: unknown;
  readonly extractionRequired?: boolean;
  readonly usage: Usage;
  readonly terminalCauseKind?: TurnTerminalCauseKind;
  readonly identity?: TranscriptMessageIdentity;
  /**
   * The committed assistant message whose text `result` repeats (possibly a
   * message from an earlier run). Absent when no such message carries an id.
   */
  readonly assistantMessageId?: string;
}

export interface ExtractionSucceededEvent {
  readonly type: "extraction_succeeded";
  readonly sessionId: string;
  readonly structuredOutput: unknown;
  readonly schemaWarnings?: readonly SchemaWarning[];
}

export interface ExtractionFailedEvent {
  readonly type: "extraction_failed";
  readonly sessionId: string;
  readonly lastOutput: string;
  readonly attempts: number;
  readonly reason: string;
}

export type TurnTerminalOutcome =
  | "none"
  | "completed"
  | "failed"
  | "cancelled"
  | "budget_exhausted"
  | "time_budget_exceeded"
  | "structured_output_validation_failed";

export type TurnTerminalCauseKind =
  | "unknown"
  | "hook_denied"
  | "hook_failure"
  | "llm_failure"
  | "tool_failure"
  | "structured_output_validation_failed"
  | "budget_exhausted"
  | "time_budget_exceeded"
  | "retry_exhausted"
  | "turn_limit_reached"
  | "runtime_apply_failure"
  | "fatal_failure";

export interface TurnTerminalCauseReason {
  readonly reasonType: "turn_terminal_cause";
  readonly outcome: TurnTerminalOutcome;
  readonly causeKind: TurnTerminalCauseKind;
}

export interface UnknownAgentErrorReason {
  readonly reasonType: "unknown";
  readonly rawReasonType?: string;
  readonly raw: Readonly<Record<string, unknown>>;
}

export type HookAgentErrorReason = Record<string, unknown> & {
  readonly reason_type: string;
  readonly hook_id?: HookId | null;
};

export interface ProviderAgentErrorReason {
  readonly reasonType: "llm_provider_error";
  /** Preserves future provider-error kinds without reclassifying their meaning. */
  readonly providerErrorKind: LlmProviderErrorKind | (string & {});
  readonly providerErrorRetryability: LlmProviderErrorRetryability;
  readonly providerError: unknown;
}

/** The provider's own account of a refusal or filter, tagged by `provider`. */
export type ContentFilteredStopDetail = Readonly<Record<string, unknown>> & {
  readonly provider: string;
};

/**
 * The provider refused or filtered the response. `stop` is the typed meaning;
 * `detail` is the provider's tagged evidence, absent when it sent none.
 */
export interface ContentFilteredAgentErrorReason {
  readonly reasonType: "content_filtered";
  readonly stop: "refusal" | "content_filter";
  readonly detail?: ContentFilteredStopDetail;
}

/**
 * The session's reasoning effort level was refused before a provider
 * request: the typed refusal.
 */
export interface ReasoningEffortRefusedAgentErrorReason {
  readonly reasonType: "reasoning_effort_refused";
  readonly refusal: ReasoningEffortRefusal;
}

export type AgentErrorReason =
  | ProviderAgentErrorReason
  | ReasoningEffortRefusedAgentErrorReason
  | ContentFilteredAgentErrorReason
  | TurnTerminalCauseReason
  | UnknownAgentErrorReason
  | HookAgentErrorReason;

export interface AgentErrorReport {
  readonly class: AgentErrorClass;
  readonly message: string;
  readonly reason?: AgentErrorReason | null;
}

export interface RunFailedEvent {
  readonly type: "run_failed";
  readonly sessionId: string;
  readonly errorClass: string;
  readonly error: string;
  readonly terminalCauseKind?: TurnTerminalCauseKind;
  readonly errorReport?: AgentErrorReport | null;
  readonly identity?: TranscriptMessageIdentity;
}

// ---------------------------------------------------------------------------
// Turn / LLM events
// ---------------------------------------------------------------------------

/**
 * A provider turn started. `assistantMessageId` is assigned here, before any
 * delta. A repeated `turn_started` for an id that is still open (a re-poll
 * after compaction) restarts that message's live buffer.
 *
 * The message is committed exactly when a history row carries the id. The
 * matching `turn_completed` is only a live "turn finished" signal: it can
 * arrive before boundary work, run-completed hooks and persistence that can
 * still fail the run, and it is absent when a run fails after the row was
 * pushed. When the run ends, reconcile every id against history.
 */
export interface TurnStartedEvent {
  readonly type: "turn_started";
  readonly turnNumber: number;
  /**
   * Session-scoped occurrence id of the assistant message this event belongs
   * to. It equals `assistantMessageId` on the committed `block_assistant`
   * history row, so live rows join history by id, never by text or rank.
   * Absent on events written before 0.8.45 and on output that is not a
   * transcript assistant message.
   */
  readonly assistantMessageId?: string;
}

export interface TextDeltaEvent {
  readonly type: "text_delta";
  readonly delta: string;
  /**
   * Session-scoped occurrence id of the assistant message this event belongs
   * to. It equals `assistantMessageId` on the committed `block_assistant`
   * history row, so live rows join history by id, never by text or rank.
   * Absent on events written before 0.8.45 and on output that is not a
   * transcript assistant message.
   */
  readonly assistantMessageId?: string;
}

export interface TextCompleteEvent {
  readonly type: "text_complete";
  readonly content: string;
  /**
   * Session-scoped occurrence id of the assistant message this event belongs
   * to. It equals `assistantMessageId` on the committed `block_assistant`
   * history row, so live rows join history by id, never by text or rank.
   * Absent on events written before 0.8.45, on output that is not a
   * transcript assistant message, and on realtime materializer commits, whose
   * row carries no id and pairs through `SessionMessage.realtimeOrigin`.
   */
  readonly assistantMessageId?: string;
}

export interface ToolCallRequestedEvent {
  readonly type: "tool_call_requested";
  readonly id: string;
  readonly name: string;
  readonly args: ToolCallArguments;
}

/**
 * A tool result was fed back to the model. The only event that carries the
 * result body (`content`); `tool_execution_completed` for the same `id`
 * carries the execution facts.
 */
export interface ToolResultReceivedEvent {
  readonly type: "tool_result_received";
  readonly id: string;
  readonly name: string;
  readonly content: readonly ContentBlock[];
  readonly isError?: boolean;
}

/**
 * One model turn reached its terminal. A live "turn finished" signal, not the
 * commit: only a history row that carries `assistantMessageId` is the commit
 * (see `TurnStartedEvent`). `assistantMessageId` is absent when the turn
 * pushed no row, and on realtime materializer turns, which DO commit a row:
 * that row carries no `assistantMessageId` and pairs with the live transport's
 * realtime observations through `SessionMessage.realtimeOrigin.provider_item_ids`
 * (the origin keeps its generated wire shape).
 *
 * `usage` is ABSENT when the provider stream carried no normalized token
 * accounting for the turn. That is an honest absence rather than a zero: the
 * turn completed, and no token counter advanced for it. The paired
 * `turn_usage_accounting_unmeasured` event names which provider and model went
 * unaccounted. Skip an absent row when aggregating; folding it in as zero
 * silently understates every total built on top of it.
 */
export interface TurnCompletedEvent {
  readonly type: "turn_completed";
  readonly stopReason?: StopReason;
  readonly usage?: Usage;
  /**
   * Session-scoped occurrence id of the assistant message this event belongs
   * to. It equals `assistantMessageId` on the committed `block_assistant`
   * history row, so live rows join history by id, never by text or rank.
   * Absent on events written before 0.8.45, when the turn pushed no row, and
   * on realtime materializer turns, which DO commit a row without an id (it
   * pairs through `SessionMessage.realtimeOrigin`). Absence does not mean no
   * row was committed.
   */
  readonly assistantMessageId?: string;
}

// ---------------------------------------------------------------------------
// Tool execution events
// ---------------------------------------------------------------------------

export interface ToolExecutionStartedEvent {
  readonly type: "tool_execution_started";
  readonly id: string;
  readonly name: string;
}

/**
 * A tool finished executing: whether it failed, and how long it took. It
 * carries no result body: the body is on the `tool_result_received` event for
 * the same `id`. An event from an older server that still carries `content`
 * parses, and the field is ignored.
 */
export interface ToolExecutionCompletedEvent {
  readonly type: "tool_execution_completed";
  readonly id: string;
  readonly name: string;
  readonly isError?: boolean;
  readonly durationMs?: number;
}

export interface ToolExecutionTimedOutEvent {
  readonly type: "tool_execution_timed_out";
  readonly id: string;
  readonly name: string;
  readonly timeoutMs: number;
}

// ---------------------------------------------------------------------------
// Compaction events
// ---------------------------------------------------------------------------

export interface CompactionStartedEvent {
  readonly type: "compaction_started";
  readonly inputTokens: number;
  readonly estimatedHistoryTokens: number;
  readonly messageCount: number;
}

/** The kinds of text a summarization source is trimmed through, in order. */
export type SummarizationTrimStage = "tool_results" | "context" | "user_requests";

/** How much of the history a compaction summary's source carried. */
export type SummarizationSourceBound =
  | { readonly kind: "whole" }
  | { readonly kind: "trimmed"; readonly through: SummarizationTrimStage }
  | { readonly kind: "requests_only"; readonly kept: number; readonly of: number }
  | {
      readonly kind: "unknown";
      readonly rawKind: string;
      readonly raw: Readonly<Record<string, unknown>>;
    };

/** Who wrote a compaction summary. */
export type CompactionSummarySource =
  | { readonly kind: "provider_call"; readonly sourceBound: SummarizationSourceBound }
  | { readonly kind: "host_curator" }
  | { readonly kind: "mechanical_fallback" }
  | {
      readonly kind: "unknown";
      readonly rawKind: string;
      readonly raw: Readonly<Record<string, unknown>>;
    };

export interface CompactionCompletedEvent {
  readonly type: "compaction_completed";
  readonly summaryTokens: number;
  readonly messagesBefore: number;
  readonly messagesAfter: number;
  /** Absent only for a completion recorded before the source was reported. */
  readonly summarySource?: CompactionSummarySource;
  /**
   * Estimated history tokens the rewrite left, in the unit of
   * `CompactionStartedEvent.estimatedHistoryTokens`. Absent for a completion
   * recorded before it was reported, or when the history was not measured.
   */
  readonly estimatedHistoryTokensAfter?: number;
}

export interface CompactionFailedEvent {
  readonly type: "compaction_failed";
  // Typed failure-reason object ({ kind, ... }); mirrors the Rust
  // CompactionFailureReason tagged enum (was a bare `error` string).
  readonly reason: Record<string, unknown>;
}

// ---------------------------------------------------------------------------
// Budget events
// ---------------------------------------------------------------------------

export interface BudgetWarningEvent {
  readonly type: "budget_warning";
  readonly budgetType: BudgetType;
  readonly used: number;
  readonly limit: number;
  readonly percent: number;
}

// ---------------------------------------------------------------------------
// Retry events
// ---------------------------------------------------------------------------

/**
 * A provider request is being retried. Retries reuse `assistantMessageId`, so
 * discard the live buffer held for that id and render the retry's deltas in
 * its place.
 */
export interface RetryingEvent {
  readonly type: "retrying";
  /** One-based retry attempt (`retry.plan.attempt`). */
  readonly attempt: number;
  /** Configured retry ceiling (`retry.plan.max_retries`). */
  readonly maxAttempts: number;
  /** Display diagnostic (`retry.failure.message`). */
  readonly error: string;
  /** Selected delay before the retry (`retry.plan.selected_delay_ms`). */
  readonly delayMs: number;
  /** The canonical typed retry schedule, when the wire carried one. */
  readonly retry?: Readonly<Record<string, unknown>>;
  /**
   * Session-scoped occurrence id of the assistant message this event belongs
   * to. It equals `assistantMessageId` on the committed `block_assistant`
   * history row, so live rows join history by id, never by text or rank.
   * Absent on events written before 0.8.45 and on output that is not a
   * transcript assistant message.
   */
  readonly assistantMessageId?: string;
}

// ---------------------------------------------------------------------------
// Hook events
// ---------------------------------------------------------------------------

export interface HookStartedEvent {
  readonly type: "hook_started";
  readonly hookId: HookId;
  readonly point: HookPoint;
}

export interface HookCompletedEvent {
  readonly type: "hook_completed";
  readonly hookId: HookId;
  readonly point: HookPoint;
  readonly durationMs: number;
}

/** SDK wrapper for an unrecognized native cause, retaining its exact wire object. */
export interface UnknownHookFailureReason {
  readonly reason_code: "unknown";
  readonly rawReasonCode: string;
  readonly raw: Readonly<Record<string, unknown>>;
}

export type HookFailureReason = NativeHookFailureReason | UnknownHookFailureReason;

export interface HookFailedEvent {
  readonly type: "hook_failed";
  readonly hookId: HookId;
  readonly point: HookPoint;
  /** Display projection retained for existing SDK consumers. */
  readonly error: string;
  /** Canonical known cause or explicit unknown wrapper; absent only on the legacy string wire. */
  readonly reason?: HookFailureReason;
}

export interface HookDeniedEvent {
  readonly type: "hook_denied";
  readonly hookId: HookId;
  readonly point: HookPoint;
  readonly reasonCode: string;
  readonly message: string;
  readonly payload?: unknown;
}

// ---------------------------------------------------------------------------
// Skill events
// ---------------------------------------------------------------------------

export interface SkillsResolvedEvent {
  readonly type: "skills_resolved";
  readonly skills: readonly SkillKey[];
  readonly injectionBytes: number;
}

export type SkillResolutionFailureReason =
  | { readonly reasonType: "not_found"; readonly key: SkillKey }
  | { readonly reasonType: "capability_unavailable"; readonly key: SkillKey; readonly capability: string }
  | { readonly reasonType: "load"; readonly message: string }
  | { readonly reasonType: "parse"; readonly message: string }
  | {
      readonly reasonType: "source_uuid_collision";
      readonly sourceUuid: string;
      readonly existingFingerprint: string;
      readonly newFingerprint: string;
    }
  | {
      readonly reasonType: "source_uuid_mutation_without_lineage";
      readonly fingerprint: string;
      readonly existingSourceUuid: string;
      readonly mutatedSourceUuid: string;
    }
  | { readonly reasonType: "missing_skill_remaps"; readonly eventId: string; readonly eventKind: string }
  | {
      readonly reasonType: "remap_without_lineage";
      readonly fromSourceUuid: string;
      readonly fromSkillName: string;
      readonly toSourceUuid: string;
      readonly toSkillName: string;
    }
  | { readonly reasonType: "unknown_skill_alias"; readonly alias: string }
  | { readonly reasonType: "remap_cycle"; readonly sourceUuid: string; readonly skillName: string }
  | { readonly reasonType: "no_skill_engine"; readonly requested: readonly SkillKey[] }
  | { readonly reasonType: "unknown"; readonly message: string; readonly rawReasonType?: string };

export interface SkillResolutionFailedEvent {
  readonly type: "skill_resolution_failed";
  readonly skillKey?: SkillKey;
  readonly reason?: SkillResolutionFailureReason;
}

// ---------------------------------------------------------------------------
// Interaction (comms) events
// ---------------------------------------------------------------------------

export interface InteractionCompleteEvent {
  readonly type: "interaction_complete";
  readonly interactionId: string;
  readonly result: string;
  readonly structuredOutput?: unknown;
}

export type InteractionFailureReason =
  | { readonly kind: "cancelled" }
  | {
      readonly kind: "extraction_failed";
      readonly lastOutput: string;
      readonly attempts: number;
      readonly reason: string;
    }
  | { readonly kind: "abandoned"; readonly detail: string }
  | { readonly kind: "finalization_failed"; readonly detail: string }
  /**
   * The run that consumed the interaction's input left no receipt for it, and
   * a later settlement answered it: what the run did is not known. Not a
   * completion; do not resubmit the interaction because of it.
   */
  | { readonly kind: "outcome_unknown" }
  | {
      readonly kind: "unknown";
      readonly rawKind: string;
      readonly raw: Readonly<Record<string, unknown>>;
    };

export interface InteractionFailedEvent {
  readonly type: "interaction_failed";
  readonly interactionId: string;
  readonly reason: InteractionFailureReason;
}

// ---------------------------------------------------------------------------
// Stream management events
// ---------------------------------------------------------------------------

export type StreamTruncationReason =
  | { readonly kind: "channel_full" }
  | { readonly kind: "stream_lagged"; readonly dropped: number }
  | { readonly kind: "remote_cursor_overrun"; readonly watermark: number }
  | {
      readonly kind: "oversized_remote_event";
      readonly durableSeq: number;
      readonly encodedBytes: number;
      readonly maxBytes: number;
    }
  | { readonly kind: "output_audio_degraded"; readonly dropped: number }
  | {
      readonly kind: "unknown";
      readonly rawKind: string;
      readonly raw: Readonly<Record<string, unknown>>;
    };

/**
 * One provider request carried the session's reasoning effort level.
 * Emitted once per provider request that carries it (turn requests,
 * structured-output extraction, compaction summaries, model fallback
 * attempts). `resolution` says what was sent. Advisory: values this SDK
 * does not know are kept as sent.
 */
export interface RequestReasoningEffortResolvedEvent {
  readonly type: "request_reasoning_effort_resolved";
  readonly resolution?: ReasoningEffortResolution;
  readonly turnNumber?: number;
  readonly fallbackAttempt?: number;
}

export interface StreamTruncatedEvent {
  readonly type: "stream_truncated";
  readonly reason: StreamTruncationReason;
}

export type ToolConfigChangeOperation = "add" | "remove" | "reload";
export type ExternalToolDeltaPhase = "pending" | "applied" | "draining" | "forced" | "failed";

export interface BoundaryAppliedToolConfigChangeStatus {
  readonly kind: "boundary_applied";
  readonly base_changed: boolean;
  readonly visible_changed: boolean;
  readonly revision: number;
}

export interface DeferredCatalogDeltaToolConfigChangeStatus {
  readonly kind: "deferred_catalog_delta";
  readonly added_hidden_count: number;
  readonly removed_hidden_count: number;
  readonly pending_source_count: number;
}

export interface WarningFailedClosedToolConfigChangeStatus {
  readonly kind: "warning_failed_closed";
  readonly error: string;
}

export interface ExternalToolDeltaToolConfigChangeStatus {
  readonly kind: "external_tool_delta";
  readonly phase: ExternalToolDeltaPhase;
  readonly detail?: string;
  /** Native setup refusal observation; it does not change the lifecycle phase. */
  readonly confinement_refusal?: ConfinementRefusal;
}

export type ToolConfigChangeStatus =
  | BoundaryAppliedToolConfigChangeStatus
  | DeferredCatalogDeltaToolConfigChangeStatus
  | WarningFailedClosedToolConfigChangeStatus
  | ExternalToolDeltaToolConfigChangeStatus;

export interface ToolConfigChangedPayload {
  readonly operation?: ToolConfigChangeOperation;
  readonly target?: string;
  readonly status_info?: ToolConfigChangeStatus;
  /**
   * Whether the change is a settled lifecycle fact rather than a pending or
   * draining step. It is derived from `status_info` the way rkat-rpc derives
   * it, so payloads stored by 0.9.3 and earlier read correctly. It says
   * nothing about configuration: whether a change was written there is the
   * `persisted` of the `mcp/add` / `mcp/remove` response.
   */
  readonly settled?: boolean;
  readonly applied_at_turn?: number;
}

export interface ToolConfigChangedEvent {
  readonly type: "tool_config_changed";
  readonly payload: ToolConfigChangedPayload;
}

export interface BackgroundJobCompletedEvent {
  readonly type: "background_job_completed";
  readonly jobId: string;
  readonly displayName: string;
  readonly terminalStatus: BackgroundJobTerminalStatus;
  readonly detail: string;
}

/** Why a live channel closed (`LiveChannelClosedEvent.reason`). */
export type LiveChannelCloseReason =
  | "client_requested"
  | "client_disconnected"
  | "provider_closed"
  | "error"
  | "media_fault"
  | "replaced"
  | "open_abandoned";

/**
 * One of the session's live channels closed (every committed close).
 * `reopenRecommended` is true only for a `media_fault` whose session may still
 * reopen the channel with its retained context.
 */
export interface LiveChannelClosedEvent {
  readonly type: "live_channel_closed";
  readonly sessionId: string;
  readonly channelId: string;
  readonly reason: LiveChannelCloseReason;
  readonly reopenRecommended: boolean;
}

export interface TranscriptRewriteCommittedEvent {
  readonly type: "transcript_rewrite_committed";
  readonly sessionId: string;
  readonly record: Record<string, unknown>;
}

// ---------------------------------------------------------------------------
// Unknown / forward-compat
// ---------------------------------------------------------------------------

export interface UnknownEvent {
  readonly type: string;
  readonly [key: string]: unknown;
}

// ---------------------------------------------------------------------------
// Model fallback
// ---------------------------------------------------------------------------

/**
 * Why a model-fallback target can be skipped. A server newer than this SDK
 * may send a reason that is not listed here; it is delivered as its wire
 * string.
 */
export const MODEL_FALLBACK_SKIP_REASONS = [
  "provider_boundary",
  "auth_unavailable",
  "context_fit",
  "context_unknown",
  "output_budget",
  "tool_parity",
  "modality_parity",
  "request_unsupported",
  "admission_unavailable",
  "tool_choice_unsupported",
  "reasoning_effort_unsupported",
] as const satisfies readonly ModelFallbackSkipReason[];

export type { ModelFallbackSkipReason };

/**
 * A fallback target was selected for the retry of a failed request. The run
 * then either goes on with `target` (`model_fallback_committed`) or does not
 * use it (`model_fallback_skipped`).
 *
 * The four model-fallback events are typed over the object the stream
 * delivers for them: the event as the wire carries it, with its wire field
 * names. It is the object an {@link UnknownEvent} held before these types
 * existed, so code written against `UnknownEvent` reads it unchanged. Use
 * the `isModelFallback*` guards for typed access.
 */
export interface ModelFallbackStagedEvent {
  readonly type: "model_fallback_staged";
  /** The failed attempt the fallback belongs to (`retry.plan.attempt`). */
  readonly retry: LlmRetrySchedule;
  readonly previous: SessionLlmIdentity;
  readonly target: SessionLlmIdentity;
  readonly [key: string]: unknown;
}

/** A fallback target was not used: `target.identity` and why (`target.reason`). */
export interface ModelFallbackSkippedEvent {
  readonly type: "model_fallback_skipped";
  /** The failed attempt the fallback belongs to (`retry.plan.attempt`). */
  readonly retry: LlmRetrySchedule;
  readonly target: {
    readonly identity: SessionLlmIdentity;
    /**
     * One of {@link MODEL_FALLBACK_SKIP_REASONS}, or the wire string of a
     * reason this SDK version does not list.
     */
    readonly reason: ModelFallbackSkipReason | (string & {});
    /** The context budget fact of a skip that is about the context window. */
    readonly context?: ContextBudgetFact | null;
  };
  readonly [key: string]: unknown;
}

/** The run goes on with `target` in place of `previous`. */
export interface ModelFallbackCommittedEvent {
  readonly type: "model_fallback_committed";
  /** The failed attempt the fallback belongs to (`retry.plan.attempt`). */
  readonly retry: LlmRetrySchedule;
  readonly previous: SessionLlmIdentity;
  readonly target: SessionLlmIdentity;
  readonly [key: string]: unknown;
}

/** A request failed on a fallback target the session had moved to. */
export interface ModelFallbackTargetFailedEvent {
  readonly type: "model_fallback_target_failed";
  readonly previous: SessionLlmIdentity;
  readonly target: SessionLlmIdentity;
  /** The failure's report, as the wire carries it. */
  readonly error: WireAgentErrorReport;
  readonly [key: string]: unknown;
}

/** Any of the four model-fallback events. */
export type ModelFallbackEvent =
  | ModelFallbackStagedEvent
  | ModelFallbackSkippedEvent
  | ModelFallbackCommittedEvent
  | ModelFallbackTargetFailedEvent;

export interface MalformedEvent {
  readonly type: "malformed_event";
  readonly rawType: string;
  readonly raw: Record<string, unknown>;
  readonly error: string;
}

// ---------------------------------------------------------------------------
// Discriminated union
// ---------------------------------------------------------------------------

/** All known agent events, discriminated on `type`. */
export type AgentEvent =
  | RunStartedEvent
  | RunCompletedEvent
  | ExtractionSucceededEvent
  | ExtractionFailedEvent
  | RunFailedEvent
  | TurnStartedEvent
  | TextDeltaEvent
  | TextCompleteEvent
  | ToolCallRequestedEvent
  | ToolResultReceivedEvent
  | TurnCompletedEvent
  | ToolExecutionStartedEvent
  | ToolExecutionCompletedEvent
  | ToolExecutionTimedOutEvent
  | CompactionStartedEvent
  | CompactionCompletedEvent
  | CompactionFailedEvent
  | BudgetWarningEvent
  | RetryingEvent
  | HookStartedEvent
  | HookCompletedEvent
  | HookFailedEvent
  | HookDeniedEvent
  | SkillsResolvedEvent
  | SkillResolutionFailedEvent
  | InteractionCompleteEvent
  | InteractionFailedEvent
  | StreamTruncatedEvent
  | RequestReasoningEffortResolvedEvent
  | ToolConfigChangedEvent
  | BackgroundJobCompletedEvent
  | LiveChannelClosedEvent
  | TranscriptRewriteCommittedEvent
  | ModelFallbackEvent
  | MalformedEvent
  | UnknownEvent;

/** Backward-compatible alias retained for SDK consumers. */
export type CoreAgentEvent = AgentEvent;

/** Known stream events including optional scoped wrappers. */
export type StreamEvent = AgentEvent | ScopedAgentEvent;

// ---------------------------------------------------------------------------
// Type guards for the most commonly used events
// ---------------------------------------------------------------------------

export function isTextDelta(event: StreamEvent): event is TextDeltaEvent {
  return event.type === "text_delta";
}

export function isTextComplete(event: StreamEvent): event is TextCompleteEvent {
  return event.type === "text_complete";
}

export function isTurnCompleted(event: StreamEvent): event is TurnCompletedEvent {
  return event.type === "turn_completed";
}

export function isToolCallRequested(event: StreamEvent): event is ToolCallRequestedEvent {
  return event.type === "tool_call_requested";
}

export function isRunCompleted(event: StreamEvent): event is RunCompletedEvent {
  return event.type === "run_completed";
}

export function isExtractionSucceeded(event: StreamEvent): event is ExtractionSucceededEvent {
  return event.type === "extraction_succeeded";
}

export function isExtractionFailed(event: StreamEvent): event is ExtractionFailedEvent {
  return event.type === "extraction_failed";
}

export function isRunFailed(event: StreamEvent): event is RunFailedEvent {
  return event.type === "run_failed";
}

export function isSkillResolutionFailed(
  event: StreamEvent,
): event is SkillResolutionFailedEvent {
  return event.type === "skill_resolution_failed";
}

/** A wire model identity: an object that names a provider and a model. */
function isWireModelIdentity(raw: unknown): raw is SessionLlmIdentity {
  return (
    typeof raw === "object" &&
    raw !== null &&
    !Array.isArray(raw) &&
    typeof (raw as Record<string, unknown>).provider === "string" &&
    typeof (raw as Record<string, unknown>).model === "string"
  );
}

/** A wire retry schedule: an object whose plan names the failed attempt. */
function isWireRetrySchedule(raw: unknown): raw is LlmRetrySchedule {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return false;
  const plan = (raw as Record<string, unknown>).plan;
  return (
    typeof plan === "object" &&
    plan !== null &&
    !Array.isArray(plan) &&
    typeof (plan as Record<string, unknown>).attempt === "number"
  );
}

/** The value of `key` on an event of the wire type `type`, else nothing. */
function modelFallbackField(event: StreamEvent, type: string, key: string): unknown {
  return event.type === type ? (event as UnknownEvent)[key] : undefined;
}

/**
 * `event` is a `model_fallback_staged` event that names both models. An
 * event of that type with another shape stays an {@link UnknownEvent}.
 */
export function isModelFallbackStaged(event: StreamEvent): event is ModelFallbackStagedEvent {
  return (
    isWireRetrySchedule(modelFallbackField(event, "model_fallback_staged", "retry")) &&
    isWireModelIdentity(modelFallbackField(event, "model_fallback_staged", "previous")) &&
    isWireModelIdentity(modelFallbackField(event, "model_fallback_staged", "target"))
  );
}

/**
 * `event` is a `model_fallback_skipped` event that names the model and the
 * reason. An event of that type with another shape stays an
 * {@link UnknownEvent}.
 */
export function isModelFallbackSkipped(event: StreamEvent): event is ModelFallbackSkippedEvent {
  const target = modelFallbackField(event, "model_fallback_skipped", "target");
  return (
    isWireRetrySchedule(modelFallbackField(event, "model_fallback_skipped", "retry")) &&
    typeof target === "object" &&
    target !== null &&
    !Array.isArray(target) &&
    isWireModelIdentity((target as Record<string, unknown>).identity) &&
    typeof (target as Record<string, unknown>).reason === "string"
  );
}

/**
 * `event` is a `model_fallback_committed` event that names both models. An
 * event of that type with another shape stays an {@link UnknownEvent}.
 */
export function isModelFallbackCommitted(
  event: StreamEvent,
): event is ModelFallbackCommittedEvent {
  return (
    isWireRetrySchedule(modelFallbackField(event, "model_fallback_committed", "retry")) &&
    isWireModelIdentity(modelFallbackField(event, "model_fallback_committed", "previous")) &&
    isWireModelIdentity(modelFallbackField(event, "model_fallback_committed", "target"))
  );
}

/**
 * `event` is a `model_fallback_target_failed` event that names both models
 * and carries the failure's report. An event of that type with another
 * shape stays an {@link UnknownEvent}.
 */
export function isModelFallbackTargetFailed(
  event: StreamEvent,
): event is ModelFallbackTargetFailedEvent {
  const error = modelFallbackField(event, "model_fallback_target_failed", "error");
  return (
    isWireModelIdentity(modelFallbackField(event, "model_fallback_target_failed", "previous")) &&
    isWireModelIdentity(modelFallbackField(event, "model_fallback_target_failed", "target")) &&
    typeof error === "object" &&
    error !== null &&
    !Array.isArray(error) &&
    typeof (error as Record<string, unknown>).message === "string"
  );
}

/** `event` is one of the four model-fallback events, in the shape this SDK types. */
export function isModelFallbackEvent(event: StreamEvent): event is ModelFallbackEvent {
  return (
    isModelFallbackStaged(event) ||
    isModelFallbackSkipped(event) ||
    isModelFallbackCommitted(event) ||
    isModelFallbackTargetFailed(event)
  );
}

// ---------------------------------------------------------------------------
// Wire → typed parser
// ---------------------------------------------------------------------------

/** `{ [key]: resolution }` when `raw` is a readable resolution, else nothing. */
function reasoningEffortResolutionField<K extends "reasoningEffort" | "resolution">(
  raw: unknown,
  key: K,
): { readonly [P in K]?: ReasoningEffortResolution } {
  const resolution = parseReasoningEffortResolution(raw);
  return (resolution === undefined ? {} : { [key]: resolution }) as {
    readonly [P in K]?: ReasoningEffortResolution;
  };
}

function isPlainRecord(raw: unknown): raw is Record<string, unknown> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw);
}

function malformedEvent(raw: Record<string, unknown>, rawType: string, error: string): MalformedEvent {
  return { type: "malformed_event", rawType, raw, error };
}

function requireStringField(raw: Record<string, unknown>, field: string): string {
  const value = raw[field];
  if (typeof value !== "string") {
    throw new Error(`${field} must be string`);
  }
  return value;
}

function requireNumberField(raw: Record<string, unknown>, field: string): number {
  const value = raw[field];
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new Error(`${field} must be number`);
  }
  return value;
}

function requireNonNegativeIntegerField(
  raw: Record<string, unknown>,
  field: string,
): number {
  const value = requireNumberField(raw, field);
  if (!Number.isSafeInteger(value) || value < 0) {
    throw new Error(`${field} must be a non-negative safe integer`);
  }
  return value;
}

const CONFINEMENT_REFUSAL_MESSAGES = {
  invalid_requirement: "invalid execution confinement requirement",
  invalid_launch: "invalid confined process launch",
  unsupported_requirement: "required execution confinement is unsupported by this backend",
  backend_unavailable: "required execution confinement backend is unavailable",
  preparation_failed: "confined process preparation failed",
  untrusted_configuration_source: "launch configuration comes from a source the host does not trust",
} as const satisfies Record<ConfinementRefusal, string>;

function parseHookFailureReason(raw: unknown): HookFailureReason {
  if (!isPlainRecord(raw)) throw new Error("hook reason must be object");
  const code = requireStringField(raw, "reason_code");
  switch (code) {
    case "timeout":
      requireNonNegativeIntegerField(raw, "timeout_ms");
      break;
    case "execution_failed":
    case "config_invalid":
      requireStringField(raw, "message");
      break;
    case "observe_only_violation":
      break;
    case "confinement_refused": {
      const refusal = requireStringField(raw, "refusal");
      if (!hasOwn(CONFINEMENT_REFUSAL_MESSAGES, refusal)) {
        return { reason_code: "unknown", rawReasonCode: code, raw };
      }
      break;
    }
    default:
      return { reason_code: "unknown", rawReasonCode: code, raw };
  }
  return raw as NativeHookFailureReason;
}

function hookFailureMessage(reason: HookFailureReason): string {
  switch (reason.reason_code) {
    case "timeout": return `hook timed out after ${reason.timeout_ms}ms`;
    case "execution_failed":
    case "config_invalid": return reason.message;
    case "observe_only_violation": return "background hooks are observe-only";
    case "confinement_refused": return CONFINEMENT_REFUSAL_MESSAGES[reason.refusal];
    case "unknown": return "unknown hook failure";
  }
}

function requireBooleanField(raw: Record<string, unknown>, field: string): boolean {
  const value = raw[field];
  if (typeof value !== "boolean") {
    throw new Error(`${field} must be boolean`);
  }
  return value;
}

function requireRecordField(raw: Record<string, unknown>, field: string): Record<string, unknown> {
  const value = raw[field];
  if (!isPlainRecord(value)) {
    throw new Error(`${field} must be object`);
  }
  return value;
}

function assistantMessageIdField(raw: Record<string, unknown>): { assistantMessageId?: string } {
  if (!hasOwn(raw, "assistant_message_id") || raw.assistant_message_id === null) return {};
  return { assistantMessageId: requireStringField(raw, "assistant_message_id") };
}

/**
 * Parse `retrying`. The canonical wire carries one typed `retry` schedule;
 * the flat projection fields are derived from it. The flat legacy shape is
 * still accepted when no schedule is present.
 */
function parseRetryingEvent(raw: Record<string, unknown>): RetryingEvent {
  if (hasOwn(raw, "retry")) {
    const retry = requireRecordField(raw, "retry");
    const plan = requireRecordField(retry, "plan");
    const failure = requireRecordField(retry, "failure");
    return {
      type: "retrying",
      attempt: requireNumberField(plan, "attempt"),
      maxAttempts: requireNumberField(plan, "max_retries"),
      error: requireStringField(failure, "message"),
      delayMs: requireNumberField(plan, "selected_delay_ms"),
      retry,
      ...assistantMessageIdField(raw),
    };
  }
  return {
    type: "retrying",
    attempt: requireNumberField(raw, "attempt"),
    maxAttempts: requireNumberField(raw, "max_attempts"),
    error: requireStringField(raw, "error"),
    delayMs: requireNumberField(raw, "delay_ms"),
    ...assistantMessageIdField(raw),
  };
}

function transcriptIdentityField(raw: Record<string, unknown>): { identity?: TranscriptMessageIdentity } {
  if (!hasOwn(raw, "identity")) return {};
  const identity = requireRecordField(raw, "identity");
  for (const field of ["interaction_id", "run_id", "objective_id"]) {
    if (hasOwn(identity, field) && identity[field] !== null) requireStringField(identity, field);
  }
  if (hasOwn(identity, "realtime_origin") && identity.realtime_origin !== null) {
    const origin = requireRecordField(identity, "realtime_origin");
    requireNonNegativeIntegerField(origin, "canonical_row_sequence");
    requireStringField(origin, "channel_id");
    requireStringField(origin, "session_id");
    if (hasOwn(origin, "provider_item_ids")) {
      const items = origin.provider_item_ids;
      if (!Array.isArray(items) || items.some(item => typeof item !== "string")) {
        throw new Error("identity.realtime_origin.provider_item_ids must be strings");
      }
    }
    if (hasOwn(origin, "context_observation_id") && origin.context_observation_id !== null) {
      const observation = requireRecordField(origin, "context_observation_id");
      for (const field of ["channel_id", "namespace", "nonce"]) requireStringField(observation, field);
    }
  }
  return { identity: identity as TranscriptMessageIdentity };
}

function requireOneOf<T extends string>(
  value: string,
  field: string,
  allowed: readonly T[],
): T {
  if (!(allowed as readonly string[]).includes(value)) {
    throw new Error(`${field} must be one of ${allowed.join(", ")}`);
  }
  return value as T;
}

function parseAccounting(raw: unknown): ProviderTokenAccounting | undefined {
  if (raw == null) {
    return undefined;
  }
  if (!isPlainRecord(raw)) {
    throw new Error("usage.accounting must be an object");
  }
  return {
    provider: requireStringField(raw, "provider"),
    model: requireStringField(raw, "model"),
    presentedTokens: requireNumberField(raw, "presented_tokens"),
    convention: requireStringField(raw, "convention"),
    aggregation: requireStringField(raw, "aggregation"),
  };
}

/** Parse a wire usage object (per-call or cumulative). */
export function parseUsage(raw: unknown): Usage {
  if (!isPlainRecord(raw)) {
    throw new Error("missing usage");
  }
  const accounting = parseAccounting(raw.accounting);
  return {
    inputTokens: requireNumberField(raw, "input_tokens"),
    outputTokens: requireNumberField(raw, "output_tokens"),
    cacheCreationTokens: raw.cache_creation_tokens != null
      ? requireNumberField(raw, "cache_creation_tokens")
      : undefined,
    cacheReadTokens: raw.cache_read_tokens != null
      ? requireNumberField(raw, "cache_read_tokens")
      : undefined,
    ...(raw.reasoning_tokens != null
      ? { reasoningTokens: requireNumberField(raw, "reasoning_tokens") }
      : {}),
    ...(accounting !== undefined ? { accounting } : {}),
  };
}

function hasOwn(raw: Record<string, unknown>, field: string): boolean {
  return Object.prototype.hasOwnProperty.call(raw, field);
}

function parseTerminalCauseKind(raw: Record<string, unknown>): TurnTerminalCauseKind | undefined {
  const causeKind = parseWireString(raw.terminal_cause_kind ?? raw.terminalCauseKind);
  if (
    causeKind !== undefined &&
    TURN_TERMINAL_CAUSE_KINDS.has(causeKind as TurnTerminalCauseKind)
  ) {
    return causeKind as TurnTerminalCauseKind;
  }
  return undefined;
}

function terminalCauseKindField(
  raw: Record<string, unknown>,
): { readonly terminalCauseKind: TurnTerminalCauseKind } | Record<string, never> {
  const terminalCauseKind = parseTerminalCauseKind(raw);
  return terminalCauseKind === undefined ? {} : { terminalCauseKind };
}

function parseAgentErrorReason(raw: unknown): AgentErrorReason | null | undefined {
  if (raw === undefined) {
    return undefined;
  }
  if (raw === null) {
    return null;
  }
  if (!isPlainRecord(raw)) {
    throw new Error("error_report.reason must be object");
  }

  const reasonType = parseWireString(raw.reason_type ?? raw.reasonType);
  if (reasonType === undefined) {
    throw new Error("error_report.reason.reason_type must be string");
  }

  if (reasonType === "turn_terminal_cause") {
    const outcome = parseWireString(raw.outcome);
    const causeKind = parseWireString(raw.cause_kind ?? raw.causeKind);
    if (
      outcome !== undefined &&
      causeKind !== undefined &&
      TURN_TERMINAL_OUTCOMES.has(outcome as TurnTerminalOutcome) &&
      TURN_TERMINAL_CAUSE_KINDS.has(causeKind as TurnTerminalCauseKind)
    ) {
      return {
        reasonType,
        outcome: outcome as TurnTerminalOutcome,
        causeKind: causeKind as TurnTerminalCauseKind,
      };
    }
    return undefined;
  }

  if (reasonType === "llm_provider_error") {
    const providerErrorKind = requireStringField(raw, "provider_error_kind");
    const providerErrorRetryability = requireStringField(raw, "provider_error_retryability");
    if (providerErrorRetryability !== "retryable" && providerErrorRetryability !== "non_retryable") {
      throw new Error("error_report.reason.provider_error_retryability is invalid");
    }
    if (!hasOwn(raw, "provider_error")) {
      throw new Error("error_report.reason.provider_error is required");
    }
    return {
      reasonType,
      providerErrorKind,
      providerErrorRetryability,
      providerError: raw.provider_error,
    };
  }

  if (reasonType === "content_filtered") {
    const stop = raw.stop;
    if (stop !== "refusal" && stop !== "content_filter") {
      return { reasonType: "unknown", rawReasonType: reasonType, raw };
    }
    // Provider evidence never fails the report: a detail that is not a
    // provider-tagged object reads as absent, as Core decodes it.
    const detail = raw.detail;
    if (isPlainRecord(detail) && typeof detail.provider === "string") {
      return { reasonType, stop, detail: detail as ContentFilteredStopDetail };
    }
    return { reasonType, stop };
  }

  if (reasonType === "reasoning_effort_refused") {
    const refusal = parseReasoningEffortRefusal(raw.refusal);
    // A refusal this SDK cannot read (a reason from a newer server) is
    // never read as another one: the raw data stays.
    return refusal === undefined
      ? { reasonType: "unknown", rawReasonType: reasonType, raw }
      : { reasonType, refusal };
  }

  if (!["hook_denied", "hook_timeout", "hook_execution_failed"].includes(reasonType)) {
    return { reasonType: "unknown", rawReasonType: reasonType, raw };
  }

  const reason: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(raw)) {
    if (key !== "hook_id" && key !== "hook_id_string") {
      reason[key] = value;
    }
  }
  reason.reason_type = reasonType;

  if (reasonType === "hook_denied") {
    reason.point = requireStringField(raw, "point");
    reason.reason_code = requireStringField(raw, "reason_code");
  } else {
    reason.hook_id = requireStringField(raw, "hook_id");
  }

  if (reasonType === "hook_timeout") {
    reason.timeout_ms = requireNumberField(raw, "timeout_ms");
  }
  if (reasonType === "hook_execution_failed") {
    reason.reason = requireStringField(raw, "reason");
  }

  if (reasonType === "hook_denied" && hasOwn(raw, "hook_id")) {
    const hookId = raw.hook_id;
    if (hookId !== null && typeof hookId !== "string") {
      throw new Error("error_report.reason.hook_id must be string or null");
    }
    reason.hook_id = hookId;
  }

  return reason as HookAgentErrorReason;
}

function parseAgentErrorReport(raw: unknown): AgentErrorReport | null | undefined {
  if (raw === undefined) {
    return undefined;
  }
  if (raw === null) {
    return null;
  }
  if (!isPlainRecord(raw)) {
    throw new Error("error_report must be object");
  }

  const reason = hasOwn(raw, "reason")
    ? parseAgentErrorReason(raw.reason)
    : undefined;
  return {
    class: requireStringField(raw, "class"),
    message: requireStringField(raw, "message"),
    ...(reason !== undefined ? { reason } : {}),
  };
}

function validateRunInputBlock(raw: unknown): void {
  if (!isPlainRecord(raw)) {
    throw new Error("input content block must be object");
  }
  switch (raw.type) {
    case "text":
      requireStringField(raw, "text");
      return;
    case "image":
    case "video": {
      requireStringField(raw, "media_type");
      if (raw.type === "video") {
        const duration = requireNumberField(raw, "duration_ms");
        if (!Number.isInteger(duration) || duration < 0 || duration >= 2 ** 64) {
          throw new Error("input video duration_ms must be a non-negative u64 integer");
        }
      }
      if (raw.source === "inline") {
        requireStringField(raw, "data");
      } else if (raw.type === "image" && raw.source === "blob") {
        requireStringField(raw, "blob_id");
      } else if (raw.type === "video" && raw.source === "uri") {
        requireStringField(raw, "uri");
      } else {
        throw new Error("input content block has unsupported media source");
      }
      return;
    }
    case "structured":
      if (!hasOwn(raw, "data")) {
        throw new Error("structured input content requires data");
      }
      return;
    case "skill_context": {
      const key = requireRecordField(raw, "skill_key");
      const source = requireStringField(key, "source_uuid");
      const uuid = source.startsWith("urn:uuid:") ? source.slice(9)
        : source.startsWith("{") && source.endsWith("}") ? source.slice(1, -1)
        : source;
      if (!/^(?:[0-9a-f]{32}|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$/i.test(uuid)) {
        throw new Error("skill context requires a valid source_uuid");
      }
      if (!/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(requireStringField(key, "skill_name"))) {
        throw new Error("skill context requires a canonical skill_name");
      }
      requireStringField(raw, "text");
      return;
    }
    default:
      throw new Error("input content block must have a known type");
  }
}

function parseRunInput(raw: unknown): RunInput {
  if (!isPlainRecord(raw)) {
    throw new Error("input must be object");
  }
  if (raw.kind === "content") {
    if (typeof raw.content !== "string") {
      if (!Array.isArray(raw.content)) {
        throw new Error("input.content must be string or content block array");
      }
      for (const block of raw.content) validateRunInputBlock(block);
    }
  } else if (raw.kind !== "pending_tool_results") {
    throw new Error("input.kind must be a known run input variant");
  }
  return raw as RunInput;
}

function parseContentBlocks(raw: unknown, legacyText?: unknown): readonly ContentBlock[] {
  if (Array.isArray(raw)) return raw as readonly ContentBlock[];
  if (raw != null) throw new Error("content must be a content block array");
  if (typeof legacyText === "string" && legacyText.length > 0) {
    return [{ type: "text", text: legacyText }];
  }
  return [];
}

/**
 * A tool config payload's lifecycle fact, derived like rkat-rpc derives it.
 *
 * Tool-scope, deferred-catalog and failed-closed changes are settled, and an
 * external tool delta is settled unless it is pending or draining. Only a
 * status this SDK does not know falls back to the stored bit: `settled` from
 * rkat-rpc 0.9.4 and later, or the `persisted` that 0.9.3 and earlier stored
 * (served back unchanged), which was `false` for tool-scope, deferred-catalog
 * and failed-closed changes that had already applied.
 */
function toolConfigSettled(payloadRaw: Record<string, unknown>): boolean {
  const stored = requireBooleanField(payloadRaw, hasOwn(payloadRaw, "settled") ? "settled" : "persisted");
  const status = payloadRaw.status_info;
  if (isPlainRecord(status)) {
    switch (status.kind) {
      case "boundary_applied":
      case "deferred_catalog_delta":
      case "warning_failed_closed":
        return true;
      case "external_tool_delta":
        if (status.phase === "applied" || status.phase === "forced" || status.phase === "failed") {
          return true;
        }
        if (status.phase === "pending" || status.phase === "draining") {
          return false;
        }
        break;
    }
  }
  return stored;
}

function parseToolConfigChangeStatus(raw: unknown): ToolConfigChangeStatus | undefined {
  if (raw == null || typeof raw !== "object") {
    return undefined;
  }

  const value = raw as Record<string, unknown>;
  const kind = String(value.kind ?? "");
  switch (kind) {
    case "boundary_applied":
      return {
        kind,
        base_changed: typeof value.base_changed === "boolean" ? value.base_changed : false,
        visible_changed: typeof value.visible_changed === "boolean" ? value.visible_changed : false,
        revision: Number(value.revision ?? 0),
      };
    case "deferred_catalog_delta":
      return {
        kind,
        added_hidden_count: Number(value.added_hidden_count ?? 0),
        removed_hidden_count: Number(value.removed_hidden_count ?? 0),
        pending_source_count: Number(value.pending_source_count ?? 0),
      };
    case "warning_failed_closed":
      return {
        kind,
        error: String(value.error ?? ""),
      };
    case "external_tool_delta": {
      const refusal = value.confinement_refusal == null
        ? undefined
        : requireStringField(value, "confinement_refusal");
      if (refusal !== undefined && !hasOwn(CONFINEMENT_REFUSAL_MESSAGES, refusal)) {
        throw new Error("confinement_refusal must be a known native reason");
      }
      return {
        kind,
        phase: String(value.phase ?? "pending") as ExternalToolDeltaPhase,
        ...(value.detail != null ? { detail: String(value.detail) } : {}),
        ...(refusal !== undefined ? { confinement_refusal: refusal as ConfinementRefusal } : {}),
      };
    }
    default:
      return undefined;
  }
}

function parseSkillKey(raw: unknown): SkillKey | undefined {
  if (!isPlainRecord(raw)) {
    return undefined;
  }
  const value = raw;
  const sourceUuid = value.source_uuid ?? value.sourceUuid;
  const skillName = value.skill_name ?? value.skillName;
  if (typeof sourceUuid !== "string" || sourceUuid.length === 0) {
    return undefined;
  }
  if (typeof skillName !== "string" || skillName.length === 0) {
    return undefined;
  }
  return {
    sourceUuid,
    skillName,
  };
}

function requireSkillKey(raw: unknown, field: string): SkillKey {
  const skillKey = parseSkillKey(raw);
  if (!skillKey) {
    throw new Error(`${field} must be SkillKey`);
  }
  return skillKey;
}

function requireSkillKeyArray(raw: unknown): readonly SkillKey[] {
  if (!Array.isArray(raw)) {
    throw new Error("skills must be SkillKey array");
  }
  return raw.map((skill, index) => requireSkillKey(skill, `skills[${index}]`));
}

const STOP_REASONS = new Set<StopReason>([
  "end_turn",
  "tool_use",
  "max_tokens",
  "stop_sequence",
  "content_filter",
  "cancelled",
  "refusal",
  "pause_turn",
  "context_window_exceeded",
]);

function parseStopReason(raw: unknown): StopReason | undefined {
  return typeof raw === "string" && STOP_REASONS.has(raw as StopReason)
    ? (raw as StopReason)
    : undefined;
}

const TOOL_CONFIG_CHANGE_OPERATIONS = new Set<ToolConfigChangeOperation>([
  "add",
  "remove",
  "reload",
]);

function parseToolConfigChangeOperation(raw: unknown): ToolConfigChangeOperation | undefined {
  return typeof raw === "string" && TOOL_CONFIG_CHANGE_OPERATIONS.has(raw as ToolConfigChangeOperation)
    ? (raw as ToolConfigChangeOperation)
    : undefined;
}

function parseWireString(raw: unknown): string | undefined {
  return typeof raw === "string" ? raw : undefined;
}

function parseWireBoolean(raw: unknown): boolean | undefined {
  return typeof raw === "boolean" ? raw : undefined;
}

const TURN_TERMINAL_OUTCOMES = new Set<TurnTerminalOutcome>([
  "none",
  "completed",
  "failed",
  "cancelled",
  "budget_exhausted",
  "time_budget_exceeded",
  "structured_output_validation_failed",
]);

const TURN_TERMINAL_CAUSE_KINDS = new Set<TurnTerminalCauseKind>([
  "unknown",
  "hook_denied",
  "hook_failure",
  "llm_failure",
  "tool_failure",
  "structured_output_validation_failed",
  "budget_exhausted",
  "time_budget_exceeded",
  "retry_exhausted",
  "turn_limit_reached",
  "runtime_apply_failure",
  "fatal_failure",
]);

function parseSkillResolutionFailureReason(
  raw: unknown,
): SkillResolutionFailureReason | undefined {
  if (raw == null || typeof raw !== "object") {
    return undefined;
  }

  const value = raw as Record<string, unknown>;
  const reasonTypeRaw = value.reason_type ?? value.reasonType;
  if (typeof reasonTypeRaw !== "string") {
    return undefined;
  }
  const reasonType = reasonTypeRaw;
  switch (reasonType) {
    case "not_found": {
      const key = parseSkillKey(value.key);
      return key ? { reasonType, key } : undefined;
    }
    case "capability_unavailable": {
      const key = parseSkillKey(value.key);
      if (!key || typeof value.capability !== "string" || value.capability.length === 0) {
        return undefined;
      }
      return {
        reasonType,
        key,
        capability: value.capability,
      };
    }
    case "load":
    case "parse":
      return { reasonType, message: String(value.message ?? "") };
    case "source_uuid_collision":
      return {
        reasonType,
        sourceUuid: String(value.source_uuid ?? value.sourceUuid ?? ""),
        existingFingerprint: String(value.existing_fingerprint ?? value.existingFingerprint ?? ""),
        newFingerprint: String(value.new_fingerprint ?? value.newFingerprint ?? ""),
      };
    case "source_uuid_mutation_without_lineage":
      return {
        reasonType,
        fingerprint: String(value.fingerprint ?? ""),
        existingSourceUuid: String(value.existing_source_uuid ?? value.existingSourceUuid ?? ""),
        mutatedSourceUuid: String(value.mutated_source_uuid ?? value.mutatedSourceUuid ?? ""),
      };
    case "missing_skill_remaps":
      return {
        reasonType,
        eventId: String(value.event_id ?? value.eventId ?? ""),
        eventKind: String(value.event_kind ?? value.eventKind ?? ""),
      };
    case "remap_without_lineage":
      return {
        reasonType,
        fromSourceUuid: String(value.from_source_uuid ?? value.fromSourceUuid ?? ""),
        fromSkillName: String(value.from_skill_name ?? value.fromSkillName ?? ""),
        toSourceUuid: String(value.to_source_uuid ?? value.toSourceUuid ?? ""),
        toSkillName: String(value.to_skill_name ?? value.toSkillName ?? ""),
      };
    case "unknown_skill_alias":
      return { reasonType, alias: String(value.alias ?? "") };
    case "remap_cycle":
      return {
        reasonType,
        sourceUuid: String(value.source_uuid ?? value.sourceUuid ?? ""),
        skillName: String(value.skill_name ?? value.skillName ?? ""),
      };
    case "no_skill_engine": {
      if (!Array.isArray(value.requested)) {
        return undefined;
      }
      const requested: SkillKey[] = [];
      for (const entry of value.requested) {
        const key = parseSkillKey(entry);
        if (!key) {
          return undefined;
        }
        requested.push(key);
      }
      return { reasonType, requested };
    }
    case "unknown":
      return { reasonType, message: String(value.message ?? "") };
    default:
      return {
        reasonType: "unknown",
        message: String(value.message ?? ""),
        rawReasonType: reasonType,
      };
  }
}

/**
 * The skill and the reason of a skill that did not resolve, read from `raw`:
 * a `skill_resolution_failed` event, or an entry of an answer's
 * `skill_resolution_failures`. Both carry the same two members.
 *
 * @internal
 */
export function parseSkillResolutionFailure(
  raw: Record<string, unknown>,
): SkillResolutionFailure {
  const skillKey = parseSkillKey(raw.skill_key);
  const reason = parseSkillResolutionFailureReason(raw.reason);
  return {
    ...(skillKey ? { skillKey } : {}),
    ...(reason ? { reason } : {}),
  };
}

function parseInteractionFailureReason(raw: unknown): InteractionFailureReason {
  if (!isPlainRecord(raw)) {
    throw new Error("interaction_failed.reason must be object");
  }
  const kind = requireStringField(raw, "kind");
  switch (kind) {
    case "cancelled":
    case "outcome_unknown":
      return { kind };
    case "extraction_failed":
      return {
        kind,
        lastOutput: requireStringField(raw, "last_output"),
        attempts: requireNonNegativeIntegerField(raw, "attempts"),
        reason: requireStringField(raw, "reason"),
      };
    case "abandoned":
    case "finalization_failed":
      return { kind, detail: requireStringField(raw, "detail") };
    default:
      return { kind: "unknown", rawKind: kind, raw };
  }
}

const SUMMARIZATION_TRIM_STAGES: readonly SummarizationTrimStage[] = [
  "tool_results",
  "context",
  "user_requests",
];

function parseSummarizationSourceBound(raw: unknown): SummarizationSourceBound {
  if (!isPlainRecord(raw)) {
    throw new Error("summary_source.source_bound must be object");
  }
  const kind = requireStringField(raw, "kind");
  switch (kind) {
    case "whole":
      return { kind };
    case "trimmed": {
      const through = requireStringField(raw, "through");
      const stage = SUMMARIZATION_TRIM_STAGES.find((known) => known === through);
      if (stage !== undefined) {
        return { kind, through: stage };
      }
      return { kind: "unknown", rawKind: kind, raw };
    }
    case "requests_only":
      return {
        kind,
        kept: requireNonNegativeIntegerField(raw, "kept"),
        of: requireNonNegativeIntegerField(raw, "of"),
      };
    default:
      return { kind: "unknown", rawKind: kind, raw };
  }
}

function parseCompactionSummarySource(raw: unknown): CompactionSummarySource {
  if (!isPlainRecord(raw)) {
    throw new Error("compaction_completed.summary_source must be object");
  }
  const kind = requireStringField(raw, "kind");
  switch (kind) {
    case "provider_call":
      return { kind, sourceBound: parseSummarizationSourceBound(raw.source_bound) };
    case "host_curator":
    case "mechanical_fallback":
      return { kind };
    default:
      return { kind: "unknown", rawKind: kind, raw };
  }
}

function parseStreamTruncationReason(raw: unknown): StreamTruncationReason {
  if (!isPlainRecord(raw)) {
    throw new Error("stream_truncated.reason must be object");
  }
  const kind = requireStringField(raw, "kind");
  switch (kind) {
    case "channel_full":
      return { kind };
    case "stream_lagged":
    case "output_audio_degraded":
      return { kind, dropped: requireNonNegativeIntegerField(raw, "dropped") };
    case "remote_cursor_overrun":
      return { kind, watermark: requireNonNegativeIntegerField(raw, "watermark") };
    case "oversized_remote_event":
      return {
        kind,
        durableSeq: requireNonNegativeIntegerField(raw, "durable_seq"),
        encodedBytes: requireNonNegativeIntegerField(raw, "encoded_bytes"),
        maxBytes: requireNonNegativeIntegerField(raw, "max_bytes"),
      };
    default:
      return { kind: "unknown", rawKind: kind, raw };
  }
}

/**
 * Parse a raw wire event dict into a typed {@link StreamEvent}.
 *
 * Fails CLOSED: a `type` that is not in the generated
 * {@link KNOWN_AGENT_EVENT_TYPES} inventory (including an empty/absent `type`)
 * throws a typed {@link MeerkatError}. A `type` that is in the inventory but
 * has no parser case in this SDK version is surfaced as an {@link UnknownEvent}
 * for forward-compatibility; a known type with a malformed payload is preserved
 * as a `malformed_event` {@link MalformedEvent}.
 */
export function parseEvent(raw: Record<string, unknown>): StreamEvent {
  const hasScopedEnvelopeKey = Object.hasOwn(raw, "event") ||
    Object.hasOwn(raw, "scope_id") ||
    Object.hasOwn(raw, "scope_path");

  if (hasScopedEnvelopeKey) {
    if (raw.type !== undefined) {
      throw invalidScopedEvent(raw, "outer `type` must be absent");
    }
    if (typeof raw.scope_id !== "string" || raw.scope_id.length === 0) {
      throw invalidScopedEvent(raw, "`scope_id` must be a non-empty string");
    }
    if (!Array.isArray(raw.scope_path)) {
      throw invalidScopedEvent(raw, "`scope_path` must be an array");
    }
    if (
      typeof raw.event !== "object" ||
      raw.event === null ||
      Array.isArray(raw.event)
    ) {
      throw invalidScopedEvent(raw, "`event` must be an object");
    }

    const scopePath = parseScopePath(raw.scope_path, raw);
    const canonicalScopeId = scopeIdFromPath(scopePath);
    if (raw.scope_id !== canonicalScopeId) {
      throw invalidScopedEvent(
        raw,
        `\`scope_id\` ${JSON.stringify(raw.scope_id)} does not match canonical ${JSON.stringify(canonicalScopeId)}`,
      );
    }

    return {
      type: "scoped_agent_event",
      scopeId: canonicalScopeId,
      scopePath,
      event: parseCoreEvent(raw.event as Record<string, unknown>),
    };
  }

  return parseCoreEvent(raw);
}

function invalidScopedEvent(raw: Record<string, unknown>, reason: string): MeerkatError {
  return new MeerkatError(
    "INVALID_RESPONSE",
    `invalid scoped agent event: ${reason}`,
    raw,
  );
}

function requiredScopeString(
  frame: Record<string, unknown>,
  field: string,
  frameIndex: number,
  raw: Record<string, unknown>,
): string {
  const value = frame[field];
  if (typeof value !== "string" || value.length === 0) {
    throw invalidScopedEvent(
      raw,
      `\`scope_path[${frameIndex}].${field}\` must be a non-empty string`,
    );
  }
  return value;
}

function parseScopePath(
  value: readonly unknown[],
  raw: Record<string, unknown>,
): StreamScopeFrame[] {
  return value.map((entry, index) => {
    if (typeof entry !== "object" || entry === null || Array.isArray(entry)) {
      throw invalidScopedEvent(raw, `\`scope_path[${index}]\` must be an object`);
    }

    const frame = entry as Record<string, unknown>;
    switch (frame.scope) {
      case "primary":
        return {
          scope: "primary",
          session_id: requiredScopeString(frame, "session_id", index, raw),
        };
      case "mob_member":
        return {
          scope: "mob_member",
          flow_run_id: requiredScopeString(frame, "flow_run_id", index, raw),
          agent_identity: requiredScopeString(frame, "agent_identity", index, raw),
        };
      default:
        throw invalidScopedEvent(
          raw,
          `\`scope_path[${index}].scope\` has unknown value ${JSON.stringify(frame.scope)}`,
        );
    }
  });
}

function scopeIdFromPath(path: readonly StreamScopeFrame[]): string {
  if (path.length === 0) {
    return "primary";
  }
  return path
    .map((frame) =>
      frame.scope === "primary" ? "primary" : `mob:${frame.agent_identity}`
    )
    .join("/");
}

const KNOWN_AGENT_EVENT_TYPE_SET: ReadonlySet<string> = new Set(KNOWN_AGENT_EVENT_TYPES);

/** Parse a raw wire event as a core (non-wrapper) agent event. */
export function parseCoreEvent(raw: Record<string, unknown>): AgentEvent {
  const type = String(raw.type ?? "");

  // Row #283: a frame with no `type` discriminant is malformed, not a typed
  // event — preserve it as a `malformed_event` frame (never fabricate a typed
  // event from a missing discriminant, and never crash a streaming consumer on
  // a control/keepalive frame).
  if (type === "") {
    return malformedEvent(raw, type, "event is missing a `type` discriminant");
  }
  // Fail CLOSED on a present-but-unknown discriminant: a `type` absent from the
  // schema-derived KNOWN_AGENT_EVENT_TYPES inventory is a contract violation for
  // a version-matched client. (Version skew is handled separately by the
  // contract-version check.) A type that IS in the inventory but has no parser
  // case below falls through to `default` and is surfaced as a forward-compatible
  // UnknownEvent. This guard is OUTSIDE the try/catch so it is not laundered.
  if (!KNOWN_AGENT_EVENT_TYPE_SET.has(type)) {
    throw new MeerkatError("UNKNOWN_EVENT_TYPE", `unknown agent event type "${type}"`, raw);
  }

  try {
  switch (type) {
    // Session lifecycle
    case "run_started":
      return {
        type,
        sessionId: requireStringField(raw, "session_id"),
        input: parseRunInput(raw.input),
        ...transcriptIdentityField(raw),
        ...reasoningEffortResolutionField(raw.reasoning_effort, "reasoningEffort"),
      };
    case "run_completed":
      return {
        type,
        sessionId: requireStringField(raw, "session_id"),
        result: requireStringField(raw, "result"),
        ...(raw.structured_output !== undefined ? { structuredOutput: raw.structured_output } : {}),
        ...(raw.extraction_required !== undefined ? { extractionRequired: Boolean(raw.extraction_required) } : {}),
        usage: parseUsage(raw.usage),
        ...terminalCauseKindField(raw),
        ...transcriptIdentityField(raw),
        ...assistantMessageIdField(raw),
      };
    case "extraction_succeeded": {
      const rawWarnings = Array.isArray(raw.schema_warnings) ? raw.schema_warnings : undefined;
      const schemaWarnings = rawWarnings?.map((warning) => {
        const record = isPlainRecord(warning) ? warning : {};
        return {
          provider: String(record.provider ?? ""),
          path: String(record.path ?? ""),
          message: String(record.message ?? ""),
        };
      });
      return {
        type,
        sessionId: requireStringField(raw, "session_id"),
        structuredOutput: raw.structured_output,
        ...(schemaWarnings ? { schemaWarnings } : {}),
      };
    }
    case "extraction_failed":
      return {
        type,
        sessionId: requireStringField(raw, "session_id"),
        lastOutput: requireStringField(raw, "last_output"),
        attempts: requireNumberField(raw, "attempts"),
        reason: requireStringField(raw, "reason"),
      };
    case "run_failed": {
      const errorReport = parseAgentErrorReport(raw.error_report);
      return {
        type,
        sessionId: requireStringField(raw, "session_id"),
        errorClass: errorReport?.class ?? requireStringField(raw, "error_class"),
        error: errorReport?.message ?? requireStringField(raw, "error"),
        ...terminalCauseKindField(raw),
        ...(hasOwn(raw, "error_report") ? { errorReport: errorReport ?? null } : {}),
        ...transcriptIdentityField(raw),
      };
    }

    // Turn / LLM
    case "turn_started":
      return { type, turnNumber: requireNumberField(raw, "turn_number"), ...assistantMessageIdField(raw) };
    case "text_delta":
      return { type, delta: requireStringField(raw, "delta"), ...assistantMessageIdField(raw) };
    case "text_complete":
      return { type, content: requireStringField(raw, "content"), ...assistantMessageIdField(raw) };
    case "tool_call_requested":
      return {
        type,
        id: requireStringField(raw, "id"),
        name: requireStringField(raw, "name"),
        args: requireRecordField(raw, "args"),
      };
    case "tool_result_received":
      return {
        type,
        id: requireStringField(raw, "id"),
        name: requireStringField(raw, "name"),
        content: parseContentBlocks(raw.content),
        isError: requireBooleanField(raw, "is_error"),
      };
    case "turn_completed":
      return {
        type,
        stopReason: requireOneOf(
          requireStringField(raw, "stop_reason"),
          "stop_reason",
          [
            "end_turn",
            "tool_use",
            "max_tokens",
            "stop_sequence",
            "content_filter",
            "cancelled",
            "refusal",
            "pause_turn",
            "context_window_exceeded",
          ] as const,
        ),
        // An unaccounted turn omits `usage` entirely. Parsing it as a zero row
        // would turn "no measurement" into a wrong measurement that looks
        // right, and rejecting the event would let an accounting gap erase a
        // completed turn.
        ...(raw.usage !== undefined && raw.usage !== null ? { usage: parseUsage(raw.usage) } : {}),
        ...assistantMessageIdField(raw),
      };

    // Tool execution
    case "tool_execution_started":
      return { type, id: requireStringField(raw, "id"), name: requireStringField(raw, "name") };
    case "tool_execution_completed":
      return {
        type,
        id: requireStringField(raw, "id"),
        name: requireStringField(raw, "name"),
        ...(parseWireBoolean(raw.is_error) != null ? { isError: parseWireBoolean(raw.is_error) } : {}),
        ...(typeof raw.duration_ms === "number" && Number.isFinite(raw.duration_ms)
          ? { durationMs: raw.duration_ms }
          : {}),
      };
    case "tool_execution_timed_out":
      return { type, id: requireStringField(raw, "id"), name: requireStringField(raw, "name"), timeoutMs: requireNumberField(raw, "timeout_ms") };

    // Compaction
    case "compaction_started":
      return { type, inputTokens: requireNumberField(raw, "input_tokens"), estimatedHistoryTokens: requireNumberField(raw, "estimated_history_tokens"), messageCount: requireNumberField(raw, "message_count") };
    case "compaction_completed":
      return {
        type,
        summaryTokens: requireNumberField(raw, "summary_tokens"),
        messagesBefore: requireNumberField(raw, "messages_before"),
        messagesAfter: requireNumberField(raw, "messages_after"),
        ...(raw.summary_source === undefined || raw.summary_source === null
          ? {}
          : { summarySource: parseCompactionSummarySource(raw.summary_source) }),
        ...(raw.estimated_history_tokens_after === undefined ||
        raw.estimated_history_tokens_after === null
          ? {}
          : {
              estimatedHistoryTokensAfter: requireNonNegativeIntegerField(
                raw,
                "estimated_history_tokens_after",
              ),
            }),
      };
    case "compaction_failed": {
      const reason = requireRecordField(raw, "reason");
      requireStringField(reason, "kind");
      return { type, reason };
    }

    // Budget
    case "budget_warning":
      return { type, budgetType: requireOneOf(requireStringField(raw, "budget_type"), "budget_type", ["tokens", "time", "tool_calls"] as const), used: requireNumberField(raw, "used"), limit: requireNumberField(raw, "limit"), percent: requireNumberField(raw, "percent") };

    // Retry
    case "retrying":
      return parseRetryingEvent(raw);

    // Hooks
    case "hook_started":
      return { type, hookId: requireStringField(raw, "hook_id"), point: requireStringField(raw, "point") as HookPoint };
    case "hook_completed":
      return { type, hookId: requireStringField(raw, "hook_id"), point: requireStringField(raw, "point") as HookPoint, durationMs: requireNumberField(raw, "duration_ms") };
    case "hook_failed": {
      const reason = hasOwn(raw, "reason") ? parseHookFailureReason(raw.reason) : undefined;
      return {
        type, hookId: requireStringField(raw, "hook_id"), point: requireStringField(raw, "point") as HookPoint,
        error: reason ? hookFailureMessage(reason) : requireStringField(raw, "error"),
        ...(reason ? { reason } : {}),
      };
    }
    case "hook_denied":
      return { type, hookId: requireStringField(raw, "hook_id"), point: requireStringField(raw, "point") as HookPoint, reasonCode: requireStringField(raw, "reason_code"), message: requireStringField(raw, "message"), ...(hasOwn(raw, "payload") ? { payload: raw.payload } : {}) };

    // Skills
    case "skills_resolved":
      return {
        type,
        skills: requireSkillKeyArray(raw.skills),
        injectionBytes: requireNumberField(raw, "injection_bytes"),
      };
    case "skill_resolution_failed":
      return { type, ...parseSkillResolutionFailure(raw) };

    // Interaction (comms)
    case "interaction_complete":
      return {
        type,
        interactionId: requireStringField(raw, "interaction_id"),
        result: requireStringField(raw, "result"),
        ...(raw.structured_output !== undefined ? { structuredOutput: raw.structured_output } : {}),
      };
    case "interaction_failed":
      return {
        type,
        interactionId: requireStringField(raw, "interaction_id"),
        reason: parseInteractionFailureReason(raw.reason),
      };

    // Reasoning effort
    case "request_reasoning_effort_resolved":
      return {
        type,
        ...reasoningEffortResolutionField(raw.resolution, "resolution"),
        ...(typeof raw.turn_number === "number" ? { turnNumber: raw.turn_number } : {}),
        ...(typeof raw.fallback_attempt === "number"
          ? { fallbackAttempt: raw.fallback_attempt }
          : {}),
      };

    // Stream management
    case "stream_truncated":
      return { type, reason: parseStreamTruncationReason(raw.reason) };
    case "tool_config_changed": {
      if (!isPlainRecord(raw.payload)) throw new Error("payload must be object");
      const payloadRaw = raw.payload;
      const appliedAtTurnRaw = payloadRaw.applied_at_turn;
      const appliedAtTurn = typeof appliedAtTurnRaw === "number" && Number.isFinite(appliedAtTurnRaw)
        ? appliedAtTurnRaw
        : undefined;
      const statusInfo = parseToolConfigChangeStatus(payloadRaw?.status_info);
      return {
        type,
        payload: {
          ...(statusInfo != null ? { status_info: statusInfo } : {}),
          operation: requireOneOf(requireStringField(payloadRaw, "operation"), "operation", ["add", "remove", "reload"] as const),
          target: requireStringField(payloadRaw, "target"),
          settled: toolConfigSettled(payloadRaw),
          ...(appliedAtTurn != null ? { applied_at_turn: appliedAtTurn } : {}),
        },
      };
    }
    case "background_job_completed": {
      return {
        type,
        jobId: requireStringField(raw, "job_id"),
        displayName: requireStringField(raw, "display_name"),
        terminalStatus: requireOneOf(
          requireStringField(raw, "terminal_status"),
          "terminal_status",
          ["completed", "failed", "aborted", "cancelled", "retired", "terminated"] as const,
        ),
        detail: requireStringField(raw, "detail"),
      };
    }
    case "live_channel_closed": {
      const reopen = raw.reopen_recommended;
      if (reopen !== undefined && typeof reopen !== "boolean") {
        throw new Error("reopen_recommended must be boolean");
      }
      return {
        type,
        sessionId: requireStringField(raw, "session_id"),
        channelId: requireStringField(raw, "channel_id"),
        reason: requireOneOf(
          requireStringField(raw, "reason"),
          "reason",
          [
            "client_requested",
            "client_disconnected",
            "provider_closed",
            "error",
            "media_fault",
            "replaced",
            "open_abandoned",
          ] as const,
        ),
        reopenRecommended: reopen === true,
      };
    }
    case "transcript_rewrite_committed": {
      if (!isPlainRecord(raw.record)) throw new Error("record must be object");
      return {
        type,
        sessionId: requireStringField(raw, "session_id"),
        record: raw.record,
      };
    }

    // Forward-compat: `type` is in the schema-known inventory (guaranteed by
    // the fail-closed guard above) but this SDK version has no parser case for
    // it yet. Surface it as an UnknownEvent rather than rejecting — it is a
    // genuine, contract-valid future event, not a violation.
    default:
      return { type, ...raw } as UnknownEvent;
  }
  } catch (error) {
    return malformedEvent(
      raw,
      type,
      error instanceof Error ? error.message : String(error),
    );
  }
}
