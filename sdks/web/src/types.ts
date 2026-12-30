import { KNOWN_AGENT_EVENT_TYPES } from './generated/events.js';
import type { AgentEvent, SkillKey, Usage } from './generated/events.js';
import type { AuthBindingRef } from './generated/runtime.js';
import type {
  WireHostRef,
  WireMemberLifecycleCapabilities,
  WireMobLifecycleFailure,
  WireMemberPreviewUnavailable,
  WireMemberProgressSnapshot,
  WireMemberRegistrationHookCall,
  WireMemberCustodyDeferralCause,
  WireMemberCustodyRestore,
  WireMobMemberStatus,
  WireNonPortableResourceKind,
  WireReachability,
  WireWorkGraphFlowExecutionBinding,
} from './generated/mob.js';

// These types appear in the public `MobMemberSnapshot` shape, so consumers
// must be able to name them through the package root rather than an
// unexported generated-module path.
export type {
  WireMemberPreviewUnavailable,
  WireMemberProgressSnapshot,
  WireMemberRegistrationHookCall,
  WireMobLifecycleFailure,
  WireMemberCustodyDeferral,
  WireMemberCustodyDeferralCause,
  WireMemberCustodyRestore,
} from './generated/mob.js';

// The destroy report of `Mob.lifecycle('destroy')` and of
// `mobDestroyIncompleteReport`, nameable through the package root.
export type {
  MobLifecycleResult,
  WireMemberReloadRefusal,
  WireMemberReloadRefusalRepairBlocked,
  WireMemberReloadRefusalUnknown,
  WireMobDestroyIncompleteData,
  WireMobDestroyMemberRefusal,
  WireMobDestroyReport,
} from './generated/mob.js';

// ─── Bootstrap / session config (generated wire parity) ─────────
//
// K19: RuntimeConfig / InitResult / SessionConfig / AuthBindingRef are
// generated wire types (sdk-codegen `runtime` module), not hand-modeled
// here. The generated module also owns the fail-closed parse guards
// (`parseInitResult`) consumed by `runtime.ts`.
export type {
  AuthBindingRef,
  InitResult,
  MobpackTrustConfig,
  MobpackTrustPolicy,
  RuntimeConfig,
  SessionConfig,
} from './generated/runtime.js';

/** A content block in a multimodal prompt. */
export type ContentBlock =
  | { type: 'text'; text: string }
  | { type: 'image'; media_type: string; data: string }
  | { type: 'video'; media_type: string; duration_ms: number; source?: 'inline'; data: string }
  | { type: 'video'; media_type: string; duration_ms: number; source: 'uri'; uri: string };

/** Canonical ordinary content input. */
export type ContentInput = string | ContentBlock[];

/** Runtime handling mode for ordinary work. */
export type HandlingMode = 'queue' | 'steer';

/** Standardized rendering class for injected ordinary work. */
export type RenderClass =
  | 'user_prompt'
  | 'peer_message'
  | 'peer_request'
  | 'peer_response'
  | 'external_event'
  | 'flow_step'
  | 'continuation'
  | 'system_notice'
  | 'tool_scope_notice'
  | 'ops_progress';

/** Normalized rendering salience for injected work. */
export type RenderSalience = 'background' | 'normal' | 'important' | 'urgent';

/** Normalized rendering metadata for injected work. */
export interface RenderMetadata {
  class: RenderClass;
  salience?: RenderSalience;
}

/** Append one ordinary durable ordered System message. */
export interface AppendSystemContextOptions {
  /** Exact message text, including empty or whitespace-only content. */
  text: string;
  /** Optional source label for provenance/debugging. */
  source?: string;
  /** Optional per-session idempotency key. */
  idempotencyKey?: string;
}

/** Result of appending an ordinary durable System message. */
export type { InjectSystemContextResult as AppendSystemContextResult } from './generated/session.js';

