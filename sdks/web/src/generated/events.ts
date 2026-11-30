// Generated raw event types for @rkat/web
// Source: artifacts/schemas/events.json

export type AgentErrorClass = "llm" | "operation_refused" | "store" | "tool" | "policy_indeterminate" | "mcp" | "session_not_found" | "budget" | "max_tokens" | "content_filtered" | "max_turns" | "cancelled" | "invalid_state" | "operation_not_found" | "depth_limit" | "concurrency_limit" | "config" | "internal" | "build" | "auth" | "callback_pending" | "skill" | "structured_output" | "invalid_output_schema" | "hook" | "terminal" | "no_pending_boundary";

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

export type AnthropicCacheControlPolicy = "disabled" | "automatic" | "system_prefix" | "system_and_conversation";

export type AnthropicCacheTtl = "5m" | "1h";

export type AnthropicCompactionConfig = {
  kind: "auto";
} | {
  edit: OpaqueProviderBody;
  kind: "custom";
};

export type AnthropicContextWindow = "one_megabyte";

export type AnthropicEffort = "low" | "medium" | "high" | "max" | "x_high";

export type AnthropicInferenceGeo = {
  kind: "us";
} | {
  kind: "global";
} | {
  kind: "other";
  region: string;
};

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

export interface AssistantImageEvent {
  blob_ref: BlobRef;
  height: number;
  image_id: AssistantImageId;
  media_type: string;
  meta: ProviderImageMetadata;
  revised_prompt: RevisedPromptDisposition;
  width: number;
}

export type AssistantImageId = string;

export type AssistantMessageId = string;

export type AuthBindingRef = {
  binding: BindingId;
  origin?: BindingOrigin;
  profile?: ProfileId | null;
  realm: RealmId;
};

export type BackgroundJobTerminalStatus = "completed" | "failed" | "aborted" | "cancelled" | "retired" | "terminated";

export type BindingId = string;

export type BindingOrigin = "configured" | "synthetic_env_default";

export type BlobId = string;

export interface BlobRef {
  blob_id: BlobId;
  media_type: string;
}

export interface BoundaryAppendsDiscarded {
  input_ids: InputId[];
  run_id: RunId;
  session_id: SessionId;
}

export interface BoundedToolResult {
  kept_bytes: number;
  tool_name: string;
  tool_use_id: string;
  total_bytes: number;
}

export type BudgetType = "tokens" | "time" | "tool_calls";

export type CacheBreakpointBoundary = {
  kind: "system_profile_prefix";
  message_count: number;
} | {
  kind: "transcript_after";
  message_count: number;
};

export type CacheBreakpointDiscardOrigin = "authored_this_turn" | "persisted_evidence";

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

export type CapabilityId = string;

export type CommsNoticeKind = string;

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

export type CompactionHandoffRefusal = "session_mismatch" | "runtime_epoch_rotated" | "runtime_epoch_retired" | "runtime_binding_rotated" | "runtime_binding_absent" | "durable_projection_unsupported" | "unclassified";

export type CompactionPreservedHistoryFit = "unclassified" | "still_fits" | "over_window";

export interface CompactionRewriteRange {
  end: number;
  start: number;
}

export type CompactionSummarySource = {
  kind: "provider_call";
  source_bound: SummarizationSourceBound;
} | {
  kind: "host_curator";
} | {
  kind: "mechanical_fallback";
};

export type ConfinementRefusal = "invalid_requirement" | "invalid_launch" | "unsupported_requirement" | "backend_unavailable" | "preparation_failed" | "untrusted_configuration_source";

export type ContentBlock = {
  text: string;
  type: "text";
} | {
  data: string;
  source: "inline";
} | {
  blob_id: BlobId;
  source: "blob";
} | {
  data: string;
  source: "inline";
} | {
  source: "uri";
  uri: string;
} | {
  data: unknown;
  type: "structured";
} | {
  skill_key: SkillKey;
  text: string;
  type: "skill_context";
};

export type ContentFilteredStop = "refusal" | "content_filter";

export type ContentInput = string | ContentBlock[];

export type ContextBudgetEstimateProvenance = "canonical_forecast" | "exact_provider_token_count";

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

export type ContextBudgetState = "within" | "forecast_exceeded" | "exceeded";

export type CumulativeUsage = Usage;

export interface DeferredCatalogDelta {
  added_hidden_names?: ToolName[];
  pending_sources?: string[];
  removed_hidden_names?: ToolName[];
}

export type DiscardedCacheBreakpoint = {
  identity?: DiscardedCacheBreakpointIdentity | null;
  origin: CacheBreakpointDiscardOrigin;
  reason: CacheBreakpointDiscardReason;
};

export interface DiscardedCacheBreakpointIdentity {
  boundary: CacheBreakpointBoundary;
  model: string;
  provider: Provider;
}

export interface DisputedTurnUsageAccountingIdentity {
  active_model: string;
  active_provider: Provider;
  reported_model: string;
  reported_provider: Provider;
}

export type EffortLevel = "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max";

export type ExternalToolDeltaPhase = "pending" | "applied" | "draining" | "forced" | "failed";

