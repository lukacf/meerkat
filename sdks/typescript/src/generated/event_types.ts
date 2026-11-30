// Generated agent-event payload types for the Meerkat TypeScript SDK
// Source: artifacts/schemas/events.json (named $defs of the event roots)
//
// Every named payload definition in the event schema is emitted here so a
// consumer can name the reason enums and payload records the runtime
// publishes instead of mirroring them by hand. Coverage is asserted by
// scripts/verify_sdk_event_inventory.py.

import type {
  AssistantImageId,
  AuthBindingRef,
  BackgroundJobTerminalStatus,
  BindingId,
  BlobId,
  BlobRef,
  CommsNoticeKind,
  CompactionRewriteRange,
  ConfinementRefusal,
  ContentBlock,
  ContentInput,
  DeferredCatalogDelta,
  ExternalToolDeltaPhase,
  ForkBoundaryNotice,
  ForkNoticeKind,
  ForkNoticeSource,
  ForkNoticeSystemPrompt,
  ForkNoticeTools,
  ForkToolsNotComparedReason,
  GeminiImageMetadata,
  InstructionContentDigest,
  InstructionEntryKind,
  InstructionKey,
  InstructionKeyRef,
  InstructionNamespace,
  InteractionId,
  InterruptedInputKind,
  InterruptedToolRunDisposition,
  LiveBridgeEffectKind,
  LiveBridgeEffectOutcome,
  LiveChannelId,
  LiveContextObservationId,
  McpAttachmentRestoreWireOutcome,
  MeerkatSchema,
  MobMemberBinding,
  OpenAiImageMetadata,
  OperationId,
  OutputSchema,
  PeerId,
  PrincipalId,
  PrincipalKind,
  PrincipalQualification,
  PrincipalRef,
  ProfileId,
  PromptText,
  Provider,
  ProviderImageMetadata,
  RealmId,
  RealtimeMessageOrigin,
  RevisedPromptDisposition,
  RevisedPromptSource,
  RunId,
  SchemaCompat,
  SchemaFormat,
  SenderContentTaint,
  SessionId,
  SkillKey,
  SkillName,
  SourceUuid,
  StructuredProviderExtension,
  SystemNoticeBlock,
  SystemNoticeDirection,
  SystemNoticeKind,
  SystemNoticePeer,
  ToolConfigChangeDomain,
  ToolConfigChangeOperation,
  ToolConfigChangeStatus,
  ToolConfigChangedPayload,
  ToolDispatchAdmissionSource,
  ToolDispatchSettlementFailure,
  ToolDispatchTerminalErrorKind,
  ToolName,
  ToolProcessCessation,
  ToolProcessSpawner,
  TranscriptEditRewriteRange,
  TranscriptRewriteReason,
  TranscriptRewriteSelection,
  TrustDomainId,
} from './types.js';

export type AgentErrorClass = "llm" | "operation_refused" | "store" | "tool" | "policy_indeterminate" | "mcp" | "session_not_found" | "budget" | "max_tokens" | "content_filtered" | "max_turns" | "cancelled" | "invalid_state" | "operation_not_found" | "depth_limit" | "concurrency_limit" | "config" | "internal" | "build" | "auth" | "callback_pending" | "skill" | "structured_output" | "invalid_output_schema" | "hook" | "terminal" | "no_pending_boundary";

/**
 * The refusing stop a content-filtered run ended on: the closed pair of
 * [`StopReason`]s that fail a run as
 * [`AgentError::ContentFiltered`](crate::error::AgentError::ContentFiltered).
 */
export type ContentFilteredStop = "refusal" | "content_filter";

/**
 * Why a build's scoped tool grant gate was refused: a gate no grant could
 * honour. The agent factory answers it, and a session service surfaces it as
 * [`crate::error::AgentError::ToolGrantGateRefused`], whose wire form is an
 * invalid-params error carrying this refusal, tagged by `kind`.
 */
export type GrantGateRefusal = {
  family: string;
  kind: "unknown_family";
} | {
  family: string;
  kind: "family_disabled";
} | {
  family: string;
  kind: "family_not_mounted";
} | {
  kind: "tool_not_mounted";
  tool: string;
} | {
  kind: "unknown_tool";
  tool: string;
} | {
  kind: "policy_refused";
  tool: string;
} | {
  kind: "no_grant_service";
};

/**
 * Typed reason a hook execution failed (engine-level fault, not a guardrail
 * denial).
 *
 * Mirrors the [`HookReasonCode`] precedent: the variant is the typed owner of
 * the failure cause; the human-readable string is a [`Display`] derivation,
 * never a separately-stored field.
 *
 * [`Display`]: std::fmt::Display
 */
export type HookFailureReason = {
  reason_code: "timeout";
  timeout_ms: number;
} | {
  message: string;
  reason_code: "execution_failed";
} | {
  message: string;
  reason_code: "config_invalid";
} | {
  reason_code: "observe_only_violation";
} | {
  reason_code: "confinement_refused";
  refusal: ConfinementRefusal;
};

/**
 * Stable identifier for a configured hook.
 */
export type HookId = string;

/**
 * Hook points available in V1.
 */
export type HookPoint = "run_started" | "run_completed" | "run_failed" | "pre_llm_request" | "post_llm_response" | "pre_tool_execution" | "post_tool_execution" | "turn_boundary" | "runtime_input_accepted" | "runtime_input_rejected" | "runtime_input_deduplicated" | "peer_ingress_committed" | "peer_egress_committed" | "interaction_completed";

/**
 * Typed reason codes for guardrail denials.
 */
export type HookReasonCode = "policy_violation" | "safety_violation" | "schema_violation" | "timeout" | "runtime_error";

export type LlmProviderErrorKind = "invalid_request" | "content_filtered" | "server_error" | "server_overloaded" | "connection_reset" | "unknown" | "stream_parse_error" | "incomplete_response" | "operation_refused" | "operation_observation_unavailable" | "operation_authorization_unavailable" | "authorization_route_changed" | "request_too_large" | "quota_exhausted" | "policy_stop";

export type LlmProviderErrorRetryability = "retryable" | "non_retryable";

export type ModelFallbackSkipReason = "provider_boundary" | "auth_unavailable" | "context_fit" | "context_unknown" | "output_budget" | "tool_parity" | "modality_parity" | "request_unsupported" | "admission_unavailable" | "tool_choice_unsupported" | "reasoning_effort_unsupported";

/**
 * Where Gemini blocked a response.
 */
export type GeminiStopStage = "prompt" | "candidate";

/**
 * A provider's own account of why it refused or filtered a response, held
 * as tagged provider data.
 *
 * The meaning is the [`StopReason`] (and, for a failed run,
 * [`ContentFilteredStop`]); this is evidence. Its fields are the provider's
 * raw strings, tagged by provider, and nothing in the agent loop, retry,
 * error classification or error codes reads them: provider crates build a
 * detail with the constructors below and core only carries it to the
 * caller. Each text field is capped at [`PROVIDER_STOP_DETAIL_TEXT_CAP`]
 * bytes.
 */
export type ProviderStopDetail = {
  category?: string | null;
  explanation?: string | null;
  provider: "anthropic";
} | {
  provider: "open_ai";
  reason: string;
  refusal?: string | null;
} | {
  blocked_categories?: string[];
  provider: "gemini";
  reason: string;
  stage: GeminiStopStage;
};

/**
 * Reasoning/effort control level, the shared typed vocabulary behind both
 * Anthropic `output_config.effort` and OpenAI `reasoning.effort`.
 *
 * The two providers expose effort in different request shapes but draw from
 * the same level vocabulary; modeling it as a typed enum keeps the catalog
 * value-domain compiler-checked instead of relying on raw string literals.
 * Each catalog row declares its accepted subset via `effort_levels`.
 */
export type EffortLevel = "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max";

/**
 * Why a requested `reasoning_effort` level is refused.
 *
 * A closed set: every reader matches it exhaustively, so adding a variant
 * is a breaking change. The variants serialize as the snake_case strings
 * below and keep this order.
 */