export type {
  SessionState, WireRunResult, WireTurnInputOptions, RuntimeProfileCapability, RuntimeProfileRefusal,
  WireRunStopReceipt, WireRunStopContributor, WireRunStopCompletion,
  WireQueuedInputRecall,
  RuntimeProfileClearingAction, RuntimeProfileId,
} from './generated/session.js';

/** Result of appending an ordinary durable System message to a mob member session. */
export interface MobAppendSystemContextResult {
  mob_id: string;
  agent_identity: string;
  status: 'applied' | 'duplicate';
}

/**
 * The input a member's runtime admitted for a send, named before the send
 * answered. Match `input_id` against `boundary_append_applied.input_id` and
 * `boundary_appends_discarded.input_ids`.
 */
export interface MemberInputAdmission {
  session_id: string;
  input_id: string;
}

/** Delivery receipt for a direct mob member turn. */
export interface MemberDeliveryReceipt {
  agent_identity: string;
  member_ref: MobMemberRef;
  handling_mode: HandlingMode;
  /**
   * Absent when the answer precedes runtime admission (an autonomous
   * member's inbox delivery), for a member not served by this runtime, and
   * from a runtime older than contract 0.9.12.
   */
  admission?: MemberInputAdmission;
}

/** Respawn receipt for a mob member. */
export interface MemberRespawnReceipt {
  agent_identity: string;
  member_ref: MobMemberRef;
}

/** Result envelope for a member respawn operation. */
export interface MobRespawnResult {
  status: 'completed' | 'topology_restore_failed';
  receipt: MemberRespawnReceipt;
  failed_peer_ids?: string[];
}

/**
 * Result of a turn execution.
 *
 * The wire truth is the generated {@link WireRunResult} twin (the same
 * envelope RPC's `turn/start` returns). The
 * runtime-owned terminal class is carried by `terminal_cause_kind`; there is
 * no fabricated in-band `status` string. Agent-level faults reject the
 * underlying promise instead of resolving with a synthetic failure payload.
 */
export type TurnResult = import('./generated/session.js').WireRunResult;

export type {
  AgentEvent,
  AssistantMessageId,
  BudgetType,
  HookId,
  HookPoint,
  HookReasonCode,
  InteractionId,
  LiveChannelId,
  LiveContextObservationId,
  ObjectiveId,
  RealtimeMessageOrigin,
  KnownAgentEventType,
  ReasoningCompleteEvent,
  ReasoningDeltaEvent,
  RunCompletedEvent,
  RunFailedEvent,
  RunStartedEvent,
  RunId,
  SessionId,
  SkillKey,
  SkillName,
  SkillsResolvedEvent,
  SkillResolutionFailedEvent,
  SourceUuid,
  StopReason,
  StreamTruncatedEvent,
  TextCompleteEvent,
  TextDeltaEvent,
  TranscriptMessageIdentity,
  ToolCallRequestedEvent,
  ToolConfigChangeOperation,
  ToolConfigChangedEvent,
  ToolConfigChangedPayload,
  ToolExecutionCompletedEvent,
  ToolExecutionStartedEvent,
  ToolExecutionTimedOutEvent,
  ToolResultReceivedEvent,
  TurnCompletedEvent,
  TurnStartedEvent,
  Usage,
  HookStartedEvent,
  HookCompletedEvent,
  HookFailedEvent,
  HookDeniedEvent,
  CompactionStartedEvent,
  CompactionCompletedEvent,
  CompactionFailedEvent,
  BudgetWarningEvent,
  RetryingEvent,
  InteractionCompleteEvent,
  InteractionFailedEvent,
} from './generated/events.js';

/** Backward-compatible alias for the generated skill key shape. */
export type SkillId = SkillKey;

// ─── Mob types (matches meerkat-mob Rust wire format) ───────────

/** Closed provider vocabulary (matches Rust `meerkat_core::Provider`). */
export type ProviderName =
  | 'anthropic'
  | 'openai'
  | 'gemini'
  | 'self_hosted'
  | 'other';

/**
 * Profile fields that win over durable session metadata on resume.
 * `reasoning_effort` makes the profile decide a resumed member's
 * provider-neutral reasoning effort level: the level its `provider_params`
 * name, or none.
 */
