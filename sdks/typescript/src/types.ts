/**
 * Public domain types for the Meerkat TypeScript SDK.
 *
 * These replace the `Wire*` prefixed generated types.
 */

import type {
  CommsChecksumTokenParams as WireCommsChecksumTokenParams,
  CustomModelConfig,
  MobBackendConfigInput,
  MobEventRouterConfigInput,
  MobFlowSpecInput,
  MobLimitsSpecInput,
  MobOrchestratorInput,
  MobSkillSourceInput,
  MobSpawnPolicyInput,
  MobSupervisorSpecInput,
  MobToolConfigInput,
  MobTopologySpecInput,
  MobTurnStartParams,
  MobWiringRulesInput,
  OutputSchema,
  WireAuthBindingRef,
  WireContentInput,
  WireHostRef,
  WireMemberLaunchMode,
  Provider,
  WireMobBackendKind,
  WireMobKickoffNotices,
  WireMobProfile,
  WireMobResumeOverrideField,
  WireMobRuntimeMode,
  WireProviderParamsOverride,
  WireRuntimeBinding,
  WireToolAccessPolicy,
  WireToolFilter,
} from "./generated/types.js";
import type * as Generated from "./generated/types.js";
import type {
  ReasoningEffortLevel,
  ReasoningEffortReport,
  ReasoningEffortTurnOverride,
} from "./reasoning-effort.js";
import type {
  RealtimeMessageOrigin,
  SkillResolutionFailureReason,
  TurnTerminalCauseKind,
  Usage,
} from "./events.js";

export type { ProviderTokenAccounting, TurnTerminalCauseKind, Usage } from "./events.js";
export type {
  AttentionDelegatedAuthority,
  AttentionProjectionPolicy,
  WorkAttentionMode,
  WorkAttentionStatus,
  WorkCompletionPolicy,
  WorkGraphStatus,
  WorkGraphPriority,
} from "./generated/types.js";

declare const peerIdBrand: unique symbol;
declare const peerCorrelationIdBrand: unique symbol;

/** Canonical comms routing identity for a peer. */
export type PeerId = string & { readonly [peerIdBrand]: "PeerId" };

/** Canonical request/response correlation identity for peer interactions. */
export type PeerCorrelationId = string & {
  readonly [peerCorrelationIdBrand]: "PeerCorrelationId";
};

/** Presentation-only metadata for terminal peer responses. */
export interface PeerResponseTerminalOptions {
  readonly displayName?: string;
}

/** Warning emitted when structured output doesn't match a provider's schema. */
export interface SchemaWarning {
  readonly provider: string;
  readonly path: string;
  readonly message: string;
}

/** Runtime health snapshot for skill source resolution. */
export interface SourceHealthSnapshot {
  readonly state: string;
  readonly invalidRatio: number;
  readonly invalidCount: number;
  readonly totalCount: number;
  readonly failureStreak: number;
  readonly handshakeFailed: boolean;
}

/** Diagnostic details for a single quarantined skill entry. */
export interface SkillQuarantineDiagnostic {
  readonly sourceUuid: string;
  readonly skillId: string;
  readonly location: string;
  readonly errorCode: string;
  readonly errorClass: string;
  readonly message: string;
  readonly firstSeenUnixSecs: number;
  readonly lastSeenUnixSecs: number;
}

/** Runtime diagnostics emitted by the Rust skill subsystem. */
export interface SkillRuntimeDiagnostics {
  readonly sourceHealth: SourceHealthSnapshot;
  readonly quarantined: readonly SkillQuarantineDiagnostic[];
  readonly collectionFault?: unknown;
}

/** Structured skill identifier (source UUID + skill name). */
export interface SkillKey {
  readonly sourceUuid: string;
  readonly skillName: string;
}

/** A structured skill reference. */
export type SkillRef = SkillKey;

/**
 * A skill that a session's build asked for and left out: the skill and why.
 * These are the two members of the `skill_resolution_failed` event.
 */
export interface SkillResolutionFailure {
  readonly skillKey?: SkillKey;
  readonly reason?: SkillResolutionFailureReason;
}

/** Inline image content accepted by input-bearing APIs. */
export interface InlineImageBlock {
  readonly type: "image";
  readonly media_type: string;
  readonly source?: "inline";
  readonly data: string;
}

/** Blob-backed image content accepted by input-bearing APIs. */
export interface BlobImageBlock {
  readonly type: "image";
  readonly media_type: string;
  readonly source: "blob";
  readonly blob_id: string;
}

/** Inline video content accepted by input-bearing APIs. */
export interface InlineVideoBlock {
  readonly type: "video";
  readonly media_type: string;
  readonly duration_ms: number;
  readonly source?: "inline";
  readonly data: string;
}

/** URI-referenced video content accepted by input-bearing APIs. */
export interface UriVideoBlock {
  readonly type: "video";
  readonly media_type: string;
  readonly duration_ms: number;
  readonly source: "uri";
  readonly uri: string;
}

/** A content block in a multimodal prompt. */
export type ContentBlock =
  | { type: "text"; text: string }
  | InlineImageBlock
  | BlobImageBlock
  | InlineVideoBlock
  | UriVideoBlock;

/** Canonical content input accepted by input-bearing APIs. */
export type ContentInput = string | readonly ContentBlock[];

/**
 * Generated transcript content block. Unlike input-bearing `ContentBlock`,
 * history may contain structured or explicitly unknown blocks and may omit
 * provider bytes that are not part of the wire projection.
 */
export type SessionContentBlock = Generated.WireContentBlock;

/** Exact generated content projection used by session and tool-result history. */
export type SessionContentInput = Generated.WireContentInput;

/**
 * The dedupe key of one callback tool call, sent with a call that an
 * agent-loop round dispatched. A resumed run that dispatches the same call
 * again sends the same key, so a tool with effects that must not repeat
 * deduplicates on all four fields.
 */
export interface ToolCallDedupeKey {
  readonly run_id: string;
  readonly round: number;
  readonly call_id: string;
  readonly call_digest: string;
}

/**
 * The principal a callback call's requester names, as the runtime sends it:
 * its category (`"human"` for a person), its id, and its trust domain when it
 * is qualified (for a person signed in through an identity provider,
 * `"oidc-issuer:"` and the issuer).
 */
export interface RequesterPrincipal {
  readonly kind: string;
  readonly id: string;
  readonly trust_domain_id?: string;
}

/**
 * The original requester of the run a callback tool call serves. The runtime
 * sets it from the run's admitted inputs; tool arguments never do. `carried`
 * is true when the run's work reached its agent through another actor (a peer
 * hop or an approval): a tool that acts in a person's name serves only a
 * requester that is not carried.
 */
export interface ToolCallRequester {
  readonly principal: RequesterPrincipal;
  readonly carried: boolean;
}

/** Raw blob bytes fetched by blob id. */
export interface BlobPayload {
  readonly blobId: string;
  readonly mediaType: string;
  readonly dataBase64: string;
}

/** Ephemeral per-turn tool visibility overlay. */
export interface TurnToolOverlay {
  readonly allowedTools?: readonly string[];
  readonly blockedTools?: readonly string[];
  /**
   * Tool choice for this turn's model requests, in order: entry `k` applies
   * to the run's `k`-th provider call, and every call after the plan is
   * exhausted is `{ mode: "auto" }`. Run-local; never persisted.
   */
  readonly toolChoicePlan?: readonly Generated.ToolChoice[];
}

/** Result of an agent session creation or turn. */
export interface RunResult {
  readonly sessionId: string;
  readonly sessionRef?: string;
  readonly text: string;
  readonly turns: number;
  readonly toolCalls: number;
  /** Session-cumulative usage. Take the latest value; never sum across runs. */
  readonly usage: Usage;
  /** Usage of this run alone: the session total's change over the run. */
  readonly runUsage?: Usage;
  /** One row per provider request this run made, in order, each with its
   * `accounting` (tool-loop calls, extraction and compaction summaries). */
  readonly requestUsage?: readonly Usage[];
  /**
   * What the run did with the session's reasoning effort level: the level
   * requested and each distinct resolution sent. Absent when the session
   * has no level.
   */
  readonly reasoningEffort?: ReasoningEffortReport;
  readonly terminalCauseKind?: TurnTerminalCauseKind;
  readonly structuredOutput?: unknown;
  readonly extractionError?: ExtractionError;
  readonly schemaWarnings?: readonly SchemaWarning[];
  readonly skillDiagnostics?: SkillRuntimeDiagnostics;
  /**
   * The skills the session's build asked for and left out. The run went on
   * without them. Absent when nothing was reported; a server before 0.9.23
   * never reports on a call that does not stream.
   */
  readonly skillResolutionFailures?: readonly SkillResolutionFailure[];
}