export type ReasoningEffortRefusalReason = "unsupported_level" | "supported_levels_unknown" | "supported_levels_unavailable" | "conflicting_provider_effort" | "conflicting_thinking_budget" | "conflicting_thinking_type" | "conflicting_reasoning_body" | "conflicting_reasoning_mode";

/**
 * The source of the effort levels a route accepts for a model. Each
 * backend kind names its own (`reasoning_levels_source()` on the
 * provider-matrix kinds, [`ReasoningBackend::levels_source`]); a refusal
 * and a resolution report it as `facts`.
 */
export type ReasoningFactsSource = "catalog" | "account" | "operator";

/**
 * The provider API a request is sent on.
 */
export type ModelApi = "responses" | "chat_completions" | "messages" | "generate_content" | "realtime";

/**
 * The route a request is served on, in its reported form:
 * `{"backend": "<provider-matrix string>", "api": "<snake_case API>"}`.
 *
 * Built by [`ReasoningRoute::new`] from a typed backend, or read from that
 * form, which refuses a backend that is not a provider-matrix backend
 * string. Either way `backend` is always one. Displays as `backend/api`.
 */
export interface ReasoningRoute {
  api: ModelApi;
  backend: string;
}

/**
 * A refused `reasoning_effort` level: what was requested, for which model
 * and route, and why. Raised before any provider request is sent.
 *
 * `route`, `supported` and `facts` are always serialized, as `null` when
 * absent (`facts` is absent exactly when `supported` is). The two
 * `conflicting_*` fields are serialized only when present. The `Display`
 * text is for people and is not a contract; read the fields.
 *
 * Non-exhaustive: a later release can add a field, so code outside this
 * crate reads the fields and does not build the value with a struct
 * literal (a value is read from its wire form).
 */
export type ReasoningEffortRefusal = {
  conflicting_level?: EffortLevel | null;
  conflicting_param?: string | null;
  facts: ReasoningFactsSource | null;
  model: string;
  provider: Provider;
  reason: ReasoningEffortRefusalReason;
  requested: EffortLevel;
  route: ReasoningRoute | null;
  supported: EffortLevel[] | null;
};

/**
 * Closed machine-owned classifier for why a turn reached a terminal failure.
 */
export type TurnTerminalCauseKind = "unknown" | "hook_denied" | "hook_failure" | "llm_failure" | "tool_failure" | "structured_output_validation_failed" | "budget_exhausted" | "time_budget_exceeded" | "retry_exhausted" | "turn_limit_reached" | "runtime_apply_failure" | "fatal_failure";

/**
 * Terminal outcome of a turn.
 */
export type TurnTerminalOutcome = "none" | "completed" | "failed" | "cancelled" | "budget_exhausted" | "time_budget_exceeded" | "structured_output_validation_failed";

export type AgentErrorReason = {
  reason_type: "llm_rate_limited";
  retry_after_ms?: number | null;
} | {
  max: number;
  reason_type: "llm_context_exceeded";
  requested: number;
} | {
  reason_type: "llm_auth_error";
} | {
  model: string;
  reason_type: "llm_invalid_model";
} | {
  provider_error: unknown;
  provider_error_kind: LlmProviderErrorKind;
  provider_error_retryability: LlmProviderErrorRetryability;
  reason_type: "llm_provider_error";
} | {
  duration_ms: number;
  reason_type: "llm_network_timeout";
} | {
  duration_ms: number;
  reason_type: "llm_call_timeout";
} | {
  hook_id?: HookId | null;
  point: HookPoint;
  reason_code: HookReasonCode;
  reason_type: "hook_denied";
} | {
  hook_id: HookId;
  reason_type: "hook_timeout";
  timeout_ms: number;
} | {
  hook_id: HookId;
  reason: string;
  reason_type: "hook_execution_failed";
} | {
  reason: string;
  reason_type: "hook_config_invalid";
} | {
  attempts: number;
  reason: string;
  reason_type: "structured_output_validation_failed";
} | {
  reason: string;
  reason_type: "invalid_output_schema";
} | {
  binding_key: string;
  message: string;
  reason_type: "auth_reauth_required";
} | {
  args: unknown;
  reason_type: "callback_pending";
  tool_name: string;
  tool_use_id?: string;
} | {
  cause_kind: TurnTerminalCauseKind;
  outcome: TurnTerminalOutcome;
  reason_type: "turn_terminal_cause";
} | {
  model: string;
  provider: Provider;
  reason: ModelFallbackSkipReason;
  reason_type: "model_fallback_resume_held";
} | {
  hook_id: HookId;
  reason: HookFailureReason;
  reason_type: "hook_launch_refused";
} | {
  detail?: ProviderStopDetail | null;
  reason_type: "content_filtered";
  stop: ContentFilteredStop;
} | {
  reason_type: "tool_grant_gate_refused";
  refusal: GrantGateRefusal;
} | {
  reason_type: "reasoning_effort_refused";
  refusal: ReasoningEffortRefusal;
};

export type AgentErrorReport = {
  class: AgentErrorClass;
  message: string;
  reason?: AgentErrorReason | null;
};

/**
 * Typed public event payload for a canonical assistant image block appended to history.
 */
export interface AssistantImageEvent {
  blob_ref: BlobRef;
  height: number;
  image_id: AssistantImageId;
  media_type: string;
  meta: ProviderImageMetadata;
  revised_prompt: RevisedPromptDisposition;
  width: number;
}

/**
 * Session-scoped identity of one committed assistant message occurrence.
 *
 * The agent loop mints this id when a provider turn starts, before any
 * streamed delta, and stamps the same value on every live event for that
 * message (`turn_started`, `text_delta`, `text_complete`, `reasoning_*`,
 * `server_tool_content`, `assistant_image_appended`, `turn_completed`) and on
 * the canonical [`BlockAssistantMessage`] it commits. A consumer joins live
 * rows to history by this id alone; it never has to compare text or rank.
 *
 * The value is opaque. It is never derived from content, so two
 * byte-identical answers always carry different ids, and it is not a
 * timestamp: native builds happen to mint UUIDv7 while browser builds mint
 * UUIDv4, so ordering by the id is meaningless. Only `meerkat-core` mints
 * ids; other crates copy and compare them. Persisted and wire values
 * round-trip verbatim through serde.
 *
 * Retries of the same provider turn (same-model, empty-output, stall,
 * timeout, model fallback, and a re-poll after compaction) reuse the id, so
 * an id is on at most one committed message. Rows a live display-text drain
 * commits get their own id when committed. Messages written before this
 * field existed, rows the realtime transcript materializer commits (they
 * pair with the live transport's realtime observations through
 * [`RealtimeMessageOrigin::provider_item_ids`]), and compaction summaries
 * carry none.
 */
export type AssistantMessageId = string;

/**
 * Opaque identifier for an input accepted by the runtime layer.
 *
 * Core passes this through in `contributing_input_ids` on receipts and events
 * but NEVER interprets it. The runtime layer creates and manages these.
 */
export type InputId = string;

/**
 * Exact negative application fact projected from durable boundary join resolution.
 *
 * This does not terminalize an input or invalidate a later application in a
 * different run. A canonical retained history row remains authoritative.
 */
export interface BoundaryAppendsDiscarded {
  input_ids: InputId[];
  run_id: RunId;
  session_id: SessionId;
}

/**
 * One tool result a model request carried shortened, as
 * [`AgentEvent::ToolResultsBoundedForRequest`] names it.
 */
export interface BoundedToolResult {
  kept_bytes: number;
  tool_name: string;
  tool_use_id: string;
  total_bytes: number;
}

/**
 * Type of budget being tracked
 */
export type BudgetType = "tokens" | "time" | "tool_calls";

/**
 * Typed cause of a compaction projection-handoff refusal.
 *
 * The runtime coordinator refuses for structurally different reasons, and a
 * host routing severity (page vs log) needs the cause, not a message
 * substring. This is the wire-stable vocabulary carried by
 * [`crate::event::CompactionFailureReason::ProjectionHandoffRefused`];
 * [`CompactionCommitCoordinationError::refusal`] is its only producer.
 */