export type ResumeOverrideField = 'model' | 'provider' | 'provider_params' | 'reasoning_effort';

/**
 * User-defined model registry entry (`[models.<id>]`).
 *
 * Matches Rust `meerkat_core::config::CustomModelConfig`.
 */
export interface CustomModelEntry {
  /** Typed provider that serves this model. */
  provider: ProviderName;
  /** Human-readable display name (defaults to the model id). */
  display_name?: string;
  /** Model context window in tokens (drives compaction scaling). */
  context_window?: number;
  /** Maximum output tokens per call. */
  max_output_tokens?: number;
  /** Whether the model accepts image input (conservative default: false). */
  vision?: boolean;
  /** Whether the model supports provider-native web search. */
  web_search?: boolean;
  /** Default call timeout in seconds. */
  call_timeout_secs?: number;
}

/**
 * Mob definition passed to {@link MeerkatRuntime.createMob}.
 *
 * Matches Rust `MobDefinition` in `crates/meerkat-mob/src/definition.rs`.
 */
export interface MobDefinition {
  id: string;
  profiles: Record<string, Profile>;
  /** Mob-scoped custom model registry entries (`[models.<id>]`). */
  models?: Record<string, CustomModelEntry>;
  /** Mob-level default provider for Auto image-generation targets. */
  image_generation_provider?: ProviderName;
  /** Wiring rules for automatic peer connections. */
  wiring?: WiringRules;
  /** Named flow definitions. */
  flows?: Record<string, unknown>;
  /** Named MCP server configurations. */
  mcp_servers?: Record<string, unknown>;
  /** Named skill sources. */
  skills?: Record<string, unknown>;
  /** Orchestrator configuration. */
  orchestrator?: unknown;
  /** Backend selection config. */
  backend?: unknown;
}

/**
 * Profile template for spawning agents.
 *
 * Matches Rust `Profile` in `crates/meerkat-mob/src/profile.rs`.
 * Note: there is NO `system_prompt` field — prompts are built from skills.
 */
export interface Profile {
  /** LLM model name (e.g. "claude-sonnet-5-5"). */
  model: string;
  /** Explicit typed provider for the profile model. */
  provider?: ProviderName;
  /** Durable self-hosted server binding for configured self-hosted aliases. */
  self_hosted_server_id?: string;
  /** Configured default provider for Auto image-generation targets. */
  image_generation_provider?: ProviderName;
  /** Per-profile auto-compaction threshold override (tokens, non-zero). */
  auto_compact_threshold?: number;
  /** Profile fields that win over durable session metadata on resume. */
  resume_overrides?: ResumeOverrideField[];
  /** Skill references to load. */
  skills?: string[];
  /** Tool configuration. */
  tools?: ToolConfig;
  /** Human-readable role description visible to peers. */
  peer_description?: string;
  /** Whether this agent can receive turns from external callers. */
  external_addressable?: boolean;
  /** Runtime mode: 'turn_driven' or 'autonomous_host'. */
  runtime_mode?: string;
  /** Max peer-count threshold for inline peer lifecycle notifications. */
  max_inline_peer_notifications?: number;
  /** JSON Schema for structured output extraction. */
  output_schema?: unknown;
  /**
   * Provider-specific parameters (e.g. thinking_budget). The provider-neutral
   * reasoning effort level of the profile's members is its `reasoning_effort`
   * key: `{ reasoning_effort: 'high' }`.
   */
  provider_params?: unknown;
}

/** Tool configuration for a profile. Matches Rust `ToolConfig`. */
export interface ToolConfig {
  /** Enable built-in tools (file read, etc.). */
  builtins?: boolean;
  /** Enable shell execution tool. */
  shell?: boolean;
  /** Enable comms tools (peer messaging). */
  comms?: boolean;
  /** Enable memory/semantic search tools. */
  memory?: boolean;
  /** Enable mob management tools (spawn, retire, wire, unwire, list). */
  mob?: boolean;
  /** MCP server names this profile connects to. */
  mcp?: string[];
  /**
   * Give the profile's members that a mob places on another host the four
   * work order tools of a placed member. The browser runtime places no
   * member on another host, so the key changes nothing here; it belongs to
   * a definition written for a host that does.
   */
  placed_work_orders?: boolean;
}