export interface ExtractionError {
  readonly lastOutput: string;
  readonly attempts: number;
  readonly reason: string;
}

export type HelpExecutionMode = "explain_only" | "plan_execution";

export interface HelpOptions {
  readonly prompt?: string;
  readonly executionMode?: HelpExecutionMode;
  readonly model?: string;
  readonly provider?: string;
  readonly maxTokens?: number;
}

export interface HelpRequest extends HelpOptions {
  readonly question: string;
}

/** Session metadata shape used by `listSessions()` and `readSession()`. */
export interface SessionInfo {
  readonly sessionId: string;
  readonly sessionRef?: string;
  readonly createdAt: number;
  readonly updatedAt: number;
  readonly messageCount: number;
  readonly totalTokens?: number;
  readonly isActive: boolean;
  readonly model?: string;
  readonly provider?: string;
  readonly lastAssistantText?: string;
  readonly resolvedCapabilities?: ResolvedModelCapabilities;
  readonly labels: Readonly<Record<string, string>>;
}

export interface SessionToolResult {
  readonly toolUseId: string;
  readonly content: SessionContentInput;
  readonly isError: boolean;
  readonly settlementFailures?: readonly Generated.ToolDispatchSettlementFailure[];
}

/**
 * Ordered block inside a block-assistant transcript message.
 *
 * `blockType` carries the lane discriminator (`text`, `transcript`,
 * `reasoning`, `tool_use`, `server_tool_content`, `image`, ...). For
 * `transcript` blocks `source` records the originating lane (today
 * `"spoken"`); both `text` and `transcript` blocks expose their rendered
 * string in `text`.
 */
export interface SessionAssistantBlock {
  readonly blockType: string;
  readonly text?: string;
  readonly id?: string;
  readonly name?: string;
  readonly args?: unknown;
  readonly imageId?: string;
  readonly blobId?: string;
  readonly mediaType?: string;
  readonly width?: number;
  readonly height?: number;
  readonly revisedPrompt?: Record<string, unknown>;
  readonly meta?: Record<string, unknown>;
  /**
   * Generated lane provenance for `transcript` blocks. Undefined for
   * non-transcript block types; unknown provenance preserves its debug value.
   */
  readonly source?: Generated.WireTranscriptSource;
  readonly raw?: Record<string, unknown>;
}

/** Durable key and version carried by one system-prompt history row. */
export interface SystemPromptVersionIdentity {
  readonly key: string;
  readonly version: number;
}

export interface SessionMessage {
  readonly role: string;
  readonly createdAt: string;
  readonly kind?: string;
  readonly body?: string;
  readonly content?: SessionContentInput;
  readonly stopReason?: string;
  readonly interactionId?: string;
  readonly runId?: string;
  /**
   * Session-scoped occurrence id of a `block_assistant` row, equal to the
   * `assistantMessageId` its live events carried. Join live rows to history
   * by this id; it implies nothing about position. The row is committed
   * exactly because history carries the id; `turn_completed` is not the
   * commit. Restoring a transcript revision keeps the restored rows' ids,
   * and rows a live display-text drain committed have one. Absent on rows
   * committed before 0.8.45, on rows the realtime transcript materializer
   * committed (see `realtimeOrigin`), and on rows a rewrite or fork edit
   * replaced.
   */
  readonly assistantMessageId?: string;
  /**
   * Realtime provenance of a `block_assistant` row the realtime transcript
   * materializer committed, in the generated wire shape. Its
   * `provider_item_ids` are the provider item ids the live transport's
   * realtime observations carry, so a realtime row pairs with its live
   * rendering by provider item id. Absent on every other row.
   */
  readonly realtimeOrigin?: RealtimeMessageOrigin;
  readonly promptVersion?: SystemPromptVersionIdentity;
  readonly instructionActivation?: InstructionActivationIdentity;
  readonly blocks: readonly SessionAssistantBlock[];
  readonly results: readonly SessionToolResult[];
  readonly raw?: Record<string, unknown>;
}

export interface SessionHistory {
  readonly sessionId: string;
  readonly sessionRef?: string;
  readonly messageCount: number;
  readonly offset: number;
  readonly limit?: number;
  readonly hasMore: boolean;
  readonly messages: readonly SessionMessage[];
}

export interface SessionTranscriptRevision {
  readonly sessionId: string;
  readonly sessionRef?: string;
  readonly revision: string;
  readonly headRevision: string;
  readonly messageCount: number;
  readonly offset: number;
  readonly limit?: number;
  readonly hasMore: boolean;
  readonly messages: readonly SessionMessage[];
}

/** One transcript rewrite commit in a session's revision graph. */
export interface SessionTranscriptRevisionEntry {
  readonly revision: string;
  readonly parentRevision: string;
  readonly actor?: string;
  readonly reason: string;
  /** Commit timestamp as seconds since the Unix epoch. */
  readonly committedAt: number;
}

/** Ordered (oldest-first) transcript revision commit list for a session. */
export interface SessionTranscriptRevisionList {
  readonly headRevision: string;
  readonly entries: readonly SessionTranscriptRevisionEntry[];
}

/** Behavior for transcript edit requests when the source session has active work. */
export type TranscriptEditRunningBehavior = "reject";

/** Options shared by transcript mutation APIs. */
export interface TranscriptEditOptions {
  readonly runningBehavior?: TranscriptEditRunningBehavior;
}

/**
 * What a fork does with the instruction activations its child inherits.
 * `require_explicit_activation` (the default) and `refuse` refuse a
 * `session/fork_at` or `session/fork_replace` whose child would inherit
 * activations; `reactivate_inherited` re-activates them in the child.
 */
export type ForkInstructionPolicy =
  | "require_explicit_activation"
  | "reactivate_inherited"
  | "refuse";

/** Options specific to transcript fork APIs. */
export interface TranscriptForkOptions extends TranscriptEditOptions {
  readonly toolAccessPolicy?: WireToolAccessPolicy;
  readonly inheritedInstructions?: ForkInstructionPolicy;
}

/** Canonical message-shaped replacement payload for `session/fork_replace`. */
export interface TranscriptMessageReplacement {
  readonly type: "message";
  readonly message: TranscriptRewriteMessage;
}

/** Replace one content block in a user message. */
export interface TranscriptUserContentBlockReplacement {
  readonly type: "user_content_block";
  readonly blockIndex: number;
  readonly block: ContentBlock;
}

/** Replace one block in a block-assistant message. */
export interface TranscriptAssistantBlockReplacement {
  readonly type: "assistant_block";
  readonly blockIndex: number;
  readonly block: Generated.WireAssistantBlock;
}

/** Replace one content block inside one tool-result payload. */
export interface TranscriptToolResultContentBlockReplacement {
  readonly type: "tool_result_content_block";
  readonly resultIndex: number;
  readonly blockIndex: number;
  readonly block: ContentBlock;
}

/** Typed transcript replacement used to create an edited session fork. */
export type TranscriptReplacement =
  | TranscriptMessageReplacement
  | TranscriptUserContentBlockReplacement
  | TranscriptAssistantBlockReplacement
  | TranscriptToolResultContentBlockReplacement;

/** Concrete transcript selection for same-session rewrite. */
export interface TranscriptMessageRangeSelection {
  readonly type: "message_range";
  readonly start: number;
  readonly end: number;
}

export type TranscriptRewriteSelection = TranscriptMessageRangeSelection;

/** Machine-readable reason for a same-session transcript rewrite. */
export interface TranscriptRewriteReason {
  readonly kind: string;
  readonly note?: string;
}

/** Generated wire message accepted by same-session rewrite APIs. */
export type TranscriptRewriteMessage = Generated.TranscriptRewriteMessage;

export type TranscriptRewriteInputMessage = TranscriptRewriteMessage | SessionMessage;

/** Options for same-session transcript rewrite APIs. */
export interface TranscriptRewriteOptions extends TranscriptEditOptions {
  readonly actor?: string;
  readonly expectedParentRevision?: string;
}