export type CompactionHandoffRefusal = "session_mismatch" | "runtime_epoch_rotated" | "runtime_epoch_retired" | "runtime_binding_rotated" | "runtime_binding_absent" | "durable_projection_unsupported" | "unclassified";

/**
 * Whether the history a failed compaction preserved can still be sent.
 *
 * This is the severity discriminator for compaction-persistence failures: the
 * same refusal is a log line on a session that still fits its window and a
 * hard wedge on one that does not (every subsequent turn is refused, and the
 * only path out is a compaction that persists). Classification reuses the
 * pre-dispatch authorities rather than a second limit table:
 * [`ContextBudgetState`](crate::ContextBudgetState) over the active model
 * profile's window, and the compactor's effective request-byte cap over the
 * exact provider-lowered body size.
 *
 * Both authorities are read at composed-request scope, which is the scope the
 * question is asked at: the transcript is not what crosses the provider
 * boundary, the request built from it is. A transcript-only token measure
 * under-reports every request by the tool schemas that ride it, which is the
 * exact shape that used to be reported as [`Self::StillFits`] while every
 * turn died on the provider's context limit.
 */
export type CompactionPreservedHistoryFit = "unclassified" | "still_fits" | "over_window";

/**
 * Typed, serializable cause of a non-fatal compaction failure.
 *
 * Compaction is best-effort: when it fails the agent continues with the
 * uncompacted history. This enum is the wire-stable projection of the
 * in-flight [`crate::agent::compact::CompactionError`] plus the post-summary
 * commit failures (memory indexing, transcript rewrite) surfaced from the
 * agent loop. Each variant carries the typed cause; the [`Display`] impl
 * renders the human-facing message consumers used to read off the old
 * `error: String` field.
 *
 * [`Display`]: std::fmt::Display
 */
export type CompactionFailureReason = {
  error_class: AgentErrorClass;
  kind: "llm_failed";
  message: string;
} | {
  kind: "empty_summary";
} | {
  kind: "curator_failed";
  message: string;
} | {
  kind: "estimation_failed";
  message: string;
} | {
  attempted_entries: number;
  kind: "memory_indexing_failed";
  message: string;
} | {
  kind: "transcript_rewrite_failed";
  message: string;
} | {
  attempted_entries: number;
  kind: "projection_handoff_refused";
  message: string;
  preserved_history: CompactionPreservedHistoryFit;
  refusal: CompactionHandoffRefusal;
};

/**
 * The kinds of text a summarization source is trimmed through, in order:
 * tool results first, user requests last.
 */
export type SummarizationTrimStage = "tool_results" | "context" | "user_requests";

/**
 * How much of the history being compacted a summarization source carries.
 */
export type SummarizationSourceBound = {
  kind: "whole";
} | {
  kind: "trimmed";
  through: SummarizationTrimStage;
} | {
  kept: number;
  kind: "requests_only";
  of: number;
};

/**
 * Who produced a compaction summary.
 */
export type CompactionSummarySource = {
  kind: "provider_call";
  source_bound: SummarizationSourceBound;
} | {
  kind: "host_curator";
} | {
  kind: "mechanical_fallback";
};

/**
 * Provider-native convention used to normalize tokens presented to a model.
 */
export type PresentedTokenConvention = "anthropic_disjoint_input_components" | "open_ai_input_includes_cached_subset" | "gemini_prompt_includes_cached_subset" | "open_ai_compatible_prompt_includes_cache_details" | "host_declared_inclusive_input_total";

/**
 * How the provider adapter obtained the normalized presented-token total.
 */
export type TokenAggregationProvenance = "sum_disjoint_provider_components" | "provider_inclusive_input_total";

/**
 * One provider adapter's normalized accounting for a single model turn.
 */
export interface ProviderTokenAccounting {
  aggregation: TokenAggregationProvenance;
  convention: PresentedTokenConvention;
  model: string;
  presented_tokens: number;
  provider: Provider;
}

/**
 * Token usage statistics.
 *
 * # The same field names carry two different denominators
 *
 * This shape is reused for two semantically different accounts, and
 * `input_tokens` does not mean the same thing in both:
 *
 * - **Per-call** ([`TurnUsage`], carried by `turn_completed.usage`): raw
 *   provider counters for exactly one provider request. For Anthropic
 *   `input_tokens` is the *uncached* input only, with cache-write and
 *   cache-read input reported separately in `cache_creation_tokens` and
 *   `cache_read_tokens`. The normalized presented-input total for that one
 *   call is [`TurnUsage::presented_tokens`].
 * - **Cumulative** ([`CumulativeUsage`], carried by `run_completed.usage`): a
 *   running total over every provider call recorded on the *session*, not on
 *   one run. Its `input_tokens` is the saturating sum of each call's
 *   *presented* tokens (see [`CumulativeUsage::add_turn`]). Its cache detail
 *   fields and `reasoning_tokens` are provider-normalized sums: every
 *   provider's cache-read and cache-write counts are disjoint parts of that
 *   call's presented input, and reasoning is a subset of output, so on a
 *   cumulative value `cache_read_tokens + cache_creation_tokens <=
 *   input_tokens` and `reasoning_tokens <= output_tokens` on every provider.
 *   A field stays `None` until some call reports it.
 *
 * # What consumers must not sum
 *
 * - Never sum `run_completed.usage` with per-call usage, and never sum
 *   `run_completed.usage` across runs: each value is already the whole
 *   session's total to date, so adding two of them double-counts everything
 *   before the later one. Take the latest value.
 * - Never sum per-call `input_tokens` and expect it to match
 *   `run_completed.usage.input_tokens`. On a cache-heavy Anthropic session the
 *   two use different denominators and will not agree. Sum
 *   `turn_completed.usage.accounting.presented_tokens` (that is,
 *   [`TurnUsage::presented_tokens`]) instead, which is exactly what
 *   [`CumulativeUsage::add_turn`] does.
 * - Do not expect the per-call rows to reconcile with the cumulative account
 *   unconditionally. An agent-loop call publishes a `turn_completed` row
 *   when its turn completes and every extraction request a `request_usage`
 *   row on the extraction outcome event, but the compaction summary call and
 *   a call whose turn fails after the provider answered are charged to the
 *   cumulative account without a row. That includes a call whose assistant
 *   row was already committed when a later hook failed the run, so a
 *   committed row does not imply a `turn_completed`.
 *
 * The worked example lives in `docs/reference/usage-accounting.mdx`. Its
 * numbers are pinned against the agent loop by
 * `turn_rows_cover_every_call_while_the_run_total_is_session_cumulative`
 * (`crates/meerkat-core/src/agent/usage_accounting_tests.rs`) and against this type's
 * arithmetic by `cumulative_usage_matches_documented_aggregation_example`.
 */
export type Usage = {
  cache_creation_tokens?: number | null;
  cache_read_tokens?: number | null;
  input_tokens: number;
  output_tokens: number;
  provider_accounting?: ProviderTokenAccounting | null;
  reasoning_tokens?: number | null;
};

/**
 * Cumulative usage across committed turns. Cache detail counters and
 * reasoning are aggregated as provider-normalized subsets: see
 * [`CumulativeUsage::add_turn`].
 *
 * This value is **already a total**, and the total is session-scoped: on the
 * event stream it is `Session::total_usage()`, which is persisted with the
 * session and restored on resume, so `run_completed.usage` on the second run of
 * a session already contains the first run's calls. Adding it to per-call
 * usage, or summing the values observed on two runs, double-counts. It also
 * intentionally carries no [`crate::ProviderTokenAccounting`], because one
 * session may span providers and models and so cannot truthfully claim a
 * single per-call convention; per-model attribution is read from the per-call
 * rows (`turn_completed.usage` and the extraction events' `request_usage`).
 */
export type CumulativeUsage = Usage;

/**
 * Which side of a turn commit produced the discarded proof.
 *
 * Load-bearing for hosts: `PersistedEvidence` is inherited poison from an
 * earlier turn, `AuthoredThisTurn` is this turn's own lowering disagreeing
 * with the committed transcript. The two have different root causes and are
 * otherwise indistinguishable from the outside.
 */