/** Wiring rules controlling automatic peer connections. */
export interface WiringRules {
  /** Automatically wire every spawned agent to the orchestrator. */
  auto_wire_orchestrator?: boolean;
  /** Fan-out wiring rules between profile roles. */
  role_wiring?: RoleWiringRule[];
}

/** Wiring rule between two profile roles. */
export interface RoleWiringRule {
  /** First profile name. */
  a: string;
  /** Second profile name. */
  b: string;
}

/** Spawn specification for a single agent within a mob. */
export interface SpawnSpec {
  profile: string;
  agent_identity: string;
  runtime_mode?: 'turn_driven' | 'autonomous_host';
  initial_message?: string | ContentBlock[];
  /** Bound host peer ID. The browser runtime rejects this with a typed capability error. */
  placement?: WireHostRef;
  labels?: Record<string, string>;
  context?: Record<string, unknown>;
  additional_instructions?: string[];
  model_override?: string;
  /**
   * Whether the phases of the member's kickoff are told to its wired peers:
   * `'wired_peers'` (what a spec that omits it does, as before) or `'off'`.
   * With `'off'` no peer is sent a kickoff notice; the first message still
   * runs once and the member's own status holds the kickoff's phase.
   */
  kickoff_notices?: 'wired_peers' | 'off';
}

/**
 * Server-resolved opaque handle for a mob member. Treat as an opaque
 * token: app code never constructs or inspects these — they come back
 * from mob spawn and member-list surfaces, and are passed back on
 * work-lane and member-targeted calls.
 */
export type MobMemberRef = string;

/** Typed lifecycle action for the `mob/lifecycle` surface. */
export type MobLifecycleAction = 'stop' | 'resume' | 'complete' | 'reset' | 'destroy';

/** Result of a spawn operation. */
export interface SpawnResult {
  mob_id: string;
  agent_identity: string;
  member_ref: MobMemberRef;
}

/** A mob member entry from listMembers. */
export interface MobMember {
  agent_identity: string;
  member_ref: MobMemberRef;
  profile: string;
  peer_id?: string;
  external_peer_specs?: Record<string, Record<string, unknown>>;
  runtime_mode?: string;
  wired_to?: string[];
  labels?: Record<string, string>;
  status?: string;
  error?: string;
  is_final?: boolean;
  kickoff?: Record<string, unknown>;
}

export interface ExternalPeerTarget {
  external: {
    name: string;
    address: string;
    identity: {
      kind: "ed25519_public_key";
      public_key: string;
    };
  };
}

export type MobPeerTarget = string | ExternalPeerTarget;

/** Mob status. */
export interface MobStatus {
  mob_id: string;
  /** The last machine phase the mob's actor published. */
  status: string;
  /**
   * Present means the mob's actor has stopped; `status` is the last machine
   * phase. Why the actor stopped, typed.
   */
  failure?: WireMobLifecycleFailure;
}

/** Unreachable peer entry from a live member connectivity snapshot. */
export interface MobUnreachablePeer {
  peer: string;
  reason?: string;
}

/** Live peer connectivity projection for a mob member snapshot. */
export interface MobPeerConnectivitySnapshot {
  reachable_peer_count: number;
  unknown_peer_count: number;
  unreachable_peers: MobUnreachablePeer[];
}

/**
 * Tri-state peer-connectivity projection for a mob member snapshot.
 *
 * Distinguishes a member with no bridge session (`not_applicable`) from a
 * transiently-unresolved live probe (`probe_timed_out`) from a resolved
 * connectivity snapshot (`known`). The legacy projection collapsed the first
 * two cases into an absent field.
 */