export interface ForkBoundaryNotice {
  child_session_id: string;
  earlier_rows_omitted?: number;
  fork: ForkNoticeKind;
  injected_rows_carried?: number;
  injected_rows_removed?: number;
  instructions_added?: InstructionKeyRef[];
  instructions_carried?: InstructionKeyRef[];
  instructions_removed?: InstructionKeyRef[];
  skills_carried?: SkillKey[];
  skills_removed?: SkillKey[];
  source: ForkNoticeSource;
  source_system_prompt: ForkNoticeSystemPrompt;
  summary: string;
  tools: ForkNoticeTools;
}

export type ForkNoticeKind = "transcript" | "prompt_context";

export type ForkNoticeSource = {
  member?: MobMemberBinding | null;
  session_id?: string | null;
};

export type ForkNoticeSystemPrompt = "not_carried" | "not_applicable";

export type ForkNoticeTools = {
  added?: ToolName[];
  comparison: "compared";
  omitted?: number;
  removed?: ToolName[];
} | {
  comparison: "not_compared";
  reason: ForkToolsNotComparedReason;
};

export type ForkToolsNotComparedReason = "source_not_live" | "placed_source" | "member_host_unsupported" | "seed_unreadable";

export type GeminiImageMetadata = {
  continuity_ref?: string | null;
  response_id?: string | null;
  target_model: string;
};

export type GeminiStopStage = "prompt" | "candidate";

export type GeminiThinkingConfig = {
  include_thoughts?: boolean | null;
  thinking_budget?: number | null;
  thinking_level?: GeminiThinkingLevel | null;
};

export type GeminiThinkingLevel = "minimal" | "low" | "medium" | "high";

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

export type HookId = string;

export type HookPoint = "run_started" | "run_completed" | "run_failed" | "pre_llm_request" | "post_llm_response" | "pre_tool_execution" | "post_tool_execution" | "turn_boundary" | "runtime_input_accepted" | "runtime_input_rejected" | "runtime_input_deduplicated" | "peer_ingress_committed" | "peer_egress_committed" | "interaction_completed";

export type HookReasonCode = "policy_violation" | "safety_violation" | "schema_violation" | "timeout" | "runtime_error";

export type InputId = string;

export interface InstructionActiveRef {
  body_bytes: number;
  content_sha256: InstructionContentDigest;
  key: InstructionKey;
  namespace: InstructionNamespace;
  revision: InstructionRevision;
}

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

export type InstructionContentDigest = string;

export type InstructionEntryKind = "delta" | "snapshot";

export type InstructionKey = string;

export interface InstructionKeyRef {
  key: string;
  namespace: string;
}

export type InstructionNamespace = string;

export type InstructionRevision = number;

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

export type InteractionId = string;

export type InteractionStreamAbandonReason = "send_failed" | "admission_rejected" | "response_rejected" | "terminal_delivery_failed";

export type InterruptedInputKind = "prompt" | "peer" | "flow_step" | "external_event" | "continuation" | "operation" | "unknown";

export type InterruptedToolRunDisposition = {
  inputs: number;
  kind: "inputs_settled";
  unrestored?: InterruptedInputKind[];
} | {
  kind: "run_completed";
} | {
  kind: "unknown";
};

export type LiveBridgeEffectKind = "model_computation" | "read_only_memory_snapshot" | "tool_dispatch" | "durable_memory_mutation" | "comms" | "helper_spawn" | "external_io";

export type LiveBridgeEffectOutcome = "committed" | "failed" | "unknown";

export type LiveChannelCloseReason = "client_requested" | "client_disconnected" | "provider_closed" | "error" | "media_fault" | "replaced" | "open_abandoned";

export type LiveChannelId = string;

export interface LiveContextObservationId {
  channel_id: LiveChannelId;
  namespace: string;
  nonce: string;
}

export type LlmProviderErrorKind = "invalid_request" | "content_filtered" | "server_error" | "server_overloaded" | "connection_reset" | "unknown" | "stream_parse_error" | "incomplete_response" | "operation_refused" | "operation_observation_unavailable" | "operation_authorization_unavailable" | "authorization_route_changed" | "request_too_large" | "quota_exhausted" | "policy_stop";

export type LlmProviderErrorRetryability = "retryable" | "non_retryable";

export type LlmRetryFailure = {
  duration_ms?: number | null;
  kind: LlmRetryFailureKind;
  message: string;
  provider: string;
  retry_after_ms?: number | null;
};

export type LlmRetryFailureKind = "rate_limited" | "network_timeout" | "call_timeout" | "retryable_provider_error";

export type LlmRetryPlan = {
  attempt: number;
  budget_capped: boolean;
  computed_delay_ms: number;
  max_retries: number;
  rate_limit_floor_applied: boolean;
  retry_after_hint_ms?: number | null;
  selected_delay_ms: number;
};

export interface LlmRetrySchedule {
  failure: LlmRetryFailure;
  plan: LlmRetryPlan;
}

export type LoweredRequestEncoding = "anthropic_messages_json" | "open_ai_responses_json" | "open_ai_chat_completions_json" | "gemini_generate_content_json";

export interface LoweredRequestProvenance {
  body_sha256: number[];
  encoding: LoweredRequestEncoding;
  provider: Provider;
}