/** Result of committing a same-session transcript rewrite. */
export interface SessionTranscriptRewriteResult {
  readonly sessionId: string;
  readonly parentRevision: string;
  readonly revision: string;
  readonly messageCount: number;
  readonly commit: Record<string, unknown>;
}

/** Options for explicitly replacing one durable system-prompt key. */
export interface SystemPromptUpdateOptions {
  readonly expectedVersion?: number;
  readonly targetMessageIndex?: number;
  readonly actor?: string;
  readonly expectedParentRevision?: string;
}

/** Result of explicitly replacing one durable system-prompt key. */
export interface SystemPromptUpdateResult {
  readonly sessionId: string;
  readonly key: string;
  readonly version: number;
  readonly messageIndex: number;
  readonly status: "applied" | "duplicate";
  readonly transcriptRevision: string;
  readonly commit?: Record<string, unknown>;
}

/** Immutable application-owned instruction revision reference. */
export interface InstructionRevisionRef {
  readonly namespace: string;
  readonly key: string;
  readonly revisionId: string;
  readonly contentSha256: string;
}

/** Closed CAS expectation for one instruction key. */
export type InstructionActivationExpectation =
  | { readonly kind: "absent" }
  | { readonly kind: "effective"; readonly activationId: string };

/** One immutable instruction revision transition. */
export interface InstructionActivationRequest {
  readonly revision: InstructionRevisionRef;
  readonly activationId: string;
  readonly expectation: InstructionActivationExpectation;
  readonly supersedes?: string;
  readonly body: string;
}

/** Typed identity sealed onto a chronological System row. */
export interface InstructionActivationIdentity {
  readonly activationId: string;
  readonly revision: InstructionRevisionRef;
  readonly supersedes?: string;
  readonly originSessionId: string;
  readonly renderVersion: number;
}

/** Authoritative durable activation record. */
export interface InstructionActivationRecord {
  readonly sessionId: string;
  readonly identity: InstructionActivationIdentity;
  readonly activationOrdinal: number;
  readonly projectionWitness: InstructionActivationProjectionWitness;
}

/** Current transcript projection containing an activation row. */
export interface InstructionActivationProjectionWitness {
  readonly messageIndex: number;
  readonly transcriptRevision: string;
}

/** Canonical per-key state derived by Meerkat from the ordered transcript. */
export interface InstructionActivationKeyState {
  readonly sessionId: string;
  readonly namespace: string;
  readonly key: string;
  readonly effectiveOriginLocal?: InstructionActivationRecord;
  readonly chronologicalHead?: InstructionActivationRecord;
  readonly requiresExplicitChildActivation: boolean;
  readonly nextExpectation: InstructionActivationExpectation;
  readonly nextSupersedes?: string;
}

export type InstructionActivationDisposition =
  | "applied"
  | "duplicate";

/** Receipt for one safe-boundary activation command. */
export interface InstructionActivationReceipt {
  readonly record: InstructionActivationRecord;
  readonly disposition: InstructionActivationDisposition;
}

/** Bounded page of activation records in transcript order. */
export interface InstructionActivationReadPage {
  readonly sessionId: string;
  readonly records: readonly InstructionActivationRecord[];
  readonly keyState?: InstructionActivationKeyState;
  readonly nextOffset?: number;
}

/** Filters for durable activation record reads. */
export interface InstructionActivationReadOptions {
  readonly namespace?: string;
  readonly key?: string;
  readonly offset?: number;
  readonly limit?: number;
}

/** Provider identity carried by authored fork-cache evidence. */
export type ForkCacheProvider = Provider;

/** Exact lowered request encoding that authored a cache breakpoint. */
export type ForkCacheLoweredRequestEncoding =
  | "anthropic_messages_json"
  | "open_ai_responses_json"
  | "open_ai_chat_completions_json"
  | "gemini_generate_content_json";

/** Provider cache lifetime selected for an authored breakpoint. */
export type ForkCacheTtl =
  | "five_minutes"
  | "one_hour"
  | "thirty_minutes"
  | "twenty_four_hours"
  | "provider_default"
  | "twelve_hours";

/**
 * A cache lifetime this SDK does not know, as the server sent it: the
 * evidence vocabulary grows with provider cache lifetimes, and an unknown
 * value is surfaced, not refused.
 */
export interface ForkCacheTtlUnknown {
  readonly unknown: string;
}

/** Why a durable fork could not inherit provider cache state. */
export type ForkCacheInheritanceUnavailableReason =
  | "no_authored_breakpoint_at_boundary"
  | "provider_model_mismatch"
  | "target_identity_unresolved"
  | "target_lowering_unavailable"
  | "rendered_prefix_projection_unavailable"
  | "authored_evidence_invalid";

/** Canonical transcript boundary at which a provider authored a breakpoint. */
export interface ForkCacheBreakpointBoundary {
  readonly kind: "system_profile_prefix" | "transcript_after";
  readonly messageCount: number;
}

/** Provenance of the fully lowered provider request body. */
export interface ForkCacheLoweredRequestProvenance {
  readonly provider: ForkCacheProvider;
  readonly encoding: ForkCacheLoweredRequestEncoding;
  readonly bodySha256: readonly number[];
}

/** Provider-authored evidence for one cache-compatible transcript boundary. */
export interface ForkAuthoredCacheBreakpoint {
  readonly provider: ForkCacheProvider;
  readonly model: string;
  readonly boundary: ForkCacheBreakpointBoundary;
  readonly canonicalPrefixSha256: string;
  readonly canonicalPrefixBytes: number;
  readonly renderedPrefixSha256: string;
  readonly renderedPrefixBytes: number;
  readonly loweredRequestProvenance: ForkCacheLoweredRequestProvenance;
  readonly ttl: ForkCacheTtl | ForkCacheTtlUnknown;
}

/** Verified provider-cache-compatible durable transcript fork point. */
export interface ForkPoint {
  readonly messageCount: number;
  readonly authoredCacheBreakpoint: ForkAuthoredCacheBreakpoint;
}

/** A fork inherited cache evidence at an actually authored breakpoint. */
export interface ForkCacheInheritanceAvailable {
  readonly status: "available";
  readonly forkPoint: ForkPoint;
}

/** A valid durable fork could not inherit provider cache evidence. */
export interface ForkCacheInheritanceUnavailable {
  readonly status: "unavailable";
  readonly messageCount: number;
  readonly reason: ForkCacheInheritanceUnavailableReason;
}

/** Exact provider cache inheritance disposition for a durable fork. */
export type ForkCacheInheritance =
  | ForkCacheInheritanceAvailable
  | ForkCacheInheritanceUnavailable;

/** Result of creating a forked transcript branch. */
export interface SessionForkResult {
  readonly sourceSessionId: string;
  readonly sessionId: string;
  readonly sessionRef?: string;
  readonly messageCount: number;
  readonly cacheInheritance: ForkCacheInheritance;
  /**
   * Instruction re-activation rows the fork appended after the copied
   * prefix; `messageCount` counts them.
   */
  readonly reactivatedInstructionCount: number;
}

/** Session listing filters for `session/list`. */
export interface SessionListOptions {
  readonly labels?: Readonly<Record<string, string>>;
  readonly limit?: number;
  readonly offset?: number;
}

/** Shared source/idempotency options used by runtime context/event APIs. */
export interface SessionIngressOptions {
  readonly source?: string;
  readonly idempotencyKey?: string;
}