export type MobPeerConnectivity =
  | { status: 'not_applicable' }
  | { status: 'probe_timed_out' }
  | { status: 'known'; snapshot: MobPeerConnectivitySnapshot };

export interface ResolvedModelCapabilities {
  vision: boolean;
  image_input: boolean;
  image_tool_results: boolean;
  inline_video: boolean;
  realtime: boolean;
  web_search: boolean;
  image_generation: boolean;
}

/** Point-in-time execution snapshot for a mob member. */
export interface MobMemberSnapshot {
  status: WireMobMemberStatus;
  member_ref: MobMemberRef;
  output_preview?: string;
  error?: string;
  tokens_used: number;
  is_final: boolean;
  current_session_id?: string;
  resolved_capabilities?: ResolvedModelCapabilities;
  progress?: WireMemberProgressSnapshot;
  external_member?: unknown;
  kickoff?: Record<string, unknown>;
  peer_connectivity?: MobPeerConnectivity;
  /** Owning host; absent means the controlling host. */
  placement?: WireHostRef;
  control_reachability?: WireReachability;
  comms_reachability?: WireReachability;
  /** Observer-local monotonic milliseconds since last verified contact. */
  last_seen_ms?: number;
  freshness_reason?: string;
  lifecycle_capabilities?: WireMemberLifecycleCapabilities;
  non_portable_disabled?: WireNonPortableResourceKind[];
  /**
   * Set when this read did not observe the member's session: `output_preview`
   * and `tokens_used` are then missing, not an empty preview and a zero count.
   * Absent when they are observations.
   */
  preview_unavailable?: WireMemberPreviewUnavailable;
  /**
   * Set when the member's host refused its restored registration: the hook
   * call that refused it. The member stays broken until an explicit repair.
   */
  registration_refusal?: WireMemberRegistrationHookCall;
  /**
   * Set when a mob start deferred the member's custody restore instead of
   * failing the whole start: the restore and the cause its last attempt met.
   * Every operation on the member re-attempts it first.
   */
  custody_deferred?: MobMemberCustodyDeferral;
}

/**
 * A custody restore or cause this SDK does not know, as the server sent it:
 * the deferral vocabularies may grow, and an unknown value is surfaced, not
 * refused.
 */
export interface MobMemberCustodyUnknown {
  unknown: string;
}

/** A member's custody restore a mob start deferred, and the cause its last attempt met. */
export interface MobMemberCustodyDeferral {
  restore: WireMemberCustodyRestore | MobMemberCustodyUnknown;
  cause: WireMemberCustodyDeferralCause | MobMemberCustodyUnknown;
}

/** Result envelope for helper-style mob flows. */
export type MobBoundedHelperResultStatus =
  | 'completed'
  | 'completed_truncated'
  | 'failed'
  | 'failed_truncated'
  | 'in_progress'
  | 'in_progress_truncated'
  | 'unavailable'
  | 'unavailable_truncated';

export interface MobBoundedHelperResult {
  label: string;
  status: MobBoundedHelperResultStatus;
  text: string;
}

export interface MobHelperResult {
  output: string;
  tokens_used: number;
  agent_identity: string;
  member_ref: MobMemberRef;
  bounded_result: MobBoundedHelperResult;
  session_id: string;
  usage: Usage;
  turns: number;
  tool_calls: number;
  retirement_error?: string;
}

export interface MobHelperOptions {
  agentIdentity: string;
  resultLabel: string;
  maxTextBytes: number;
  profileName?: string;
  modelOverride?: string;
  authBinding?: AuthBindingRef;
  runtimeMode?: string;
  backend?: string;
}

export interface MobForkHelperOptions extends MobHelperOptions {
  forkContext?: Record<string, unknown>;
}

// ─── Event types (matches meerkat-core AgentEvent serde) ────────

/** Typed event source identity used for event source semantics. */
export type EventSourceIdentity =
  | { type: 'session'; session_id: string }
  | { type: 'runtime'; runtime_id: string }
  | { type: 'interaction'; interaction_id: string }
  | { type: 'callback' }
  | { type: 'external'; source_id: string };