export type McpAttachmentRestoreWireOutcome = "suppressed" | "retired" | "rebound" | "account_changed" | "denied" | "unavailable" | "not_current" | "review_required" | "mismatch" | "stage_failed" | "renewal_required";

export type MeerkatSchema = unknown;

export interface MobMemberBinding {
  member: string;
  mob_id: string;
  role: string;
}

export type ModelApi = "responses" | "chat_completions" | "messages" | "generate_content" | "realtime";

export type ModelFallbackSkipReason = "provider_boundary" | "auth_unavailable" | "context_fit" | "context_unknown" | "output_budget" | "tool_parity" | "modality_parity" | "request_unsupported" | "admission_unavailable" | "tool_choice_unsupported" | "reasoning_effort_unsupported";

export type ModelFallbackSkippedTarget = {
  context?: ContextBudgetFact | null;
  identity: SessionLlmIdentity;
  reason: ModelFallbackSkipReason;
};

export interface NoActionDeclaration {
  reason: NoActionReason;
}

export type NoActionReason = "nothing_to_do" | "already_done" | "not_addressed_to_me" | "waiting_on_another" | "superseded" | string;

export type ObjectiveId = string;

export type OpaqueProviderBody = string;

export type OpenAiImageMetadata = {
  image_generation_call_id?: string | null;
  response_id?: string | null;
  target_model: string;
};

export type OpenAiPromptCacheMode = "implicit" | "explicit";

export type OpenAiPromptCacheOptions = {
  mode?: OpenAiPromptCacheMode | null;
  ttl?: OpenAiPromptCacheTtl | null;
};

export type OpenAiPromptCacheRetention = "in_memory" | "24h";

export type OpenAiPromptCacheTtl = "30m" | "12h";

export type OpenAiReasoningContext = "auto" | "current_turn" | "all_turns";

export type OpenAiReasoningMode = "standard" | "pro";

export type OpenAiTextVerbosity = "low" | "medium" | "high";

export type OperationId = string;

export type OperationObservationPhase = "outcome";

export type OutputSchema = {
  compat?: SchemaCompat;
  format?: SchemaFormat;
  name?: string | null;
  schema: MeerkatSchema;
  strict?: boolean;
};

export type PeerId = string;

export type PendingCallbackToolCall = {
  args: unknown;
  dedupe_key?: ToolCallDedupeKey | null;
  settlement_failures?: ToolDispatchSettlementFailure[];
  tool_name: string;
  tool_use_id: string;
};

export type PresentedTokenConvention = "anthropic_disjoint_input_components" | "open_ai_input_includes_cached_subset" | "gemini_prompt_includes_cached_subset" | "open_ai_compatible_prompt_includes_cache_details" | "host_declared_inclusive_input_total";

export type PrincipalId = string;

export type PrincipalKind = "human" | "personal_agent" | "shared_agent" | "runtime_host" | "service_account";

export type PrincipalQualification = {
  kind: "unqualified";
} | {
  kind: "qualified";
  trust_domain_id: TrustDomainId;
};

export interface PrincipalRef {
  id: PrincipalId;
  kind: PrincipalKind;
  qualification?: PrincipalQualification;
}

export type ProfileId = string;

export interface PromptText {
  content: string;
}

export type Provider = "anthropic" | "openai" | "gemini" | "self_hosted" | "other";

export type ProviderImageMetadata = {
  provider: "not_emitted";
} | {
  image_generation_call_id?: string | null;
  response_id?: string | null;
  target_model: string;
  provider: "openai";
} | {
  continuity_ref?: string | null;
  response_id?: string | null;
  target_model: string;
  provider: "gemini";
};

export type ProviderParamsOverride = {
  max_output_tokens?: number | null;
  provider_tag?: ProviderTag | null;
  reasoning?: ReasoningMode | null;
  reasoning_effort?: EffortLevel | null;
  temperature?: number | null;
  thinking_budget_tokens?: number | null;
  top_p?: number | null;
};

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

export interface ProviderTokenAccounting {
  aggregation: TokenAggregationProvenance;
  convention: PresentedTokenConvention;
  model: string;
  presented_tokens: number;
  provider: Provider;
}

export type RealmId = string;

export type RealtimeMessageOrigin = {
  canonical_row_sequence: number;
  channel_id: LiveChannelId;
  context_observation_id?: LiveContextObservationId | null;
  provider_item_ids?: string[];
  session_id: SessionId;
};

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

export type ReasoningEffort = "none" | "low" | "medium" | "high" | "xhigh" | "max";

export type ReasoningEffortDecidedBy = "request" | "preference";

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

export type ReasoningEffortRefusalReason = "unsupported_level" | "supported_levels_unknown" | "supported_levels_unavailable" | "conflicting_provider_effort" | "conflicting_thinking_budget" | "conflicting_thinking_type" | "conflicting_reasoning_body" | "conflicting_reasoning_mode";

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

export type ReasoningFactsSource = "catalog" | "account" | "operator";

export type ReasoningLoweringBaseline = {
  kind: "explicit";
  level: EffortLevel;
} | {
  kind: "provider_default";
};

export type ReasoningLoweringOutcome = {
  detail: EffortLevel;
  kind: "applied";
} | {
  detail: ReasoningNotAppliedReason;
  kind: "not_applied";
};