export type CacheBreakpointDiscardOrigin = "authored_this_turn" | "persisted_evidence";

/**
 * Why one provider-authored cache breakpoint was discarded instead of
 * retained as durable session evidence.
 *
 * A cache breakpoint is an optimization artifact anchored to the exact
 * transcript head a provider lowered. Ordinary transcript motion - a
 * synthetic-notice refresh, a compaction, a re-materialized prefix - moves
 * that anchor without saying anything about the transcript's own integrity.
 * Every variant here therefore describes the ARTIFACT. Faults that describe
 * the committed TRANSCRIPT stay [`CacheBreakpointEvidenceError`].
 */
export type CacheBreakpointDiscardReason = {
  kind: "boundary_outside_committed_transcript";
  message_count: number;
  message_len: number;
} | {
  kind: "canonical_prefix_moved";
} | {
  detail: string;
  kind: "evidence_unusable";
} | {
  kind: "projected_boundary_unmappable";
};

/**
 * Stable provider-independent identity of an authored cache breakpoint.
 */
export type CacheBreakpointBoundary = {
  kind: "system_profile_prefix";
  message_count: number;
} | {
  kind: "transcript_after";
  message_count: number;
};

/**
 * Identity of a discarded proof, when the proof itself could be decoded.
 */
export interface DiscardedCacheBreakpointIdentity {
  boundary: CacheBreakpointBoundary;
  model: string;
  provider: Provider;
}

/**
 * One provider-authored cache proof that could not be retained.
 */
export type DiscardedCacheBreakpoint = {
  identity?: DiscardedCacheBreakpointIdentity | null;
  origin: CacheBreakpointDiscardOrigin;
  reason: CacheBreakpointDiscardReason;
};

/**
 * One turn's provider-authored accounting named a different provider/model
 * than the request it answered.
 *
 * # Why this is not the same fault as absent accounting
 *
 * A mismatched identity still arrives with a complete, internally consistent
 * measurement: the [`PresentedTokenConvention`] travels with the number, so
 * the counters mean what they say regardless of which name is attached. The
 * disputed fact is attribution alone, so the token axis still advances on the
 * number the provider actually sent. Absent accounting has no number at all
 * and therefore cannot advance anything. Collapsing the two would either kill
 * correct work over a name or fabricate counters over silence.
 *
 * # Why the reported identity is preserved verbatim
 *
 * Rewriting `reported_*` to the active identity would publish an agreement
 * that was never observed - a guess laundered as evidence. Both sides are
 * carried so a host can see exactly who disagreed with whom.
 */
export interface DisputedTurnUsageAccountingIdentity {
  active_model: string;
  active_provider: Provider;
  reported_model: string;
  reported_provider: Provider;
}

/**
 * A slot's revision: at least 1, strictly increasing per slot within the
 * owner that mints it.
 */
export type InstructionRevision = number;

/**
 * One slot of the active set an entry leaves in effect.
 */
export interface InstructionActiveRef {
  body_bytes: number;
  content_sha256: InstructionContentDigest;
  key: InstructionKey;
  namespace: InstructionNamespace;
  revision: InstructionRevision;
}

/**
 * One change a delta entry carries.
 */
export type InstructionChange = {
  body_bytes: number;
  change: "activate";
  content_sha256: InstructionContentDigest;
  key: InstructionKey;
  namespace: InstructionNamespace;
  revision: InstructionRevision;
  supersedes?: InstructionRevision | null;
} | {
  change: "revoke";
  key: InstructionKey;
  namespace: InstructionNamespace;
  revision: InstructionRevision;
  revokes: InstructionRevision;
};

/**
 * Typed reason an interaction stream was abandoned before normal terminal
 * delivery. This is intentionally distinct from [`InteractionStreamState::Expired`]:
 * expiry proves that the attach TTL elapsed while the stream was still
 * reserved, whereas abandonment records an observed failure.
 */
export type InteractionStreamAbandonReason = "send_failed" | "admission_rejected" | "response_rejected" | "terminal_delivery_failed";

/**
 * Typed reason an interaction-scoped run failed (terminal event for tap
 * subscribers).
 *
 * Mirrors [`CompactionFailureReason`]: the variant is the typed owner of the
 * failure cause; the human-readable string is a [`Display`] derivation,
 * never a separately-carried field.
 *
 * [`Display`]: std::fmt::Display
 */
export type InteractionFailureReason = {
  kind: "cancelled";
} | {
  detail: string;
  kind: "abandoned";
} | {
  kind: "interaction_stream_abandoned";
  reason: InteractionStreamAbandonReason;
} | {
  detail: string;
  kind: "finalization_failed";
} | {
  attempts: number;
  kind: "extraction_failed";
  last_output: string;
  reason: string;
} | {
  kind: "outcome_unknown";
};

/**
 * Typed cause of a committed live channel close.
 */
export type LiveChannelCloseReason = "client_requested" | "client_disconnected" | "provider_closed" | "error" | "media_fault" | "replaced" | "open_abandoned";

/**
 * Closed classifier for recoverable LLM failures.
 */
export type LlmRetryFailureKind = "rate_limited" | "network_timeout" | "call_timeout" | "retryable_provider_error";

/**
 * Typed recoverable LLM failure carried through retry authority.
 */
export type LlmRetryFailure = {
  duration_ms?: number | null;
  kind: LlmRetryFailureKind;
  message: string;
  provider: string;
  retry_after_ms?: number | null;
};

/**
 * Typed retry delay plan selected for a recoverable LLM failure.
 */
export type LlmRetryPlan = {
  attempt: number;
  budget_capped: boolean;
  computed_delay_ms: number;
  max_retries: number;
  rate_limit_floor_applied: boolean;
  retry_after_hint_ms?: number | null;
  selected_delay_ms: number;
};

/**
 * Recoverable LLM retry lifecycle payload accepted by turn authority.
 */
export interface LlmRetrySchedule {
  failure: LlmRetryFailure;
  plan: LlmRetryPlan;
}

/**
 * Provenance of the effective input-token value used for classification.
 */
export type ContextBudgetEstimateProvenance = "canonical_forecast" | "exact_provider_token_count";

/**
 * Typed pre-dispatch state of one exact request budget projection.
 */
export type ContextBudgetState = "within" | "forecast_exceeded" | "exceeded";

/**
 * Exact provider request encoding measured after all lowering.
 */
export type LoweredRequestEncoding = "anthropic_messages_json" | "open_ai_responses_json" | "open_ai_chat_completions_json" | "gemini_generate_content_json";

/**
 * Identity of the fully lowered provider request body used for pressure and
 * context evidence.
 */
export interface LoweredRequestProvenance {
  body_sha256: number[];
  encoding: LoweredRequestEncoding;
  provider: Provider;
}

/**
 * Deterministic budget evidence for a loaded durable session and one exact
 * prospective provider request.
 *
 * This is a projection, not authority. The context window is copied only as
 * evidence from the supplied registry-minted [`ModelProfileWitness`]; callers
 * cannot provide an independent limit to this classifier.
 */
export type ContextBudgetFact = {
  context_window_tokens: number;
  estimate_provenance?: ContextBudgetEstimateProvenance;
  estimated_input_tokens: number;
  estimated_tool_tokens: number;
  estimated_total_tokens: number;
  lowered_request_provenance?: LoweredRequestProvenance | null;
  max_input_tokens?: number | null;
  overage_tokens: number;
  provider_issued_input_tokens?: number | null;
  provider_lowered_encoded_bytes?: number | null;
  remaining_tokens: number;
  reserved_output_tokens: number;
  state: ContextBudgetState;
};

/**
 * Origin discriminant for an [`AuthBindingRef`].
 *
 * Distinguishes a binding that names a durable, config-resolvable identity
 * (`Configured`) from the synthetic env-var fallback the resolver mints when
 * no realm config exists but a well-known API-key env var is set
 * (`SyntheticEnvDefault`). The synthetic origin is ephemeral: it must never be
 * rehydrated as a durable identity nor publish a durable auth lease.
 *
 * This is the typed owner of the "is this the env-var default?" fact, replacing
 * the prior recovery-by-magic-slug (`realm == "env_default"`,
 * `binding == "default"`). Identity slugs (`RealmId`/`BindingId`) are pure
 * opaque identity again; origin is carried explicitly.
 */