/** Per-turn options for normal turns and deferred first turns. */
export interface TurnOptions {
  /**
   * Host-attached injected context for this turn. Each entry materializes as
   * a separate typed injected-context user-channel message immediately
   * before the turn's user message, in order. Injected context is excluded
   * from semantic-memory indexing.
   */
  readonly injectedContext?: readonly ContentInput[];
  /** Request-only host facts for this logical turn. */
  readonly transientTurnContext?: string;
  readonly skillRefs?: SkillRef[];
  readonly turnToolOverlay?: TurnToolOverlay;
  readonly additionalInstructions?: string[];
  readonly keepAlive?: boolean;
  readonly model?: string;
  readonly provider?: string;
  /** Exact configured local-server route for a self-hosted model. */
  readonly selfHostedServerId?: string;
  readonly maxTokens?: number;
  readonly systemPrompt?: string;
  readonly outputSchema?: Record<string, unknown>;
  readonly structuredOutputRetries?: number;
  readonly providerParams?: Record<string, unknown>;
  /**
   * The session's provider-neutral reasoning effort level from this turn
   * on: a level sets it, `{ action: "clear" }` removes it, and leaving the
   * option out keeps it. It is its own setting: a turn that replaces
   * `providerParams` keeps the level. Sent only to a server whose contract
   * carries the option (`REASONING_EFFORT_MIN_CONTRACT` in `client.ts`).
   */
  readonly reasoningEffort?: ReasoningEffortTurnOverride;
  /**
   * Switch the session's credential binding from this turn on; omit it to
   * keep the current one. See {@link TurnAuthBindingOverride}.
   */
  readonly authBinding?: TurnAuthBindingOverride;
}

/**
 * Per-turn auth-binding override, the `turn/start` wire's Set/Clear
 * tri-state: a binding ref (or `{ action: "set", value }`) switches the
 * session to that binding, `{ action: "clear" }` drops the session's binding.
 */
export type TurnAuthBindingOverride =
  | WireAuthBindingRef
  | { readonly action: "set"; readonly value: WireAuthBindingRef }
  | { readonly action: "clear" };

export type EventSourceIdentity =
  | { readonly type: "session"; readonly sessionId: string }
  | { readonly type: "runtime"; readonly runtimeId: string }
  | { readonly type: "interaction"; readonly interactionId: string }
  | { readonly type: "callback" }
  | { readonly type: "external"; readonly sourceId: string };

export interface EventEnvelope<T = unknown> {
  readonly timestamp_ms: number;
  readonly source: EventSourceIdentity;
  readonly seq: number;
  readonly event_id: string;
  readonly payload: T;
  readonly mob_id?: string;
}

export interface AttributedEvent {
  readonly source: string;
  readonly sourceFenceToken?: number;
  readonly role: string;
  readonly envelope: EventEnvelope;
}

/** Public mob definition input for host-side `mob/create`. */
export type MobToolConfig = MobToolConfigInput;

export interface MobProfile {
  readonly model: string;
  readonly provider?: Provider;
  readonly self_hosted_server_id?: string;
  readonly image_generation_provider?: Provider;
  readonly auto_compact_threshold?: number;
  readonly resume_overrides?: readonly WireMobResumeOverrideField[];
  readonly skills?: readonly string[];
  readonly tools?: MobToolConfig;
  readonly peer_description?: string;
  readonly external_addressable?: boolean;
  readonly backend?: WireMobBackendKind;
  readonly runtime_mode?: WireMobRuntimeMode;
  readonly max_inline_peer_notifications?: number;
  readonly output_schema?: OutputSchema;
  readonly provider_params?: WireProviderParamsOverride;
}

export type MobProfileBinding = MobProfile | { readonly realm_profile: string };

export interface MobDefinition {
  readonly id: string;
  readonly orchestrator?: MobOrchestratorInput;
  readonly profiles: Readonly<Record<string, MobProfileBinding>>;
  readonly models?: Readonly<Record<string, CustomModelConfig>>;
  readonly image_generation_provider?: Provider;
  readonly wiring?: MobWiringRulesInput;
  readonly flows?: Readonly<Record<string, MobFlowSpecInput>>;
  readonly skills?: Readonly<Record<string, MobSkillSourceInput>>;
  readonly backend?: MobBackendConfigInput;
  readonly topology?: MobTopologySpecInput;
  readonly supervisor?: MobSupervisorSpecInput;
  readonly limits?: MobLimitsSpecInput;
  readonly spawn_policy?: MobSpawnPolicyInput;
  readonly event_router?: MobEventRouterConfigInput;
}

export interface SpawnManySpec {
  readonly profile: string;
  readonly agentIdentity: string;
  readonly initialMessage?: WireContentInput;
  readonly runtimeMode?: WireMobRuntimeMode;
  readonly backend?: WireMobBackendKind;
  readonly labels?: Record<string, string>;
  readonly context?: unknown;
  readonly additionalInstructions?: string[];
  /** Bound host peer ID for placed execution; omit for the controlling host. */
  readonly placement?: WireHostRef;
  readonly authBinding?: WireAuthBindingRef;
  readonly modelOverride?: string;
  /**
   * Whether the phases of the member's kickoff are told to its wired peers:
   * `"wired_peers"` (what a spec that omits it does, as before) or `"off"`.
   * With `"off"` no peer is sent a kickoff notice; the first message is
   * still recorded with the membership and run once, and the member's own
   * status holds the kickoff's phase. A server older than this member
   * refuses a request that states it.
   */
  readonly kickoffNotices?: WireMobKickoffNotices;
}

export interface SpawnSpec extends SpawnManySpec {
  readonly binding?: WireRuntimeBinding;
  readonly shellEnv?: Readonly<Record<string, string>>;
  readonly autoWireParent?: boolean;
  readonly launchMode?: WireMemberLaunchMode;
  readonly toolAccessPolicy?: WireToolAccessPolicy;
  readonly inheritedToolFilter?: WireToolFilter;
  readonly overrideProfile?: WireMobProfile;
}

export interface MobSpawnResult {
  readonly mobId: string;
  readonly agentIdentity: string;
  readonly memberRef: MobMemberRef;
}

export interface MobWireMembersBatchEdge {
  readonly a: string;
  readonly b: string;
}

export type MobWireMembersBatchEdgeInput =
  | MobWireMembersBatchEdge
  | readonly [string, string];

export interface MobWireMembersBatchResult {
  readonly requested: number;
  readonly wired: readonly MobWireMembersBatchEdge[];
  readonly alreadyWired: readonly MobWireMembersBatchEdge[];
}

export interface MobMember {
  readonly agentIdentity: string;
  readonly memberRef: MobMemberRef;
  readonly profile: string;
  readonly peerId?: string;
  readonly externalPeerSpecs?: Readonly<Record<string, Record<string, unknown>>>;
  readonly runtimeMode?: string;
  readonly wiredTo?: readonly string[];
  readonly labels?: Record<string, string>;
  readonly status?: string;
  readonly error?: string;
  readonly isFinal?: boolean;
}

/** Closed control-plane scope vocabulary, derived from the wire contract. */
export type MobControlScope = Generated.WireControlScope;

/**
 * One raw control-scope grant record. The SDK intentionally preserves the
 * generated snake_case wire shape, including `expires_at_ms`; expired rows
 * appear verbatim and the server evaluates expiry at the enforcement seam.
 */
export type MobGrantRecord = Generated.WireGrantRecord;

export interface MobSummary {
  readonly mobId: string;
  /** The last machine phase the mob's actor published. */
  readonly status: string;
  /**
   * Present means the mob's actor has stopped; `status` is the last machine
   * phase. Why the actor stopped, typed.
   */
  readonly failure?: MobLifecycleFailure;
}

/**
 * Why a listed mob's actor has stopped: the fields a failed
 * `mob/spawn_many` row carries.
 */
export interface MobLifecycleFailure {
  /** The mob failure cause, as the mob's machine classifies it. */
  readonly cause: string;
  readonly message: string;
  /** Stable classification supplied by the canonical failure owner. */
  readonly code?: string;
  readonly structuredData?: unknown;
}

/**
 * A persisted mob whose store did not restore, kept quarantined: one
 * `mob/list` `quarantined` row. Its store is kept exactly as found and no
 * actor runs for it; every call that addresses its id fails with the
 * `mob_quarantined` refusal (read it with `mobQuarantined`).
 */
export interface QuarantinedMobSummary {
  readonly mobId: string;
  /**
   * Why it is quarantined (the wire `class`): `store_unavailable` (a store
   * could not serve now; the next call that addresses the mob re-attempts
   * its restore), `store_unreadable` or `resume_refused` (repair the store,
   * then `mobRestoreRetry`). A class this SDK does not know is kept as sent.
   */
  readonly quarantineClass: string;
  /** Whether a later attempt may restore it with no repair. */
  readonly retryable: boolean;
  /** A re-attempt of its restore is in flight. */
  readonly retrying: boolean;
  /** Re-attempts of its restore that ended since the server quarantined it. */
  readonly attempts: number;
  /** The refusal a lookup of the mob answers. */
  readonly message: string;
  /** The code a lookup of the mob answers. */
  readonly code?: string;
  /** The structured data a lookup of the mob answers. */
  readonly structuredData?: unknown;
}