/** Envelope wrapping an agent event with metadata. */
export interface EventEnvelope {
  event_id: string;
  source: EventSourceIdentity;
  seq: number;
  mob_id?: string;
  timestamp_ms: number;
  agent_identity?: string;
  member_ref?: MobMemberRef;
  cursor?: string | number;
  payload: AgentEvent | { type: string; [key: string]: unknown };
}

/**
 * Direct-session event item.
 *
 * K19: a lagged receiver surfaces the generated `stream_truncated` AgentEvent
 * (reason `stream_lagged`) — the handwritten `{type:'lagged'}` sentinel is
 * deleted; the lag contract is the same generated event the RPC stream emits.
 */
export type SessionEvent = AgentEvent;

/** Member subscription item from the browser runtime. */
export type MemberEventItem = EventEnvelope;

/** Runtime identity for one mob member incarnation. */
export interface AgentRuntimeId {
  identity: string;
  generation: number;
}

/** Attributed mob-wide event from mob subscriptions. */
export interface AttributedEvent {
  source: AgentRuntimeId;
  source_fence_token?: number;
  role: string;
  envelope: EventEnvelope;
}

/** Mob-wide subscription item from the browser runtime. */
export type AttributedEventItem = AttributedEvent;

/** Structural mob event from the mob event log. */
export interface MobEvent {
  cursor: number;
  timestamp: string;
  mob_id: string;
  kind: Record<string, unknown>;
}

export { KNOWN_AGENT_EVENT_TYPES };

