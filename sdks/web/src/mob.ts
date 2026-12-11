import { EventSubscription } from './events.js';
import {
  MeerkatError,
  parseRunStopReceipt,
  refusedEventError,
  serializePromptContentInput,
} from './session.js';
import { parseMobDestroyReport } from './mob-destroy-report.js';
import { parseMemberInbox } from './member-inbox.js';
import type { MobMemberInboxResult } from './generated/mob.js';
import type { WireRunStopReceipt } from './generated/session.js';
import { foldUnknownSkillResolutionReason, isKnownEvent } from './types.js';
import type { ProviderTokenAccounting } from './generated/events.js';
import { MOB_SPAWN_MANY_FAILURE_CAUSES } from './generated/mob.js';
import type {
  AuthBindingRef,
  ContentInput,
  HandlingMode,
  SpawnSpec,
  SpawnResult,
  MobMember,
  MobPeerTarget,
  MobStatus,
  MobLifecycleAction,
  FlowStatus,
  AttributedEventItem,
  MemberEventItem,
  MobEvent,
  AppendSystemContextOptions,
  MobAppendSystemContextResult,
  RenderMetadata,
  ContentBlock,
  MemberDeliveryReceipt,
  MemberInputAdmission,
  MobRespawnResult,
  MobMemberCustodyDeferral,
  MobMemberSnapshot,
  MobPeerConnectivity,
  MobPeerConnectivitySnapshot,
  MobUnreachablePeer,
  ResolvedModelCapabilities,
  MobHelperResult,
  MobHelperOptions,
  MobForkHelperOptions,
  EventEnvelope,
  EventSourceIdentity,
  AgentRuntimeId,
} from './types.js';
import type {
  MobAppendSystemContextResult as WireMobAppendSystemContextResult,
  MobFlowStatusResult as WireMobFlowStatusResult,
  MobHelperResult as WireMobHelperResult,
  MobLifecycleResult,
  MobMemberSendResult as WireMobMemberSendResult,
  MobMemberStatusResult as WireMobMemberStatusResult,
  MobRespawnResult as WireMobRespawnResult,
  MobStatusResult as WireMobStatusResult,
  MobSpawnManyFailureCause,
  WireMobMemberStatus,
  WireMemberLifecycleCapabilities,
  WireMemberPreviewUnavailable,
  WireMemberProgressSnapshot,
  WireMemberRegistrationHookCall,
  WireMobLifecycleFailure,
  WireMemberCustodyDeferralCause,
  WireMemberCustodyRestore,
  WireNonPortableResourceKind,
  WireReachability,
  WireResolvedModelCapabilities,
} from './generated/mob.js';

function isMobSpawnManyFailureCause(value: unknown): value is MobSpawnManyFailureCause {
  return (
    typeof value === 'string' &&
    (MOB_SPAWN_MANY_FAILURE_CAUSES as readonly string[]).includes(value)
  );
}

// WASM function signatures (bound at construction)
interface MobWasmBindings {
  mob_spawn: (mobId: string, specs: string) => Promise<string>;
  mob_retire: (mobId: string, agentIdentity: string) => Promise<void>;
  mob_release_member: (mobId: string, agentIdentity: string) => Promise<void>;
  mob_wire: (mobId: string, a: string, b: string) => Promise<void>;
  mob_unwire: (mobId: string, a: string, b: string) => Promise<void>;
  mob_wire_peer: (mobId: string, member: string, peerJson: string) => Promise<void>;
  mob_member_peer_target: (mobId: string, member: string) => Promise<string>;
  mob_unwire_peer: (mobId: string, member: string, peerJson: string) => Promise<void>;
  mob_list_members: (mobId: string) => Promise<string>;
  mob_append_system_context: (
    mobId: string,
    agentIdentity: string,
    requestJson: string,
  ) => Promise<string>;
  mob_member_send: (mobId: string, agentIdentity: string, requestJson: string) => Promise<string>;
  mob_member_status: (mobId: string, agentIdentity: string) => Promise<string>;
  mob_member_inbox: (
    mobId: string,
    agentIdentity: string,
    endedTail?: number,
  ) => Promise<string>;
  mob_respawn: (mobId: string, agentIdentity: string, initialMessage?: string) => Promise<string>;
  mob_force_cancel: (mobId: string, agentIdentity: string) => Promise<void>;
  mob_stop_member_run: (
    mobId: string,
    agentIdentity: string,
    runId: string,
    reason: string,
  ) => Promise<string>;
  mob_spawn_helper: (mobId: string, requestJson: string) => Promise<string>;
  mob_fork_helper: (mobId: string, requestJson: string) => Promise<string>;
  mob_status: (mobId: string) => Promise<string>;
  mob_lifecycle: (mobId: string, action: string) => Promise<string>;
  mob_events: (mobId: string, afterCursor: string, limit: number) => Promise<string>;
  mob_run_flow: (mobId: string, flowId: string, params: string) => Promise<string>;
  mob_flow_status: (mobId: string, runId: string) => Promise<string>;
  mob_cancel_flow: (mobId: string, runId: string) => Promise<void>;
  mob_member_subscribe: (mobId: string, agentIdentity: string) => Promise<string>;
  mob_subscribe_events: (mobId: string) => Promise<string>;
  poll_subscription: (streamId: string) => string;
  close_subscription: (streamId: string) => void;
}