export interface MobStatus {
  readonly mobId: string;
  readonly status: string;
}

export type MobLifecycleAction = "stop" | "resume" | "complete" | "destroy" | "reset";

/**
 * Server-resolved opaque handle for a mob member. Treat as an opaque token:
 * app code never constructs or inspects these — they come back from
 * `mob/ensure_member`, `mob/spawn_helper`, `mob/fork_helper`, and member
 * list surfaces, and are passed back on work-lane and member-targeted
 * calls.
 */
export type MobMemberRef = string;

export interface MobFlowStatus {
  readonly run?: Record<string, unknown> | null;
  readonly execution_binding?: Generated.WireWorkGraphFlowExecutionBinding | null;
}

export interface MobRunResult {
  readonly run?: Record<string, unknown> | null;
}

type MobTurnStartWireOptions = Omit<
  MobTurnStartParams,
  "mob_id" | "agent_identity" | "prompt"
>;

export interface MobTurnStartOptions {
  readonly skillRefs?: SkillRef[];
  readonly turnToolOverlay?: TurnToolOverlay;
  readonly additionalInstructions?: MobTurnStartWireOptions["additional_instructions"];
  /**
   * Host-attached ambient context delivered as separate typed transcript
   * messages immediately before the turn's user message (excluded from
   * semantic-memory indexing).
   */
  readonly injectedContext?: ContentInput[];
  /** Request-only host facts for this logical turn. */
  readonly transientTurnContext?: string;
  readonly keepAlive?: MobTurnStartWireOptions["keep_alive"];
  readonly model?: MobTurnStartWireOptions["model"];
  readonly provider?: MobTurnStartWireOptions["provider"];
  /** Exact configured local-server route for a self-hosted model. */
  readonly selfHostedServerId?: MobTurnStartWireOptions["self_hosted_server_id"];
  readonly maxTokens?: MobTurnStartWireOptions["max_tokens"];
  readonly systemPrompt?: MobTurnStartWireOptions["system_prompt"];
  readonly outputSchema?: MobTurnStartWireOptions["output_schema"];
  readonly structuredOutputRetries?: MobTurnStartWireOptions["structured_output_retries"];
  /**
   * Provider-params override for this turn, carried exactly as the wire's
   * canonical Inherit/Set/Clear tri-state: pass `{ action: "set", value }`
   * (or an untagged value, which the server admits as Set),
   * `{ action: "clear" }`, or omit the option to inherit.
   */
  readonly providerParams?: Record<string, unknown>;
  /**
   * The member session's provider-neutral reasoning effort level from this
   * turn on: a level sets it, `{ action: "clear" }` removes it, and leaving
   * the option out keeps it. Sent only to a server whose contract carries
   * the option (`REASONING_EFFORT_MIN_CONTRACT` in `client.ts`).
   */
  readonly reasoningEffort?: ReasoningEffortTurnOverride;
  /**
   * Auth-binding override for this turn, carried exactly as the wire's
   * canonical Inherit/Set/Clear tri-state: pass `{ action: "set", value }`
   * (or an untagged binding ref, which the server admits as Set),
   * `{ action: "clear" }`, or omit the option to inherit.
   */
  readonly authBinding?: TurnAuthBindingOverride;
}

export interface MobEventsOptions {
  readonly afterCursor?: number;
  readonly limit?: number;
}

export interface MobEventsResult {
  readonly events: readonly unknown[];
}

export interface MobStoredProfile {
  readonly name: string;
  readonly profile: MobProfile;
  readonly revision: number;
  readonly createdAt: string;
  readonly updatedAt: string;
}

export interface MobProfileLookupResult {
  readonly notFound: boolean;
  readonly name: string;
  readonly profile?: MobProfile;
  readonly revision?: number;
  readonly createdAt?: string;
  readonly updatedAt?: string;
}

export interface MobProfileDeleteResult {
  readonly name: string;
  readonly deletedRevision: number;
}

export interface Capability {
  readonly id: string;
  readonly description: string;
  readonly status: string;
}

// K20: the config envelope is the generated wire contract — the SDK no
// longer owns a camelCase projection of it.
export type { ConfigEnvelope, ConfigWriteResult } from "./generated/types.js";

/** The `comms/send` receipt exactly as the server returns it (snake_case). */
export type CommsSendReceipt = Generated.CommsSendResult;

// ---------------------------------------------------------------------------
// comms/send typed command surface.
//
// Mirrors the Rust `CommsCommandRequest` enum (`crates/meerkat-core/src/comms.rs`).
// Invalid discriminator values are rejected at the server's typed-serde
// boundary — these aliases document the closed-world shape for callers.
// ---------------------------------------------------------------------------

export type CommsHandlingMode = "queue" | "steer";
export type CommsInputSource = "tcp" | "uds" | "stdin" | "webhook" | "rpc";
export type CommsInputStreamMode = "none" | "reserve_interaction";
export type CommsResponseStatus = "accepted" | "completed" | "failed";

export interface CommsInputCommand {
  kind: "input";
  body: string;
  blocks?: readonly ContentBlock[];
  source?: CommsInputSource;
  stream?: CommsInputStreamMode;
  handling_mode?: CommsHandlingMode;
  allow_self_session?: boolean;
}

export interface CommsPeerMessageCommand {
  kind: "peer_message";
  to: string;
  body: string;
  blocks?: readonly ContentBlock[];
  handling_mode?: CommsHandlingMode;
}

export interface CommsPeerLifecycleCommand {
  kind: "peer_lifecycle";
  to: string;
  lifecycle_kind: Generated.CommsSendParamsPeerLifecycle["lifecycle_kind"];
  params: Generated.CommsPeerLifecycleParams;
}

// The supervisor bridge is a generated wire contract. The package-root
// surface derives every field from that authority so schema evolution cannot
// drift behind a hand-authored shadow union. Deep readonly preserves the
// SDK's intentional input ergonomics; the only semantic adapter is content,
// where the public SDK's richer `ContentInput` is the supported caller shape.
type DeepReadonly<T> = T extends (...args: never[]) => unknown
  ? T
  : T extends readonly (infer Item)[]
    ? readonly DeepReadonly<Item>[]
    : T extends object
      ? { readonly [Key in keyof T]: DeepReadonly<T[Key]> }
      : T;

type PublicBridgeDelivery<T> = Omit<
  DeepReadonly<T>,
  "content" | "injected_context"
> & {
  readonly content: ContentInput;
  readonly injected_context?: readonly ContentInput[];
};

type PublicBridgeCommandVariant<T> =
  T extends Generated.BridgeCommandDeliverMemberInput
    ? PublicBridgeDelivery<T>
    : DeepReadonly<T>;

type GeneratedBridgeCommandVariant<
  Command extends Generated.BridgeCommand["command"],
> = Extract<Generated.BridgeCommand, { command: Command }>;

export type BridgeBootstrapToken = Generated.BridgeBootstrapToken;
export type BridgeCommand = PublicBridgeCommandVariant<Generated.BridgeCommand>;
export type BridgeCommandBindMember = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"bind_member">
>;
export type BridgeCommandAuthorizeSupervisor = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"authorize_supervisor">
>;
export type BridgeCommandRevokeSupervisor = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"revoke_supervisor">
>;
export type BridgeCommandDeliverMemberInput = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"deliver_member_input">
>;
export type BridgeCommandObserveMember = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"observe_member">
>;
export type BridgeCommandInterruptMember = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"interrupt_member">
>;
export type BridgeCommandHardCancelMember = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"hard_cancel_member">
>;
export type BridgeCommandCancelTrackedMemberInput = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"cancel_tracked_member_input">
>;
export type BridgeCommandRetireMember = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"retire_member">
>;
export type BridgeCommandDestroyMember = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"destroy_member">
>;
export type BridgeCommandWireMember = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"wire_member">
>;
export type BridgeCommandUnwireMember = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"unwire_member">
>;
export type BridgeCommandDeclareMemberOutboundTaint = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"declare_member_outbound_taint">
>;
export type BridgeCommandReadMemberHistory = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"read_member_history">
>;
export type BridgeCommandPollMemberEvents = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"poll_member_events">
>;
export type BridgeCommandOpenMemberLiveChannel = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"open_member_live_channel">
>;
export type BridgeCommandCloseMemberLiveChannel = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"close_member_live_channel">
>;
export type BridgeCommandMemberLiveChannelStatus = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"member_live_channel_status">
>;
export type BridgeCommandControlMemberLiveChannel = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"control_member_live_channel">
>;
export type BridgeCommandBindHost = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"bind_host">
>;
export type BridgeCommandRebindHost = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"rebind_host">
>;
export type BridgeCommandRevokeHost = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"revoke_host">
>;
export type BridgeCommandMaterializeMember = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"materialize_member">
>;
export type BridgeCommandReleaseMember = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"release_member">
>;
export type BridgeCommandInstallPeerTrust = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"install_peer_trust">
>;
export type BridgeCommandRemovePeerTrust = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"remove_peer_trust">
>;
export type BridgeCommandHostStatus = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"host_status">
>;
export type BridgeCommandMemberOperatorRequest = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"member_operator_request">
>;
export type BridgeCommandObserveSupervisorRotation = PublicBridgeCommandVariant<
  GeneratedBridgeCommandVariant<"observe_supervisor_rotation">