export type BindingOrigin = "configured" | "synthetic_env_default";

/**
 * Typed shape of Anthropic's prompt-cache breakpoint policy.
 */
export type AnthropicCacheControlPolicy = "disabled" | "automatic" | "system_prefix" | "system_and_conversation";

/**
 * Anthropic prompt-cache TTL selected per agent/profile.
 */
export type AnthropicCacheTtl = "5m" | "1h";

/**
 * Opaque provider-native JSON body carried verbatim from caller to
 * provider. Used for pass-through sub-shapes (web search config,
 * provider-native custom compaction edits, OpenAI-compatible
 * `chat_template_kwargs`/`thinking`/`reasoning` forwards) where the
 * exact wire shape varies across downstream providers (Anthropic /
 * DeepSeek / OpenRouter / custom proxies) and the runtime deliberately
 * does not parse the body — it simply forwards it.
 */
export type OpaqueProviderBody = string;

/**
 * Typed shape of Anthropic's automatic-compaction knob.
 */
export type AnthropicCompactionConfig = {
  kind: "auto";
} | {
  edit: OpaqueProviderBody;
  kind: "custom";
};

/**
 * Typed shape of Anthropic's context-window opt-in.
 */
export type AnthropicContextWindow = "one_megabyte";

/**
 * Typed shape of Anthropic's response-effort knob.
 * `XHigh` is the Opus 4.8 / 4.7 extended-high effort level.
 */
export type AnthropicEffort = "low" | "medium" | "high" | "max" | "x_high";

/**
 * Typed shape of Anthropic's data-residency knob.
 */
export type AnthropicInferenceGeo = {
  kind: "us";
} | {
  kind: "global";
} | {
  kind: "other";
  region: string;
};

/**
 * Typed shape of Anthropic's extended-thinking knob.
 */
export type AnthropicThinkingConfig = {
  type: "adaptive";
} | {
  budget_tokens: number;
  type: "enabled";
} | {
  type: "between_tools";
} | {
  type: "disabled";
};

/**
 * Gemini 3 reasoning levels accepted by the API.
 */
export type GeminiThinkingLevel = "minimal" | "low" | "medium" | "high";

/**
 * Typed shape of Gemini's thinking knob.
 */
export type GeminiThinkingConfig = {
  include_thoughts?: boolean | null;
  thinking_budget?: number | null;
  thinking_level?: GeminiThinkingLevel | null;
};

/**
 * Request-wide GPT-5.6 prompt-cache breakpoint policy.
 */
export type OpenAiPromptCacheMode = "implicit" | "explicit";

/**
 * Minimum lifetime for GPT-5.6 prompt-cache entries.
 */
export type OpenAiPromptCacheTtl = "30m" | "12h";

/**
 * GPT-5.6 request-wide prompt-cache controls.
 */
export type OpenAiPromptCacheOptions = {
  mode?: OpenAiPromptCacheMode | null;
  ttl?: OpenAiPromptCacheTtl | null;
};

/**
 * Typed shape of OpenAI's prompt-cache retention hint.
 */
export type OpenAiPromptCacheRetention = "in_memory" | "24h";

/**
 * Which available reasoning items GPT-5.6 may render into the next sample.
 */
export type OpenAiReasoningContext = "auto" | "current_turn" | "all_turns";

/**
 * GPT-5.6 Responses execution mode.
 */
export type OpenAiReasoningMode = "standard" | "pro";

/**
 * Default level of detail for OpenAI text output.
 */
export type OpenAiTextVerbosity = "low" | "medium" | "high";

/**
 * Typed projection of OpenAI's reasoning-effort knob.
 */
export type ReasoningEffort = "none" | "low" | "medium" | "high" | "xhigh" | "max";

/**
 * Provider-specific typed override payload carried on a single turn.
 *
 * Each provider family gets its own typed variant. Anything that does not
 * fit a typed field belongs on the per-binding auth/backend profile, not
 * on the per-turn override — the per-turn seam carries only scalars the
 * runtime can route authoritatively.
 *
 * `Unknown { bag }` is the typed escape hatch for V3 legacy-row
 * deserialize (see C-TM-V3): the untyped `serde_json::Value` thinking
 * carrier from pre-wave rows projects into `StructuredProviderExtension`
 * rather than being silently dropped (persistence-migration.md §3.1,
 * adversarial review flaw 5).
 */
export type ProviderTag = {
  cache_control?: AnthropicCacheControlPolicy | null;
  cache_ttl?: AnthropicCacheTtl | null;
  compaction?: AnthropicCompactionConfig | null;
  context?: AnthropicContextWindow | null;
  effort?: AnthropicEffort | null;
  inference_geo?: AnthropicInferenceGeo | null;
  provider: "anthropic";
  structured_output?: OutputSchema | null;
  supports_temperature_override?: boolean | null;
  thinking?: AnthropicThinkingConfig | null;
  thinking_budget_tokens?: number | null;
  top_k?: number | null;
  web_search?: OpaqueProviderBody | null;
} | {
  chat_template_kwargs?: OpaqueProviderBody | null;
  frequency_penalty?: number | null;
  presence_penalty?: number | null;
  prompt_cache_enabled?: boolean | null;
  prompt_cache_key?: string | null;
  prompt_cache_options?: OpenAiPromptCacheOptions | null;
  prompt_cache_retention?: OpenAiPromptCacheRetention | null;
  provider: "open_ai";
  reasoning?: OpaqueProviderBody | null;
  reasoning_context?: OpenAiReasoningContext | null;
  reasoning_effort?: ReasoningEffort | null;
  reasoning_mode?: OpenAiReasoningMode | null;
  seed?: number | null;
  store?: boolean | null;
  structured_output?: OutputSchema | null;
  supports_reasoning_override?: boolean | null;
  supports_temperature_override?: boolean | null;
  text_verbosity?: OpenAiTextVerbosity | null;
  thinking?: OpaqueProviderBody | null;
  web_search?: OpaqueProviderBody | null;
} | {
  cached_content_name?: string | null;
  candidate_count?: number | null;
  google_search?: OpaqueProviderBody | null;
  provider: "gemini";
  structured_output?: OutputSchema | null;
  thinking?: GeminiThinkingConfig | null;
  thinking_budget?: number | null;
  thinking_level?: GeminiThinkingLevel | null;
  top_k?: number | null;
  top_p?: number | null;
} | {
  bag: StructuredProviderExtension;
  provider: "unknown";
};

/**
 * Typed mode for generalized reasoning emission.
 */
export type ReasoningMode = "emit" | "silent" | "off";

/**
 * Typed per-turn provider parameter overrides.
 *
 * Replaces the legacy untyped `serde_json::Value` bag. Every knob exposed
 * by the runtime on a per-turn seam must have a typed field here. Anything
 * provider-specific enough to not fit goes on [`ProviderTag`]; anything
 * that is fundamentally per-binding (not per-turn) lives on the auth /
 * backend profile and never traverses this seam.
 */
export type ProviderParamsOverride = {
  max_output_tokens?: number | null;
  provider_tag?: ProviderTag | null;
  reasoning?: ReasoningMode | null;
  reasoning_effort?: EffortLevel | null;
  temperature?: number | null;
  thinking_budget_tokens?: number | null;
  top_p?: number | null;
};

/**
 * Canonical durable LLM identity for a session.
 */
export type SessionLlmIdentity = {
  auth_binding?: AuthBindingRef | null;
  model: string;
  provider: Provider;
  provider_params?: ProviderParamsOverride | null;
  self_hosted_server_id?: string | null;
};

/**
 * Evidence attached even when every configured candidate is rejected.
 */
export type ModelFallbackSkippedTarget = {
  context?: ContextBudgetFact | null;
  identity: SessionLlmIdentity;
  reason: ModelFallbackSkipReason;
};