export type ReasoningMode = "emit" | "silent" | "off";

export type ReasoningNotAppliedReason = "no_catalog_fact" | "unsupported_level" | "unknown_supported_levels" | "budget_conflict" | "thinking_mode_conflict" | "opaque_reasoning_body" | "reasoning_disabled_by_baseline";

export interface ReasoningRoute {
  api: ModelApi;
  backend: string;
}

export type RequestedCompactionSkipReason = "first_model_request" | "nothing_to_fold";

export type RevisedPromptDisposition = {
  disposition: "not_requested";
} | {
  disposition: "unsupported_by_backend";
} | {
  disposition: "unchanged";
} | {
  disposition: "revised";
  source: RevisedPromptSource;
  text: PromptText;
};

export type RevisedPromptSource = "provider" | "meerkat_projection";

export type RunId = string;

export type RunInput = {
  content: ContentInput;
  kind: "content";
} | {
  kind: "pending_tool_results";
};

export type RunResumePointKind = "tools_pending" | "awaiting_model";

export interface RuntimeAppendOrigin {
  append_ordinal: number;
  input_id: InputId;
  run_id: RunId;
  session_id: SessionId;
}

export type SchemaCompat = "lossy" | "strict";

export type SchemaFormat = "meerkat_v1";

export interface SchemaWarning {
  message: string;
  path: string;
  provider: Provider;
}

export type SenderContentTaint = "clean" | "tainted";

export type ServerToolKind = {
  kind: "web_search";
} | {
  kind: "google_search";
} | {
  kind: "provider_native";
  name: string;
};

export type SessionId = string;

export type SessionLlmIdentity = {
  auth_binding?: AuthBindingRef | null;
  model: string;
  provider: Provider;
  provider_params?: ProviderParamsOverride | null;
  self_hosted_server_id?: string | null;
};

export interface SkillKey {
  skill_name: SkillName;
  source_uuid: SourceUuid;
}

export type SkillName = string;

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

export type SourceUuid = string;

export type StopReason = "end_turn" | "tool_use" | "max_tokens" | "stop_sequence" | "content_filter" | "cancelled" | "refusal" | "pause_turn" | "context_window_exceeded";

export type StreamScopeFrame = {
  scope: "primary";
  session_id: string;
} | {
  agent_identity: string;
  flow_run_id: string;
  scope: "mob_member";
};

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

export type StructuredOutputOrigin = "extraction_request" | "final_reply";

export interface StructuredProviderExtension {
  body?: string;
  key: string;
  namespace: string;
}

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

export type SummarizationTrimStage = "tool_results" | "context" | "user_requests";

export type SystemNoticeBlock = {
  content?: ContentBlock[];
  delivery_id?: InteractionId | null;
  direction: SystemNoticeDirection;
  in_reply_to?: InteractionId | null;
  intent?: string | null;
  kind: CommsNoticeKind;
  payload?: unknown;
  peer?: SystemNoticePeer | null;
  request_id?: string | null;
  sender_taint?: SenderContentTaint | null;
  status?: string | null;
  summary?: string | null;
  type: "comms";
} | {
  body?: string | null;
  content?: ContentBlock[];
  event_type: string;
  payload?: unknown;
  source: string;
  summary?: string | null;
  type: "external_event";
} | {
  payload: ToolConfigChangedPayload;
  type: "tool_config";
} | {
  confinement_refusal?: ConfinementRefusal | null;
  detail?: string | null;
  operation?: ToolConfigChangeOperation | null;
  pending_sources?: string[];
  persisted?: boolean;
  phase?: ExternalToolDeltaPhase | null;
  server_id?: string | null;
  settled?: boolean;
  type: "mcp";
} | {
  detail?: string | null;
  display_name?: string | null;
  job_id: string;
  persisted?: boolean;
  status: BackgroundJobTerminalStatus;
  type: "background_job";
} | {
  binding?: string | null;
  detail?: string | null;
  state: string;
  type: "auth";
} | {
  category: string;
  content?: ContentBlock[];
  detail?: string | null;
  payload?: unknown;
  type: "runtime_notice";
} | {
  cessation: ToolProcessCessation;
  disposition: InterruptedToolRunDisposition;
  run_id: RunId;
  spawner: ToolProcessSpawner;
  tool_call_id?: string | null;
  type: "tool_process_interrupted";
} | {
  child_session_id: string;
  earlier_rows_omitted?: number;
  fork: ForkNoticeKind;
  injected_rows_carried?: number;
  injected_rows_removed?: number;
  instructions_added?: InstructionKeyRef[];
  instructions_carried?: InstructionKeyRef[];
  instructions_removed?: InstructionKeyRef[];
  skills_carried?: SkillKey[];
  skills_removed?: SkillKey[];
  source: ForkNoticeSource;
  source_system_prompt: ForkNoticeSystemPrompt;
  summary: string;
  tools: ForkNoticeTools;
  type: "fork_boundary";
} | {
  payload?: unknown;
  summary?: string | null;
  type: "unknown";
};

export type SystemNoticeDirection = "incoming" | "outgoing" | "internal";

export type SystemNoticeKind = "generic" | "comms" | "external_event" | "mcp_pending" | "mcp" | "background_job" | "tool_scope" | "tool_scope_warning" | "auth_reauth_required" | "tool_process_recovery";