function isNonEmptyString(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function isWireSkillKey(value: unknown): value is SkillKey {
  return (
    isRecord(value) &&
    isNonEmptyString(value.source_uuid) &&
    isNonEmptyString(value.skill_name)
  );
}

function hasStringFields(value: Record<string, unknown>, fields: readonly string[]): boolean {
  return fields.every((field) => typeof value[field] === 'string');
}

const KNOWN_SKILL_RESOLUTION_REASON_TYPES: readonly string[] = [
  'not_found',
  'capability_unavailable',
  'load',
  'parse',
  'unknown',
  'source_uuid_collision',
  'source_uuid_mutation_without_lineage',
  'missing_skill_remaps',
  'remap_without_lineage',
  'unknown_skill_alias',
  'remap_cycle',
  'no_skill_engine',
];

/**
 * Fold a `skill_resolution_failed` reason whose `reason_type` this SDK does
 * not know into the typed `unknown` reason, exactly as the Rust decoder does.
 * A newer runtime adding a reason must not make the whole event (and the
 * poll batch carrying it) unparseable. Every other event is returned as is;
 * malformed known reasons still fail validation in `isKnownEvent`.
 */
export function foldUnknownSkillResolutionReason<T extends { type: string }>(event: T): T {
  if (event.type !== 'skill_resolution_failed') {
    return event;
  }
  const reason = (event as Record<string, unknown>).reason;
  if (
    !isRecord(reason) ||
    typeof reason.reason_type !== 'string' ||
    KNOWN_SKILL_RESOLUTION_REASON_TYPES.includes(reason.reason_type)
  ) {
    return event;
  }
  return {
    ...event,
    reason: {
      reason_type: 'unknown',
      message: typeof reason.message === 'string' ? reason.message : '',
    },
  };
}

function isSkillResolutionFailureReason(value: unknown): boolean {
  if (!isRecord(value) || typeof value.reason_type !== 'string') {
    return false;
  }
  switch (value.reason_type) {
    case 'not_found':
      return isWireSkillKey(value.key);
    case 'capability_unavailable':
      return isWireSkillKey(value.key) && isNonEmptyString(value.capability);
    case 'load':
    case 'parse':
    case 'unknown':
      return typeof value.message === 'string';
    case 'source_uuid_collision':
      return hasStringFields(value, ['source_uuid', 'existing_fingerprint', 'new_fingerprint']);
    case 'source_uuid_mutation_without_lineage':
      return hasStringFields(value, ['fingerprint', 'existing_source_uuid', 'mutated_source_uuid']);
    case 'missing_skill_remaps':
      return hasStringFields(value, ['event_id', 'event_kind']);
    case 'remap_without_lineage':
      return hasStringFields(value, [
        'from_source_uuid',
        'from_skill_name',
        'to_source_uuid',
        'to_skill_name',
      ]);
    case 'unknown_skill_alias':
      return typeof value.alias === 'string';
    case 'remap_cycle':
      return hasStringFields(value, ['source_uuid', 'skill_name']);
    case 'no_skill_engine':
      return Array.isArray(value.requested) && value.requested.every(isWireSkillKey);
    default:
      return false;
  }
}

function isKnownSkillResolutionEvent(event: { type: string }): boolean {
  const value = event as Record<string, unknown>;

  if (event.type === 'skills_resolved') {
    return (
      Array.isArray(value.skills) &&
      value.skills.every(isWireSkillKey) &&
      typeof value.injection_bytes === 'number' &&
      Number.isFinite(value.injection_bytes) &&
      value.injection_bytes >= 0
    );
  }

  if (event.type === 'skill_resolution_failed') {
    return (
      (value.skill_key == null || isWireSkillKey(value.skill_key)) &&
      (value.reason == null || isSkillResolutionFailureReason(value.reason))
    );
  }

  return true;
}

/** Type guard for known event types. */
export function isKnownEvent(event: { type: string }): event is AgentEvent {
  return (
    (KNOWN_AGENT_EVENT_TYPES as readonly string[]).includes(event.type) &&
    isKnownSkillResolutionEvent(event)
  );
}

// ─── Tool callback types ────────────────────────────────────────

/** JSON schema object for tool input. */
export type JsonSchema = Record<string, unknown>;

/**
 * Result returned from a tool callback.
 *
 * `content` mirrors the canonical `WireToolResultContent` union
 * (`string | ContentBlock[]`): plain text OR typed multimodal blocks
 * (images, video). Block content survives to the agent as typed
 * {@link ContentBlock}s rather than being narrowed to a string at the
 * WASM boundary.
 */
export interface ToolCallbackResult {
  content: string | ContentBlock[];
  is_error: boolean;
}

/**
 * The dedupe key of one tool call, a tool callback's second argument when an
 * agent-loop round dispatched the call. A resumed run that dispatches the
 * same call again passes the same key, so a tool with effects that must not
 * repeat deduplicates on all four fields.
 */
export interface ToolCallDedupeKey {
  run_id: string;
  round: number;
  call_id: string;
  call_digest: string;
}

/**
 * A tool callback function. `dedupeKey` is the call's
 * {@link ToolCallDedupeKey}, or `undefined` when the call has none.
 */
export type ToolCallback = (
  args: string,
  dedupeKey?: ToolCallDedupeKey,
) => Promise<ToolCallbackResult>;

/**
 * Parse the dedupe key the WASM runtime passes a tool callback: a JSON
 * string, or `undefined`. Unknown fields are ignored; an absent or malformed
 * value is `undefined`, because the key is advisory and never fails the
 * call.
 */
export function parseToolCallDedupeKey(raw: unknown): ToolCallDedupeKey | undefined {
  if (typeof raw !== 'string') {
    return undefined;
  }
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return undefined;
  }
  if (value === null || typeof value !== 'object' || Array.isArray(value)) {
    return undefined;
  }
  const { run_id, round, call_id, call_digest } = value as Record<string, unknown>;
  if (
    typeof run_id !== 'string' ||
    typeof round !== 'number' ||
    !Number.isSafeInteger(round) ||
    round < 0 ||
    typeof call_id !== 'string' ||
    typeof call_digest !== 'string'
  ) {
    return undefined;
  }
  return { run_id, round, call_id, call_digest };
}

// ─── Flow types ─────────────────────────────────────────────────

/** Status of a running flow. */
export interface FlowStatus {
  run_id: string;
  status: string;
  execution_binding?: WireWorkGraphFlowExecutionBinding | null;
  [key: string]: unknown;
}