/**
 * Why an agent declared that it takes no action. A closed set.
 *
 * The reason is what the agent declared, not a finding of the runtime: a
 * turn that called other tools before it declared still carries the reason,
 * and the run's tool-call count says what else ran.
 */
export type NoActionReason = "nothing_to_do" | "already_done" | "not_addressed_to_me" | "waiting_on_another" | "superseded";

/**
 * The declaration a completed run carries when its agent ended the turn by
 * declaring no action.
 *
 * It sits beside a completed terminal and never replaces it: a reader that
 * does not know the member still reads a completion.
 */
export interface NoActionDeclaration {
  reason: NoActionReason;
}

/**
 * Stage whose observation could not be retained after the real operation.
 * A diagnostic never changes the operation's returned result or permits retry.
 */
export type OperationObservationPhase = "outcome";

/**
 * Deduplication key a tool sees for one call of one round of one run.
 *
 * A resumed run dispatches the calls of a round whose results were not
 * committed again, under the same key, so a tool with external effects can
 * recognize a repeat. A round that had no committed model response is asked
 * of the model again, and a provider may reuse a call id for a different
 * call; the digest of the call's tool name and arguments keeps such calls
 * apart, so a repeat is only a call with the same name and arguments.
 *
 * Build it with [`ToolCallDedupeKey::new`], which computes the digest, so
 * every producer derives the same key for the same call.
 *
 * Every kind of tool receives it unchanged: an in-process tool from
 * [`crate::ToolDispatchContext::tool_call_dedupe_key`], an MCP tool as the
 * `tools/call` `_meta` entry [`crate::TOOL_CALL_DEDUPE_KEY_META_KEY`], and a
 * callback tool as the `dedupe_key` of its request or pending call. A call
 * outside an agent-loop round has no key.
 */
export interface ToolCallDedupeKey {
  call_digest: string;
  call_id: string;
  round: number;
  run_id: RunId;
}

/**
 * One externally routed callback tool call inside a suspended assistant
 * tool-use batch.
 */
export type PendingCallbackToolCall = {
  args: unknown;
  dedupe_key?: ToolCallDedupeKey | null;
  settlement_failures?: ToolDispatchSettlementFailure[];
  tool_name: string;
  tool_use_id: string;
};

/**
 * How one runtime batch resolved its inputs' reasoning preferences. The
 * fold is order-independent (set semantics over the batch); every outcome
 * other than [`Self::Apply`] leaves the baseline request unchanged, and the
 * batch always runs.
 */
export type ReasoningBatchDisposition = {
  disposition: "apply";
  level: EffortLevel;
} | {
  disposition: "superseded_by_explicit";
} | {
  disposition: "conflicting";
} | {
  disposition: "mixed_with_unpreferred";
};

/**
 * Who decided the level a request was sent with.
 */
export type ReasoningEffortDecidedBy = "request" | "preference";

/**
 * A resolved `reasoning_effort` level: what one provider request is sent
 * with, for which model and route.
 *
 * Non-exhaustive: a later release can add a field, so code outside this
 * crate reads the fields and does not build the value with a struct
 * literal (a value is read from its wire form).
 */
export interface ReasoningEffortResolution {
  decided_by: ReasoningEffortDecidedBy;
  facts: ReasoningFactsSource;
  fields: string[];
  level: EffortLevel;
  model: string;
  provider: Provider;
  requested: EffortLevel;
  route: ReasoningRoute;
}

/**
 * What one provider attempt's baseline request already said about effort,
 * before any preference was considered.
 */
export type ReasoningLoweringBaseline = {
  kind: "explicit";
  level: EffortLevel;
} | {
  kind: "provider_default";
};

/**
 * Why a reasoning preference left one attempt's request unchanged.
 */
export type ReasoningNotAppliedReason = "no_catalog_fact" | "unsupported_level" | "unknown_supported_levels" | "budget_conflict" | "thinking_mode_conflict" | "opaque_reasoning_body" | "reasoning_disabled_by_baseline";

/**
 * What one provider attempt did with the turn's reasoning preference.
 */
export type ReasoningLoweringOutcome = {
  detail: EffortLevel;
  kind: "applied";
} | {
  detail: ReasoningNotAppliedReason;
  kind: "not_applied";
};

/**
 * Why the compaction check that consumed a host's compaction request
 * compacted nothing, as [`AgentEvent::RequestedCompactionSkipped`] reports
 * it. The vocabulary may grow.
 */
export type RequestedCompactionSkipReason = "first_model_request" | "nothing_to_fold";

/**
 * Typed input fact for a run boundary.
 *
 * A run either starts from caller-provided content or resumes from tool
 * results already staged at the session's pending-continuation boundary.
 * The pending-tail case is its own typed variant — run-boundary events and
 * hooks never fabricate an empty-string prompt to stand in for it.
 */
export type RunInput = {
  content: ContentInput;
  kind: "content";
} | {
  kind: "pending_tool_results";
};

/**
 * Where a resumed run continues, as [`AgentEvent::RunResumed`] reports it.
 */
export type RunResumePointKind = "tools_pending" | "awaiting_model";

/**
 * Warnings emitted during schema lowering.
 */
export interface SchemaWarning {
  message: string;
  path: string;
  provider: Provider;
}

/**
 * Typed semantic kind of a provider-executed (server-side) tool.
 *
 * This is the single typed owner of the server-tool identity. Each provider
 * adapter parses its native discriminator into this enum once at the streaming
 * boundary, so downstream consumers never re-classify by matching a
 * `name: String`. Provider-native sub-event detail (e.g. OpenAI's
 * `web_search_call` vs `web_search_result`) is preserved in the accompanying
 * `content` JSON, not in this kind.
 *
 * `ProviderNative` is the verbatim escape hatch for dynamic provider tool
 * names (Anthropic `server_tool_use` carries an arbitrary tool name that must
 * round-trip exactly on replay). It is the only variant carrying a string,
 * and that string IS the typed fact — not a re-derivable label.
 */
export type ServerToolKind = {
  kind: "web_search";
} | {
  kind: "google_search";
} | {
  kind: "provider_native";
  name: string;
};

/**
 * Slug-validated capability identifier for skill requirements.
 *
 * Replaces the legacy `Vec<String>` capability lists with a typed
 * namespace. Parsed at construction, so callers cannot smuggle invalid
 * identifiers into descriptors or requirements.
 */
export type CapabilityId = string;

export type SkillResolutionFailureReason = {
  key: SkillKey;
  reason_type: "not_found";
} | {
  capability: CapabilityId;
  key: SkillKey;
  reason_type: "capability_unavailable";
} | {
  message: string;
  reason_type: "load";
} | {
  message: string;
  reason_type: "parse";
} | {
  existing_fingerprint: string;
  new_fingerprint: string;
  reason_type: "source_uuid_collision";
  source_uuid: string;
} | {
  existing_source_uuid: string;
  fingerprint: string;
  mutated_source_uuid: string;
  reason_type: "source_uuid_mutation_without_lineage";
} | {
  event_id: string;
  event_kind: string;
  reason_type: "missing_skill_remaps";
} | {
  from_skill_name: string;
  from_source_uuid: string;
  reason_type: "remap_without_lineage";
  to_skill_name: string;
  to_source_uuid: string;
} | {
  alias: string;
  reason_type: "unknown_skill_alias";
} | {
  reason_type: "remap_cycle";
  skill_name: string;
  source_uuid: string;
} | {
  reason_type: "no_skill_engine";
  requested: SkillKey[];
} | {
  message: string;
  reason_type: "unknown";
};

/**
 * Why the model stopped generating
 */
export type StopReason = "end_turn" | "tool_use" | "max_tokens" | "stop_sequence" | "content_filter" | "cancelled" | "refusal" | "pause_turn" | "context_window_exceeded";

/**
 * Typed reason a best-effort event stream dropped frames.
 *
 * The variant is the typed owner of the truncation cause; the human-readable
 * string is a [`Display`](std::fmt::Display) derivation, never a
 * separately-carried field. `StreamTruncated` is a UI hint — the terminal
 * event remains authoritative.
 */