>;

export type BridgeDeliveryPayload = PublicBridgeDelivery<Generated.BridgeDeliveryPayload>;
export type BridgeDeliveryRejectionCause = DeepReadonly<
  Generated.BridgeDeliveryRejectionCause
>;
export type BridgeDeliveryRejectionCauseStaleMemberIncarnation = DeepReadonly<
  Generated.BridgeDeliveryRejectionCauseStaleMemberIncarnation
>;
export type BridgeDeliveryRejectionCauseStaleMemberResidency = DeepReadonly<
  Generated.BridgeDeliveryRejectionCauseStaleMemberResidency
>;
export type BridgeEventCursor = DeepReadonly<Generated.BridgeEventCursor>;
export type BridgeEventCursorAt = DeepReadonly<Generated.BridgeEventCursorAt>;
export type BridgeEventCursorTail = DeepReadonly<Generated.BridgeEventCursorTail>;
export type BridgeMemberIncarnation = DeepReadonly<Generated.BridgeMemberIncarnation>;
export type BridgeMobPeerOverlayHandoff = DeepReadonly<
  Generated.BridgeMobPeerOverlayHandoff
>;
export type BridgeOutboundTaintTarget = DeepReadonly<Generated.BridgeOutboundTaintTarget>;
export type BridgePeerSpec = DeepReadonly<Generated.BridgePeerSpec>;
export type BridgePeerWiringPayload = DeepReadonly<Generated.BridgePeerWiringPayload>;
export type BridgeProtocolVersion = Generated.BridgeProtocolVersion;
export type BridgeHostCapabilityRequirements = DeepReadonly<
  Generated.BridgeHostCapabilityRequirements
>;
export type BridgeTrackedInputCancelOutcome = DeepReadonly<
  Generated.BridgeTrackedInputCancelOutcome
>;
export type BridgeTurnDirective = DeepReadonly<Generated.BridgeTurnDirective>;
export type BridgeTurnOutcomeAck = DeepReadonly<Generated.BridgeTurnOutcomeAck>;
export type BridgeTurnOutcomeRecord = DeepReadonly<Generated.BridgeTurnOutcomeRecord>;
export type WireFlowFailureDetail = DeepReadonly<Generated.WireFlowFailureDetail>;
export type WireFlowTurnOutcome = DeepReadonly<Generated.WireFlowTurnOutcome>;
export type WireControlScope = Generated.WireControlScope;
export type WireGrantRecord = DeepReadonly<Generated.WireGrantRecord>;
export type MobGrantScopesParams = DeepReadonly<Generated.MobGrantScopesParams>;
export type MobGrantScopesResult = DeepReadonly<Generated.MobGrantScopesResult>;
export type MobRevokeScopesParams = DeepReadonly<Generated.MobRevokeScopesParams>;
export type MobRevokeScopesResult = DeepReadonly<Generated.MobRevokeScopesResult>;
export type MobGrantsResult = DeepReadonly<Generated.MobGrantsResult>;
export type MobHardCancelParams = DeepReadonly<Generated.MobHardCancelParams>;
export type MobHardCancelResult = DeepReadonly<Generated.MobHardCancelResult>;
export type MobStopMemberRunResult = DeepReadonly<Generated.MobStopMemberRunResult>;
export type StopRunResult = DeepReadonly<Generated.StopRunResult>;
export type CompactSessionResult = DeepReadonly<Generated.CompactSessionResult>;
export type MobCompactMemberResult = DeepReadonly<Generated.MobCompactMemberResult>;
export type MobMemberInboxResult = DeepReadonly<Generated.MobMemberInboxResult>;
export type WireMemberInboxSender = DeepReadonly<Generated.WireMemberInboxSender>;
export type WireMemberInboxQueuedRow = DeepReadonly<Generated.WireMemberInboxQueuedRow>;
export type WireMemberInboxInputRow = DeepReadonly<Generated.WireMemberInboxInputRow>;
export type WireMemberInboxDeliveredRow = DeepReadonly<Generated.WireMemberInboxDeliveredRow>;
export type WireMemberInboxSenderCounts = DeepReadonly<Generated.WireMemberInboxSenderCounts>;
export type WireMemberInboxQueuedPart = DeepReadonly<Generated.WireMemberInboxQueuedPart>;
export type WireMemberInboxInputsPart = DeepReadonly<Generated.WireMemberInboxInputsPart>;
export type WireMemberInboxDeliveredPart = DeepReadonly<Generated.WireMemberInboxDeliveredPart>;
export type WireMemberInboxCountPart = DeepReadonly<Generated.WireMemberInboxCountPart>;
export type MobReportingMember = DeepReadonly<Generated.MobReportingMember>;
export type MobRetireMemberResult = DeepReadonly<Generated.MobRetireMemberResult>;
export type MobReleaseMemberResult = DeepReadonly<Generated.MobReleaseMemberResult>;
export type MobReleaseOutcome = Generated.MobReleaseOutcome;
export type MobKeepNotRecorded = DeepReadonly<Generated.MobKeepNotRecorded>;
export type MobKeepNotRecordedReason = Generated.MobKeepNotRecordedReason;
export type WireCompactionRequestOutcome = Generated.WireCompactionRequestOutcome;
export type RecallInputResult = DeepReadonly<Generated.RecallInputResult>;
export type WireQueuedInputRecall = DeepReadonly<Generated.WireQueuedInputRecall>;
export type WireNoActionRecord = DeepReadonly<Generated.WireNoActionRecord>;
export type WireRunStopReceipt = DeepReadonly<Generated.WireRunStopReceipt>;
export type WireRunStopContributor = DeepReadonly<Generated.WireRunStopContributor>;
export type LiveOpenTransport = Generated.LiveOpenTransport;
export type OperationId = Generated.OperationId;
export type RunId = Generated.RunId;

export interface CommsChecksumTokenPeerRequestCommand {
  kind: "peer_request";
  to: string;
  intent: "checksum_token";
  params: WireCommsChecksumTokenParams;
  blocks?: readonly ContentBlock[];
  handling_mode?: CommsHandlingMode;
  stream?: CommsInputStreamMode;
}

export interface CommsSupervisorBridgePeerRequestCommand {
  kind: "peer_request";
  to: string;
  intent: "supervisor.bridge";
  params: BridgeCommand;
  blocks?: readonly ContentBlock[];
  handling_mode?: CommsHandlingMode;
  stream?: CommsInputStreamMode;
}

export type CommsPeerRequestCommand =
  | CommsChecksumTokenPeerRequestCommand
  | CommsSupervisorBridgePeerRequestCommand;

export interface CommsPeerResponseCommand {
  kind: "peer_response";
  to: string;
  in_reply_to: string;
  status: CommsResponseStatus;
  result?: Generated.CommsPeerResponseResult;
  handling_mode?: CommsHandlingMode;
}

/** Typed comms/send command — serde-tagged on `kind`. */
export type CommsCommand =
  | CommsInputCommand
  | CommsPeerMessageCommand
  | CommsPeerLifecycleCommand
  | CommsPeerRequestCommand
  | CommsPeerResponseCommand;

export type ModelTier = "recommended" | "supported";