export type SystemNoticeMessage = {
  blocks?: SystemNoticeBlock[];
  body?: string | null;
  created_at?: string;
  kind: SystemNoticeKind;
  runtime_origin?: RuntimeAppendOrigin | null;
};

export type SystemNoticePeer = {
  display_name?: string | null;
  id: PeerId;
};

export interface SystemTime {
  nanos_since_epoch: number;
  secs_since_epoch: number;
}

export type TokenAggregationProvenance = "sum_disjoint_provider_components" | "provider_inclusive_input_total";

export type ToolCallArguments = Record<string, unknown>;

export interface ToolCallDedupeKey {
  call_digest: string;
  call_id: string;
  round: number;
  run_id: RunId;
}

export type ToolConfigChangeDomain = "tool_scope" | "deferred_catalog";

export type ToolConfigChangeOperation = "add" | "remove" | "reload";

export type ToolConfigChangeStatus = {
  base_changed: boolean;
  kind: "boundary_applied";
  revision: number;
  visible_changed: boolean;
} | {
  added_hidden_count: number;
  kind: "deferred_catalog_delta";
  pending_source_count: number;
  removed_hidden_count: number;
} | {
  error: string;
  kind: "warning_failed_closed";
} | {
  confinement_refusal?: ConfinementRefusal | null;
  detail?: string | null;
  kind: "external_tool_delta";
  phase: ExternalToolDeltaPhase;
  restore?: McpAttachmentRestoreWireOutcome | null;
};

export type ToolConfigChangedPayload = {
  applied_at_turn?: number | null;
  deferred_catalog_delta?: DeferredCatalogDelta | null;
  domain?: ToolConfigChangeDomain | null;
  operation: ToolConfigChangeOperation;
  persisted?: boolean;
  settled?: boolean;
  status_info: ToolConfigChangeStatus;
  target: string;
};

export type ToolDispatchAdmissionSource = "configured_gate" | "context_gate" | "authorization_audit";

export interface ToolDispatchSettlementFailure {
  admission_source: ToolDispatchAdmissionSource;
  effect_kind: LiveBridgeEffectKind;
  failure_kind: ToolDispatchTerminalErrorKind;
  physical_outcome: LiveBridgeEffectOutcome;
}

export type ToolDispatchTerminalErrorKind = "not_found" | "unavailable" | "invalid_arguments" | "execution_failed" | "timeout" | "access_denied" | "authorization_refused" | "operation_observation_unavailable" | "operation_authorization_unavailable" | "policy_denied" | "policy_indeterminate" | "other" | "callback_pending" | "confinement_refused" | "hook_denied" | "outcome_uncertain" | "review_unsatisfied" | "review_unavailable" | "hook_launch_refused";

export type ToolName = string;

export type ToolProcessCessation = {
  kind: "never_started";
} | {
  kind: "already_exited";
} | {
  kind: "group_reassigned";
} | {
  kind: "killed_by_recovery";
  members: number;
} | {
  kind: "prior_environment_ended";
} | {
  kind: "exited_before_commit";
} | {
  kind: "foreign_incarnation_ended";
} | {
  kind: "unknown";
};

export type ToolProcessSpawner = {
  kind: "shell_call";
} | {
  job_id: string;
  kind: "background_job";
} | {
  job_id: string;
  kind: "monitor";
} | {
  hook_id: string;
  kind: "command_hook";
} | {
  kind: "unknown";
};

export type ToolResultBoundAxis = "request_bytes" | "context_window";

export interface TranscriptEditRewriteRange {
  end: number;
  start: number;
}

export type TranscriptMessageIdentity = {
  interaction_id?: InteractionId | null;
  objective_id?: ObjectiveId | null;
  realtime_origin?: RealtimeMessageOrigin | null;
  requester?: TurnRequester | null;
  run_id?: RunId | null;
  turn_input?: TranscriptTurnInput | null;
};

export type TranscriptRevisionBody = {
  created_at: SystemTime;
  messages: unknown[];
  parent_revision?: string | null;
  revision: string;
};

export interface TranscriptRewriteAuditReceiptBatch {
  commits: TranscriptRewriteCommit[];
  end_prefix: TranscriptRewritePrefixAccumulator;
  start_prefix: TranscriptRewritePrefixAccumulator;
}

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

export interface TranscriptRewritePrefixAccumulator {
  digest: string;
  occurrence_count: number;
}

export type TranscriptRewriteReason = {
  kind: string;
  note?: string | null;
};

export interface TranscriptRewriteRecord {
  commit: TranscriptRewriteCommit;
  digest_format?: number;
  parent_body: TranscriptRevisionBody;
  revision_body: TranscriptRevisionBody;
}

export type TranscriptRewriteSelection = {
  end: number;
  start: number;
  type: "message_range";
} | {
  range: TranscriptEditRewriteRange;
  type: "edit_message_range";
} | {
  range: CompactionRewriteRange;
  type: "compaction_message_range";
};

export type TranscriptTurnInput = "runtime_authored" | "typed_text";

export type TrustDomainId = string;

export interface TurnRequester {
  carried?: boolean;
  principal: PrincipalRef;
}