function spawnSpecPayload(spec: SpawnSpec): Record<string, unknown> {
  return {
    profile: spec.profile,
    agent_identity: spec.agent_identity,
    runtime_mode: spec.runtime_mode,
    initial_message: spec.initial_message,
    placement: spec.placement,
    labels: spec.labels,
    context: spec.context,
    additional_instructions: spec.additional_instructions,
    model_override: spec.model_override,
    kickoff_notices: spec.kickoff_notices,
  };
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function requireOnlyKeys(
  value: Record<string, unknown>,
  allowedKeys: readonly string[],
  message: string,
): void {
  const allowed = new Set(allowedKeys);
  for (const key of Object.keys(value)) {
    if (!allowed.has(key)) {
      throw new Error(message);
    }
  }
}

function parseJsonPayload(json: string, context: string): unknown {
  try {
    return JSON.parse(json) as unknown;
  } catch (error) {
    throw new Error(`${context}: invalid JSON`);
  }
}

function requireRecord(value: unknown, message: string): Record<string, unknown> {
  if (!isRecord(value)) {
    throw new Error(message);
  }
  return value;
}

function requireStringField(
  value: Record<string, unknown>,
  field: string,
  message: string,
): string {
  const raw = value[field];
  if (typeof raw !== 'string' || raw.length === 0) {
    throw new Error(message);
  }
  return raw;
}

function optionalStringField(
  value: Record<string, unknown>,
  field: string,
  message: string,
): string | undefined {
  const raw = value[field];
  if (raw == null) {
    return undefined;
  }
  if (typeof raw !== 'string') {
    throw new Error(message);
  }
  return raw;
}

function requirePresentStringField(
  value: Record<string, unknown>,
  field: string,
  message: string,
): string {
  const raw = value[field];
  if (typeof raw !== 'string') {
    throw new Error(message);
  }
  return raw;
}

function optionalNonEmptyStringField(
  value: Record<string, unknown>,
  field: string,
  message: string,
): string | undefined {
  const raw = optionalStringField(value, field, message);
  if (raw === undefined) {
    return undefined;
  }
  if (raw.length === 0) {
    throw new Error(message);
  }
  return raw;
}

function requireNumberField(
  value: Record<string, unknown>,
  field: string,
  message: string,
): number {
  const raw = value[field];
  if (typeof raw !== 'number' || !Number.isFinite(raw)) {
    throw new Error(message);
  }
  return raw;
}

function requireNonNegativeIntegerField(
  value: Record<string, unknown>,
  field: string,
  message: string,
): number {
  const raw = requireNumberField(value, field, message);
  if (!Number.isInteger(raw) || raw < 0) {
    throw new Error(message);
  }
  return raw;
}

function optionalNumberField(
  value: Record<string, unknown>,
  field: string,
  message: string,
): number | undefined {
  const raw = value[field];
  if (raw == null) {
    return undefined;
  }
  if (typeof raw !== 'number' || !Number.isFinite(raw)) {
    throw new Error(message);
  }
  return raw;
}

function requireBooleanField(
  value: Record<string, unknown>,
  field: string,
  message: string,
): boolean {
  const raw = value[field];
  if (typeof raw !== 'boolean') {
    throw new Error(message);
  }
  return raw;
}

function optionalRecordField(
  value: Record<string, unknown>,
  field: string,
  message: string,
): Record<string, unknown> | undefined {
  const raw = value[field];
  if (raw == null) {
    return undefined;
  }
  return requireRecord(raw, message);
}

function parseResolvedModelCapabilities(
  raw: unknown,
): ResolvedModelCapabilities | undefined {
  if (raw == null) {
    return undefined;
  }
  const record = requireRecord(
    raw,
    'Invalid mob member_status response: resolved_capabilities must be object',
  ) as Partial<WireResolvedModelCapabilities> & Record<string, unknown>;
  // Strict consumption of the generated WireResolvedModelCapabilities: every
  // capability flag must arrive as a real boolean. We fail closed on
  // absent/malformed booleans rather than coercing with Boolean(...), which
  // would silently project `undefined`/`null`/non-booleans into `false`.
  return {
    vision: requireBooleanField(
      record,
      'vision',
      'Invalid mob member_status response: resolved_capabilities.vision must be boolean',
    ),
    image_input: requireBooleanField(
      record,
      'image_input',
      'Invalid mob member_status response: resolved_capabilities.image_input must be boolean',
    ),
    image_tool_results: requireBooleanField(
      record,
      'image_tool_results',
      'Invalid mob member_status response: resolved_capabilities.image_tool_results must be boolean',
    ),
    inline_video: requireBooleanField(
      record,
      'inline_video',
      'Invalid mob member_status response: resolved_capabilities.inline_video must be boolean',
    ),
    realtime: requireBooleanField(
      record,
      'realtime',
      'Invalid mob member_status response: resolved_capabilities.realtime must be boolean',
    ),
    web_search: requireBooleanField(
      record,
      'web_search',
      'Invalid mob member_status response: resolved_capabilities.web_search must be boolean',
    ),
    image_generation: requireBooleanField(
      record,
      'image_generation',
      'Invalid mob member_status response: resolved_capabilities.image_generation must be boolean',
    ),
  };
}

function optionalStringArrayField(
  value: Record<string, unknown>,
  field: string,
  message: string,
): string[] | undefined {
  const raw = value[field];
  if (raw == null) {
    return undefined;
  }
  if (!Array.isArray(raw) || raw.some((entry) => typeof entry !== 'string')) {
    throw new Error(message);
  }
  return [...raw];
}

const WIRE_MOB_MEMBER_STATUSES: readonly WireMobMemberStatus[] = [
  'active',
  'retiring',
  'broken',
  'completed',
  'unknown',
];

function parseWireMobMemberStatus(raw: unknown, message: string): WireMobMemberStatus {
  if (
    typeof raw === 'string' &&
    WIRE_MOB_MEMBER_STATUSES.includes(raw as WireMobMemberStatus)
  ) {
    return raw as WireMobMemberStatus;
  }
  throw new Error(message);
}

const WIRE_HANDLING_MODES: readonly HandlingMode[] = ['queue', 'steer'];

function parseWireHandlingMode(raw: unknown, message: string): HandlingMode {
  if (typeof raw === 'string' && WIRE_HANDLING_MODES.includes(raw as HandlingMode)) {
    return raw as HandlingMode;
  }
  throw new Error(message);
}

function parseMobUnreachablePeer(raw: unknown): MobUnreachablePeer {
  const record = requireRecord(
    raw,
    'Invalid mob member_status response: peer_connectivity.unreachable_peers entry must be object',
  );
  const peer = requireStringField(
    record,
    'peer',
    'Invalid mob member_status response: peer_connectivity.unreachable_peers entry missing peer',
  );
  const reason = optionalStringField(
    record,
    'reason',
    'Invalid mob member_status response: peer_connectivity.unreachable_peers entry reason must be string',
  );
  return reason === undefined ? { peer } : { peer, reason };
}

function parseMobPeerConnectivitySnapshot(raw: unknown): MobPeerConnectivitySnapshot {
  const record = requireRecord(
    raw,
    'Invalid mob member_status response: peer_connectivity.snapshot must be object',
  );
  const unreachableRaw = record.unreachable_peers;
  const unreachable_peers =
    unreachableRaw === undefined
      ? []
      : Array.isArray(unreachableRaw)
        ? unreachableRaw.map(parseMobUnreachablePeer)
        : (() => {
            throw new Error(
              'Invalid mob member_status response: peer_connectivity.snapshot.unreachable_peers must be array',
            );
          })();
  return {
    reachable_peer_count: requireNonNegativeIntegerField(
      record,
      'reachable_peer_count',
      'Invalid mob member_status response: peer_connectivity.snapshot.reachable_peer_count must be number',
    ),
    unknown_peer_count: requireNonNegativeIntegerField(
      record,
      'unknown_peer_count',
      'Invalid mob member_status response: peer_connectivity.snapshot.unknown_peer_count must be number',
    ),
    unreachable_peers,
  };
}

/**
 * Fail-closed parser for the tri-state `peer_connectivity` projection. Mirrors
 * `parseWireHandlingMode`: switch on the variant `status` tag and THROW on any
 * unknown tag rather than coalescing it into a permissive default. Absent
 * connectivity (the field was omitted) returns `undefined`.
 */
function parseMobPeerConnectivity(raw: unknown): MobPeerConnectivity | undefined {
  if (raw == null) {
    return undefined;
  }
  const record = requireRecord(
    raw,
    'Invalid mob member_status response: peer_connectivity must be object',
  );
  const status = record.status;
  switch (status) {
    case 'not_applicable':
      return { status: 'not_applicable' };
    case 'probe_timed_out':
      return { status: 'probe_timed_out' };
    case 'known':
      return {
        status: 'known',
        snapshot: parseMobPeerConnectivitySnapshot(record.snapshot),
      };
    default:
      throw new Error(
        `Invalid mob member_status response: unknown peer_connectivity status ${JSON.stringify(
          status,
        )}`,
      );
  }
}

export function parseMobStatusResult(
  raw: unknown,
  context = 'Invalid mob/status response',
): MobStatus {
  const record = requireRecord(raw, `${context}: malformed envelope`) as Partial<
    WireMobStatusResult
  > &
    Record<string, unknown>;
  const mobId = requireStringField(
    record,
    'mob_id',
    `${context}: missing mob_id`,
  );
  const status = requireStringField(
    record,
    'status',
    `${context}: missing status`,
  );
  const failure = parseMobLifecycleFailure(record.failure, context);
  return failure === undefined
    ? { mob_id: mobId, status }
    : { mob_id: mobId, status, failure };
}

/**
 * The typed failure of a listed mob. Present means the mob's actor has
 * stopped; `status` is the last machine phase. Absent or `null` yields
 * `undefined`.
 */
function parseMobLifecycleFailure(
  raw: unknown,
  context: string,
): WireMobLifecycleFailure | undefined {
  if (raw == null) {
    return undefined;
  }
  const record = requireRecord(raw, `${context}: malformed failure`);
  const cause = record.cause;
  if (!isMobSpawnManyFailureCause(cause)) {
    throw new Error(`${context}: failure missing cause`);
  }
  const message = record.message;
  if (typeof message !== 'string') {
    throw new Error(`${context}: failure missing message`);
  }
  const code = record.code;
  if (code != null && (typeof code !== 'string' || code.length === 0)) {
    throw new Error(`${context}: failure has invalid code`);
  }
  return {
    cause,
    message,
    ...(code == null ? {} : { code: code as WireMobLifecycleFailure['code'] }),
    ...(record.structured_data == null ? {} : { structured_data: record.structured_data }),
  };
}

function parseMobAppendSystemContextResult(raw: unknown): MobAppendSystemContextResult {
  const record = requireRecord(
    raw,
    'Invalid mob append_system_context response: malformed envelope',
  ) as Partial<WireMobAppendSystemContextResult> & Record<string, unknown>;
  const status = requireStringField(
    record,
    'status',
    'Invalid mob append_system_context response: missing status',
  );
  if (status !== 'applied' && status !== 'duplicate') {
    throw new Error('Invalid mob append_system_context response: invalid status');
  }
  return {
    mob_id: requireStringField(
      record,
      'mob_id',
      'Invalid mob append_system_context response: missing mob_id',
    ),
    agent_identity: requireStringField(
      record,
      'agent_identity',
      'Invalid mob append_system_context response: missing agent_identity',
    ),
    status,
  };
}

function normalizeSpawnManyEntry(raw: unknown, mobId: string): SpawnResult {
  if (!isRecord(raw)) {
    throw new Error('Invalid mob spawn response: malformed result entry');
  }
  if ('ok' in raw) {
    throw new Error('Invalid mob spawn response: legacy ok result row');
  }
  requireOnlyKeys(raw, ['status', 'result'], 'Invalid mob spawn response: malformed result entry');

  const status = raw.status;
  if (status !== 'spawned' && status !== 'failed') {
    throw new Error('Invalid mob spawn response: invalid result status');
  }
  if (!isRecord(raw.result)) {
    throw new Error('Invalid mob spawn response: missing result payload');
  }

  if (status === 'failed') {
    requireOnlyKeys(
      raw.result,
      ['cause', 'message', 'code', 'structured_data'],
      'Invalid mob spawn response: malformed failed result payload',
    );
    const cause = raw.result.cause;
    if (!isMobSpawnManyFailureCause(cause)) {
      throw new Error('Invalid mob spawn response: failed result has unknown cause');
    }
    const message = raw.result.message;
    if (typeof message !== 'string' || message.length === 0) {
      throw new Error('Invalid mob spawn response: failed result missing message');
    }
    const code = raw.result.code;
    if (code !== undefined && (typeof code !== 'string' || code.length === 0)) {
      throw new Error('Invalid mob spawn response: failed result has invalid code');
    }
    throw new MeerkatError(
      code ?? 'mob_spawn_failed',
      `Mob spawn failed (${cause}): ${message}`,
      raw.result.structured_data,
    );
  }

  requireOnlyKeys(
    raw.result,
    ['agent_identity', 'member_ref'],
    'Invalid mob spawn response: malformed spawned result payload',
  );
  const agentIdentity = raw.result.agent_identity;
  const memberRef = raw.result.member_ref;
  if (typeof agentIdentity !== 'string' || agentIdentity.length === 0) {
    throw new Error('Invalid mob spawn response: spawned result missing agent_identity');
  }
  if (typeof memberRef !== 'string' || memberRef.length === 0) {
    throw new Error('Invalid mob spawn response: spawned result missing member_ref');
  }
  return {
    mob_id: mobId,
    agent_identity: agentIdentity,
    member_ref: memberRef,
  };
}

function normalizeEventSourceIdentity(raw: unknown, context: string): EventSourceIdentity {
  const source = requireRecord(raw, `${context}: missing source`);
  const sourceType = requireStringField(source, 'type', `${context}: source missing type`);
  switch (sourceType) {
    case 'session': {
      requireOnlyKeys(source, ['type', 'session_id', 'sessionId'], `${context}: malformed source`);
      const sessionId =
        typeof source.session_id === 'string' ? source.session_id : source.sessionId;
      if (typeof sessionId !== 'string' || sessionId.length === 0) {
        throw new Error(`${context}: source missing session_id`);
      }
      return { type: 'session', session_id: sessionId };
    }
    case 'runtime': {
      requireOnlyKeys(source, ['type', 'runtime_id', 'runtimeId'], `${context}: malformed source`);
      const runtimeId =
        typeof source.runtime_id === 'string' ? source.runtime_id : source.runtimeId;
      if (typeof runtimeId !== 'string' || runtimeId.length === 0) {
        throw new Error(`${context}: source missing runtime_id`);
      }
      return { type: 'runtime', runtime_id: runtimeId };
    }
    case 'interaction': {
      requireOnlyKeys(
        source,
        ['type', 'interaction_id', 'interactionId'],
        `${context}: malformed source`,
      );
      const interactionId =
        typeof source.interaction_id === 'string' ? source.interaction_id : source.interactionId;
      if (typeof interactionId !== 'string' || interactionId.length === 0) {
        throw new Error(`${context}: source missing interaction_id`);
      }
      return { type: 'interaction', interaction_id: interactionId };
    }
    case 'callback':
      requireOnlyKeys(source, ['type'], `${context}: malformed source`);
      return { type: 'callback' };
    case 'external': {
      requireOnlyKeys(source, ['type', 'source_id', 'sourceId'], `${context}: malformed source`);
      const sourceId = typeof source.source_id === 'string' ? source.source_id : source.sourceId;
      if (typeof sourceId !== 'string' || sourceId.length === 0) {
        throw new Error(`${context}: source missing source_id`);
      }
      return { type: 'external', source_id: sourceId };
    }
    default:
      throw new Error(`${context}: unsupported source type`);
  }
}

function parseEventPayload(raw: unknown, context: string): EventEnvelope['payload'] {
  const payload = requireRecord(raw, `${context}: missing payload`);
  const type = requireStringField(payload, 'type', `${context}: payload missing type`);
  // Fail closed on an unrecognized event type: validate the full record
  // against the generated `AgentEvent` inventory via `isKnownEvent` instead
  // of blindly casting an arbitrary record. An unknown discriminant is a
  // malformed/forward-incompatible wire shape — mirroring session.ts and the
  // TS SDK's parseCoreEvent policy, with the same code for a type outside
  // the inventory (`UNKNOWN_EVENT_TYPE`).
  const event = foldUnknownSkillResolutionReason(payload as { type: string });
  if (!isKnownEvent(event)) {
    throw refusedEventError(type, `${context}: unknown event type "${type}"`);
  }
  return event as EventEnvelope['payload'];
}

function parseEventEnvelope(raw: unknown, context: string): EventEnvelope {
  const record = requireRecord(raw, `${context}: malformed envelope`);
  const payload = parseEventPayload(record.payload, context);
  const envelope: EventEnvelope = {
    event_id: requireStringField(
      record,
      'event_id',
      `${context}: missing event_id`,
    ),
    source: normalizeEventSourceIdentity(record.source, context),
    seq: requireNumberField(record, 'seq', `${context}: missing seq`),
    timestamp_ms: requireNumberField(
      record,
      'timestamp_ms',
      `${context}: missing timestamp_ms`,
    ),
    payload,
  };
  const mobId = optionalNonEmptyStringField(record, 'mob_id', `${context}: mob_id must be string`);
  if (mobId !== undefined) envelope.mob_id = mobId;
  const agentIdentity = optionalNonEmptyStringField(
    record,
    'agent_identity',
    `${context}: agent_identity must be string`,
  );
  if (agentIdentity !== undefined) envelope.agent_identity = agentIdentity;
  const memberRef = optionalNonEmptyStringField(
    record,
    'member_ref',
    `${context}: member_ref must be string`,
  );
  if (memberRef !== undefined) envelope.member_ref = memberRef;
  const cursor = record.cursor;
  if (cursor != null) {
    if (typeof cursor !== 'string' && typeof cursor !== 'number') {
      throw new Error(`${context}: cursor must be string or number`);
    }
    envelope.cursor = cursor;
  }
  return envelope;
}

function parseMemberEventItem(raw: unknown, context: string): MemberEventItem {
  // K19: a lagged receiver arrives as the generated `stream_truncated`
  // envelope; every item is a full EventEnvelope, parsed fail-closed.
  return parseEventEnvelope(raw, context);
}

function parseAttributedSource(raw: unknown, context: string): AgentRuntimeId {
  const source = requireRecord(raw, `${context}: missing source`);
  const identity = requireStringField(source, 'identity', `${context}: source missing identity`);
  const generation = requireNonNegativeIntegerField(
    source,
    'generation',
    `${context}: source generation must be a non-negative integer`,
  );
  return { identity, generation };
}

function parseAttributedEventItem(raw: unknown, context: string): AttributedEventItem {
  const record = requireRecord(raw, `${context}: malformed attributed event`);
  const source = parseAttributedSource(record.source, context);
  const role = requireStringField(record, 'role', `${context}: missing role`);
  const attributed = {
    source,
    role,
    envelope: parseEventEnvelope(record.envelope, `${context}: envelope`),
  };
  const sourceFenceToken = optionalNumberField(
    record,
    'source_fence_token',
    `${context}: source_fence_token must be number`,
  );
  return sourceFenceToken === undefined
    ? attributed
    : { ...attributed, source_fence_token: sourceFenceToken };
}

function parseEventItems<T>(
  raw: unknown,
  context: string,
  parseItem: (item: unknown, itemContext: string) => T,
): T[] {
  if (!Array.isArray(raw)) {
    throw new Error(`${context}: events must be a list`);
  }
  return raw.map((item, index) => parseItem(item, `${context}[${index}]`));
}

function parseMobEvent(raw: unknown, context: string): MobEvent {
  const record = requireRecord(raw, `${context}: malformed mob event`);
  return {
    cursor: requireNumberField(record, 'cursor', `${context}: cursor must be number`),
    timestamp: requireStringField(record, 'timestamp', `${context}: missing timestamp`),
    mob_id: requireStringField(record, 'mob_id', `${context}: missing mob_id`),
    kind: requireRecord(record.kind, `${context}: missing kind`),
  };
}

function parseMobEvents(raw: unknown): MobEvent[] {
  return parseEventItems(raw, 'Invalid mob/events response', parseMobEvent);
}

const WIRE_REACHABILITY_VALUES: readonly WireReachability[] = [
  'reachable',
  'stale',
  'unreachable',
  'unknown',
];

const WIRE_MEMBER_PREVIEW_UNAVAILABLE_VALUES: readonly WireMemberPreviewUnavailable[] = [
  'observation_deadline',
  'read_failed',
  'session_absent',
  'not_observed_while_retiring',
  'store_refused',
];

/**
 * The typed reason a member-status read carries no observed preview. Absent
 * (or `null`) means `output_preview`/`tokens_used` are observations; a value
 * outside the closed vocabulary fails closed.
 */
function parseWireMemberPreviewUnavailable(
  raw: unknown,
): WireMemberPreviewUnavailable | undefined {
  if (raw == null) {
    return undefined;
  }
  if (
    typeof raw === 'string' &&
    WIRE_MEMBER_PREVIEW_UNAVAILABLE_VALUES.includes(raw as WireMemberPreviewUnavailable)
  ) {
    return raw as WireMemberPreviewUnavailable;
  }
  throw new Error(
    'Invalid mob member_status response: preview_unavailable must be a valid preview-unavailable reason',
  );
}

const WIRE_MEMBER_REGISTRATION_HOOK_CALL_VALUES: readonly WireMemberRegistrationHookCall[] = [
  'select_destination',
  'select_agent_mandate',
  'prepare_member_surface',
  'verify_member_surface',
];

/**
 * The registration hook call that refused a restored member's registration.
 * Absent (or `null`) means no host refused the member; a value outside the
 * closed vocabulary fails closed.
 */
function parseWireMemberRegistrationRefusal(
  raw: unknown,
): WireMemberRegistrationHookCall | undefined {
  if (raw == null) {
    return undefined;
  }
  if (
    typeof raw === 'string' &&
    WIRE_MEMBER_REGISTRATION_HOOK_CALL_VALUES.includes(raw as WireMemberRegistrationHookCall)
  ) {
    return raw as WireMemberRegistrationHookCall;
  }
  throw new Error(
    'Invalid mob member_status response: registration_refusal must be a valid registration hook call',
  );
}

const WIRE_MEMBER_CUSTODY_RESTORE_VALUES: readonly WireMemberCustodyRestore[] = [
  'startup_binding',
  'cleanup_delivery',
];

const WIRE_MEMBER_CUSTODY_DEFERRAL_CAUSE_VALUES: readonly WireMemberCustodyDeferralCause[] = [
  'served_elsewhere',
  'hosting_unavailable',
  'durable_tail_unprovable',
  'store_unavailable',
  'store_unreadable',
];

/**
 * The member's custody restore a mob start deferred: which restore, and the
 * cause its last attempt met. Absent (or `null`) means no restore is
 * deferred. The field is advisory and its vocabularies may grow: a restore or
 * cause this SDK does not know reads as `{ unknown: <value> }`, and a field
 * it does not know is ignored, so a newer server never fails the read. A
 * value that is not an object, or a restore or cause that is not a string,
 * is malformed and fails closed.
 */
function parseWireMemberCustodyDeferral(raw: unknown): MobMemberCustodyDeferral | undefined {
  if (raw == null) {
    return undefined;
  }
  if (typeof raw !== 'object' || Array.isArray(raw)) {
    throw new Error('Invalid mob member_status response: custody_deferred must be an object');
  }
  const record = raw as Record<string, unknown>;
  const restore = record.restore;
  if (typeof restore !== 'string') {
    throw new Error(
      'Invalid mob member_status response: custody_deferred.restore must be a string',
    );
  }
  const cause = record.cause;
  if (typeof cause !== 'string') {
    throw new Error('Invalid mob member_status response: custody_deferred.cause must be a string');
  }
  return {
    restore: WIRE_MEMBER_CUSTODY_RESTORE_VALUES.includes(restore as WireMemberCustodyRestore)
      ? (restore as WireMemberCustodyRestore)
      : { unknown: restore },
    cause: WIRE_MEMBER_CUSTODY_DEFERRAL_CAUSE_VALUES.includes(
      cause as WireMemberCustodyDeferralCause,
    )
      ? (cause as WireMemberCustodyDeferralCause)
      : { unknown: cause },
  };
}

function parseWireReachability(raw: unknown, field: string): WireReachability | undefined {
  if (raw == null) {
    return undefined;
  }
  if (
    typeof raw === 'string' &&
    WIRE_REACHABILITY_VALUES.includes(raw as WireReachability)
  ) {
    return raw as WireReachability;
  }
  throw new Error(
    `Invalid mob member_status response: ${field} must be a valid reachability`,
  );
}

function parseMemberLifecycleCapabilities(
  raw: unknown,
): WireMemberLifecycleCapabilities | undefined {
  if (raw == null) {
    return undefined;
  }
  const record = requireRecord(
    raw,
    'Invalid mob member_status response: lifecycle_capabilities must be object',
  );
  return {
    transcript_edits: requireBooleanField(
      record,
      'transcript_edits',
      'Invalid mob member_status response: lifecycle_capabilities.transcript_edits must be boolean',
    ),
    revisions: requireBooleanField(
      record,
      'revisions',
      'Invalid mob member_status response: lifecycle_capabilities.revisions must be boolean',
    ),
    resume_after_restart: requireBooleanField(
      record,
      'resume_after_restart',
      'Invalid mob member_status response: lifecycle_capabilities.resume_after_restart must be boolean',
    ),
  };
}

const WIRE_MEMBER_RUN_STATES: readonly WireMemberProgressSnapshot['run_state'][] = [
  'idle',
  'run_open',
  'unknown',
];
const WIRE_MEMBER_PROGRESS_EVENTS: readonly WireMemberProgressSnapshot['last_progress_event'][] = [
  'execution_advanced',
  'became_idle',
  'unchanged',
];
const WIRE_MEMBER_HEALTH_CLASSES: readonly WireMemberProgressSnapshot['health'][] = [
  'healthy',
  'degraded',
  'wedged',
  'unknown',
];

function parseMemberProgressSnapshot(raw: unknown): WireMemberProgressSnapshot | undefined {
  if (raw == null) {
    return undefined;
  }
  const record = requireRecord(
    raw,
    'Invalid mob member_status response: progress must be object',
  );
  const runState = requireStringField(
    record,
    'run_state',
    'Invalid mob member_status response: progress.run_state must be string',
  );
  if (
    !WIRE_MEMBER_RUN_STATES.includes(
      runState as WireMemberProgressSnapshot['run_state'],
    )
  ) {
    throw new Error(
      'Invalid mob member_status response: progress.run_state must be a valid run state',
    );
  }
  const lastProgressEvent = requireStringField(
    record,
    'last_progress_event',
    'Invalid mob member_status response: progress.last_progress_event must be string',
  );
  if (
    !WIRE_MEMBER_PROGRESS_EVENTS.includes(
      lastProgressEvent as WireMemberProgressSnapshot['last_progress_event'],
    )
  ) {
    throw new Error(
      'Invalid mob member_status response: progress.last_progress_event must be a valid progress event',
    );
  }
  const health = requireStringField(
    record,
    'health',
    'Invalid mob member_status response: progress.health must be string',
  );
  if (
    !WIRE_MEMBER_HEALTH_CLASSES.includes(
      health as WireMemberProgressSnapshot['health'],
    )
  ) {
    throw new Error(
      'Invalid mob member_status response: progress.health must be a valid health class',
    );
  }
  return {
    run_state: runState as WireMemberProgressSnapshot['run_state'],
    in_flight_work: requireNonNegativeIntegerField(
      record,
      'in_flight_work',
      'Invalid mob member_status response: progress.in_flight_work must be a non-negative integer',
    ),
    last_progress_at_ms: requireNonNegativeIntegerField(
      record,
      'last_progress_at_ms',
      'Invalid mob member_status response: progress.last_progress_at_ms must be a non-negative integer',
    ),
    last_progress_event:
      lastProgressEvent as WireMemberProgressSnapshot['last_progress_event'],
    health: health as WireMemberProgressSnapshot['health'],
  };
}

const WIRE_NON_PORTABLE_RESOURCE_KINDS: readonly WireNonPortableResourceKind[] = [
  'rust_bundles',
  'per_spawn_external_tools',
  'mob_default_external_tools',
  'default_llm_client_override',
  'host_surface_mcp_allowlist',
  'workgraph_tools',
];

function parseNonPortableDisabled(raw: unknown): WireNonPortableResourceKind[] | undefined {
  if (raw == null) {
    return undefined;
  }
  if (
    !Array.isArray(raw) ||
    raw.some(
      (entry) =>
        typeof entry !== 'string' ||
        !WIRE_NON_PORTABLE_RESOURCE_KINDS.includes(entry as WireNonPortableResourceKind),
    )
  ) {
    throw new Error(
      'Invalid mob member_status response: non_portable_disabled must contain valid resource kinds',
    );
  }
  return raw as WireNonPortableResourceKind[];
}

function parseMobMemberSnapshot(raw: unknown): MobMemberSnapshot {
  const snapshot = requireRecord(
    raw,
    'Invalid mob member_status response: malformed envelope',
  ) as Partial<WireMobMemberStatusResult> & Record<string, unknown>;
  const currentSessionId = optionalStringField(
    snapshot,
    'current_session_id',
    'Invalid mob member_status response: current_session_id must be string',
  );
  const result: MobMemberSnapshot = {
    status: parseWireMobMemberStatus(
      snapshot.status,
      'Invalid mob member_status response: missing status',
    ),
    // The opaque member handle is runtime-owned: read it from the payload
    // rather than synthesizing it client-side from {mobId, agentIdentity}.
    member_ref: requireStringField(
      snapshot,
      'member_ref',
      'Invalid mob member_status response: missing member_ref',
    ),
    output_preview: optionalStringField(
      snapshot,
      'output_preview',
      'Invalid mob member_status response: output_preview must be string',
    ),
    error: optionalStringField(
      snapshot,
      'error',
      'Invalid mob member_status response: error must be string',
    ),
    tokens_used: requireNonNegativeIntegerField(
      snapshot,
      'tokens_used',
      'Invalid mob member_status response: tokens_used must be number',
    ),
    is_final: requireBooleanField(
      snapshot,
      'is_final',
      'Invalid mob member_status response: is_final must be boolean',
    ),
    kickoff: optionalRecordField(
      snapshot,
      'kickoff',
      'Invalid mob member_status response: kickoff must be object',
    ),
  };
  if (currentSessionId !== undefined) {
    result.current_session_id = currentSessionId;
  }
  const peerConnectivity = parseMobPeerConnectivity(snapshot.peer_connectivity);
  if (peerConnectivity !== undefined) {
    result.peer_connectivity = peerConnectivity;
  }
  const resolvedCapabilities = parseResolvedModelCapabilities(
    snapshot.resolved_capabilities,
  );
  if (resolvedCapabilities !== undefined) {
    result.resolved_capabilities = resolvedCapabilities;
  }
  const progress = parseMemberProgressSnapshot(snapshot.progress);
  if (progress !== undefined) {
    result.progress = progress;
  }
  if (Object.prototype.hasOwnProperty.call(snapshot, 'external_member')) {
    result.external_member = snapshot.external_member;
  }
  const placement = optionalStringField(
    snapshot,
    'placement',
    'Invalid mob member_status response: placement must be string',
  );
  if (placement !== undefined) {
    result.placement = placement;
  }
  const controlReachability = parseWireReachability(
    snapshot.control_reachability,
    'control_reachability',
  );
  if (controlReachability !== undefined) {
    result.control_reachability = controlReachability;
  }
  const commsReachability = parseWireReachability(
    snapshot.comms_reachability,
    'comms_reachability',
  );
  if (commsReachability !== undefined) {
    result.comms_reachability = commsReachability;
  }
  if (snapshot.last_seen_ms != null) {
    result.last_seen_ms = requireNonNegativeIntegerField(
      snapshot,
      'last_seen_ms',
      'Invalid mob member_status response: last_seen_ms must be a non-negative integer',
    );
  }
  const freshnessReason = optionalStringField(
    snapshot,
    'freshness_reason',
    'Invalid mob member_status response: freshness_reason must be string',
  );
  if (freshnessReason !== undefined) {
    result.freshness_reason = freshnessReason;
  }
  const lifecycleCapabilities = parseMemberLifecycleCapabilities(
    snapshot.lifecycle_capabilities,
  );
  if (lifecycleCapabilities !== undefined) {
    result.lifecycle_capabilities = lifecycleCapabilities;
  }
  const nonPortableDisabled = parseNonPortableDisabled(snapshot.non_portable_disabled);
  if (nonPortableDisabled !== undefined) {
    result.non_portable_disabled = nonPortableDisabled;
  }
  const previewUnavailable = parseWireMemberPreviewUnavailable(snapshot.preview_unavailable);
  if (previewUnavailable !== undefined) {
    result.preview_unavailable = previewUnavailable;
  }
  const registrationRefusal = parseWireMemberRegistrationRefusal(snapshot.registration_refusal);
  if (registrationRefusal !== undefined) {
    result.registration_refusal = registrationRefusal;
  }
  const custodyDeferred = parseWireMemberCustodyDeferral(snapshot.custody_deferred);
  if (custodyDeferred !== undefined) {
    result.custody_deferred = custodyDeferred;
  }
  return result;
}

const WIRE_MOB_RESPAWN_OUTCOMES: readonly MobRespawnResult['status'][] = [
  'completed',
  'topology_restore_failed',
];

function parseMobRespawnResult(raw: unknown): MobRespawnResult {
  const result = requireRecord(raw, 'Invalid mob respawn response: malformed envelope') as Partial<
    WireMobRespawnResult
  > &
    Record<string, unknown>;
  const status = requireStringField(
    result,
    'status',
    'Invalid mob respawn response: missing status',
  );
  if (!WIRE_MOB_RESPAWN_OUTCOMES.includes(status as MobRespawnResult['status'])) {
    throw new Error('Invalid mob respawn response: invalid status');
  }
  const respawnStatus = status as MobRespawnResult['status'];
  const receipt = requireRecord(result.receipt, 'Invalid mob respawn response: missing receipt');
  const memberRef = requireStringField(
    receipt,
    'member_ref',
    'Invalid mob respawn response: receipt missing member_ref',
  );
  const identity = requireStringField(
    receipt,
    'identity',
    'Invalid mob respawn response: receipt missing identity',
  );
  return {
    status: respawnStatus,
    receipt: {
      agent_identity: identity,
      member_ref: memberRef,
    },
    failed_peer_ids: optionalStringArrayField(
      result,
      'failed_peer_ids',
      'Invalid mob respawn response: failed_peer_ids must be string list',
    ),
  };
}

function parseMemberDeliveryReceipt(
  raw: unknown,
  expectedMobId: string,
  expectedAgentIdentity: string,
): MemberDeliveryReceipt {
  const receipt = requireRecord(
    raw,
    'Invalid mob member delivery response: malformed envelope',
  ) as Partial<WireMobMemberSendResult> & Record<string, unknown>;
  const mobId = requireStringField(
    receipt,
    'mob_id',
    'Invalid mob member delivery response: missing mob_id',
  );
  if (mobId !== expectedMobId) {
    throw new Error('Invalid mob member delivery response: mob_id mismatch');
  }
  const agentIdentity = requireStringField(
    receipt,
    'agent_identity',
    'Invalid mob member delivery response: missing agent_identity',
  );
  if (agentIdentity !== expectedAgentIdentity) {
    throw new Error('Invalid mob member delivery response: agent_identity mismatch');
  }
  const parsed: MemberDeliveryReceipt = {
    agent_identity: agentIdentity,
    member_ref: requireStringField(
      receipt,
      'member_ref',
      'Invalid mob member delivery response: missing member_ref',
    ),
    handling_mode: parseWireHandlingMode(
      receipt.handling_mode,
      'Invalid mob member delivery response: missing handling_mode',
    ),
  };
  if (receipt.admission !== undefined && receipt.admission !== null) {
    parsed.admission = parseMemberInputAdmission(receipt.admission);
  }
  return parsed;
}

function parseMemberInputAdmission(raw: unknown): MemberInputAdmission {
  const context = 'Invalid mob member delivery response: invalid admission';
  const admission = requireRecord(raw, context);
  return {
    session_id: requireStringField(admission, 'session_id', context),
    input_id: requireStringField(admission, 'input_id', context),
  };
}

function parseMobHelperResult(raw: unknown, context: string): MobHelperResult {
  const result = requireRecord(raw, `${context}: malformed envelope`) as Partial<
    WireMobHelperResult
  > &
    Record<string, unknown>;
  const output = requirePresentStringField(result, 'output', `${context}: output must be string`);
  const tokensUsed = requireNonNegativeIntegerField(
    result,
    'tokens_used',
    `${context}: tokens_used must be number`,
  );
  const agentIdentity = requireStringField(
    result,
    'agent_identity',
    `${context}: missing agent_identity`,
  );
  const memberRef = requireStringField(result, 'member_ref', `${context}: missing member_ref`);
  const boundedResult = requireRecord(
    result.bounded_result,
    `${context}: bounded_result must be object`,
  );
  const status = requireStringField(
    boundedResult,
    'status',
    `${context}: bounded_result missing status`,
  );
  const statuses = new Set([
    'completed',
    'completed_truncated',
    'failed',
    'failed_truncated',
    'in_progress',
    'in_progress_truncated',
    'unavailable',
    'unavailable_truncated',
  ]);
  if (!statuses.has(status)) {
    throw new Error(`${context}: unsupported bounded_result status ${status}`);
  }
  const usage = requireRecord(result.usage, `${context}: usage must be object`);
  const providerAccounting = usage.provider_accounting == null
    ? undefined
    : (() => {
        const accounting = requireRecord(
          usage.provider_accounting,
          `${context}: usage.provider_accounting must be object`,
        );
        const provider = requireStringField(
          accounting,
          'provider',
          `${context}: usage.provider_accounting missing provider`,
        );
        const convention = requireStringField(
          accounting,
          'convention',
          `${context}: usage.provider_accounting missing convention`,
        );
        const aggregation = requireStringField(
          accounting,
          'aggregation',
          `${context}: usage.provider_accounting missing aggregation`,
        );
        if (!['anthropic', 'openai', 'gemini', 'self_hosted', 'other'].includes(provider)) {
          throw new Error(`${context}: unsupported usage.provider_accounting provider ${provider}`);
        }
        if (![
          'anthropic_disjoint_input_components',
          'open_ai_input_includes_cached_subset',
          'gemini_prompt_includes_cached_subset',
          'open_ai_compatible_prompt_includes_cache_details',
          'host_declared_inclusive_input_total',
        ].includes(convention)) {
          throw new Error(`${context}: unsupported usage.provider_accounting convention ${convention}`);
        }
        if (![
          'sum_disjoint_provider_components',
          'provider_inclusive_input_total',
        ].includes(aggregation)) {
          throw new Error(`${context}: unsupported usage.provider_accounting aggregation ${aggregation}`);
        }
        return {
          provider,
          model: requireStringField(
            accounting,
            'model',
            `${context}: usage.provider_accounting missing model`,
          ),
          presented_tokens: requireNonNegativeIntegerField(
            accounting,
            'presented_tokens',
            `${context}: usage.provider_accounting.presented_tokens must be number`,
          ),
          convention,
          aggregation,
        } as ProviderTokenAccounting;
      })();
  const retirementError = optionalStringField(
    result,
    'retirement_error',
    `${context}: retirement_error must be string`,
  );
  return {
    output,
    tokens_used: tokensUsed,
    agent_identity: agentIdentity,
    member_ref: memberRef,
    bounded_result: {
      label: requireStringField(
        boundedResult,
        'label',
        `${context}: bounded_result missing label`,
      ),
      status: status as MobHelperResult['bounded_result']['status'],
      text: requirePresentStringField(
        boundedResult,
        'text',
        `${context}: bounded_result missing text`,
      ),
    },
    session_id: requireStringField(result, 'session_id', `${context}: missing session_id`),
    usage: {
      input_tokens: requireNonNegativeIntegerField(
        usage,
        'input_tokens',
        `${context}: usage.input_tokens must be number`,
      ),
      output_tokens: requireNonNegativeIntegerField(
        usage,
        'output_tokens',
        `${context}: usage.output_tokens must be number`,
      ),
      ...(usage.cache_creation_tokens != null
        ? {
            cache_creation_tokens: requireNonNegativeIntegerField(
              usage,
              'cache_creation_tokens',
              `${context}: usage.cache_creation_tokens must be number`,
            ),
          }
        : {}),
      ...(usage.cache_read_tokens != null
        ? {
            cache_read_tokens: requireNonNegativeIntegerField(
              usage,
              'cache_read_tokens',
              `${context}: usage.cache_read_tokens must be number`,
            ),
          }
        : {}),
      ...(usage.reasoning_tokens != null
        ? {
            reasoning_tokens: requireNonNegativeIntegerField(
              usage,
              'reasoning_tokens',
              `${context}: usage.reasoning_tokens must be number`,
            ),
          }
        : {}),
      ...(providerAccounting !== undefined
        ? { provider_accounting: providerAccounting }
        : {}),
    },
    turns: requireNonNegativeIntegerField(result, 'turns', `${context}: turns must be number`),
    tool_calls: requireNonNegativeIntegerField(
      result,
      'tool_calls',
      `${context}: tool_calls must be number`,
    ),
    ...(retirementError !== undefined ? { retirement_error: retirementError } : {}),
  };
}

function parseMobFlowStatusResult(raw: unknown): FlowStatus | null {
  const context = 'Invalid mob flow_status response';
  const record = requireRecord(raw, `${context}: malformed envelope`) as Partial<
    WireMobFlowStatusResult
  > &
    Record<string, unknown>;
  if (!Object.prototype.hasOwnProperty.call(record, 'run')) {
    throw new Error(`${context}: missing run`);
  }
  if (record.run == null) {
    return null;
  }
  const run = requireRecord(record.run, `${context}: run must be object`);
  return {
    ...run,
    run_id: requireStringField(run, 'run_id', `${context}: run missing run_id`),
    status: requireStringField(run, 'status', `${context}: run missing status`),
    execution_binding: record.execution_binding ?? null,
  };
}

/** Capability-bearing handle for one mob member. */
export class Member {
  private mobId: string;
  private agentIdentity: string;
  private bindings: MobWasmBindings;

  constructor(mobId: string, agentIdentity: string, bindings: MobWasmBindings) {
    this.mobId = mobId;
    this.agentIdentity = agentIdentity;
    this.bindings = bindings;
  }

  async send(
    content: ContentInput,
    handlingMode: HandlingMode = 'queue',
    renderMetadata?: RenderMetadata,
  ): Promise<MemberDeliveryReceipt> {
    const json = await this.bindings.mob_member_send(
      this.mobId,
      this.agentIdentity,
      JSON.stringify({
        content,
        handling_mode: handlingMode,
        render_metadata: renderMetadata,
      }),
    );
    return parseMemberDeliveryReceipt(
      parseJsonPayload(json, 'Invalid mob member delivery response'),
      this.mobId,
      this.agentIdentity,
    );
  }

  async subscribe(): Promise<EventSubscription<MemberEventItem>> {
    const streamId = await this.bindings.mob_member_subscribe(this.mobId, this.agentIdentity);
    return new EventSubscription<MemberEventItem>(
      () => this.bindings.poll_subscription(streamId),
      (raw) =>
        parseEventItems(raw, 'Invalid mob member subscription event', parseMemberEventItem),
      () => this.bindings.close_subscription(streamId),
    );
  }
}

/** A mob instance — a group of agents with shared orchestration. */
export class Mob {
  /** The mob's unique identifier. */
  readonly mobId: string;

  private bindings: MobWasmBindings;

  /** @internal — use MeerkatRuntime.createMob() instead. */
  constructor(mobId: string, bindings: MobWasmBindings) {
    this.mobId = mobId;
    this.bindings = bindings;
  }

  /** Spawn one or more agents into the mob. */
  async spawn(specs: SpawnSpec[]): Promise<SpawnResult[]> {
    let json: string;
    try {
      json = await this.bindings.mob_spawn(
        this.mobId,
        JSON.stringify(specs.map(spawnSpecPayload)),
      );
    } catch (error) {
      throw MeerkatError.fromWasm(error);
    }
    const parsed = parseJsonPayload(json, 'Invalid mob spawn response');
    if (!Array.isArray(parsed)) {
      throw new Error('Invalid mob spawn response: results must be a list');
    }
    return parsed.map((entry) => normalizeSpawnManyEntry(entry, this.mobId));
  }

  /** Retire an agent from the mob. */
  async retire(agentIdentity: string): Promise<void> {
    await this.bindings.mob_retire(this.mobId, agentIdentity);
  }

  /**
   * Release an idle member.
   *
   * On a host that keeps durable sessions a release closes the member's live
   * session and its next delivery wakes it. The browser runtime keeps no
   * durable sessions, so here the call closes nothing: the member stays
   * live, and the call resolves once the member is idle. While the member
   * has work in flight it rejects with a {@link MeerkatError} whose `data`
   * is `{ kind: 'mob_lifecycle_operation_pending', retryable: true, ... }`.
   */
  async releaseMember(agentIdentity: string): Promise<void> {
    try {
      await this.bindings.mob_release_member(this.mobId, agentIdentity);
    } catch (error) {
      throw MeerkatError.fromWasm(error);
    }
  }

  /** Wire two agents for comms trust. */
  async wire(member: string, peer: MobPeerTarget): Promise<void> {
    if (typeof peer === 'string') {
      await this.bindings.mob_wire(this.mobId, member, peer);
      return;
    }
    await this.bindings.mob_wire_peer(this.mobId, member, JSON.stringify(peer));
  }

  /**
   * Resolve a member's cross-mob peer target as an opaque JSON `PeerTarget`.
   *
   * Cross-mob wiring needs the peer's comms public key + in-proc address, which
   * the runtime resolves server-side. Pass the result to {@link wireToPeer} on
   * the mob whose member should trust this one.
   */
  async crossMobPeerTarget(member: string): Promise<string> {
    return this.bindings.mob_member_peer_target(this.mobId, member);
  }

  /**
   * Install trust from a local member to a peer in another mob, using a target
   * obtained from that mob's {@link crossMobPeerTarget}.
   */
  async wireToPeer(member: string, peerTargetJson: string): Promise<void> {
    await this.bindings.mob_wire_peer(this.mobId, member, peerTargetJson);
  }

  /** Remove comms trust between two agents. */
  async unwire(member: string, peer: MobPeerTarget): Promise<void> {
    if (typeof peer === 'string') {
      await this.bindings.mob_unwire(this.mobId, member, peer);
      return;
    }
    await this.bindings.mob_unwire_peer(this.mobId, member, JSON.stringify(peer));
  }

  /** List all members in the mob. */
  async listMembers(): Promise<MobMember[]> {
    const json = await this.bindings.mob_list_members(this.mobId);
    const parsed = parseJsonPayload(json, 'Invalid mob list_members response');
    if (!Array.isArray(parsed)) {
      throw new Error('Invalid mob list_members response: members must be a list');
    }
    return parsed.map((rawMember, index) => {
      const member = requireRecord(
        rawMember,
        `Invalid mob list_members entry ${index}: malformed member`,
      );
      if (typeof member.agent_identity !== 'string' || member.agent_identity.length === 0) {
        throw new Error('Invalid mob list_members entry: missing agent_identity');
      }
      const agentIdentity = member.agent_identity;
      const memberRef =
        typeof member.member_ref === 'string' && member.member_ref.length > 0
          ? member.member_ref
          : '';
      if (!memberRef) {
        throw new Error('Invalid mob list_members entry: missing member_ref');
      }
      const profile = typeof member.role === 'string' && member.role.length > 0
        ? member.role
        : undefined;
      if (!profile) {
        throw new Error('Invalid mob list_members entry: missing role');
      }
      return {
        agent_identity: agentIdentity,
        member_ref: memberRef,
        profile,
        peer_id: member.peer_id != null ? String(member.peer_id) : undefined,
        external_peer_specs:
          member.external_peer_specs && typeof member.external_peer_specs === 'object'
            ? Object.fromEntries(
                Object.entries(member.external_peer_specs as Record<string, unknown>).map(
                  ([key, value]) => [key, (value ?? {}) as Record<string, unknown>],
                ),
              )
            : undefined,
        runtime_mode: member.runtime_mode != null ? String(member.runtime_mode) : undefined,
        wired_to: Array.isArray(member.wired_to)
          ? member.wired_to.map((peer) => String(peer))
          : undefined,
        labels:
          member.labels && typeof member.labels === 'object'
            ? Object.fromEntries(
                Object.entries(member.labels as Record<string, unknown>).map(([key, value]) => [key, String(value)]),
              )
            : undefined,
        status: member.status != null ? String(member.status) : undefined,
        error: member.error != null ? String(member.error) : undefined,
        is_final: member.is_final != null ? Boolean(member.is_final) : undefined,
        kickoff:
          member.kickoff && typeof member.kickoff === 'object'
            ? (member.kickoff as Record<string, unknown>)
            : undefined,
      };
    });
  }

  /** Append one ordinary durable ordered System message to a member session. */
  async appendSystemContext(
    agentIdentity: string,
    options: AppendSystemContextOptions,
  ): Promise<MobAppendSystemContextResult> {
    const json = await this.bindings.mob_append_system_context(
      this.mobId,
      agentIdentity,
      JSON.stringify({
        text: options.text,
        source: options.source,
        idempotency_key: options.idempotencyKey,
      }),
    );
    return parseMobAppendSystemContextResult(
      parseJsonPayload(json, 'Invalid mob append_system_context response'),
    );
  }

  /** Get a capability-bearing handle for one member. */
  member(agentIdentity: string): Member {
    return new Member(this.mobId, agentIdentity, this.bindings);
  }

  /** Retire and re-spawn an agent with the same profile. Returns a result envelope with receipt. */
  async respawn(
    agentIdentity: string,
    initialMessage?: string | ContentBlock[],
  ): Promise<MobRespawnResult> {
    // K19: the initial message crosses the WASM boundary as the tagged
    // content-input wire shape — the tag is the discriminator, never JSON
    // shape-sniffing of a raw string.
    const payload =
      initialMessage != null
        ? serializePromptContentInput(initialMessage)
        : undefined;
    let json: string;
    try {
      json = await this.bindings.mob_respawn(this.mobId, agentIdentity, payload);
    } catch (error) {
      throw MeerkatError.fromWasm(error);
    }
    return parseMobRespawnResult(parseJsonPayload(json, 'Invalid mob respawn response'));
  }

  /** Force-cancel an active member turn. */
  async forceCancel(agentIdentity: string): Promise<void> {
    await this.bindings.mob_force_cancel(this.mobId, agentIdentity);
  }

  /**
   * Stop one exact run of a member (run-fenced Stop) and terminalize its
   * contributors. A stale `runId` resolves to a `not_current` receipt.
   */
  async stopMemberRun(
    agentIdentity: string,
    runId: string,
    reason: string,
  ): Promise<WireRunStopReceipt> {
    let json: string;
    try {
      json = await this.bindings.mob_stop_member_run(this.mobId, agentIdentity, runId, reason);
    } catch (error) {
      throw MeerkatError.fromWasm(error);
    }
    return parseRunStopReceipt(JSON.parse(json));
  }

  /** Read the current execution snapshot for a member. */
  async memberStatus(agentIdentity: string): Promise<MobMemberSnapshot> {
    const json = await this.bindings.mob_member_status(this.mobId, agentIdentity);
    return parseMobMemberSnapshot(
      parseJsonPayload(json, 'Invalid mob member_status response'),
    );
  }

  /**
   * Read what a member was sent, without content: the `mob/member_inbox`
   * answer.
   *
   * The answer's five parts are `queued` (the items the member's comms
   * queue holds), `waiting` and `running` (its admitted inputs), `delivered`
   * (the hand-offs the queue keeps) and `ended` (the most recently ended
   * inputs: at most `endedTail` of them, 16 when left out, never more than
   * 512); `senders` counts per sender.
   *
   * Each part, and each of a sender's counts (`queued`, `waiting`,
   * `running`, `delivered_kept`), is in one of three states:
   * `{ state: "observed", value }`, `{ state: "not_observed", cause }` (it
   * could not be read; nothing is said of its value) or
   * `{ state: "hidden" }`. A part that is not observed is never an empty
   * list or a zero: read a part with `memberInboxPartValue`, which answers
   * `undefined` for both other states. `senders` is left out when nothing a
   * sender is counted in was read; that is not the empty list. The answer
   * holds no total.
   *
   * The read is made with no caller member: the mob's member tool audience
   * is asked as for any call made by no member of the mob. A mob without an
   * audience answers `completeness` `complete`. With one, the answer says
   * `may_be_incomplete` unless the host's audience says such a call is shown
   * every member, and it does not say whether anything was left out
   * (`memberInboxIsComplete` is true only for `complete`). A member the
   * audience hides and a member the mob does not hold are refused with the
   * same error; `listMembers` and `memberStatus` do not ask the audience, so
   * a member they list can be refused here as not found. An answer whose part
   * names no known state throws, and so does an `endedTail` that is not a
   * whole number from 0 to 4294967295, before the runtime is called.
   */
  async memberInbox(
    agentIdentity: string,
    options?: { endedTail?: number },
  ): Promise<MobMemberInboxResult> {
    const endedTail = options?.endedTail ?? undefined;
    if (
      endedTail !== undefined &&
      (typeof endedTail !== 'number' ||
        !Number.isInteger(endedTail) ||
        endedTail < 0 ||
        endedTail > 0xffff_ffff)
    ) {
      throw new Error(
        'Invalid mob member_inbox request: endedTail must be a whole number from 0 to 4294967295',
      );
    }
    const json = await this.bindings.mob_member_inbox(this.mobId, agentIdentity, endedTail);
    const context = 'Invalid mob member_inbox response';
    return parseMemberInbox(parseJsonPayload(json, context), context);
  }

  /**
   * Spawn a short-lived helper and return its terminal result.
   *
   * `agentIdentity` is required: the surface does not allocate member
   * identity (#115) — the runtime fails closed without it.
   */
  async spawnHelper(
    prompt: string,
    options: MobHelperOptions,
  ): Promise<MobHelperResult> {
    let json: string;
    try {
      json = await this.bindings.mob_spawn_helper(
        this.mobId,
        JSON.stringify({
          prompt,
          result_label: options.resultLabel,
          max_text_bytes: options.maxTextBytes,
          agent_identity: options.agentIdentity,
          // Canonical wire field is `role_name` (the WASM helper structs +
          // TS/Python SDKs all consume `role_name`); serializing `profile_name`
          // here was silently dropped by the WASM deserializer, so the helper
          // was built with the default profile.
          role_name: options.profileName,
          model_override: options.modelOverride,
          auth_binding: options.authBinding,
          runtime_mode: options.runtimeMode,
          backend: options.backend,
        }),
      );
    } catch (error) {
      throw MeerkatError.fromWasm(error);
    }
    return parseMobHelperResult(
      parseJsonPayload(json, 'Invalid mob spawn_helper response'),
      'Invalid mob spawn_helper response',
    );
  }

  /**
   * Fork a helper from an existing member and return its terminal result.
   *
   * `agentIdentity` is required: the surface does not allocate member
   * identity (#115) — the runtime fails closed without it.
   */
  async forkHelper(
    sourceMemberId: string,
    prompt: string,
    options: MobForkHelperOptions,
  ): Promise<MobHelperResult> {
    let json: string;
    try {
      json = await this.bindings.mob_fork_helper(
        this.mobId,
        JSON.stringify({
          source_member_id: sourceMemberId,
          prompt,
          result_label: options.resultLabel,
          max_text_bytes: options.maxTextBytes,
          agent_identity: options.agentIdentity,
          // Canonical wire field is `role_name` (the WASM helper structs +
          // TS/Python SDKs all consume `role_name`); serializing `profile_name`
          // here was silently dropped by the WASM deserializer, so the helper
          // was built with the default profile.
          role_name: options.profileName,
          model_override: options.modelOverride,
          auth_binding: options.authBinding,
          fork_context: options.forkContext,
          runtime_mode: options.runtimeMode,
          backend: options.backend,
        }),
      );
    } catch (error) {
      throw MeerkatError.fromWasm(error);
    }
    return parseMobHelperResult(
      parseJsonPayload(json, 'Invalid mob fork_helper response'),
      'Invalid mob fork_helper response',
    );
  }

  /** Get mob status. */
  async status(): Promise<MobStatus> {
    const json = await this.bindings.mob_status(this.mobId);
    return parseMobStatusResult(parseJsonPayload(json, 'Invalid mob/status response'));
  }

  /** Perform a lifecycle action (stop, resume, complete, destroy).
   *
   *  Returns the typed {@link MobLifecycleResult} from the WASM boundary
   *  (carrying the typed destroy_report for a destroy action), parsed
   *  fail-closed: a malformed payload throws instead of being dropped. A
   *  refusal `kind` this SDK does not know reads as `{ kind: 'unknown' }`.
   *  A refused action rejects with a {@link MeerkatError}; a destroy that did
   *  not finish has code `mob_destroy_incomplete`, and
   *  `mobDestroyIncompleteReport(error)` reads its report. */
  async lifecycle(action: MobLifecycleAction): Promise<MobLifecycleResult> {
    let json: string;
    try {
      json = await this.bindings.mob_lifecycle(this.mobId, action);
    } catch (error) {
      throw MeerkatError.fromWasm(error);
    }
    const raw = parseJsonPayload(json, 'Invalid mob/lifecycle response');
    if (
      typeof raw !== 'object' ||
      raw === null ||
      typeof (raw as { ok?: unknown }).ok !== 'boolean' ||
      typeof (raw as { mob_id?: unknown }).mob_id !== 'string' ||
      typeof (raw as { action?: unknown }).action !== 'string'
    ) {
      throw new Error('Invalid mob/lifecycle response: missing typed fields');
    }
    const result = raw as MobLifecycleResult;
    if (result.destroy_report === undefined || result.destroy_report === null) {
      return result;
    }
    const destroyReport = parseMobDestroyReport(result.destroy_report);
    if (destroyReport === undefined) {
      throw new Error('Invalid mob/lifecycle response: malformed destroy_report');
    }
    return { ...result, destroy_report: destroyReport };
  }

  /** Get mob events after a cursor. The cursor is an opaque u64-backed string
   *  forwarded verbatim — it MUST NOT be narrowed through Number() (which both
   *  caps it at u32 range and silently resets a non-finite value to 0). */
  async events(afterCursor = '', limit = 100): Promise<MobEvent[]> {
    const json = await this.bindings.mob_events(this.mobId, afterCursor, limit);
    return parseMobEvents(parseJsonPayload(json, 'Invalid mob/events response'));
  }

  /** Run a flow. Returns the run ID. */
  async runFlow(flowId: string, params: Record<string, unknown> = {}): Promise<string> {
    return this.bindings.mob_run_flow(
      this.mobId,
      flowId,
      JSON.stringify(params),
    );
  }

  /** Get flow status. */
  async flowStatus(runId: string): Promise<FlowStatus | null> {
    const json = await this.bindings.mob_flow_status(this.mobId, runId);
    return parseMobFlowStatusResult(parseJsonPayload(json, 'Invalid mob flow_status response'));
  }

  /** Cancel a running flow. */
  async cancelFlow(runId: string): Promise<void> {
    await this.bindings.mob_cancel_flow(this.mobId, runId);
  }

  /** Subscribe to events for a specific member. */
  async subscribeMemberEvents(agentIdentity: string): Promise<EventSubscription<MemberEventItem>> {
    const streamId = await this.bindings.mob_member_subscribe(this.mobId, agentIdentity);
    return new EventSubscription<MemberEventItem>(
      () => this.bindings.poll_subscription(streamId),
      (raw) =>
        parseEventItems(raw, 'Invalid mob member subscription event', parseMemberEventItem),
      () => this.bindings.close_subscription(streamId),
    );
  }

  /** Subscribe to all mob-wide attributed events. */
  async subscribeEvents(): Promise<EventSubscription<AttributedEventItem>> {
    const streamId = await this.bindings.mob_subscribe_events(this.mobId);
    return new EventSubscription<AttributedEventItem>(
      () => this.bindings.poll_subscription(streamId),
      (raw) =>
        parseEventItems(raw, 'Invalid mob attributed subscription event', parseAttributedEventItem),
      () => this.bindings.close_subscription(streamId),
    );
  }

}