export interface ResolvedModelCapabilities {
  readonly vision: boolean;
  readonly imageInput: boolean;
  readonly imageToolResults: boolean;
  readonly inlineVideo: boolean;
  readonly realtime: boolean;
  readonly webSearch: boolean;
  readonly imageGeneration: boolean;
}

export interface ModelProfile {
  readonly modelFamily: string;
  readonly vision: boolean;
  readonly imageInput: boolean;
  readonly imageToolResults: boolean;
  readonly supportsTemperature: boolean;
  readonly supportsThinking: boolean;
  readonly supportsReasoning: boolean;
  readonly inlineVideo: boolean;
  readonly realtime: boolean;
  readonly webSearch: boolean;
  readonly imageGeneration: boolean;
  readonly paramsSchema: unknown;
  /**
   * The levels the provider-neutral `reasoningEffort` option accepts for the
   * model on its provider's own API, lowest first; empty when the model
   * takes no level there. Absent when no source states them (a self-hosted
   * model, a model with no catalog row). A route that answers for itself (a
   * GitHub Copilot account's model list) can accept other levels: a refused
   * request names that route's own.
   */
  readonly reasoningEffortLevels?: readonly string[];
}

export interface CatalogModel {
  readonly id: string;
  readonly displayName: string;
  readonly tier: ModelTier;
  readonly contextWindow?: number;
  readonly maxOutputTokens?: number;
  readonly serverId?: string;
  readonly profile?: ModelProfile;
}

export interface ProviderModelCatalog {
  readonly provider: string;
  readonly defaultModelId: string;
  readonly models: readonly CatalogModel[];
}

export interface ContractVersion {
  readonly major: number;
  readonly minor: number;
  readonly patch: number;
}

export interface ModelsCatalog {
  readonly contractVersion: ContractVersion;
  readonly providers: readonly ProviderModelCatalog[];
}

export interface Schedule {
  readonly scheduleId: string;
  readonly phase: "active" | "paused" | "deleted";
  readonly revision: number;
  readonly name?: string;
  readonly description?: string;
  readonly trigger: Record<string, unknown>;
  readonly target: Record<string, unknown>;
  readonly misfirePolicy: Record<string, unknown>;
  readonly overlapPolicy: "allow_concurrent" | "skip_if_running";
  readonly missingTargetPolicy: "skip" | "mark_misfired";
  readonly planningHorizonDays: number;
  readonly planningHorizonOccurrences: number;
  readonly nextOccurrenceOrdinal: number;
  readonly planningCursorUtc?: string;
  readonly createdAtUtc: string;
  readonly updatedAtUtc: string;
  readonly deletedAtUtc?: string;
  readonly labels: Readonly<Record<string, string>>;
  readonly supersededAckIds: readonly string[];
  /** The expiry the schedule carries, for a schedule that has one. */
  readonly expiresAtUtc?: string;
  /**
   * Why the schedule has ended and when, and the schedule that takes its
   * place where it names one. A read answers it (get, list).
   */
  readonly ended?: {
    readonly reason: string;
    readonly atUtc: string;
    readonly successor?: string;
  };
  /**
   * Which overdue occurrences fire; present for a schedule that does not
   * fire each. Open on a read: a choice a later release added is kept as
   * it came. A write takes the known choices only.
   */
  readonly overdue?: "each" | "latest_only" | (string & {});
  /**
   * What each wake of the schedule reads for the turn it wakes; present for
   * a schedule that holds references. Open on a read: a reference of a kind
   * a later release added is kept as it came. A write takes the known kinds
   * only.
   */
  readonly readAtWake?: readonly ScheduleWakeReferenceAnswer[];
  /** The condition the host checks before each occurrence fires. */
  readonly condition?: string;
  /** The schedule that takes this one's place once it has expired. */
  readonly successor?: string;
}

/**
 * One thing a schedule's wakes name for the turn they wake: a work item, read
 * when the wake is delivered as the woken target would read it, or a file,
 * named and not carried.
 */
export type ScheduleWakeReference =
  | { readonly kind: "work_item"; readonly id: string }
  | { readonly kind: "file"; readonly path: string };

/** A reference as an answer tells it: a known kind, or one a later release added. */
export type ScheduleWakeReferenceAnswer =
  | ScheduleWakeReference
  | { readonly kind: string & {}; readonly [member: string]: unknown };

export interface ScheduleOccurrence {
  readonly occurrenceId: string;
  readonly scheduleId: string;
  readonly scheduleRevision: number;
  readonly occurrenceOrdinal: number;
  readonly phase:
    | "pending"
    | "claimed"
    | "dispatching"
    | "awaiting_completion"
    | "completed"
    | "skipped"
    | "misfired"
    | "superseded"
    | "delivery_failed";
  readonly dueAtUtc: string;
  readonly triggerSnapshot: Record<string, unknown>;
  readonly targetSnapshot: Record<string, unknown>;
  readonly misfirePolicy: Record<string, unknown>;
  readonly overlapPolicy: "allow_concurrent" | "skip_if_running";
  readonly missingTargetPolicy: "skip" | "mark_misfired";
  readonly claimedBy?: string;
  readonly leaseExpiresAtUtc?: string;
  readonly deliveryCorrelationId?: string;
  readonly lastReceipt?: Record<string, unknown>;
  readonly failureClass?: string;
  readonly runtimeOutcome?: Record<string, unknown>;
  readonly failureDetail?: string;
  readonly attemptCount: number;
  readonly createdAtUtc: string;
  readonly claimedAtUtc?: string;
  readonly dispatchedAtUtc?: string;
  readonly completedAtUtc?: string;
  readonly supersededByRevision?: number;
  readonly supersededByOccurrence?: string;
  readonly missedDueTimes?: number;
  /** True for an occurrence that ended skipped because its schedule's condition was not met. */
  readonly conditionNotMet?: boolean;
}

export interface CreateScheduleRequest {
  readonly name?: string;
  readonly description?: string;
  readonly trigger: Record<string, unknown>;
  readonly target: Record<string, unknown>;
  readonly misfirePolicy?: Record<string, unknown>;
  readonly overlapPolicy?: "allow_concurrent" | "skip_if_running";
  readonly missingTargetPolicy?: "skip" | "mark_misfired";
  readonly labels?: Readonly<Record<string, string>>;
  readonly planningHorizonDays?: number;
  readonly planningHorizonOccurrences?: number;
  /** An RFC 3339 UTC time after which no due time fires. */
  readonly expiresAtUtc?: string;
  /** Beside a catch_up_within misfire policy: fire each overdue occurrence (default) or the newest only. */
  readonly overdue?: "each" | "latest_only";
  /** What each wake reads for the turn it wakes; the prompt is not changed. */
  readonly readAtWake?: readonly ScheduleWakeReference[];
  /** The name of a condition the host registered; an occurrence whose condition is not met never fires. */
  readonly condition?: string;
  /** The id of the schedule that takes this one's place once it has expired. */
  readonly successor?: string;
}

export interface UpdateSchedulePatch {
  readonly expectedRevision?: number;
  readonly name?: string;
  readonly description?: string;
  readonly trigger?: Record<string, unknown>;
  readonly target?: Record<string, unknown>;
  readonly misfirePolicy?: Record<string, unknown>;
  readonly overlapPolicy?: "allow_concurrent" | "skip_if_running";
  readonly missingTargetPolicy?: "skip" | "mark_misfired";
  readonly planningHorizonDays?: number;
  readonly planningHorizonOccurrences?: number;
  readonly labels?: Readonly<Record<string, string>>;
  /** A time sets or moves the expiry, null removes it, leaving it out keeps it. */
  readonly expiresAtUtc?: string | null;
  /** Leaving it out keeps the choice. */
  readonly overdue?: "each" | "latest_only";
  /** A list replaces what the schedule holds, null removes it, leaving it out keeps it. */
  readonly readAtWake?: readonly ScheduleWakeReference[] | null;
  /** A name sets the condition, null removes it, leaving it out keeps it. */
  readonly condition?: string | null;
  /** An id sets the successor, null removes it, leaving it out keeps it. */
  readonly successor?: string | null;
}

export interface UpdateScheduleRequest {
  readonly scheduleId: string;
  readonly update: UpdateSchedulePatch;
}

export interface ScheduleOccurrencesResult {
  readonly occurrences: readonly ScheduleOccurrence[];
}