export type TurnTerminalCauseKind = "unknown" | "hook_denied" | "hook_failure" | "llm_failure" | "tool_failure" | "structured_output_validation_failed" | "budget_exhausted" | "time_budget_exceeded" | "retry_exhausted" | "turn_limit_reached" | "runtime_apply_failure" | "fatal_failure";

export type TurnTerminalOutcome = "none" | "completed" | "failed" | "cancelled" | "budget_exhausted" | "time_budget_exceeded" | "structured_output_validation_failed";

export type TurnUsage = {
  accounting: ProviderTokenAccounting;
  cache_creation_tokens?: number | null;
  cache_read_tokens?: number | null;
  input_tokens: number;
  output_tokens: number;
  provider_accounting?: ProviderTokenAccounting | null;
  reasoning_tokens?: number | null;
};

export interface UnmeasuredTurnUsageAccounting {
  model: string;
  provider: Provider;
}

export type Usage = {
  cache_creation_tokens?: number | null;
  cache_read_tokens?: number | null;
  input_tokens: number;
  output_tokens: number;
  provider_accounting?: ProviderTokenAccounting | null;
  reasoning_tokens?: number | null;
};

export interface RunStartedEvent {
  identity?: TranscriptMessageIdentity;
  input: RunInput;
  reasoning_effort?: ReasoningEffortResolution | null;
  request_reasoning?: ReasoningBatchDisposition | null;
  session_id: SessionId;
  type: "run_started";
}

export interface RunCompletedEvent {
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
}

export interface ExtractionSucceededEvent {
  origin?: StructuredOutputOrigin;
  request_usage?: TurnUsage[];
  schema_warnings?: SchemaWarning[] | null;
  session_id: SessionId;
  structured_output: unknown;
  type: "extraction_succeeded";
}

export interface ExtractionFailedEvent {
  attempts: number;
  last_output: string;
  reason: string;
  request_usage?: TurnUsage[];
  session_id: SessionId;
  type: "extraction_failed";
}

export interface RunFailedEvent {
  error_report: AgentErrorReport;
  identity?: TranscriptMessageIdentity;
  session_id: SessionId;
  terminal_cause_kind?: TurnTerminalCauseKind | null;
  type: "run_failed";
}

export interface HookStartedEvent {
  hook_id: HookId;
  point: HookPoint;
  type: "hook_started";
}

export interface HookCompletedEvent {
  duration_ms: number;
  hook_id: HookId;
  point: HookPoint;
  type: "hook_completed";
}

export interface HookFailedEvent {
  hook_id: HookId;
  point: HookPoint;
  reason: HookFailureReason;
  type: "hook_failed";
}

export interface HookDeniedEvent {
  hook_id: HookId;
  message: string;
  payload?: unknown;
  point: HookPoint;
  reason_code: HookReasonCode;
  type: "hook_denied";
}

export interface TurnStartedEvent {
  assistant_message_id?: AssistantMessageId | null;
  turn_number: number;
  type: "turn_started";
}

export interface ReasoningDeltaEvent {
  assistant_message_id?: AssistantMessageId | null;
  delta: string;
  type: "reasoning_delta";
}

export interface ReasoningCompleteEvent {
  assistant_message_id?: AssistantMessageId | null;
  content: string;
  type: "reasoning_complete";
}

export interface TextDeltaEvent {
  assistant_message_id?: AssistantMessageId | null;
  delta: string;
  type: "text_delta";
}

export interface TextCompleteEvent {
  assistant_message_id?: AssistantMessageId | null;
  content: string;
  type: "text_complete";
}

export interface ServerToolContentEvent {
  assistant_message_id?: AssistantMessageId | null;
  content: unknown;
  id?: string | null;
  kind: ServerToolKind;
  type: "server_tool_content";
}

export interface AssistantImageAppendedEvent {
  assistant_message_id?: AssistantMessageId | null;
  image: AssistantImageEvent;
  type: "assistant_image_appended";
}

export interface ToolCallRequestedEvent {
  args: ToolCallArguments;
  id: string;
  name: string;
  type: "tool_call_requested";
}

export interface ToolResultReceivedEvent {
  content: ContentBlock[];
  id: string;
  is_error: boolean;
  name: string;
  type: "tool_result_received";
}

export interface TurnCompletedEvent {
  assistant_message_id?: AssistantMessageId | null;
  stop_reason: StopReason;
  type: "turn_completed";
  usage?: TurnUsage | null;
}

export interface ToolExecutionStartedEvent {
  id: string;
  name: string;
  type: "tool_execution_started";
}

export interface ToolExecutionCompletedEvent {
  duration_ms: number;
  id: string;
  is_error: boolean;
  name: string;
  type: "tool_execution_completed";
}

export interface ToolExecutionTimedOutEvent {
  id: string;
  name: string;
  timeout_ms: number;
  type: "tool_execution_timed_out";
}

export interface CompactionStartedEvent {
  estimated_history_tokens: number;
  input_tokens: number;
  message_count: number;
  type: "compaction_started";
}

export interface CompactionCompletedEvent {
  estimated_history_tokens_after?: number | null;
  messages_after: number;
  messages_before: number;
  summary_source?: CompactionSummarySource | null;
  summary_tokens: number;
  type: "compaction_completed";
}