export type StreamTruncationReason = {
  kind: "channel_full";
} | {
  dropped: number;
  kind: "stream_lagged";
} | {
  dropped: number;
  kind: "output_audio_degraded";
} | {
  kind: "remote_cursor_overrun";
  watermark: number;
} | {
  durable_seq: number;
  encoded_bytes: number;
  kind: "oversized_remote_event";
  max_bytes: number;
};

/**
 * Which request produced a run's structured output.
 */
export type StructuredOutputOrigin = "extraction_request" | "final_reply";

/**
 * Exact runtime application provenance for one canonical notice.
 *
 * Input and ordinal identify the logical append; session and run identify
 * its application attempt. This record grants no execution or commit authority.
 */
export interface RuntimeAppendOrigin {
  append_ordinal: number;
  input_id: InputId;
  run_id: RunId;
  session_id: SessionId;
}

/**
 * System notice message stored in the canonical transcript.
 */
export type SystemNoticeMessage = {
  blocks?: SystemNoticeBlock[];
  body?: string | null;
  created_at?: string;
  kind: SystemNoticeKind;
  runtime_origin?: RuntimeAppendOrigin | null;
};

export type ToolCallArguments = Record<string, unknown>;

/**
 * The limit a model request was over with the run's own tool results
 * whole, as [`AgentEvent::ToolResultsBoundedForRequest`] reports it.
 */
export type ToolResultBoundAxis = "request_bytes" | "context_window";

/**
 * Durable correlation identity for one delegated objective.
 */
export type ObjectiveId = string;

/**
 * Authorship of a turn's input that readers act on (see
 * [`TranscriptMessageIdentity::turn_input`]). Absent for every other turn
 * (spoken, peer-driven, or a batch whose inputs disagree).
 */
export type TranscriptTurnInput = "runtime_authored" | "typed_text";

/**
 * The original requester of a turn: the principal its inputs share, and
 * whether it reached them directly.
 *
 * The principal is opaque to Core. A host supplies it for the inputs it
 * admits (the authenticated caller it acts for), or a governed input's work
 * association names it. Core carries it and never interprets it: it has no
 * person, account or assurance concept for it.
 */
export interface TurnRequester {
  carried?: boolean;
  principal: PrincipalRef;
}

/**
 * Stable runtime identity for a transcript message.
 *
 * These fields are optional so older persisted sessions deserialize without a
 * migration, while new runtime-backed turns can expose the same identity that
 * live event streams carry.
 */
export type TranscriptMessageIdentity = {
  interaction_id?: InteractionId | null;
  objective_id?: ObjectiveId | null;
  realtime_origin?: RealtimeMessageOrigin | null;
  requester?: TurnRequester | null;
  run_id?: RunId | null;
  turn_input?: TranscriptTurnInput | null;
};

export interface SystemTime {
  nanos_since_epoch: number;
  secs_since_epoch: number;
}

/**
 * Immutable rewrite commit that advances a session transcript head.
 */
export type TranscriptRewriteCommit = {
  actor?: string | null;
  committed_at: SystemTime;
  messages_after: number;
  messages_before: number;
  original_span_digest: string;
  parent_revision: string;
  reason: TranscriptRewriteReason;
  replacement_digest: string;
  revision: string;
  rewrite_generation?: number;
  selection: TranscriptRewriteSelection;
};

/**
 * Rolling, canonical identity of an ordered exact rewrite-commit prefix.
 *
 * This is a semantic graph fact, not a replay-cursor assertion. It is carried
 * by the graph, folded into checkpoint authority, and independently matched
 * against the EventStore's receipt. One ordinary lineage-tail commit extends
 * the accumulator with one commit serialization; it never re-hashes the
 * accumulated prefix.
 */
export interface TranscriptRewritePrefixAccumulator {
  digest: string;
  occurrence_count: number;
}

/**
 * Receipt for one non-empty ordered transcript-rewrite suffix.
 *
 * The transition is self-verifying:
 * `start_prefix.extend(commits) == end_prefix`. Occurrence generations are
 * checked by [`TranscriptRewritePrefixAccumulator::extend`], so neither a gap
 * nor a duplicate can be hidden inside one receipt.
 */
export interface TranscriptRewriteAuditReceiptBatch {
  commits: TranscriptRewriteCommit[];
  end_prefix: TranscriptRewritePrefixAccumulator;
  start_prefix: TranscriptRewritePrefixAccumulator;
}

/**
 * Immutable transcript revision body retained by the session-local graph.
 */
export type TranscriptRevisionBody = {
  created_at: SystemTime;
  messages: unknown[];
  parent_revision?: string | null;
  revision: string;
};

/**
 * Self-contained append-only transcript rewrite record.
 */
export interface TranscriptRewriteRecord {
  commit: TranscriptRewriteCommit;
  digest_format?: number;
  parent_body: TranscriptRevisionBody;
  revision_body: TranscriptRevisionBody;
}

/**
 * Usage for one provider turn.
 *
 * This is deliberately distinct from cumulative [`Usage`] on event
 * boundaries, while retaining the existing flat wire shape.
 *
 * # Model and provider attribution
 *
 * `accounting` is the single owner of per-call attribution: it carries the
 * [`crate::Provider`] and the model string of the request that produced these
 * counters, minted by the provider adapter from the lowered request rather than
 * from configuration intent. A consumer reading only the event stream can
 * therefore attribute one `turn_completed` row to a model without joining
 * against session metadata:
 * `turn_completed.usage.accounting.provider` /
 * `turn_completed.usage.accounting.model`.
 *
 * There is deliberately no second copy of the model or provider beside
 * `accounting` on the event: attribution has one owner.
 */
export type TurnUsage = {
  accounting: ProviderTokenAccounting;
  cache_creation_tokens?: number | null;
  cache_read_tokens?: number | null;
  input_tokens: number;
  output_tokens: number;
  provider_accounting?: ProviderTokenAccounting | null;
  reasoning_tokens?: number | null;
};

/**
 * Provider token accounting for one model turn was absent.
 *
 * # What this makes untrue, and what it does not
 *
 * A provider that streams a complete answer and no usage event has stated
 * nothing about tokens. The turn's SEMANTIC facts - what the model said,
 * which tools it asked for, what may be committed to the transcript - are
 * untouched by that silence, so this absence terminalizes none of them. Only
 * the accounting axis is affected, and it is affected by being left exactly
 * where it was: no counter advances, no per-call row is published, and no
 * value is substituted for the one the provider did not send.
 *
 * This value states the absence and nothing more. It does not assert that the
 * turn completed: the turn's own terminal fact has its own owner, and a turn
 * whose accounting went missing can still fail afterwards on unrelated
 * grounds.
 *
 * # Why the identity here is not accounting
 *
 * `provider` and `model` name the REQUEST this turn was lowered for. They are
 * the address of the missing measurement, not a reconstruction of it, and
 * carry no counters. This is exactly the line
 * [`ProviderTokenAccounting::host_declared`] would cross: it would mint
 * provider attribution for numbers no provider issued.
 */
export interface UnmeasuredTurnUsageAccounting {
  model: string;
  provider: Provider;
}

/**
 * Events emitted during agent execution
 *
 * These events form the streaming API for consumers.
 */