export interface ScheduleToolsResult {
  readonly tools: readonly Record<string, unknown>[];
}

export interface ScheduleListOptions {
  readonly labels?: Readonly<Record<string, string>>;
  readonly limit?: number;
  readonly offset?: number;
}

export interface ScheduleOccurrencesOptions {
  readonly includeTerminal?: boolean;
}

export interface ScheduleToolCallRequest {
  readonly name: string;
  readonly arguments?: unknown;
}

// `WorkGraphStatus` and `WorkGraphPriority` are generated from the WorkItem
// schema's closed enums and re-exported above (see the `./generated/types.js`
// import). They are no longer hand-declared here (dogma row #256).

// Generated wire types for the workgraph read APIs — the signature-parity
// gate enforces that client wrappers consume these generated shapes
// (re-exported verbatim), not hand-rolled mirrors.
export type {
  ReadyWorkFilter,
  WorkEdge,
  WorkEdgeKind,
  WorkGraphEvent,
  WorkGraphEventFilter,
  WorkGraphEventKind,
  WorkGraphEventRecord,
  WorkGraphEventsResponse,
  WorkGraphFeedPage,
  WorkGraphIdParams,
  WorkGraphItemsResponse,
  WorkGraphSnapshot,
  WorkGraphSnapshotFilter,
  WorkItemFilter,
} from "./generated/types.js";

// K21: the workgraph read shapes are fully generated (including the promoted
// inline-object types `WorkItemOwner` / `WorkItemClaim` /
// `WorkItemExternalRef`) and carry fail-closed `parseX` wire parsers. The
// hand camelCase twins (`WorkGraphOwner*`, `WorkGraphClaim`,
// `ExternalWorkRef`, hand `WorkEvidenceRef`/`WorkItem`/`WorkAttentionBinding`
// and the goal/attention request/result mirrors) are deleted.
export type {
  AttentionListRequest,
  AttentionListResult,
  GoalStatusRequest,
  GoalStatusResult,
  WorkAttentionBinding,
  WorkEvidenceKind,
  WorkEvidenceRef,
  WorkItem,
  WorkItemClaim,
  WorkItemExternalRef,
  WorkItemOwner,
  WorkItemRef,
  WorkItemView,
  WorkOwnerKey,
  WorkOwnerKind,
  WorkWaitCondition,
  WorkWaitEndedBy,
  WorkWaitOn,
  WorkWaitState,
  WorkWaitStatusPage,
  WorkWaitStatusRequest,
  WorkWaitStatusRow,
  WorkWaitWakeState,
} from "./generated/types.js";

export {
  parseAttentionListResult,
  parseGoalStatusResult,
  parseWorkAttentionBinding,
  parseWorkEdge,
  parseWorkGraphEvent,
  parseWorkGraphEventRecord,
  parseWorkGraphEventsResponse,
  parseWorkGraphFeedPage,
  parseWorkGraphItemsResponse,
  parseWorkGraphSnapshot,
  parseWorkItem,
  parseWorkItemView,
  parseWorkWaitStatusPage,
} from "./generated/types.js";

// Generated wire types for the work order reads (`workgraph/orders/get`,
// `workgraph/orders/list`). The hand-written readers that check them are in
// `./work-orders.ts`.
export type {
  ProposedWorkItem,
  WireWorkOrderRefusal,
  WorkMemberSeat,
  WorkOrderCarried,
  WorkOrderDesignation,
  WorkOrderErrorData,
  WorkOrderEventKind,
  WorkOrderFilter,
  WorkOrderIdParams,
  WorkOrderKind,
  WorkOrderParty,
  WorkOrderRead,
  WorkOrderRefusalCode,
  WorkOrderRole,
  WorkOrderStanding,
  WorkOrderState,
  WorkOrdersResult,
} from "./generated/types.js";

// Generated register wire types for keyed inputs, history and citation.
// Checked by work-register.ts and work-register-input.ts.
export type {
  WireWorkRegisterRefusal,
  WorkActorRecord,
  WorkActorSource,
  WorkAdmission,
  WorkDeciderBinding,
  WorkDecisionAuthority,
  WorkDecisionGrant,
  WorkDecisionIdentity,
  WorkDecisionSubject,
  WorkDecisionTerms,
  WorkDelegationRead,
  WorkGrantSource,
  WorkParticipant,
  WorkParticipantRole,
  WorkProposal,
  WorkProposalAnswer,
  WorkProposalState,
  WorkRegisterErrorData,
  WorkRegisterInput,
  WorkRegisterInputParams,
  WorkRegisterOutcome,
  WorkRegisterReceipt,
  WorkRegisterStep,
  WorkRegisterReadParams,
  WorkRegisterCitation,
  WorkRegisterCiteParams,
  WorkRegisterReadback,
  WorkRegisterRefusalCode,
  WorkRegisterRole,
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
} from "./generated/types.js";

export interface WorkGraphItemLookupOptions {
  readonly realmId?: string;
  readonly namespace?: string;
}

/**
 * Per-session system-prompt policy.
 *
 * Omit the create-session option to inherit configured prompt sources, pass any
 * string (including `""`) to set an explicit prompt, or pass the exact disable
 * action to suppress inherited prompt sources.
 */
export type SystemPromptOverride = string | { readonly action: "disable" };

/** Options for creating a new session. */
export interface SessionOptions {
  /**
   * Host-attached injected context for the first turn. Each entry
   * materializes as a separate typed injected-context user-channel message
   * immediately before the first turn's user message, in order. Injected
   * context is excluded from semantic-memory indexing.
   */
  injectedContext?: readonly ContentInput[];
  /** Request-only host facts for the immediate first turn. */
  transientTurnContext?: string;
  model?: string;
  provider?: string;
  systemPrompt?: SystemPromptOverride;
  maxTokens?: number;
  outputSchema?: Record<string, unknown>;
  structuredOutputRetries?: number;
  hooksOverride?: Record<string, unknown>;
  enableBuiltins?: boolean;
  enableShell?: boolean;
  enableMemory?: boolean;
  enableSchedule?: boolean;
  enableWorkGraph?: boolean;
  enableMob?: boolean;
  enableWebSearch?: boolean;
  toolFilter?: WireToolFilter;
  /**
   * Scoped tool grant gate: built-in tool families and tool names the session
   * mounts hidden and refuses at dispatch until `grantTool` opens them. The
   * client sends it only to a server whose contract (0.9.9 or later) takes
   * it: an older server would build the session with these tools ungated.
   */
  grantGatedTools?: {
    readonly families?: readonly string[];
    readonly tools?: readonly string[];
  };
  keepAlive?: boolean;
  commsName?: string;
  peerMeta?: Record<string, unknown>;
  budgetLimits?: Record<string, unknown>;
  providerParams?: Record<string, unknown>;
  /**
   * The session's provider-neutral reasoning effort level (`none`,
   * `minimal`, `low`, `medium`, `high`, `xhigh` or `max`). Meerkat checks
   * it against the model on the route that serves the request and writes
   * the provider's own field; a level the model or route does not accept is
   * refused before any provider request (see `reasoningEffortRefusal`).
   * Sent only to a server whose contract carries the option
   * (`REASONING_EFFORT_MIN_CONTRACT` in `client.ts`).
   */
  reasoningEffort?: ReasoningEffortLevel;
  authBinding?: WireAuthBindingRef;
  preloadSkills?: SkillRef[];
  skillRefs?: SkillRef[];
  labels?: Readonly<Record<string, string>>;
  additionalInstructions?: readonly string[];
  appContext?: unknown;
  shellEnv?: Readonly<Record<string, string>>;
  externalTools?: readonly Record<string, unknown>[];
}


/** Explicit standalone session-event envelope. */
export interface AgentEventEnvelope {
  readonly eventId: string;
  readonly source: EventSourceIdentity;
  readonly seq: number;
  readonly timestampMs: number;
  readonly payload: import("./events.js").AgentEvent;
  readonly mobId?: string;
}

/** Mob-wide attributed event emitted by member/mob observation streams. */
export interface AttributedMobEvent {
  readonly source: string;
  readonly profile: string;
  readonly envelope: AgentEventEnvelope;
}

/** Options for creating a mob through the RPC-backed SDK surface. */
export interface MobCreateOptions {
  definition: MobDefinition;
}