export interface CompactionFailedEvent {
  reason: CompactionFailureReason;
  type: "compaction_failed";
}

export interface BudgetWarningEvent {
  budget_type: BudgetType;
  limit: number;
  percent: number;
  type: "budget_warning";
  used: number;
}

export interface RetryingEvent {
  assistant_message_id?: AssistantMessageId | null;
  retry: LlmRetrySchedule;
  type: "retrying";
}

export interface SkillsResolvedEvent {
  injection_bytes: number;
  skills: SkillKey[];
  type: "skills_resolved";
}

export interface SkillResolutionFailedEvent {
  reason: SkillResolutionFailureReason;
  skill_key?: SkillKey | null;
  type: "skill_resolution_failed";
}

export interface InteractionCompleteEvent {
  interaction_id: InteractionId;
  no_action?: NoActionDeclaration | null;
  result: string;
  structured_output?: unknown;
  type: "interaction_complete";
}

export interface InteractionCallbackPendingEvent {
  args: unknown;
  interaction_id: InteractionId;
  pending_tool_calls?: PendingCallbackToolCall[];
  tool_name: string;
  type: "interaction_callback_pending";
}

export interface InteractionFailedEvent {
  interaction_id: InteractionId;
  reason: InteractionFailureReason;
  type: "interaction_failed";
}

export interface StreamTruncatedEvent {
  reason: StreamTruncationReason;
  type: "stream_truncated";
}

export interface ToolConfigChangedEvent {
  payload: ToolConfigChangedPayload;
  type: "tool_config_changed";
}

export interface BackgroundJobCompletedEvent {
  detail: string;
  display_name: string;
  job_id: string;
  terminal_status: BackgroundJobTerminalStatus;
  type: "background_job_completed";
}

export interface TranscriptRewriteCommittedEvent {
  record: TranscriptRewriteRecord;
  session_id: SessionId;
  type: "transcript_rewrite_committed";
}

export interface TranscriptRewriteAuditReceiptCommittedEvent {
  final_assistant_text?: string | null;
  receipt: TranscriptRewriteAuditReceiptBatch;
  session_id: SessionId;
  type: "transcript_rewrite_audit_receipt_committed";
}

export interface ProviderCacheBreakpointsDiscardedEvent {
  discarded: DiscardedCacheBreakpoint[];
  retained: number;
  session_id: SessionId;
  type: "provider_cache_breakpoints_discarded";
}

export interface PeerContentIngestedEvent {
  delivery_id?: InteractionId | null;
  kind: CommsNoticeKind;
  peer?: SystemNoticePeer | null;
  request_id?: string | null;
  sender_taint?: SenderContentTaint | null;
  type: "peer_content_ingested";
}

export interface TurnUsageAccountingUnmeasuredEvent {
  session_id: SessionId;
  type: "turn_usage_accounting_unmeasured";
  unmeasured: UnmeasuredTurnUsageAccounting;
}

export interface TurnUsageAccountingIdentityDisputedEvent {
  dispute: DisputedTurnUsageAccountingIdentity;
  session_id: SessionId;
  type: "turn_usage_accounting_identity_disputed";
}

export interface ModelFallbackSkippedEvent {
  retry: LlmRetrySchedule;
  target: ModelFallbackSkippedTarget;
  type: "model_fallback_skipped";
}

export interface ModelFallbackStagedEvent {
  previous: SessionLlmIdentity;
  retry: LlmRetrySchedule;
  target: SessionLlmIdentity;
  type: "model_fallback_staged";
}

export interface ModelFallbackCommittedEvent {
  previous: SessionLlmIdentity;
  retry: LlmRetrySchedule;
  target: SessionLlmIdentity;
  type: "model_fallback_committed";
}

export interface ModelFallbackTargetFailedEvent {
  error: AgentErrorReport;
  previous: SessionLlmIdentity;
  target: SessionLlmIdentity;
  type: "model_fallback_target_failed";
}

export interface BoundaryAppendAppliedEvent {
  append_count: number;
  content: ContentInput;
  input_id: InputId;
  notices?: SystemNoticeMessage[];
  run_id: RunId;
  transcript_start?: number | null;
  type: "boundary_append_applied";
}

export interface BoundaryAppendsDiscardedEvent {
  input_ids: InputId[];
  run_id: RunId;
  session_id: SessionId;
  type: "boundary_appends_discarded";
}

export interface LiveChannelClosedEvent {
  channel_id: string;
  reason: LiveChannelCloseReason;
  reopen_recommended: boolean;
  session_id: SessionId;
  type: "live_channel_closed";
}

export interface OperationObservationFailedEvent {
  operation_id: OperationId;
  phase: OperationObservationPhase;
  type: "operation_observation_failed";
}

export interface HookLaunchRefusedEvent {
  hook_id: HookId;
  point: HookPoint;
  reason: HookFailureReason;
  tool_use_id?: string | null;
  type: "hook_launch_refused";
}

export interface RequestReasoningLoweredEvent {
  baseline: ReasoningLoweringBaseline;
  fallback_attempt?: number | null;
  model?: string | null;
  outcome?: ReasoningLoweringOutcome | null;
  provider?: Provider | null;
  requested: ReasoningBatchDisposition;
  turn_number?: number | null;
  type: "request_reasoning_lowered";
}