export type AgentEvent = {
  identity?: TranscriptMessageIdentity;
  input: RunInput;
  reasoning_effort?: ReasoningEffortResolution | null;
  request_reasoning?: ReasoningBatchDisposition | null;
  session_id: SessionId;
  type: "run_started";
} | {
  assistant_message_id?: AssistantMessageId | null;
  extraction_required?: boolean;
  identity?: TranscriptMessageIdentity;
  no_action?: NoActionDeclaration | null;
  result: string;
  session_id: SessionId;
  structured_output?: unknown;
  terminal_cause_kind?: TurnTerminalCauseKind | null;
  type: "run_completed";
  usage: CumulativeUsage;
} | {
  origin?: StructuredOutputOrigin;
  request_usage?: TurnUsage[];
  schema_warnings?: SchemaWarning[] | null;
  session_id: SessionId;
  structured_output: unknown;
  type: "extraction_succeeded";
} | {
  attempts: number;
  last_output: string;
  reason: string;
  request_usage?: TurnUsage[];
  session_id: SessionId;
  type: "extraction_failed";
} | {
  error_report: AgentErrorReport;
  identity?: TranscriptMessageIdentity;
  session_id: SessionId;
  terminal_cause_kind?: TurnTerminalCauseKind | null;
  type: "run_failed";
} | {
  hook_id: HookId;
  point: HookPoint;
  type: "hook_started";
} | {
  duration_ms: number;
  hook_id: HookId;
  point: HookPoint;
  type: "hook_completed";
} | {
  hook_id: HookId;
  point: HookPoint;
  reason: HookFailureReason;
  type: "hook_failed";
} | {
  hook_id: HookId;
  message: string;
  payload?: unknown;
  point: HookPoint;
  reason_code: HookReasonCode;
  type: "hook_denied";
} | {
  assistant_message_id?: AssistantMessageId | null;
  turn_number: number;
  type: "turn_started";
} | {
  assistant_message_id?: AssistantMessageId | null;
  delta: string;
  type: "reasoning_delta";
} | {
  assistant_message_id?: AssistantMessageId | null;
  content: string;
  type: "reasoning_complete";
} | {
  assistant_message_id?: AssistantMessageId | null;
  delta: string;
  type: "text_delta";
} | {
  assistant_message_id?: AssistantMessageId | null;
  content: string;
  type: "text_complete";
} | {
  assistant_message_id?: AssistantMessageId | null;
  content: unknown;
  id?: string | null;
  kind: ServerToolKind;
  type: "server_tool_content";
} | {
  assistant_message_id?: AssistantMessageId | null;
  image: AssistantImageEvent;
  type: "assistant_image_appended";
} | {
  args: ToolCallArguments;
  id: string;
  name: string;
  type: "tool_call_requested";
} | {
  content: ContentBlock[];
  id: string;
  is_error: boolean;
  name: string;
  type: "tool_result_received";
} | {
  assistant_message_id?: AssistantMessageId | null;
  stop_reason: StopReason;
  type: "turn_completed";
  usage?: TurnUsage | null;
} | {
  id: string;
  name: string;
  type: "tool_execution_started";
} | {
  duration_ms: number;
  id: string;
  is_error: boolean;
  name: string;
  type: "tool_execution_completed";
} | {
  id: string;
  name: string;
  timeout_ms: number;
  type: "tool_execution_timed_out";
} | {
  estimated_history_tokens: number;
  input_tokens: number;
  message_count: number;
  type: "compaction_started";
} | {
  estimated_history_tokens_after?: number | null;
  messages_after: number;
  messages_before: number;
  summary_source?: CompactionSummarySource | null;
  summary_tokens: number;
  type: "compaction_completed";
} | {
  reason: CompactionFailureReason;
  type: "compaction_failed";
} | {
  budget_type: BudgetType;
  limit: number;
  percent: number;
  type: "budget_warning";
  used: number;
} | {
  assistant_message_id?: AssistantMessageId | null;
  retry: LlmRetrySchedule;
  type: "retrying";
} | {
  injection_bytes: number;
  skills: SkillKey[];
  type: "skills_resolved";
} | {
  reason: SkillResolutionFailureReason;
  skill_key?: SkillKey | null;
  type: "skill_resolution_failed";
} | {
  interaction_id: InteractionId;
  no_action?: NoActionDeclaration | null;
  result: string;
  structured_output?: unknown;
  type: "interaction_complete";
} | {
  args: unknown;
  interaction_id: InteractionId;
  pending_tool_calls?: PendingCallbackToolCall[];
  tool_name: string;
  type: "interaction_callback_pending";
} | {
  interaction_id: InteractionId;
  reason: InteractionFailureReason;
  type: "interaction_failed";
} | {
  reason: StreamTruncationReason;
  type: "stream_truncated";
} | {
  payload: ToolConfigChangedPayload;
  type: "tool_config_changed";
} | {
  detail: string;
  display_name: string;
  job_id: string;
  terminal_status: BackgroundJobTerminalStatus;
  type: "background_job_completed";
} | {
  record: TranscriptRewriteRecord;
  session_id: SessionId;
  type: "transcript_rewrite_committed";
} | {
  final_assistant_text?: string | null;
  receipt: TranscriptRewriteAuditReceiptBatch;
  session_id: SessionId;
  type: "transcript_rewrite_audit_receipt_committed";
} | {
  discarded: DiscardedCacheBreakpoint[];
  retained: number;
  session_id: SessionId;
  type: "provider_cache_breakpoints_discarded";
} | {
  delivery_id?: InteractionId | null;
  kind: CommsNoticeKind;
  peer?: SystemNoticePeer | null;
  request_id?: string | null;
  sender_taint?: SenderContentTaint | null;
  type: "peer_content_ingested";
} | {
  session_id: SessionId;
  type: "turn_usage_accounting_unmeasured";
  unmeasured: UnmeasuredTurnUsageAccounting;
} | {
  dispute: DisputedTurnUsageAccountingIdentity;
  session_id: SessionId;
  type: "turn_usage_accounting_identity_disputed";
} | {
  retry: LlmRetrySchedule;
  target: ModelFallbackSkippedTarget;
  type: "model_fallback_skipped";
} | {
  previous: SessionLlmIdentity;
  retry: LlmRetrySchedule;
  target: SessionLlmIdentity;
  type: "model_fallback_staged";
} | {
  previous: SessionLlmIdentity;
  retry: LlmRetrySchedule;
  target: SessionLlmIdentity;
  type: "model_fallback_committed";
} | {
  error: AgentErrorReport;
  previous: SessionLlmIdentity;
  target: SessionLlmIdentity;
  type: "model_fallback_target_failed";
} | {
  append_count: number;
  content: ContentInput;
  input_id: InputId;
  notices?: SystemNoticeMessage[];
  run_id: RunId;
  transcript_start?: number | null;
  type: "boundary_append_applied";
} | {
  input_ids: InputId[];
  run_id: RunId;
  session_id: SessionId;
  type: "boundary_appends_discarded";
} | {
  channel_id: string;
  reason: LiveChannelCloseReason;
  reopen_recommended: boolean;
  session_id: SessionId;
  type: "live_channel_closed";
} | {
  operation_id: OperationId;
  phase: OperationObservationPhase;
  type: "operation_observation_failed";
} | {
  hook_id: HookId;
  point: HookPoint;
  reason: HookFailureReason;
  tool_use_id?: string | null;
  type: "hook_launch_refused";
} | {
  baseline: ReasoningLoweringBaseline;
  fallback_attempt?: number | null;
  model?: string | null;
  outcome?: ReasoningLoweringOutcome | null;
  provider?: Provider | null;
  requested: ReasoningBatchDisposition;
  turn_number?: number | null;
  type: "request_reasoning_lowered";
} | {
  reasoning_effort?: ReasoningEffortResolution | null;
  resume_point: RunResumePointKind;
  round: number;
  run_id: RunId;
  session_id: SessionId;
  type: "run_resumed";
} | {
  axis: ToolResultBoundAxis;
  results: BoundedToolResult[];
  run_id: RunId;
  type: "tool_results_bounded_for_request";
} | {
  reason: RequestedCompactionSkipReason;
  run_id: RunId;
  type: "requested_compaction_skipped";
} | {
  active?: InstructionActiveRef[];
  changes?: InstructionChange[];
  entry_sequence: number;
  kind: InstructionEntryKind;
  run_id?: RunId | null;
  session_id: SessionId;
  type: "operator_instructions_applied";
} | {
  fallback_attempt?: number | null;
  resolution: ReasoningEffortResolution;
  turn_number?: number | null;
  type: "request_reasoning_effort_resolved";
};

/**
 * Scope attribution frame for multi-agent streaming.
 */
export type StreamScopeFrame = {
  scope: "primary";
  session_id: string;
} | {
  agent_identity: string;
  flow_run_id: string;
  scope: "mob_member";
};