export interface RunResumedEvent {
  reasoning_effort?: ReasoningEffortResolution | null;
  resume_point: RunResumePointKind;
  round: number;
  run_id: RunId;
  session_id: SessionId;
  type: "run_resumed";
}

export interface ToolResultsBoundedForRequestEvent {
  axis: ToolResultBoundAxis;
  results: BoundedToolResult[];
  run_id: RunId;
  type: "tool_results_bounded_for_request";
}

export interface RequestedCompactionSkippedEvent {
  reason: RequestedCompactionSkipReason;
  run_id: RunId;
  type: "requested_compaction_skipped";
}

export interface OperatorInstructionsAppliedEvent {
  active?: InstructionActiveRef[];
  changes?: InstructionChange[];
  entry_sequence: number;
  kind: InstructionEntryKind;
  run_id?: RunId | null;
  session_id: SessionId;
  type: "operator_instructions_applied";
}

export interface RequestReasoningEffortResolvedEvent {
  fallback_attempt?: number | null;
  resolution: ReasoningEffortResolution;
  turn_number?: number | null;
  type: "request_reasoning_effort_resolved";
}

export const KNOWN_AGENT_EVENT_TYPES = [
  "run_started",
  "run_completed",
  "extraction_succeeded",
  "extraction_failed",
  "run_failed",
  "hook_started",
  "hook_completed",
  "hook_failed",
  "hook_launch_refused",
  "hook_denied",
  "turn_started",
  "reasoning_delta",
  "reasoning_complete",
  "text_delta",
  "text_complete",
  "assistant_image_appended",
  "tool_call_requested",
  "tool_result_received",
  "server_tool_content",
  "turn_completed",
  "turn_usage_accounting_unmeasured",
  "turn_usage_accounting_identity_disputed",
  "tool_execution_started",
  "tool_execution_completed",
  "tool_execution_timed_out",
  "compaction_started",
  "compaction_completed",
  "compaction_failed",
  "budget_warning",
  "operation_observation_failed",
  "retrying",
  "model_fallback_staged",
  "model_fallback_committed",
  "model_fallback_skipped",
  "model_fallback_target_failed",
  "skills_resolved",
  "skill_resolution_failed",
  "interaction_complete",
  "interaction_callback_pending",
  "interaction_failed",
  "stream_truncated",
  "tool_config_changed",
  "background_job_completed",
  "transcript_rewrite_committed",
  "transcript_rewrite_audit_receipt_committed",
  "peer_content_ingested",
  "provider_cache_breakpoints_discarded",
  "boundary_append_applied",
  "boundary_appends_discarded",
  "live_channel_closed",
  "request_reasoning_lowered",
  "run_resumed",
  "tool_results_bounded_for_request",
  "requested_compaction_skipped",
  "operator_instructions_applied",
  "request_reasoning_effort_resolved"
] as const;

export type KnownAgentEventType = typeof KNOWN_AGENT_EVENT_TYPES[number];

export type AgentEvent =
  RunStartedEvent |
  RunCompletedEvent |
  ExtractionSucceededEvent |
  ExtractionFailedEvent |
  RunFailedEvent |
  HookStartedEvent |
  HookCompletedEvent |
  HookFailedEvent |
  HookDeniedEvent |
  TurnStartedEvent |
  ReasoningDeltaEvent |
  ReasoningCompleteEvent |
  TextDeltaEvent |
  TextCompleteEvent |
  ServerToolContentEvent |
  AssistantImageAppendedEvent |
  ToolCallRequestedEvent |
  ToolResultReceivedEvent |
  TurnCompletedEvent |
  ToolExecutionStartedEvent |
  ToolExecutionCompletedEvent |
  ToolExecutionTimedOutEvent |
  CompactionStartedEvent |
  CompactionCompletedEvent |
  CompactionFailedEvent |
  BudgetWarningEvent |
  RetryingEvent |
  SkillsResolvedEvent |
  SkillResolutionFailedEvent |
  InteractionCompleteEvent |
  InteractionCallbackPendingEvent |
  InteractionFailedEvent |
  StreamTruncatedEvent |
  ToolConfigChangedEvent |
  BackgroundJobCompletedEvent |
  TranscriptRewriteCommittedEvent |
  TranscriptRewriteAuditReceiptCommittedEvent |
  ProviderCacheBreakpointsDiscardedEvent |
  PeerContentIngestedEvent |
  TurnUsageAccountingUnmeasuredEvent |
  TurnUsageAccountingIdentityDisputedEvent |
  ModelFallbackSkippedEvent |
  ModelFallbackStagedEvent |
  ModelFallbackCommittedEvent |
  ModelFallbackTargetFailedEvent |
  BoundaryAppendAppliedEvent |
  BoundaryAppendsDiscardedEvent |
  LiveChannelClosedEvent |
  OperationObservationFailedEvent |
  HookLaunchRefusedEvent |
  RequestReasoningLoweredEvent |
  RunResumedEvent |
  ToolResultsBoundedForRequestEvent |
  RequestedCompactionSkippedEvent |
  OperatorInstructionsAppliedEvent |
  RequestReasoningEffortResolvedEvent;
