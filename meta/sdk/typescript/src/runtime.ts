/**
 * Meta runtime — the running instance returned by the builder.
 *
 * @example
 * ```ts
 * const rt = await Meta.builder().mob("mob.toml").gateway(bin).build();
 * const handle = rt.mobHandle();
 *
 * const status = await handle.status();
 * console.log(status.contractVersion, status.loadedModules);
 *
 * await rt.shutdown();
 * ```
 */

import { AsyncResource } from "node:async_hooks";
import { request as httpRequest } from "node:http";
import { request as httpsRequest } from "node:https";
import { readFileSync } from "node:fs";
import { randomUUID } from "node:crypto";

import { GatingDecision, GatingMethod } from "./approval-operations.js";
import type { MetaBuilderConfig } from "./builder.js";
import { FilesClient } from "./files.js";
import {
  confirmOrigin, originResult, reserveOrigin,
  type InstructionOriginArchive, type InstructionOriginLink, type InstructionOriginReader,
  type InstructionOriginReservation, type ReserveInstructionOriginOptions,
} from "./instruction-origin.js";
import { RETENTION_KEYS as EVENT_LOG_RETENTION_KEYS } from "./config/event-log.js";
import {
  CallbackDispatcher,
  type DecisionNoticeHandler,
  type ScheduleFireHandler,
  type SessionAgentBuilder,
} from "./agent-builder.js";
import {
  type DecisionDecideOptions,
  type DecisionListOptions,
  type DecisionPresentation,
  decisionDecideParams,
  decisionIngressesOption,
  decisionListParams,
  decisionPresentationWire,
  refuseInsideToolCallback,
} from "./decisions.js";
import {
  agentRefParams,
  createAgentsParams,
  operationRefParams,
  parseAgentDirectoryPage,
  parseAgentPage,
  parseAgentRecord,
  parseAgentToolsPage,
  parseIdentityChangePlan,
  parseIdentityChangesHold,
  parseIdentityOperation,
  parseIdentityOutcome,
  parseIdentityWithdrawn,
  parseLaunchPreview,
  planParams,
  settlePreparationParams,
  toolsReadParams,
  updateAgentParams,
  type AgentChangeOptions,
  type AgentDirectoryPage,
  type AgentPage,
  type AgentRecord,
  type AgentRef,
  type AgentSet,
  type AgentSpec,
  type AgentSummary,
  type AgentToolsOptions,
  type AgentToolsPage,
  type CreateAgents,
  type DirectoryOptions,
  type IdentityChange,
  type IdentityChangeOptions,
  type IdentityChangePlan,
  type IdentityChangeResult,
  type IdentityChangesHold,
  type IdentityOperation,
  type IdentityWithdrawn,
  type InstructionOutcome,
  type LaunchPreview,
  type ListAgentsOptions,
  type OperationRef,
  type UpdateAgent,
  type UpdateAgentOptions,
} from "./identities.js";
import {
  MOB_EVENTS_STALE_CURSOR_CODE,
  EVENT_LOG_CURSOR_REFUSED_CODE,
  EventLogCursorRefusedError,
  CAPABILITY_UNAVAILABLE_CODE,
  CONSOLE_TIMELINE_REPLAY_UNAVAILABLE_CODE,
  STALE_DELIVERY_SCOPE_CODE,
  REGISTERED_SPEC_CHANGED_CODE,
  MEMORY_BACKEND_UNAVAILABLE_CODE,
  STORAGE_RESOLUTION_CODE,
  INIT_IN_PROGRESS_CODE,
  COMPOSITION_PROVENANCE_CODE,
  MEMBER_RELOAD_REQUIRED_CODE,
  MEMBER_RELOAD_REQUIRED_KIND,
  FLOW_ROLE_TARGETS_REFUSED_KIND,
  FLOW_RUN_IDEMPOTENCY_CONFLICT_KIND,
  SYSTEM_ROW_PRUNE_REFUSED_KIND,
  TRANSCRIPT_REVISION_CONFLICT_KIND,
  TOOL_GRANT_REQUEST_REFUSED_KIND,
  MOB_HOST_OUTCOME_UNCERTAIN_KIND,
  REALM_MCP_OUTCOME_UNKNOWN_KIND,
  REALM_MCP_REFUSED_KIND,
  REALM_MCP_UNAVAILABLE_KIND,
  WORKGRAPH_UNAVAILABLE_CODE,
  WORKGRAPH_CONFLICT_CODE,
  IDENTITY_UNRESUMABLE_CODE,
  IDENTITY_HISTORY_UNAVAILABLE_CODE,
  IDENTITY_HOST_ADOPTED_CODE,
  IDENTITY_WAKE_HELD_KINDS,
  IDENTITY_REFUSED_CODE,
  IdentityRefusedError,
  parseIdentityRefusal,
  MOB_HOSTING_REFUSED_CODE,
  MobHostingRefusedError,
  parseMobHostingRefusal,
  CapabilityUnavailableError,
  CompositionProvenanceError,
  ContractMismatchError,
  FlowRoleTargetsNotAppliedError,
  FlowRoleTargetsRefusedError,
  FlowRunIdempotencyConflictError,
  MemberReloadRequiredError,
  SystemRowPruneRefusedError,
  TranscriptRevisionConflictError,
  ToolGrantRequestRefusedError,
  DecisionFieldInvalidError,
  parseDecisionFieldRefusal,
  MobHostOutcomeUncertainError,
  RealmMcpOutcomeUnknownError,
  RealmMcpRefusedError,
  RealmMcpUnavailableError,
  ConsoleTimelineReplayUnavailableError,
  RegisteredSpecChangedError,
  StaleScopeError,
  MemoryBackendUnavailableError,
  MobEventsStaleError,
  NotConnectedError,
  RpcError,
  StorageResolutionError,
  InitInProgressError,
  TransportError,
  TransportReaderFailedError,
  GatewayStartupCleanupError,
  type GatewayCleanup,
  IdentityHistoryUnavailableError,
  IdentityHostAdoptedError,
  IdentityUnresumableError,
  IdentityWakeHeldError,
  InitOutcomeUnknownError,
  PostAdmissionObservationError,
  TurnFailedError,
  TurnNotDeliveredError,
  TurnTrackingUnavailableError,
  TurnUnknownError,
  TurnWaitTimeoutError,
  WaitEndedError,
  WorkGraphUnavailableError,
  WorkGraphConflictError,
  WORK_ORDER_REFUSED_CODE,
  WORK_ORDER_EXCHANGE_REFUSED_CODE,
  WorkOrderRefusedError,
  parseWorkOrderRefusal,
  parseWorkOrderExchangeError,
  isRpcError,
  parseAnnouncementRpcError,
} from "./errors.js";
import {
  parseWorkOrderExchange,
  parseWorkOrderFollowedPairs,
  parseWorkOrderOutcome,
  parseWorkOrderPage,
  parseWorkOrderRead,
  workOrderListOptionsToDict,
  workOrderInputToDict,
  workOrderOfferToDict,
  workOrderPendingOptionsToDict,
  type WorkOrderCloseOptions,
  type WorkOrderCloseOutcome,
  type WorkOrderExchange,
  type WorkOrderFollowedPair,
  type WorkOrderGetOptions,
  type WorkOrderInputOptions,
  type WorkOrderListOptions,
  type WorkOrderOffer,
  type WorkOrderOutcome,
  type WorkOrderPage,
  type WorkOrderPendingOptions,
  type WorkOrderRead,
  type WorkOrderReasonInput,
} from "./work-orders.js";
import {
  INIT_PROTOCOL_ACCEPTED_THEN_SETTLED,
  InitDeadlineExceeded,
  type InitWatch,
  PersistentTransport,
  type TransportTermination,
  buildJsonRpcRequest,
  checkedInitProgressHandler,
} from "./transport.js";
import { parseSseStream, type SseEvent } from "./sse.js";
import {
  EventStream,
  parseAgentEventFromSse,
  parseMobEventFromSse,
  type AgentEventEnvelope,
  type MobEventEnvelope,
} from "./events.js";
import {
  authBindingRefToWire,
  discoverySpecToDict,
  nativeRealmToWire,
  toolArtifactRefToWire,
  type DiscoverySpec,
} from "./models.js";
import {
  LIVE_EXECUTION_IDENTITY_V1,
  activeLiveChannelHandleToWire,
  type ActiveLiveChannelConnection,
  type ActiveLiveChannelHandle,
  type ExperimentalLiveChannelStatus,
  experimentalLiveGatewayConfigToWire,
  openAiLiveGatewayConfigToWire,
  liveOpenExecutionIdentityParams,
  type LivePlaybackOwner,
  type LivePlaybackOwnerReadiness,
  type LiveAssistantOutputAddress,
  parseExperimentalLiveChannelStatus,
  parseLiveChannelHandle,
  parseLivePlaybackOwnerReadiness,
  parsePendingLiveChannelHandle,
  parseLivePlaybackCompleteResult,
  parseLiveReplacementRequired,
  supportsLiveExecutionIdentityV1,
  supportsLiveExecutionMode,
  type LiveChannelHandle,
  type LiveExecutionIdentityV1,
  type LivePlaybackCompleteResult,
  type LiveReplacementRequired,
  type PendingLiveChannelHandle,
} from "./live.js";
import {
  parseStatusResult,
  parseStorageDoctorResult,
  parseCapabilitiesResult,
  parseReconcileResult,
  parseSpawnResult,
  parseProfileMemberSpawnResult,
  KICKOFF_NOTICES,
  parseSubscribeResult,
  parseSendMessageResult,
  parseRoutingResolution,
  parseDeliveryResult,
  parseDeliveryHistoryResult,
  parseMemoryQueryResult,
  parseAgentMemoryRecord,
  parseAgentMemoryRecallResult,
  parseAgentMemoryForgetResult,
  parseAgentMemoryPurgeResult,
  parseAgentMemoryVerdictsPage,
  parseAgentMemoryKeepResult,
  parseAgentMemoryUpdateResult,
  parseAgentMemoryManifestResult,
  parsePendingMemoryPromotionsResult,
  parseMemoryStoreInfo,
  parseMemoryIndexResult,
  parseCallToolResult,
  parseMemberSnapshot,
  parseMemberReloadResult,
  parseMemberReleaseResult,
  parseMemberHealth,
  parseRuntimeRouteResult,
  parseGatingEvaluateResult,
  parseGatingDecisionResult,
  parseGatingWithdrawResult,
  parseGatingAuditEntry,
  parseGatingPendingEntry,
  parseGatingQuestionSet,
  parseGatingQuestionSetResult,
  gatingQuestionAnswerToWire,
  parseGatingAlert,
  parseGatingAlertResult,
  parseRediscoverReport,
  parseReconcileEdgesReport,
  parsePersistedEvent,
  parseMobStructuralEvent,
  parseMobRun,
  parseRichMemberSnapshot,
  parseIdentityResolvedToolsResult,
  parseIdentityWarmResult,
  parseIdentityRoutingStatusResult,
  parseHelperResult,
  parseMobRunSnapshot,
  parseCrossMobContactEntry,
  parseModelsCatalogResult,
  parseScheduleToolsResult,
  parseMobpackToolsCatalogResult,
  parseMobpackSkillsCatalogResult,
  parseMobpackAgentDefinitionsResult,
  parseMobpackTemplatesResult,
  parseMobpackCatalogsResult,
  parseMobpackValidationResult,
  parseMobpackSourceResult,
  parseMobpackExportResult,
  parseMobpackImportResult,
  parseMobpackDraftListResult,
  parseMobpackDraftGetResult,
  parseMobpackDraftSaveResult,
  parseMobpackDraftDeleteResult,
  parseMobpackDraftHistoryResult,
  parseMobpackApplyOperationResult,
  parseMobpackDeployCommandResult,
  parseMobpackDeployResult,
  eventQueryToDict,
  parseIdentityStatus,
  parseIdentityInspection,
  parseConsoleIdentityRecord,
  parseOptionalCompletionCursor,
  parseIdentityBootstrapStatus,
  type IdentityBootstrapStatus,
  completionCursorToDict,
  parseSendResult,
  parseKeyedSendResult,
  parseSendStatusResult,
  parseInputFactsResult,
  parseDispatchResult,
  parseScopedDispatchResult,
  parseScopedRecovery,
  deliveryScopeToDict,
  parseTurnResult,
  completionProgressSince,
  parseBlobGetResult,
  parseBlobUploadResult,
  dispatchInputToDict,
  contentBlockToDict,
  parseWorkGraphItem,
  parseWrittenWorkGraphItem,
  parseWorkGraphEdge,
  parseWorkGraphAttentionBinding,
  parseWorkGraphSnapshotResult,
  parseWorkGraphItemsResult,
  parseWorkGraphGoalResult,
  parseWorkGraphAttentionReassignResult,
  parseWorkGraphEventEntry,
  workGraphFilterOptionsToDict,
  workGraphReadyOptionsToDict,
  workGraphEventsOptionsToDict,
  workGraphAttentionListOptionsToDict,
  workGraphCreateOptionsToDict,
  workGraphUpdateOptionsToDict,
  workGraphOwnerInputToDict,
  workGraphClaimOptionsToDict,
  workGraphCloseOptionsToDict,
  workGraphEvidenceInputToDict,
  workGraphGoalTargetToDict,
  workGraphGoalCreateOptionsToDict,
  workGraphGoalConfirmOptionsToDict,
  workGraphGoalRequestCloseOptionsToDict,
  workGraphAttentionPauseOptionsToDict,
  type StatusResult,
  type StorageDoctorResult,
  type CapabilitiesResult,
  type ReconcileResult,
  type SpawnResult,
  type ProfileMemberSpawnOptions,
  type ProfileMemberSpawnResult,
  type SubscribeResult,
  type SendMessageResult,
  type RoutingResolution,
  type DeliveryResult,
  type DeliveryHistoryResult,
  type MemoryQueryResult,
  type AgentMemoryRecord,
  type AgentMemoryRecordMeta,
  type PendingMemoryPromotion,
  type AgentMemoryForgetResult,
  type AgentMemoryPurgeResult,
  type AgentMemoryVerdictsPage,
  type AgentMemoryKeepResult,
  type AgentMemoryUpdateResult,
  type MemoryStoreInfo,
  type MemoryIndexResult,
  type CallToolResult,
  type MemberSnapshot,
  type MemberReloadResult,
  type MemberReleaseResult,
  type MemberHealth,
  type RuntimeRouteResult,
  type GatingEvaluateResult,
  type GatingDecisionResult,
  type GatingWithdrawResult,
  type GatingAuditEntry,
  type GatingAuditPage,
  type GatingPendingEntry,
  type GatingQuestionAnswer,
  type GatingQuestionSet,
  type GatingQuestionSetResult,
  type GatingAlert,
  type GatingAlertResult,
  type RediscoverReport,
  type ReconcileEdgesReport,
  type PersistedEvent,
  type MobStructuralEvent,
  type MobRun,
  type RichMemberSnapshot,
  type IdentityResolvedToolsResult,
  type IdentityWarmResult,
  type IdentityRoutingStatusResult,
  type HelperResult,
  type MobRunSnapshot,
  type CrossMobContactEntry,
  type ModelsCatalogResult,
  type ScheduleToolsResult,
  type MobpackToolsCatalogResult,
  type MobpackSkillsCatalogResult,
  type MobpackAgentDefinitionsResult,
  type MobpackTemplatesResult,
  type MobpackCatalogsResult,
  type MobpackValidationResult,
  type MobpackSourceResult,
  type MobpackExportResult,
  type MobpackImportResult,
  type MobpackDraftListResult,
  type MobpackDraftGetResult,
  type MobpackDraftSaveResult,
  type MobpackDraftDeleteResult,
  type MobpackDraftHistoryResult,
  type MobpackApplyOperationResult,
  type MobpackDeployCommandResult,
  type MobpackDeployResult,
  type EventQuery,
  type IdentityStatus,
  type IdentityInspection,
  type ConsoleIdentityRecord,
  type AwaitedTurn,
  type SendResult,
  type KeyedSendResult,
  type SendStatusResult,
  type InputFactsResult,
  type RegisteredSpec,
  type DispatchResult,
  type DeliveryScope,
  type ScopedDispatchResult,
  type ScopedRecovery,
  type TurnResult,
  type CompletionCursor,
  type BlobGetResult,
  type BlobUploadResult,
  type DispatchInput,
  type DispatchContentBlock,
  type WorkGraphItem,
  type WorkGraphEdge,
  type WorkGraphAttentionBinding,
  type WorkGraphSnapshotResult,
  type WorkGraphItemsResult,
  type WorkGraphGoalResult,
  type WorkGraphAttentionReassignResult,
  type WorkGraphEventEntry,
  type WorkGraphFilterOptions,
  type WorkGraphReadyOptions,
  type WorkGraphEventsOptions,
  type WorkGraphAttentionListOptions,
  type WorkGraphCreateOptions,
  type WorkGraphUpdateOptions,
  type WorkGraphOwnerInput,
  type WorkGraphClaimOptions,
  type WorkGraphCloseOptions,
  type WorkGraphEvidenceInput,
  type WorkGraphGoalTarget,
  type WorkGraphGoalCreateOptions,
  type WorkGraphGoalConfirmOptions,
  type WorkGraphGoalRequestCloseOptions,
  type WorkGraphAttentionPauseOptions,
  parseAnnounceResult,
  parseAnnouncement,
  parseAnnouncementSubscription,
  parseAnnouncementSubscriptionChange,
  parseAnnouncementSubscriptionView,
  parseAnnouncementBatch,
  parseAnnouncementDeliveryObservation,
  parseAnnouncementSourcePutResult,
  parseAnnouncementSource,
  parseAnnouncementSourceView,
  parseSourceAdvanceResult,
  parseAnnouncementAuditEntry,
  parseAnnouncementMemberView,
  parseAnnouncementEscalationsPage,
  type AnnouncementMemberView,
  type AnnouncementEscalationsPage,
  parseAnnouncementBatchHandling,
  type AnnouncementBatchHandling,
  parseAnnouncementRoleTemplate,
  parseAnnouncementDeclarationsView,
  type AnnouncementRoleSelector,
  type AnnouncementRoleTemplate,
  type AnnouncementDeclarationsView,
  type AnnounceResult,
  type Announcement,
  type AnnouncementMember,
  type AnnouncementRef,
  type AnnouncementSubscription,
  type AnnouncementSubscriptionChange,
  type AnnouncementSubscriptionView,
  type AnnouncementBatch,
  type AnnouncementDeliveryObservation,
  type AnnouncementSourcePutResult,
  type AnnouncementSource,
  type AnnouncementSourceView,
  type SourceAdvanceResult,
  type AnnouncementAuditEntry,
  EVENT_LOG_RETENTION,
  type QueryEventsOptions,
  FLOW_ROLE_TARGETS,
  supportsFlowRoleTargets,
  FLOW_RUN_IDEMPOTENCY_KEY,
  supportsFlowRunIdempotencyKey,
  HOSTED_MOBS,
  MOB_ADDRESSING,
  MOB_STANDING,
  parseHostedMob,
  parseMobBindHostResult,
  parseMobDestroyResult,
  parseMobHosts,
  parseMobLifecycleResult,
  parseMobRedefineResult,
  parseMobRevokeHostResult,
  parseMobStanding,
  type HostedMob,
  type MobBindHostResult,
  type MobDestroyResult,
  type MobHostStatus,
  type MobLifecycleResult,
  type MobRedefineResult,
  type MobRevokeHostResult,
  type MobStanding,
} from "./types.js";

interface RpcOptions {
  transportTimeoutMs?: number;
  origin?: (request: unknown) => Promise<boolean>;
}

// -- Request ID counter ---------------------------------------------------

let requestCounter = 0;
function nextRequestId(method: string): string {
  return `${method}:${++requestCounter}`;
}

/** Narrow an RPC result to a plain record, or `{}` for non-object results. */
function asWireRecord(raw: unknown): Record<string, unknown> {
  return typeof raw === "object" && raw !== null
    ? (raw as Record<string, unknown>)
    : {};
}

/**
 * The key of a keyed order write, as the caller gave it. The caller owns
 * the key: the SDK makes none, so that a retry of a write can only be made
 * under the key of its first attempt. A key that is no text, or blank, is
 * refused here and nothing is sent.
 */
function workOrderOperationKey(operationKey: unknown): string {
  if (typeof operationKey !== "string") {
    throw new TypeError("operationKey must be a string");
  }
  if (operationKey.trim() === "") {
    throw new TypeError("operationKey must not be empty");
  }
  return operationKey;
}

/** JSON-RPC 2.0 "method not found": an older gateway without the method. */
const JSONRPC_METHOD_NOT_FOUND = -32601;

/** The feature capability of a keyed `meta/send` that takes `handling_mode`. */
const KEYED_SEND_HANDLING_MODE = "keyed_send_handling_mode";

/**
 * The mob announcement methods a Meta without sources serves. Any other
 * `meta/mob_announcements/*` method came with sources, so method-not-found on
 * it means the gateway's Meta does not support sources.
 */
const ANNOUNCEMENT_METHODS_BEFORE_SOURCES: ReadonlySet<string> = new Set(
  [
    "announce",
    "get",
    "subscriptions/put",
    "subscriptions/pause",
    "subscriptions/resume",
    "subscriptions/cancel",
    "subscriptions/get",
    "subscriptions/list",
    "deliveries/list",
    "deliveries/observe",
    "deliveries/reconcile",
  ].map((name) => `meta/mob_announcements/${name}`),
);

/** A member as an announcement param: the parsed form or the wire form. */
export type AnnouncementMemberParam =
  | AnnouncementMember
  | { readonly mob_id: string; readonly identity: string };

/**
 * Confirm, by presence and type alone, that the gateway applied a finish-by
 * request. A gateway that knows the field returns the target it stored; an
 * older one returns none. The target's text is the gateway's: it is not read
 * here, and no instant is compared.
 */
function verifyFinishBy(requested: unknown, returnedItem: unknown, update = false): void {
  if (requested === undefined || (update && requested === null)) return;
  const item = asWireRecord(returnedItem);
  const returned = item.finish_by;
  const revision = item.revision;
  // Preserve only an intact identity pair, without coercion or precision loss.
  const context = typeof item.id === "string" && item.id.trim().length > 0
    && typeof revision === "number" && Number.isSafeInteger(revision) && revision >= 0
    ? { returnedItemId: item.id, returnedItemRevision: revision }
    : undefined;
  let expected: unknown = requested;
  if (update) {
    const operation = asWireRecord(requested);
    if (operation.op === "clear" && Object.keys(operation).length === 1) expected = null;
    else if (operation.op === "set" && Object.keys(operation).length === 2 && "value" in operation) expected = operation.value;
    else throw new ContractMismatchError("WorkGraph finish_by response cannot confirm the requested operation; the operation may already have committed", context);
  }
  const matches = expected === null
    ? returned === undefined || returned === null
    : typeof expected === "string" && typeof returned === "string";
  if (!matches) {
    throw new ContractMismatchError(
      "WorkGraph finish_by was not confirmed by the gateway response; the operation may already have committed",
      context,
    );
  }
}

function announcementMemberToWire(member: AnnouncementMemberParam): Record<string, string> {
  return "mobId" in member
    ? { mob_id: member.mobId, identity: member.identity }
    : { mob_id: member.mob_id, identity: member.identity };
}

/** A role template's selector as a param: the parsed form or the wire form. */
export type AnnouncementRoleSelectorParam =
  | AnnouncementRoleSelector
  | { readonly mob_id: string; readonly role: string };

function announcementRoleSelectorToWire(selector: AnnouncementRoleSelectorParam): Record<string, string> {
  return "mobId" in selector
    ? { mob_id: selector.mobId, role: selector.role }
    : { mob_id: selector.mob_id, role: selector.role };
}

/** A wire object a caller declares, sent as given (snake_case). */
export type AnnouncementWireObject = Readonly<Record<string, unknown>>;

/** Drop the unset entries: the gateway's params are strict, and an absent one takes its default. */
function definedParams(params: Record<string, unknown>): Record<string, unknown> {
  const result: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(params)) {
    if (value !== undefined) result[key] = value;
  }
  return result;
}

/**
 * Transport allowance beyond a server-side wait's own deadline, so the
 * gateway's typed answer at the deadline arrives before the transport gives
 * up.
 */
const SERVER_WAIT_TRANSPORT_HEADROOM_MS = 5_000;
/**
 * The gateway's `timeout_ms` for `meta/compact_member` when the caller names
 * none: the base of the transport deadline of such a call.
 */
const COMPACT_MEMBER_DEFAULT_TIMEOUT_MS = 60_000;
/**
 * Transport allowance beyond `meta/compact_member`'s `timeout_ms`. The
 * gateway holds the call past that deadline: for its own 5 s secondary
 * observation budget, and for what it does outside the deadline (the two
 * in-place rebuilds of the member and the transcript reads around them).
 */
const COMPACT_MEMBER_TRANSPORT_HEADROOM_MS = 30_000;
/**
 * A bind or a revoke of a member host has the gateway wait for the host's
 * answer before it answers: up to a minute for a bind, and up to two for a
 * revoke, which has the host end the members placed on it first. The
 * transport is told to wait at least this long for the answer: a caller that
 * gives up first cannot tell a change that committed from one that did not.
 */
const MOB_HOST_BIND_TRANSPORT_FLOOR_MS = 90_000;
const MOB_HOST_REVOKE_TRANSPORT_FLOOR_MS = 150_000;
// Backoff between exact-ticket observation retries after an admitted
// delivery's wait failed for a transport or RPC reason; bounded by the
// caller's remaining deadline.
const OBSERVATION_RETRY_INITIAL_MS = 100;
const OBSERVATION_RETRY_MAX_MS = 2_000;
/** Options for the `*AndWait` and `*AndWaitOutcome` helpers. */
export interface AndWaitOptions {
  timeoutMs?: number;
  pollIntervalMs?: number;
  /**
   * Throw `TurnTrackingUnavailableError` in every untracked case instead of
   * waiting identity-wide (non-attributed).
   */
  requireAttribution?: boolean;
}

/**
 * Record the admitted delivery on a failure thrown after admission. The
 * error keeps its type and is rethrown unchanged; only `admission` and
 * `ticket` are added where not already set.
 */
function attachAdmission(
  err: unknown,
  admission: SendResult | DispatchResult,
  ticket: string | null,
): void {
  if (typeof err !== "object" || err === null) return;
  const record = err as { admission?: unknown; ticket?: unknown };
  try {
    if (record.admission == null) record.admission = admission;
    if (record.ticket == null) record.ticket = ticket;
  } catch {
    // A frozen error cannot carry the receipt; it still propagates unchanged.
  }
}

/** A turn outcome thrown while waiting: it carries the admission. */
function isTurnOutcomeError(
  err: unknown,
): err is TurnFailedError | TurnUnknownError | WaitEndedError | TurnWaitTimeoutError {
  return (
    err instanceof TurnFailedError ||
    err instanceof TurnUnknownError ||
    err instanceof WaitEndedError ||
    err instanceof TurnWaitTimeoutError
  );
}

function extractMobStructuralEvents(raw: unknown): MobStructuralEvent[] {
  let events: unknown = raw;
  if (typeof raw === "object" && raw !== null) {
    const record = raw as Record<string, unknown>;
    if (Array.isArray(record.events)) {
      events = record.events;
    }
  }
  if (!Array.isArray(events)) {
    return [];
  }
  return events.map(parseMobStructuralEvent);
}

/** Serialize a config value for JSON transport.
 *
 * Recursively walks dicts/arrays with cycle detection. Calls toDict()
 * on objects that have it (e.g. typed config classes). Cyclic or
 * non-serializable leaves become their constructor name.
 */
function serializeConfig(
  value: unknown,
  seen: WeakSet<object> = new WeakSet(),
): unknown {
  if (value === null || value === undefined) return value;
  if (
    typeof value === "boolean" ||
    typeof value === "number" ||
    typeof value === "string"
  )
    return value;
  if (typeof value !== "object") return String(value);
  const obj = value as object;
  if (seen.has(obj)) {
    return `[circular:${obj.constructor?.name ?? "Object"}]`;
  }
  seen.add(obj);
  if ("toDict" in (obj as Record<string, unknown>)) {
    return (obj as { toDict(): unknown }).toDict();
  }
  if (Array.isArray(obj)) {
    return obj.map((v) => serializeConfig(v, seen));
  }
  const result: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(obj as Record<string, unknown>)) {
    result[k] = serializeConfig(v, seen);
  }
  return result;
}

export interface BlobUploadInput {
  readonly blob: Blob;
  readonly mediaType?: string;
  readonly filename?: string;
  readonly alt?: string;
}

export type BlobUploadSource = Blob | BlobUploadInput;

export interface SendMessageOptions {
  readonly attachments?: readonly BlobUploadSource[];
  readonly handlingMode?: "queue" | "steer";
  /**
   * The mob the member sits in, when that is a mob a member of this mob
   * made with its own tools (`mob_create`): the members such tools seat
   * sit there. A mob no member of this mob made is refused
   * (`foreign_mob_target`). It does not combine with `attachments`:
   * the upload door takes no member's mob, so the two together throw a
   * `TypeError` before anything is sent.
   */
  readonly memberMobId?: string;
}

export interface RememberAgentMemoryOptions {
  readonly title: string;
  readonly body: string;
  readonly tags?: readonly string[];
  readonly realm?: string;
  /**
   * The record's review-by time, in milliseconds since the Unix epoch: the
   * time after which it is due for a second look. A record past its time
   * is still recalled and listed, after the records that are not past
   * theirs. The record is written first and its time second: the result's
   * `reviewByMs` is the time the record holds then, and where the time
   * could not be stored the record is written all the same and
   * `reviewByNotStored` says why (`reviewByNotStoredKind` is the reason as
   * a token).
   */
  readonly reviewByMs?: number;
}

export interface RecallAgentMemoryOptions {
  readonly realm?: string;
  readonly selection?: "always" | "contextual";
  readonly queryText?: string;
  readonly queryTerms?: readonly string[];
  readonly maxEntries?: number;
  /**
   * Read the one record this id names (its active version, or nothing when
   * it has none); the selection, the query and `maxEntries` are then not
   * consulted.
   */
  readonly recordId?: string;
}

export interface ForgetAgentMemoryOptions {
  readonly realm?: string;
  /**
   * The record to forget, by its record id: its active version is
   * withdrawn, whichever version's id is given. Pass `null` as the
   * `memoryId` argument to name the record by this id alone.
   */
  readonly recordId?: string;
}

/**
 * A shared memory scope: a mob's by its key (the mob id), or the realm's
 * own scope. The scopes `forgetAgentMemoryInScope` removes from.
 */
export type AgentMemorySharedScopeRef =
  | { readonly kind: "mob"; readonly key: string }
  | { readonly kind: "realm" };

/**
 * The memory scope a purge names: an identity's scope by its key, or a
 * shared scope.
 */
export type AgentMemoryScopeRef =
  | { readonly kind: "identity"; readonly key: string }
  | AgentMemorySharedScopeRef;

function agentMemoryScopeWire(scope: AgentMemoryScopeRef): Record<string, unknown> {
  return scope.kind === "realm" ? { kind: "realm" } : { kind: scope.kind, key: scope.key };
}

export interface UpdateAgentMemoryOptions {
  readonly title: string;
  readonly body: string;
  readonly tags?: readonly string[];
  readonly realm?: string;
  /**
   * The record to edit, by its record id: its active version is edited,
   * whichever version's id is given. Pass `null` as the `memoryId` argument
   * to name the record by this id alone.
   */
  readonly recordId?: string;
  /**
   * The record's review-by time, in milliseconds since the Unix epoch. A
   * number sets or moves it, `null` clears it, and an update that leaves
   * the member out keeps the time as it is. The record is updated first
   * and its time second: the result's `reviewByMs` is the time the record
   * holds then (`null` once cleared), and where the change could not be
   * stored the update stands and `reviewByNotStored` says why
   * (`reviewByNotStoredKind` is the reason as a token).
   */
  readonly reviewByMs?: number | null;
}

export interface ManifestAgentMemoryOptions {
  readonly realm?: string;
  readonly tier?: "working_set" | "full";
  readonly k?: number;
}

export interface ListAgentMemoryVerdictsOptions {
  readonly realm?: string;
  /** Where the last page ended: its `nextCursor`, as it was given. */
  readonly cursor?: string;
  /** The records a page holds: 1 to 32, 16 by default. */
  readonly limit?: number;
}

export interface KeepAgentMemoryOptions {
  /** Why the record is kept: at most 400 bytes. */
  readonly reason: string;
  /**
   * Who is recorded as having answered: the application (the default) or
   * the member, which is the agent the call's `identity` names.
   */
  readonly resolver?: "application" | "member";
  readonly realm?: string;
}

/** Input alternatives for {@link MobHandle.mobpackImport}. */
export interface MobpackImportOptions {
  readonly mobToml?: string;
  readonly contentBase64?: string;
  readonly document?: Record<string, unknown>;
  readonly sourceName?: string;
}

/** Options for {@link MobHandle.mobpackCreate}. */
export interface MobpackCreateOptions {
  readonly template?: string;
  readonly name?: string;
  readonly trigger?: string;
}

/** Options for {@link MobHandle.mobpackSave}. */
export interface MobpackSaveOptions {
  readonly validation?: Record<string, unknown>;
  readonly stage?: string;
  readonly expectedRevision?: number;
  readonly expectedEtag?: string;
}

/** Options for {@link MobHandle.mobpackUndo} and {@link MobHandle.mobpackRedo}. */
export interface MobpackHistoryOptions {
  readonly expectedRevision?: number;
  readonly expectedEtag?: string;
}

function mobpackHistoryParams(
  draftId: string,
  options?: MobpackHistoryOptions,
): Record<string, unknown> {
  const params: Record<string, unknown> = { id: draftId };
  if (options?.expectedRevision !== undefined) {
    params.expected_revision = options.expectedRevision;
  }
  if (options?.expectedEtag !== undefined) {
    params.expected_etag = options.expectedEtag;
  }
  return params;
}

interface NormalizedBlobUpload {
  readonly uploadId: string;
  readonly blob: Blob;
  readonly mediaType: string;
  readonly filename: string;
  readonly alt?: string;
}

function normalizeBlobUpload(
  input: BlobUploadSource,
  index: number,
): NormalizedBlobUpload {
  const record = input instanceof Blob ? { blob: input } : input;
  const blob = record.blob;
  const mediaType = record.mediaType || blob.type || "application/octet-stream";
  const extension = mediaType.includes("/") ? mediaType.split("/")[1] : "bin";
  return {
    uploadId: `upload-${index + 1}`,
    blob,
    mediaType,
    filename: record.filename || `attachment-${index + 1}.${extension}`,
    alt: record.alt,
  };
}

// -- MetaRuntime --------------------------------------------------------

export interface JobsListOptions {
  readonly sessionId: string;
  readonly limit?: number;
}

export interface JobSubscriptionOptions {
  readonly subscriptionId: string;
  readonly sessionId: string;
  readonly delivery: Record<string, unknown>;
}

export interface MonitorStartOptions {
  readonly sessionId: string;
  readonly submissionKey: string;
  readonly command: string;
  readonly timeoutSecs: number;
  readonly restartClass:
    | "checkpoint_resumable"
    | "replayable"
    | "non_resumable";
  readonly delivery: Record<string, unknown>;
  readonly protocol?: "framed_jsonl" | "lines";
  readonly workingDir?: string;
  readonly maxLineBytes?: number;
  readonly maxNotificationsPerWindow?: number;
  readonly notificationWindowMs?: number;
  readonly maxRetainedDiagnosticBytes?: number;
}

/**
 * Long-term agents from host code: one call per `meta/identity/*` method
 * (`runtime.identities`).
 *
 * Every agent of the mob is read and changed here the same way, whoever
 * asked for it and by whatever route it came to exist. A change is named by
 * your `requestId`: the same id and request return the same state and commit
 * at most once, so a retry after a lost answer is safe, and another request
 * under the same id is refused `operation_reused`.
 *
 * A change resolves `done`, `pending_decision` (a person must decide: a
 * normal answer, read it later with {@link IdentitiesHandle.operation}) or
 * `pending_preparation` (the host prepares the agent, then
 * {@link IdentitiesHandle.settlePreparation}). Every refusal of every call
 * rejects with
 * {@link IdentityRefusedError}, with the typed `kind`, `field` and `detail`;
 * nothing of a refused change was written. Params the gateway cannot read
 * are that error too (`invalid_request`). A candidate launch refuses every
 * write before the family is reached, with the gateway-wide
 * `AnnouncementRefusedError` (`kind` `candidate_launch`). A read never wakes
 * an agent.
 */
export class IdentitiesHandle {
  /** @internal */
  constructor(private readonly runtime: MetaRuntime) {}

  private async change(
    method: string,
    params: Record<string, unknown>,
  ): Promise<IdentityChangeResult> {
    const raw = await this.runtime._rpc(method, params);
    const outcome = parseIdentityOutcome(raw);
    if (outcome.outcome === "refused") {
      // One error for a refusal, however the gateway carried it.
      const refusal = outcome.refusal;
      throw new IdentityRefusedError(
        refusal.detail ?? `identity change refused: ${refusal.kind}`,
        refusal,
        "",
        method,
        raw,
      );
    }
    return outcome;
  }

  private async _instructionOrigin(
    method: string, params: Record<string, unknown>, origin: (request: unknown) => Promise<boolean>,
  ): Promise<unknown> {
    try {
      refuseInsideToolCallback();
    } catch {
      throw new ContractMismatchError("Instruction origins require a host call");
    }
    // The stdio reader is shared. Each archive decision needs the async
    // context of its own caller, including any host authentication context.
    return this.runtime._rpc(method, params, { origin: AsyncResource.bind(origin, "InstructionOriginArchive") });
  }

  /**
   * Reserve and submit one whole-message update, explicitly including forks.
   * Supply a native UTC source as emitted by the gateway. A committed change can
   * have no pending link. Reconcile uncertain results before considering a retry.
   */
  instructionOriginReserve(
    options: ReserveInstructionOriginOptions, archive: InstructionOriginArchive,
  ): Promise<InstructionOriginReservation> {
    const mobId = MOB_VIEWS.get(this.runtime)?.mobId;
    return reserveOrigin(this._instructionOrigin.bind(this), options, archive, mobId);
  }

  /** Complete an independently archived commit after the instruction has taken effect. */
  async instructionOriginComplete(
    pending: InstructionOriginLink, archive: InstructionOriginArchive,
  ): Promise<{ link: InstructionOriginLink }> {
    const mobId = MOB_VIEWS.get(this.runtime)?.mobId;
    const link = await confirmOrigin(this._instructionOrigin.bind(this), pending, archive, null, mobId);
    return { link };
  }

  /** Recheck a qualified reader's access on every call. The host alone supplies the original. */
  async instructionOriginVerify(
    reader: InstructionOriginReader, link: InstructionOriginLink, archive: InstructionOriginArchive,
  ): Promise<{ verified: true }> {
    if (reader == null) throw new ContractMismatchError("Instruction origins require a reader");
    const mobId = MOB_VIEWS.get(this.runtime)?.mobId;
    await confirmOrigin(this._instructionOrigin.bind(this), link, archive, reader, mobId);
    return { verified: true };
  }

  /**
   * Create 1 to 256 long-term agents, all or nothing.
   *
   * Each {@link AgentSpec} names a unique `name` and a `profile` of the mob;
   * the agents may name each other as `peers`. A new agent is dormant:
   * nothing is loaded and nothing wakes until its first delivery or its
   * `firstMessage`. Each agent's outcome carries its `specDigest` and its
   * `seat` (`owed` when its first message did not start: the agent exists
   * and is seated without a restart at its next delivery). A removed
   * agent's name is never available again (`name_taken`). On a governed
   * runtime a create that gives a `firstMessage` is refused before anything
   * is written (`unsupported` at `agents[i].first_message`).
   */
  async create(
    agents: readonly AgentSpec[],
    options: IdentityChangeOptions,
  ): Promise<IdentityChangeResult> {
    return this.change("meta/identity/create", createAgentsParams({ ...options, agents }));
  }

  /**
   * Change one long-term agent.
   *
   * `expectedSpecDigest` is the agent's `specDigest` as you read it: an
   * agent that changed meanwhile refuses `stale_spec`, whose `details`
   * carry `current_digest`. `set` is what changes ({@link AgentSet}). The
   * agent's outcome carries its new `specDigest` and, for an instructions
   * change, `instructions` ({@link InstructionOutcome}): the new text is in
   * the record at once and reaches the agent at its next run; a run that
   * starts within moments of the change may still use the earlier
   * instructions; earlier instructions are never rewritten. A profile
   * change moves the agent to that profile's model and tools on the same
   * conversation. An agent the host's configuration declares refuses
   * `owner_read_only`: change it there, or {@link IdentitiesHandle.adopt} it
   * first.
   */
  async update(name: string, options: UpdateAgentOptions): Promise<IdentityChangeResult> {
    return this.change("meta/identity/update", updateAgentParams({ ...options, name }));
  }

  /**
   * Stop a long-term agent and keep it: its name, record, conversation and
   * memory stay, messages to it are refused, and
   * {@link IdentitiesHandle.unarchive} brings it back. An agent that still
   * owns mobs it created (a mob a member release recorded as kept does not
   * count) is not archived: the call is refused `owns_mobs`
   * (`details.count`, and `details.mobs` for the host, or
   * `details.may_be_incomplete` for a caller that is not given the mobs),
   * and nothing is
   * changed; have the agent destroy its mobs first, or keep the agent. Like
   * any agent that
   * leaves, it is owed the harvest and distillation of its last
   * conversation, an exit interview and the retirement hook (cause
   * `unlisted`); no order is promised between them and this answer. The
   * schedules that target it are paused with it. Each attempt while archived
   * reports the schedules paused for it (`schedules`).
   * While it is archived no schedule is pointed at it through
   * Meta: the agents' schedule tools and the Console refuse a create or an
   * update that would (`identity_archived`).
   */
  async archive(name: string, options: AgentChangeOptions): Promise<IdentityChangeResult> {
    return this.change("meta/identity/archive", agentRefParams({ ...options, name }));
  }

  /**
   * Bring an archived agent back, on its archived conversation and its
   * current instructions. Refused `not_archived` for an agent that is not
   * archived. The schedules its archive paused are resumed, and each
   * attempt reports the agent's schedules that are active after the
   * call (`schedules`), one somebody resumed by name while it was archived
   * included; a schedule somebody paused by name stays paused.
   */
  async unarchive(name: string, options: AgentChangeOptions): Promise<IdentityChangeResult> {
    return this.change("meta/identity/unarchive", agentRefParams({ ...options, name }));
  }

  /**
   * Remove a long-term agent for good. Its name can never be used again;
   * its conversation and memory are kept and no other agent can reach them.
   * It is owed what an archive owes (the harvest and distillation of its
   * last conversation, an exit interview, the retirement hook); a removal of
   * an archived agent owes nothing more. Every schedule that targets it is
   * ended. Each pass reports what it ended (`schedules`). An agent that
   * still owns mobs it created is not removed: the call is refused
   * `owns_mobs`, as its archive is, and nothing is changed. Use
   * {@link IdentitiesHandle.archive} when it may be needed later.
   */
  async remove(name: string, options: AgentChangeOptions): Promise<IdentityChangeResult> {
    return this.change("meta/identity/remove", agentRefParams({ ...options, name }));
  }

  /**
   * Release an agent from configuration: from now on it is changed at run
   * time and configuration no longer declares it.
   *
   * The agent keeps its name, its conversation, its memory and the peers it
   * has. `expectedSpecDigest` is its `specDigest` as
   * {@link IdentitiesHandle.get} or {@link IdentitiesHandle.list} read it.
   * The same `requestId` and request return the same state, so a retry is
   * safe. Refused `not_adoptable` (`details.reason` says why; an agent that
   * is changed at run time already answers `nothing_to_adopt`) and the
   * retryable `declared_apply_open` while the host's configuration is being
   * applied. Stop declaring the agent in configuration once the adoption
   * committed.
   */
  async adopt(name: string, options: AgentChangeOptions): Promise<IdentityChangeResult> {
    return this.change("meta/identity/adopt", agentRefParams({ ...options, name }));
  }

  /**
   * Withdraw a change whose decision is still held; nothing of it is
   * written. Name the change by your own `requestId` or by the
   * `operationId` its outcome named: exactly one. Refused
   * `decision_not_found` when no decision is held for it.
   */
  /**
   * Say that the host has prepared an agent that awaited it.
   *
   * A create of an agent of a profile whose preparation the launch's policy
   * names `required` answers `pending_preparation`: the agent reads
   * `readiness` `preparation_pending`, takes no delivery and runs nothing.
   * Prepare what it needs, then settle it: the agent is seated dormant and
   * its first message, if it has one, runs once. The outcome's agent carries
   * its `seat`: `owed` when its seat did not start (it is seated without a
   * restart when the mob drives its owed seats again). The same `requestId`
   * and `name` answer the same result and write nothing.
   *
   * Only the host's operator settles a preparation. Refused
   * `preparation_not_pending` for an agent that awaits none (seated,
   * archived, settled before), `identity_unknown` for a name no agent holds,
   * `owner_read_only` for an agent the host's configuration declares with a
   * preparation (its declaration settles it), and `change_denied` on a launch
   * without an enabled policy. A host that cannot prepare an agent leaves it
   * pending or removes it (`remove`).
   */
  async settlePreparation(
    name: string,
    options: { requestId: string },
  ): Promise<IdentityChangeResult> {
    return this.change(
      "meta/identity/settle_preparation",
      settlePreparationParams(name, options),
    );
  }

  async withdraw(operation: OperationRef): Promise<IdentityWithdrawn> {
    const params = operationRefParams(operation);
    return parseIdentityWithdrawn(await this.runtime._rpc("meta/identity/withdraw", params));
  }

  /**
   * Hold the mob's changes of agents (`held` true) or release them. While
   * held, every change is refused the retryable `changes_held` and nothing
   * of it is written. The hold does not survive a restart of the host: a
   * host that means to keep changes held sets the hold again as soon as its
   * start has answered, before it serves callers. The start itself is not
   * held: what a launch carries out before this call (a held change that
   * was approved, a change asked by an agent a schedule wakes) is carried
   * out. `reason` is for the host's own record.
   */
  async changesHold(
    held: boolean,
    options: { reason?: string } = {},
  ): Promise<IdentityChangesHold> {
    const params: Record<string, unknown> = { held };
    if (options.reason !== undefined) params.reason = options.reason;
    return parseIdentityChangesHold(
      await this.runtime._rpc("meta/identity/changes_hold", params),
    );
  }

  /**
   * One page of the mob's agents, in one stable order. Every agent is listed the
   * same way, whoever asked for it and by whatever route it came to exist.
   * `profile` keeps only agents of that profile; archived agents are listed
   * only with `includeArchived`; `after` is the previous page's `next`. Each
   * {@link AgentSummary} carries the `specDigest` a change names. Never
   * wakes an agent.
   */
  async list(options: ListAgentsOptions = {}): Promise<AgentPage> {
    const params: Record<string, unknown> = {
      include_archived: options.includeArchived ?? false,
    };
    if (options.profile !== undefined) params.profile = options.profile;
    if (options.after !== undefined) params.after = options.after;
    return parseAgentPage(await this.runtime._rpc("meta/identity/list", params));
  }

  /**
   * One agent in full: what {@link IdentitiesHandle.list} says of it, and
   * its instructions, context, labels and peers. Refused `identity_unknown`
   * for a name no agent has. Never wakes the agent.
   */
  async get(name: string): Promise<AgentRecord> {
    return parseAgentRecord(await this.runtime._rpc("meta/identity/get", { name }));
  }

  /**
   * The state of one change: read it after a lost answer, or to learn what
   * became of a held decision.
   *
   * Name it by your own `requestId` or by the `operationId` an outcome
   * named: exactly one. Resolves the change's outcome (`done`,
   * `pending_decision`, `pending_preparation`, or `refused` for an
   * operation that ended refused, as a value, not a rejection), or
   * `unknown`: nothing committed under it and no decision is held, so
   * asking the change commits it at most once. The SDK does not poll: call
   * this when you want the state.
   */
  async operation(operation: OperationRef): Promise<IdentityOperation> {
    const params = operationRefParams(operation);
    return parseIdentityOperation(await this.runtime._rpc("meta/identity/operation", params));
  }

  /**
   * One page of what may be named in a create or an update: the mob's
   * profiles, and the agents that may be listed as peers, each with the
   * verdict the host's rules give it. `query` keeps entries whose name or
   * display name contains it; `after` is the previous page's `next`. Never
   * wakes an agent.
   */
  async directory(options: DirectoryOptions = {}): Promise<AgentDirectoryPage> {
    const params: Record<string, unknown> = {};
    if (options.query !== undefined) params.query = options.query;
    if (options.after !== undefined) params.after = options.after;
    return parseAgentDirectoryPage(
      await this.runtime._rpc("meta/identity/directory", params),
    );
  }

  /**
   * The outcome and the rendering a change would get; nothing is held and
   * nothing is written. `change` is `create` (with a {@link CreateAgents}),
   * `update` (an {@link UpdateAgent}), or `archive`, `unarchive`, `remove`
   * or `adopt` (an {@link AgentRef}). A change the host's rules deny is
   * refused, not planned.
   */
  plan(change: "create", request: CreateAgents): Promise<IdentityChangePlan>;
  plan(change: "update", request: UpdateAgent): Promise<IdentityChangePlan>;
  plan(
    change: "archive" | "unarchive" | "remove" | "adopt",
    request: AgentRef,
  ): Promise<IdentityChangePlan>;
  async plan(
    change: IdentityChange,
    request: CreateAgents | UpdateAgent | AgentRef,
  ): Promise<IdentityChangePlan> {
    const params = planParams(change, request);
    return parseIdentityChangePlan(await this.runtime._rpc("meta/identity/plan", params));
  }

  /**
   * The tools of one agent, or of a profile alone: every tool family with
   * what is stored for it, what the agent's next build mounts, what its
   * member has mounted now and whether that can be used, and each family's
   * tools (`entries`) with what the profile gives, what the agent's record
   * adds, and whether the caller may add a tool or hand it back
   * ({@link AgentToolsPage}).
   *
   * Name the agent (`name`), a profile of the mob alone (`profile`: what a
   * new agent of it would get), or both (the agent as it would stand on
   * that profile). Refused `identity_unknown` for a name no agent holds and
   * `profile_unknown` for a profile the mob lacks. It wakes no agent, builds
   * nothing and writes nothing.
   *
   * This is a read. The SDK sends no choice of tools:
   * {@link IdentitiesHandle.create} and {@link IdentitiesHandle.update}
   * never name an agent's stored tools, so an update leaves them as they
   * are.
   */
  async tools(options: AgentToolsOptions): Promise<AgentToolsPage> {
    const params = toolsReadParams(options);
    return parseAgentToolsPage(await this.runtime._rpc("meta/identity/tools", params));
  }

  /**
   * What the next start of the mob would do with each of its agents, read
   * without starting anything ({@link LaunchPreview}).
   *
   * The preview promises nothing about a later start, which decides again
   * on the state it finds. It previews the roster this launch was given (the
   * call takes no roster) over the mob as it is stored, and names the agents
   * that roster lists only: a stored agent the roster no longer lists is not
   * in it. For each agent it says whether the start would `create` it,
   * `keep` it or `change_role`, or that the start would refuse it or cannot
   * tell yet, with the reason; and whether its session looks `resumable`,
   * `fresh`, `unrestorable` or `unknown_until_launch`, with the reason.
   *
   * A mob that is stopped is previewed as after its resume and stays
   * stopped. A candidate launch (`mob_composition.authority = "candidate"`)
   * answers it too, which is how a host reads what an authoritative launch
   * of the same roster would do before it starts one. It wakes no agent,
   * builds nothing and writes nothing.
   */
  async launchPreview(): Promise<LaunchPreview> {
    return parseLaunchPreview(await this.runtime._rpc("meta/identity/launch_preview", {}));
  }
}

/** Safe application-facing durable-job surface. */
export class JobsHandle {
  /** @internal */
  constructor(private readonly runtime: MetaRuntime) {}

  get(jobId: string): Promise<unknown> {
    return this.runtime._rpc("jobs/get", { job_id: jobId });
  }

  list(options: JobsListOptions): Promise<unknown> {
    const params: Record<string, unknown> = { session_id: options.sessionId };
    if (options.limit !== undefined) params.limit = options.limit;
    return this.runtime._rpc("jobs/list", params);
  }

  cancel(jobId: string): Promise<unknown> {
    return this.runtime._rpc("jobs/cancel", { job_id: jobId });
  }

  progress(jobId: string): Promise<unknown> {
    return this.runtime._rpc("jobs/progress", { job_id: jobId });
  }

  result(jobId: string): Promise<unknown> {
    return this.runtime._rpc("jobs/result", { job_id: jobId });
  }

  artifacts(jobId: string): Promise<unknown> {
    return this.runtime._rpc("jobs/artifacts", { job_id: jobId });
  }

  retry(jobId: string, retryDueAtMs: number): Promise<unknown> {
    return this.runtime._rpc("jobs/retry", {
      job_id: jobId,
      retry_due_at_ms: retryDueAtMs,
    });
  }

  health(): Promise<unknown> {
    return this.runtime._rpc("jobs/health", {});
  }

  subscribe(jobId: string, options: JobSubscriptionOptions): Promise<unknown> {
    return this.runtime._rpc("jobs/subscribe", {
      job_id: jobId,
      subscription_id: options.subscriptionId,
      session_id: options.sessionId,
      delivery: options.delivery,
    });
  }

  unsubscribe(jobId: string, subscriptionId: string): Promise<unknown> {
    return this.runtime._rpc("jobs/unsubscribe", {
      job_id: jobId,
      subscription_id: subscriptionId,
    });
  }
}

/**
 * The mobs of the host this runtime talks to (`meta/mobs/*`).
 *
 * `create` adds a mob to the host, `list` and `get` read what the host has,
 * `standing` says whether one is idle, `lifecycle` stops or resumes one,
 * `redefine` replaces its definition and `destroy` removes it. Each call asks the gateway: nothing is kept between
 * calls, so an entry is what the gateway said when it was asked. To work
 * with one of the mobs, name it: `runtime.mob(entry.mobId)`.
 *
 * The gateway must advertise the `hosted_mobs` feature capability: without
 * it every call here rejects with {@link CapabilityUnavailableError} and
 * sends nothing. A refusal of the calls' own rejects with
 * {@link MobHostingRefusedError}; a mob the host does not have is a plain
 * `RpcError` (data `kind` `foreign_mob_target`).
 */
export class MobsHandle {
  /** @internal */
  constructor(private readonly runtime: MetaRuntime) {}

  private async call(method: string, params?: Record<string, unknown>): Promise<unknown> {
    await this.runtime._requireFeature(
      HOSTED_MOBS,
      method,
      "this gateway does not serve the mobs of a host (meta/mobs/*)",
    );
    return this.runtime._rpc(method, params);
  }

  /**
   * Create a mob on this host from its definition and resolve its entry.
   *
   * `mobConfig` is the mob definition as TOML text, the form a launch
   * takes; the new mob's id is the definition's `[mob] id`. An id a mob of
   * the host already has rejects with {@link MobHostingRefusedError}
   * (`mob_exists`).
   */
  async create(mobConfig: string): Promise<HostedMob> {
    if (typeof mobConfig !== "string") {
      throw new TypeError("mobConfig must be the mob definition as TOML text");
    }
    const raw = await this.call("meta/mobs/create", { mob_config: mobConfig });
    return parseHostedMob(asWireRecord(raw).mob);
  }

  /**
   * Every mob of the host, the launch's own mob first. Loads no mob: it
   * answers from the host's records, so a mob that is not loaded is listed
   * as `stopped` when the records keep its stop and as `dormant` otherwise.
   */
  async list(): Promise<HostedMob[]> {
    const mobs = asWireRecord(await this.call("meta/mobs/list")).mobs;
    if (!Array.isArray(mobs)) {
      throw new ContractMismatchError("meta/mobs/list returned no list of mobs");
    }
    return mobs.map(parseHostedMob);
  }

  /**
   * The entry of one mob of the host. Loads the mob when the host created it
   * and it is not loaded, as its store has it (a stopped mob loads stopped
   * and nothing is started); a mob one of the host's agents created is
   * answered from the host's records and not loaded. A load that fails
   * rejects with what {@link lifecycle} would reject with for that mob,
   * unless the host's records show the mob quarantined: the entry then says
   * so.
   */
  async get(mobId: string): Promise<HostedMob> {
    if (typeof mobId !== "string") throw new TypeError("mobId must be a string");
    const raw = await this.call("meta/mobs/get", { mob_id: mobId });
    return parseHostedMob(asWireRecord(raw).mob);
  }

  /**
   * Where one mob of the host stands (`meta/mobs/standing`): idle, busy, or
   * not known to be either, as Meerkat itself answers it for the mob.
   *
   * `result.isIdle` is true only for the word `idle`: nothing is in flight
   * in the mob and every piece of evidence of that was read. `busy` is a mob
   * with work in flight or owed. `unknown` is a mob with nothing counted in
   * flight whose evidence was not all read: `result.causes` names each piece
   * that was missing, and it is never empty for an `unknown`. A mob that is
   * not loaded is answered from the host's records (`dormant`, `stopped`,
   * `quarantined`, `held`) without counts, and nothing is loaded for the
   * call.
   *
   * A loaded mob's actor is asked on its own loop, and the gateway bounds
   * the wait for the answer. A mob whose members own no mob with members is
   * asked once: the call costs that mob one command. A mob whose members do
   * is read together with the loaded mobs they own, each asked once or
   * twice, under the same bound, and the answer may then carry `composed`.
   * The call speaks to the stdio
   * gateway as its host, which reads Meerkat's verdict. A Console answers a
   * caller who is no administrator of its access configuration
   * `members_not_visible` for a loaded mob, without asking the mob, and
   * beside it the standing of the members that caller's rules show it by
   * the roster's own record (`membersStanding`).
   *
   * The gateway must advertise the `mob_standing` feature capability beside
   * `hosted_mobs`; without it the call rejects with
   * {@link CapabilityUnavailableError} and sends nothing. A mob the host
   * does not have rejects with `RpcError` (data `kind` `foreign_mob_target`).
   */
  async standing(mobId: string): Promise<MobStanding> {
    if (typeof mobId !== "string") throw new TypeError("mobId must be a string");
    const method = "meta/mobs/standing";
    await this.runtime._requireFeature(
      HOSTED_MOBS,
      method,
      "this gateway does not serve the mobs of a host (meta/mobs/*)",
    );
    await this.runtime._requireFeature(
      MOB_STANDING,
      method,
      "this gateway does not answer a mob's standing (meta/mobs/standing)",
    );
    return parseMobStanding(await this.runtime._rpc(method, { mob_id: mobId }));
  }

  /**
   * Stop or resume a mob of the host (`meta/mobs/lifecycle`).
   *
   * `action` is `"stop"` or `"resume"`: the mob's own stop and resume.
   * Resolves the mob's entry and, for a stop, its stop report; a stop
   * answered without one rejects with {@link ContractMismatchError}. The
   * launch's own mob is not stopped or resumed through this call: it
   * rejects with {@link MobHostingRefusedError} (`default_mob`).
   */
  async lifecycle(mobId: string, action: "stop" | "resume"): Promise<MobLifecycleResult> {
    if (typeof mobId !== "string") throw new TypeError("mobId must be a string");
    if (action !== "stop" && action !== "resume") {
      throw new TypeError('action must be "stop" or "resume"');
    }
    const result = parseMobLifecycleResult(
      await this.call("meta/mobs/lifecycle", { mob_id: mobId, action }),
    );
    if (action === "stop" && result.stopReport === null) {
      // The wire answers a stop with the mob's stop report.
      throw new ContractMismatchError(
        "meta/mobs/lifecycle answered a stop without its stop_report",
      );
    }
    return result;
  }

  /**
   * Replace the definition of a mob of the host (`meta/mobs/redefine`).
   *
   * `mobConfig` is the new definition as TOML text; `expectedRevision` is
   * the revision the update is made against, so an update against a
   * definition that moved is refused (with the revision the host found).
   * Read it from `(await get(mobId)).revision`; a dormant mob has none until
   * a call of its handle that reads the mob (`rt.mob(mobId).status()`, for
   * one) has loaded it. Resolves the mob's entry and the receipt of the
   * update.
   *
   * A definition is changed on a stopped mob: stop the mob, redefine it,
   * resume it. A mob that is not stopped rejects with
   * {@link MobHostingRefusedError} (`mob_not_stopped`), and so does the
   * launch's own mob (`default_mob`): its definition is the launch's. A
   * stopped mob that still holds something rejects with `mob_busy` and
   * `retryable` true: repeat the call once what its detail names has ended.
   */
  async redefine(
    mobId: string,
    mobConfig: string,
    expectedRevision: number,
  ): Promise<MobRedefineResult> {
    if (typeof mobId !== "string") throw new TypeError("mobId must be a string");
    if (typeof mobConfig !== "string") {
      throw new TypeError("mobConfig must be the mob definition as TOML text");
    }
    if (!Number.isSafeInteger(expectedRevision) || expectedRevision < 0) {
      throw new TypeError("expectedRevision must be a non-negative integer");
    }
    return parseMobRedefineResult(
      await this.call("meta/mobs/redefine", {
        mob_id: mobId,
        mob_config: mobConfig,
        expected_revision: expectedRevision,
      }),
    );
  }

  /**
   * Destroy a mob of the host and remove its storage (`meta/mobs/destroy`).
   *
   * The launch's own mob cannot be destroyed while the launch names it: that
   * rejects with {@link MobHostingRefusedError} (`default_mob`).
   */
  async destroy(mobId: string): Promise<MobDestroyResult> {
    if (typeof mobId !== "string") throw new TypeError("mobId must be a string");
    return parseMobDestroyResult(await this.call("meta/mobs/destroy", { mob_id: mobId }));
  }
}

/** Durable monitor convenience surface; lifecycle remains job-owned. */
export class MonitorsHandle {
  /** @internal */
  constructor(private readonly runtime: MetaRuntime) {}

  start(options: MonitorStartOptions): Promise<unknown> {
    const params: Record<string, unknown> = {
      session_id: options.sessionId,
      submission_key: options.submissionKey,
      command: options.command,
      timeout_secs: options.timeoutSecs,
      protocol: options.protocol ?? "framed_jsonl",
      restart_class: options.restartClass,
      delivery: options.delivery,
    };
    if (options.workingDir !== undefined) params.working_dir = options.workingDir;
    if (options.maxLineBytes !== undefined) params.max_line_bytes = options.maxLineBytes;
    if (options.maxNotificationsPerWindow !== undefined) {
      params.max_notifications_per_window = options.maxNotificationsPerWindow;
    }
    if (options.notificationWindowMs !== undefined) {
      params.notification_window_ms = options.notificationWindowMs;
    }
    if (options.maxRetainedDiagnosticBytes !== undefined) {
      params.max_retained_diagnostic_bytes = options.maxRetainedDiagnosticBytes;
    }
    return this.runtime._rpc("monitors/start", params);
  }
}


/** The typed process warnings the `*AndWait` helpers emit. */
export type TurnWarningType =
  | "TurnTrackingUnavailableWarning"
  | "TurnOutputTruncatedWarning"
  | "TurnOutputUnavailableWarning";

/**
 * Emit a typed Node process warning: observable with
 * `process.on("warning", ...)`, where `warning.name` is `type`.
 */
function emitTurnWarning(type: TurnWarningType, message: string): void {
  process.emitWarning(message, { type });
}

/**
 * The `*AndWait` return value for a completed turn: its text, or `null` when
 * it committed none. Truncated text and "no output of its own" are never
 * returned silently: each emits a typed warning.
 */
function textOfTurn(
  identity: string,
  turn: TurnResult,
  operation: string,
): string | null {
  if (turn.outputStatus === "text") {
    if (turn.outputTruncated) {
      emitTurnWarning(
        "TurnOutputTruncatedWarning",
        `${operation} for identity ${identity}: turn ${turn.ticket} returned ` +
          `text cut at the gateway's bound`,
      );
    }
    return turn.output;
  }
  if (turn.outputStatus === "empty") return null;
  emitTurnWarning(
    "TurnOutputUnavailableWarning",
    `${operation} for identity ${identity}: turn ${turn.ticket} completed ` +
      `without output of its own (${turn.outputStatus ?? "unknown"}); ` +
      `resolving null`,
  );
  return null;
}

/**
 * `rt:{identity}:{generation}`: a generated runtime alias, which the gateway
 * resolves to the durable identity it names (the generation is numeric).
 */
const RUNTIME_ALIAS_GENERATION = /^\+?[0-9]+$/;
const U64_MAX = 18446744073709551615n;

/**
 * The member id `meta/run_flow` echoes for a requested one: a generated
 * runtime alias names its durable identity; any other id is kept.
 */
function durableMemberAlias(member: string): string {
  if (member.startsWith("rt:")) {
    const rest = member.slice(3);
    const separator = rest.lastIndexOf(":");
    if (separator > 0) {
      const generation = rest.slice(separator + 1);
      if (
        RUNTIME_ALIAS_GENERATION.test(generation) &&
        BigInt(generation) <= U64_MAX
      ) {
        return rest.slice(0, separator);
      }
    }
  }
  return member;
}

/** The `role_targets` parameter: each role with its member ids. */
function roleTargetsRequest(
  roleTargets: Readonly<Record<string, readonly string[]>>,
): Record<string, string[]> {
  const request: Record<string, string[]> = {};
  for (const [role, members] of Object.entries(roleTargets)) {
    if (
      !Array.isArray(members) ||
      !members.every((member) => typeof member === "string")
    ) {
      throw new TypeError(
        `roleTargets[${JSON.stringify(role)}] must be an array of member id strings`,
      );
    }
    request[role] = [...members];
  }
  return request;
}

/** Whether `meta/run_flow` echoed the binding it was sent. */
function roleTargetsEchoed(
  requested: Readonly<Record<string, readonly string[]>>,
  echoed: unknown,
): boolean {
  if (typeof echoed !== "object" || echoed === null || Array.isArray(echoed)) {
    return false;
  }
  const echoedRoles = echoed as Record<string, unknown>;
  const requestedRoles = Object.keys(requested);
  if (
    Object.keys(echoedRoles).length !== requestedRoles.length ||
    !requestedRoles.every((role) =>
      Object.prototype.hasOwnProperty.call(echoedRoles, role),
    )
  ) {
    return false;
  }
  for (const role of requestedRoles) {
    const echoedMembers = echoedRoles[role];
    if (
      !Array.isArray(echoedMembers) ||
      !echoedMembers.every((member) => typeof member === "string")
    ) {
      return false;
    }
    const expected = new Set((requested[role] ?? []).map(durableMemberAlias));
    const actual = new Set(echoedMembers as string[]);
    if (
      expected.size !== actual.size ||
      ![...expected].every((member) => actual.has(member))
    ) {
      return false;
    }
  }
  return true;
}

/** The typed SDK error for a JSON-RPC error payload. */
function rpcErrorFromPayload(
  err: Record<string, unknown>,
  rid: string,
  method: string,
): Error {
  const code = Number(err.code ?? -1);
  const message = String(err.message ?? String(err));
  const dataKind =
    typeof err.data === "object" && err.data !== null
      ? (err.data as Record<string, unknown>).kind
      : undefined;
  if (code === CAPABILITY_UNAVAILABLE_CODE && dataKind === REALM_MCP_UNAVAILABLE_KIND) {
    return new RealmMcpUnavailableError(message, rid, method, err.data);
  }
  if (code === -32603 && dataKind === REALM_MCP_OUTCOME_UNKNOWN_KIND) {
    return new RealmMcpOutcomeUnknownError(message, rid, method, err.data);
  }
  if (code === -32602 && dataKind === REALM_MCP_REFUSED_KIND) {
    return new RealmMcpRefusedError(message, rid, method, err.data);
  }
  if (code === -32602 && dataKind === MOB_HOST_OUTCOME_UNCERTAIN_KIND) {
    return new MobHostOutcomeUncertainError(message, rid, method, err.data);
  }
  if (code === CAPABILITY_UNAVAILABLE_CODE) {
    return new CapabilityUnavailableError(message, rid, method, err.data);
  }
  if (code === REGISTERED_SPEC_CHANGED_CODE) {
    return new RegisteredSpecChangedError(message, rid, method, err.data);
  }
  if (code === STALE_DELIVERY_SCOPE_CODE) {
    return new StaleScopeError(message, rid, method, err.data);
  }
  if (code === MEMORY_BACKEND_UNAVAILABLE_CODE) {
    return new MemoryBackendUnavailableError(message, rid, method, err.data);
  }
  if (code === CONSOLE_TIMELINE_REPLAY_UNAVAILABLE_CODE) {
    return new ConsoleTimelineReplayUnavailableError(message, rid, method, err.data);
  }
  if (code === STORAGE_RESOLUTION_CODE) {
    return new StorageResolutionError(message, rid, method, err.data);
  }
  if (code === INIT_IN_PROGRESS_CODE) {
    return new InitInProgressError(message, rid, method, err.data);
  }
  if (code === COMPOSITION_PROVENANCE_CODE) {
    return new CompositionProvenanceError(message, rid, method, err.data);
  }
  if (
    code === MEMBER_RELOAD_REQUIRED_CODE &&
    typeof err.data === "object" &&
    err.data !== null &&
    (err.data as Record<string, unknown>).kind === MEMBER_RELOAD_REQUIRED_KIND
  ) {
    return new MemberReloadRequiredError(message, rid, method, err.data);
  }
  if (
    code === -32602 &&
    typeof err.data === "object" &&
    err.data !== null &&
    (err.data as Record<string, unknown>).kind === FLOW_ROLE_TARGETS_REFUSED_KIND
  ) {
    return new FlowRoleTargetsRefusedError(message, rid, method, err.data);
  }
  if (
    code === -32602 &&
    typeof err.data === "object" &&
    err.data !== null &&
    (err.data as Record<string, unknown>).kind === FLOW_RUN_IDEMPOTENCY_CONFLICT_KIND
  ) {
    return new FlowRunIdempotencyConflictError(message, rid, method, err.data);
  }
  if (
    code === -32602 &&
    typeof err.data === "object" &&
    err.data !== null &&
    (err.data as Record<string, unknown>).kind === SYSTEM_ROW_PRUNE_REFUSED_KIND
  ) {
    return new SystemRowPruneRefusedError(message, rid, method, err.data);
  }
  if (
    code === -32602 &&
    typeof err.data === "object" &&
    err.data !== null &&
    (err.data as Record<string, unknown>).kind === TRANSCRIPT_REVISION_CONFLICT_KIND
  ) {
    return new TranscriptRevisionConflictError(message, rid, method, err.data);
  }
  if (
    code === -32602 &&
    typeof err.data === "object" &&
    err.data !== null &&
    (err.data as Record<string, unknown>).kind === TOOL_GRANT_REQUEST_REFUSED_KIND
  ) {
    return new ToolGrantRequestRefusedError(message, rid, method, err.data);
  }
  if (code === -32602) {
    // A field or a rule this SDK does not list stays the plain error below.
    const refusal = parseDecisionFieldRefusal(err.data);
    if (refusal !== null) {
      return new DecisionFieldInvalidError(message, refusal, rid, method, err.data);
    }
  }
  if (code === WORKGRAPH_UNAVAILABLE_CODE) {
    return new WorkGraphUnavailableError(message, rid, method, err.data);
  }
  if (code === WORKGRAPH_CONFLICT_CODE) {
    return new WorkGraphConflictError(message, rid, method, err.data);
  }
  if (code === IDENTITY_REFUSED_CODE) {
    const refusal = parseIdentityRefusal(err.data);
    if (refusal !== null) {
      return new IdentityRefusedError(message, refusal, rid, method, err.data);
    }
  }
  if (code === MOB_HOSTING_REFUSED_CODE) {
    const refusal = parseMobHostingRefusal(err.data);
    if (refusal !== null) {
      return new MobHostingRefusedError(message, refusal, rid, method, err.data);
    }
  }
  if (code === WORK_ORDER_REFUSED_CODE) {
    const refusal = parseWorkOrderRefusal(err.data);
    if (refusal !== null) {
      return new WorkOrderRefusedError(message, refusal, rid, method, err.data);
    }
  }
  if (code === WORK_ORDER_EXCHANGE_REFUSED_CODE) {
    const exchangeError = parseWorkOrderExchangeError(message, rid, method, err.data);
    if (exchangeError !== null) return exchangeError;
  }
  if (code === IDENTITY_UNRESUMABLE_CODE) {
    return new IdentityUnresumableError(message, rid, method, err.data);
  }
  if (code === IDENTITY_HISTORY_UNAVAILABLE_CODE) {
    return new IdentityHistoryUnavailableError(message, rid, method, err.data);
  }
  if (code === IDENTITY_HOST_ADOPTED_CODE) {
    return new IdentityHostAdoptedError(message, rid, method, err.data);
  }
  const announcementError = parseAnnouncementRpcError(code, message, rid, method, err.data);
  if (announcementError !== null) return announcementError;
  if (
    code === -32603 &&
    typeof err.data === "object" &&
    err.data !== null &&
    IDENTITY_WAKE_HELD_KINDS.has(String((err.data as Record<string, unknown>).kind))
  ) {
    return new IdentityWakeHeldError(message, rid, method, err.data);
  }
  const rpcError = new RpcError(code, message, rid, method, err.data);
  if (code === MOB_EVENTS_STALE_CURSOR_CODE) {
    return MobEventsStaleError.fromRpcError(rpcError);
  }
  if (code === EVENT_LOG_CURSOR_REFUSED_CODE) {
    // A kind this SDK does not list stays the plain error.
    const cursorRefused = EventLogCursorRefusedError.fromRpcError(rpcError);
    if (cursorRefused !== null) return cursorRefused;
  }
  return rpcError;
}

/**
 * The result of a JSON-RPC call made over the gateway's Console HTTP route
 * (`POST /console/rpc`), read from the route's answer. `what` names the call
 * in a failure's sentence.
 *
 * A JSON-RPC error in the body is the SDK's typed error whatever the HTTP
 * status: the route refuses a caller it does not admit with a status and
 * such a body. Every other answer that is no result is a
 * {@link TransportError}. The multipart call reads its answer in this order
 * too.
 */
async function consoleRouteResult(
  response: Response,
  what: string,
  id: string,
  method: string,
): Promise<unknown> {
  const responseText = await response.text();
  let body: Record<string, unknown> | null = null;
  if (responseText.trim() !== "") {
    let parsed: unknown;
    try {
      parsed = JSON.parse(responseText);
    } catch {
      if (!response.ok) {
        throw new TransportError(`${what} failed (status=${response.status}): ${responseText}`);
      }
      throw new TransportError(`${what} returned non-JSON response`);
    }
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      if (!response.ok) {
        throw new TransportError(`${what} failed (status=${response.status}): ${responseText}`);
      }
      throw new TransportError(`${what} returned a response that is no JSON object`);
    }
    body = parsed as Record<string, unknown>;
  }
  if (!response.ok && body === null) {
    throw new TransportError(`${what} failed (status=${response.status}): ${response.statusText}`);
  }
  if (body === null) {
    throw new TransportError(`${what} returned an empty response`);
  }
  if ("error" in body) {
    throw rpcErrorFromPayload(body.error as Record<string, unknown>, id, method);
  }
  if (!response.ok) {
    throw new TransportError(`${what} failed (status=${response.status}): ${responseText}`);
  }
  return body.result;
}

/**
 * Options of {@link MetaRuntime.grantTool}: exactly one of `tool` and
 * `family`, and exactly one of `durationMs` and `expiresAtMs`.
 */
export interface GrantToolOptions {
  tool?: string;
  family?: string;
  durationMs?: number;
  expiresAtMs?: number;
  reason?: string;
  decisionRef?: string;
}

/**
 * Running Meta runtime instance.
 *
 * Supports explicit lifecycle (`connect` / `shutdown`).
 */
export class MetaRuntime {
  private _config: MetaBuilderConfig;
  private _transport: PersistentTransport | null;
  private readonly _injectedTransport: PersistentTransport | null;
  private _running = false;
  private _lifecycleTail: Promise<void> = Promise.resolve();
  private _lifecycleTailResult: Promise<void> | null = null;
  private _lifecycleTailIntent: "connect" | "shutdown" | null = null;
  private _lifecycleSequence = 0;
  private _dispatcher = new CallbackDispatcher();
  private _rustHttpBase: string | null = null;
  private _rustHttpPublicBase: string | null = null;
  // Set while a stop of `_transport` was requested and has not fulfilled:
  // the runtime keeps that transport (and its live child) until it does.
  private _stopPending = false;
  // The transport this runtime last bootstrapped, for its termination record.
  private _lastGatewayTransport: PersistentTransport | null = null;
  // What the gateway behind a transport advertises, kept while that
  // transport is the runtime's (see `_featureCapabilities`).
  private _featureCapabilitiesRead: {
    readonly transport: PersistentTransport;
    readonly features: ReadonlySet<string>;
  } | null = null;
  readonly jobs = new JobsHandle(this);
  readonly monitors = new MonitorsHandle(this);
  /** Long-term agents from host code (`meta/identity/*`). */
  readonly identities = new IdentitiesHandle(this);
  /** The mobs of this host: `create`, `list`, `get`, `lifecycle`, `redefine`, `destroy`. */
  readonly mobs = new MobsHandle(this);

  /** @internal */
  constructor(config: MetaBuilderConfig, transport?: PersistentTransport) {
    this._config = config;
    this._transport = transport ?? null;
    this._injectedTransport = transport ?? null;
    for (const [name, handler] of config.scheduleFireHandlers ?? []) {
      this._dispatcher.registerScheduleFireHandler(name, handler);
    }
  }

  /** @internal */
  static async _create(config: MetaBuilderConfig): Promise<MetaRuntime> {
    const runtime = new MetaRuntime(config);
    await runtime.connect();
    return runtime;
  }

  /** Explicitly connect to the runtime. Idempotent. */
  async connect(): Promise<void> {
    if (this._running && this._lifecycleTailIntent === null) return;
    if (
      this._lifecycleTailIntent === "connect" &&
      this._lifecycleTailResult !== null
    ) {
      return this._lifecycleTailResult;
    }

    const previous = this._lifecycleTail;
    const sequence = ++this._lifecycleSequence;
    const operation = (async () => {
      await previous;
      if (this._running) return;

      // A retained transport whose stop has not fulfilled settles first, on
      // that same owner: no second gateway child starts beside a live one,
      // and the factory is not invoked until it does.
      await this._settleRetainedTransport();

      try {
        await this._bootstrap();
      } catch (error) {
        // A failed bootstrap must not leave an unowned child behind: the
        // runtime keeps the transport until its stop fulfils.
        const transport = this._transport;
        this._rustHttpBase = null;
        this._rustHttpPublicBase = null;
        if (transport !== null) {
          try {
            await this._stopRetained(transport);
          } catch (cleanupError) {
            // Every rejected stop keeps the transport with this runtime, so
            // its cleanup travels with the failure: no runtime may be
            // returned. A rejection is not proof the process still runs; the
            // stop's record tells what it observed.
            throw new GatewayStartupCleanupError(error, cleanupError, this._gatewayCleanup());
          }
        }
        throw error;
      }

      // A later queued operation owns the final state. Do not briefly reopen
      // RPC admission when an ordered shutdown is already waiting behind us.
      if (this._lifecycleSequence === sequence) this._running = true;
    })();

    const connect = operation.finally(() => {
      if (this._lifecycleSequence === sequence) {
        this._lifecycleTailResult = null;
        this._lifecycleTailIntent = null;
      }
    });
    this._lifecycleTailResult = connect;
    this._lifecycleTailIntent = "connect";
    this._lifecycleTail = connect.then(
      () => undefined,
      () => undefined,
    );
    return connect;
  }

  /**
   * Stop `transport` and release it only once that stop fulfils. A rejected
   * stop leaves it as this runtime's retained transport, with whatever it
   * still owns, for a later `shutdown()` or `connect()` to retry.
   */
  private async _stopRetained(transport: PersistentTransport): Promise<void> {
    this._stopPending = true;
    await transport.stop();
    if (this._transport === transport) this._transport = null;
    // A transport object can start another gateway process later: what the
    // stopped one advertised is not carried over to it.
    this._featureCapabilitiesRead = null;
    this._stopPending = false;
  }

  /** Rejoin the stop of a retained transport, inside a queued lifecycle operation. */
  private async _settleRetainedTransport(): Promise<void> {
    const transport = this._transport;
    if (this._stopPending && transport !== null) await this._stopRetained(transport);
  }

  /** This runtime's gateway cleanup, for a caller that has no runtime. */
  private _gatewayCleanup(): GatewayCleanup {
    return {
      shutdown: () => this.shutdown(),
      lastTermination: () => this.lastGatewayTermination(),
    };
  }

  /**
   * What the last stop of this runtime's gateway transport observed (see
   * {@link PersistentTransport.lastTermination}), kept after `shutdown()`;
   * `null` while that gateway runs, before any stop, or without a gateway.
   * An exit 0 without escalation is the process outcome only.
   */
  lastGatewayTermination(): TransportTermination | null {
    return (this._transport ?? this._lastGatewayTransport)?.lastTermination() ?? null;
  }

  /**
   * The shutdown horizon, in milliseconds, that this runtime's gateway
   * advertised and its transport accepted (see
   * {@link PersistentTransport.advertisedShutdownHorizonMs}). A process that
   * supervises this application waits at least this long, plus the
   * transport's own TERM and KILL graces, before it kills the gateway.
   * `null` without a running gateway or when the gateway advertised no valid
   * horizon.
   */
  get gatewayShutdownHorizonMs(): number | null {
    return this._transport?.advertisedShutdownHorizonMs() ?? null;
  }

  /**
   * How long this runtime's gateway waits for the answer to one host tool
   * call, in milliseconds, as it advertised it: 120000 with the stock
   * gateway. A tool handler that outlasts it is cut: the agent is given a
   * tool timeout and the call's signal aborts (see {@link HostToolCall}).
   * One call can have less, for one under a shorter `tools.tool_timeouts`
   * entry; `HostToolCall.timeLimitMs` is what that call has. `null` without
   * a running gateway or when the gateway advertised none.
   */
  get hostToolCallTimeLimitMs(): number | null {
    return this._transport?.advertisedHostToolCallTimeLimitMs() ?? null;
  }

  /**
   * Compose the gateway transport for one connect, before any init request:
   * the configured `gatewayTransport()` factory, else the transport given to
   * the constructor, else a default `PersistentTransport`. Subclasses may
   * override it. The returned transport finishes its own trusted startup in
   * `startAsync()`; remote RPC and model parameters never select it.
   */
  protected _makeGatewayTransport(gatewayBin: string): PersistentTransport {
    const timeoutMs = this._config.gatewayTimeoutMs ?? undefined;
    const factory = this._config.gatewayTransportFactory;
    if (factory) {
      const transport = factory({ gatewayBin, timeoutMs });
      if (!(transport instanceof PersistentTransport)) {
        throw new TypeError("gateway transport factory must return a PersistentTransport");
      }
      return transport;
    }
    if (this._injectedTransport !== null) return this._injectedTransport;
    return new PersistentTransport(gatewayBin, { timeout: timeoutMs });
  }

  private async _bootstrap(): Promise<void> {
    // An init progress observer a config was given directly is refused here,
    // before anything is spawned: a refusal costs nothing to clean up.
    checkedInitProgressHandler(this._config.initProgressHandler);
    if (this._config.gatewayBin) {
      const transport = this._makeGatewayTransport(this._config.gatewayBin);
      this._transport = transport;
      this._lastGatewayTransport = transport;
      if (
        this._config.gatewayTransportFactory ||
        this._makeGatewayTransport !== MetaRuntime.prototype._makeGatewayTransport
      ) {
        transport.requireHostStartup();
      }

      // Register builder FIRST — init may trigger callback/build_agent
      if (this._config.sessionBuilder) {
        this._dispatcher.registerBuilder(this._config.sessionBuilder);
      }
      if (this._config.errorCallback !== null) {
        this._dispatcher.registerErrorCallback(this._config.errorCallback);
      }
      if (this._config.rosterProvider !== null) {
        this._dispatcher.registerRosterProvider(this._config.rosterProvider);
      }
      if (this._config.topologyProvider !== null) {
        this._dispatcher.registerTopologyProvider(
          this._config.topologyProvider,
        );
      }
      if (this._config.agentCustomizer !== null) {
        this._dispatcher.registerAgentCustomizer(this._config.agentCustomizer);
      }
      this._dispatcher.registerJobRpc(
        (method, params) => this._rpcUnchecked(method, params),
      );
      if (this._config.jobCredentialResolver !== null) {
        this._dispatcher.registerJobCredentialResolver(
          this._config.jobCredentialResolver,
        );
      }
      transport.setCallbackHandler(
        this._dispatcher.handleCallback.bind(this._dispatcher),
      );
      // Host-owned startup completes before any init request is written.
      await transport.startAsync();

      if (!transport.isRunning()) {
        throw new TransportError(
          `gateway binary failed to start: ${this._config.gatewayBin}`,
        );
      }

      try {
        const initResult = await this._runInit(transport);
        if (
          typeof initResult === "object" &&
          initResult !== null &&
          "http_base_url" in initResult
        ) {
          this._rustHttpBase =
            String(
              (initResult as Record<string, unknown>).http_base_url ?? "",
            ) || null;
        }
        if (typeof initResult === "object" && initResult !== null) {
          const publicBase = (initResult as Record<string, unknown>)
            .http_public_base_url;
          this._rustHttpPublicBase =
            typeof publicBase === "string" && publicBase ? publicBase : null;
        }
      } catch (err) {
        // Pre-fix every error path here was rewritten to a generic
        // `TransportError`, destroying the original RPC code/message
        // (e.g. config errors like `bad mob.toml: line 7`). The fix:
        // re-throw a structured RpcError whenever one was received —
        // fail-closed init refusals (the typed StorageResolutionError)
        // write the error response and then exit, so the process being
        // dead does not make the structured error a transport failure.
        if (isRpcError(err) || err instanceof InitOutcomeUnknownError) {
          throw err;
        }
        if (!transport.isRunning()) {
          throw new TransportError("gateway process died during bootstrap");
        }
        throw new TransportError(
          `meta/init failed: ${err instanceof Error ? err.message : String(err)}`,
        );
      }
      // A gateway that does not read how much the event log keeps took the
      // declaration and ignored it: the launch is refused, and the gateway
      // stopped, before anything runs on a log with no bound.
      await this._requireEventLogRetention();
    } else if (this._config.sessionBuilder) {
      this._dispatcher.registerBuilder(this._config.sessionBuilder);
    } else {
      console.warn(
        "[meta] runtime started without gateway or session builder — " +
          "RPC calls will fail with NotConnectedError",
      );
    }
  }

  /**
   * Run `meta/init` as accepted-then-settled (#550).
   *
   * The init id is generated and its watch registered before the request is
   * written. A gateway that supports the protocol answers `accepted` at once;
   * readiness comes only from the correlated `ready` settlement, and a
   * `failed` settlement throws the typed error with `data.durable_effects`.
   * An older gateway answers once with the final result, which is used as
   * before. Losing the answer, the reader or the gateway after the request
   * was written throws `InitOutcomeUnknownError`: the gateway may have
   * changed native state, so it is never reported as a refusal.
   */
  private async _runInit(transport: PersistentTransport): Promise<unknown> {
    const initId = `init-${randomUUID()}`;
    const params = this._buildInitParams();
    params.init_protocol = INIT_PROTOCOL_ACCEPTED_THEN_SETTLED;
    params.init_id = initId;
    const watch = transport.openInitWatch(initId);
    try {
      // The observer is attached to the watch the transport returned, before
      // the request is written: no phase can precede it.
      const progressHandler = this._config.initProgressHandler ?? null;
      if (progressHandler !== null) watch.observeProgress(progressHandler);
      return await this._initWithWatch(transport, watch, params);
    } finally {
      transport.closeInitWatch(watch);
    }
  }

  private async _initWithWatch(
    transport: PersistentTransport,
    watch: InitWatch,
    params: Record<string, unknown>,
  ): Promise<unknown> {
    const initId = watch.initId;
    const method = "meta/init";
    const rid = nextRequestId(method);
    const request = buildJsonRpcRequest(rid, method, params);
    let response: Record<string, unknown>;
    try {
      response = (await transport.sendAsync(
        request as unknown as Record<string, unknown>,
      )) as Record<string, unknown>;
    } catch (err) {
      const reason = err instanceof TransportReaderFailedError
        ? err.message
        : `no answer to meta/init: ${err instanceof Error ? err.message : String(err)}`;
      throw new InitOutcomeUnknownError(initId, watch.lastPhase, reason);
    }
    if ("error" in response) {
      // Refused before acceptance (or by an older gateway): typed, and
      // nothing past the pre-durable gates ran.
      throw rpcErrorFromPayload(response.error as Record<string, unknown>, rid, method);
    }
    const result = response.result as Record<string, unknown> | null | undefined;
    if (!(typeof result === "object" && result !== null && result.init_state === "accepted")) {
      // An older gateway: its single response is the final init result.
      return result;
    }
    if (result.init_id !== initId) {
      throw new InitOutcomeUnknownError(
        initId,
        watch.lastPhase,
        `the gateway accepted a different init_id (${JSON.stringify(result.init_id)})`,
      );
    }
    let settled: Record<string, unknown>;
    try {
      settled = await watch.settlement(this._config.initDeadlineMs);
    } catch (err) {
      if (err instanceof TransportReaderFailedError || err instanceof InitDeadlineExceeded) {
        throw new InitOutcomeUnknownError(initId, watch.lastPhase, err.message);
      }
      throw err;
    }
    if (settled.outcome === "ready") {
      const ready: Record<string, unknown> = { ...settled };
      delete ready.init_id;
      delete ready.outcome;
      return ready;
    }
    if (settled.outcome === "failed") {
      // The gateway exits now, with no answer to a shutdown request: the stop
      // that follows must not make one, or its rejection would be thrown in
      // place of this refusal.
      transport.initSettledFailed();
      const data = settled.data;
      const errorData: Record<string, unknown> =
        typeof data === "object" && data !== null && !Array.isArray(data)
          ? { ...(data as Record<string, unknown>) }
          : data === undefined || data === null ? {} : { detail: data };
      errorData.durable_effects = settled.durable_effects ?? "possible";
      throw rpcErrorFromPayload(
        {
          code: settled.code ?? -32603,
          message: settled.message ?? "meta/init failed",
          data: errorData,
        },
        rid,
        method,
      );
    }
    throw new InitOutcomeUnknownError(
      initId,
      watch.lastPhase,
      `unrecognized meta/init settlement outcome ${JSON.stringify(settled.outcome)}`,
    );
  }

  private _buildInitParams(): Record<string, unknown> {
    const params: Record<string, unknown> = {};
    if (this._config.preparedApplication) {
      params.prepared_application = {
        bundle_base64: Buffer.from(this._config.preparedApplication.bundle).toString("base64"),
        digest: this._config.preparedApplication.digest,
      };
    } else if (this._config.mobConfigPath) {
      params.mob_config = readFileSync(this._config.mobConfigPath, "utf-8");
    }
    if (this._config.modules.length > 0) {
      params.modules = this._config.modules;
    }
    params.has_session_builder = Boolean(this._config.sessionBuilder);
    const runtimeOptions: Record<string, unknown> = {};
    if (
      this._config.gatingConfigPath !== null &&
      this._config.gatingConfigPath !== undefined
    ) {
      runtimeOptions.gating_config_path = this._config.gatingConfigPath;
    }
    if (this._config.routingConfigPath) {
      runtimeOptions.routing_config_path = this._config.routingConfigPath;
    }
    if (this._config.hostRunnables?.length) {
      runtimeOptions.host_runnables = [...this._config.hostRunnables];
    }
    if (this._config.workgraphEnabled !== null) {
      runtimeOptions.workgraph = this._config.workgraphEnabled;
    }
    if (this._config.mobAnnouncements != null) {
      runtimeOptions.mob_announcements = { ...this._config.mobAnnouncements };
    }
    if (this._config.forkInstructionPolicy !== null) {
      runtimeOptions.fork_instruction_policy = this._config.forkInstructionPolicy;
    }
    if (this._config.identityCreation != null) {
      runtimeOptions.identity_creation = structuredClone(this._config.identityCreation);
    }
    if (this._config.decisionIngresses != null) {
      runtimeOptions.decisions = decisionIngressesOption(this._config.decisionIngresses);
    }
    if (this._config.memberRestore != null) {
      runtimeOptions.member_restore = this._config.memberRestore;
    }
    if (this._config.memoryConfig) {
      runtimeOptions.memory_config = serializeConfig(this._config.memoryConfig);
    }
    if (this._config.agentMemoryConfig) {
      runtimeOptions.agent_memory = serializeConfig(this._config.agentMemoryConfig);
    }
    if (this._config.authConfig) {
      runtimeOptions.auth_config = serializeConfig(this._config.authConfig);
    }
    if (this._config.eventLog) {
      runtimeOptions.event_log = serializeConfig(this._config.eventLog);
    }
    if (this._config.runtimeStore) {
      runtimeOptions.runtime_store = serializeConfig(this._config.runtimeStore);
    }
    if (this._config.consoleConfigPath) {
      runtimeOptions.console_config_path = this._config.consoleConfigPath;
    }
    if (
      this._config.accessConfigPath !== null &&
      this._config.accessConfigPath !== undefined
    ) {
      runtimeOptions.access_config_path = this._config.accessConfigPath;
    }
    if (this._config.meerkatConfigPath) {
      runtimeOptions.meerkat_config_path = this._config.meerkatConfigPath;
    }
    if (this._config.providerCredentialsRoot) {
      runtimeOptions.provider_credentials_root =
        this._config.providerCredentialsRoot;
    }
    if (this._config.sessionIdentityConfigRoot) {
      runtimeOptions.session_identity_config_root =
        this._config.sessionIdentityConfigRoot;
    }
    if (this._config.nativeRealm) {
      runtimeOptions.native_realm = nativeRealmToWire(this._config.nativeRealm);
    }
    if (this._config.memberAuthBinding) {
      runtimeOptions.member_auth_binding = authBindingRefToWire(
        this._config.memberAuthBinding,
      );
    }
    if (this._config.consoleRequireAppAuth !== null) {
      runtimeOptions.console_require_app_auth =
        this._config.consoleRequireAppAuth;
    }
    if (this._config.consoleReadOnly !== null) {
      runtimeOptions.console_read_only = this._config.consoleReadOnly;
    }
    if (this._config.consoleAllowedOrigins && this._config.consoleAllowedOrigins.length > 0) {
      runtimeOptions.console_allowed_origins = [...this._config.consoleAllowedOrigins];
    }
    if (this._config.consoleListNestedMobs !== null) {
      runtimeOptions.console_list_nested_mobs =
        this._config.consoleListNestedMobs;
    }
    if (this._config.consoleMcp != null) {
      runtimeOptions.console_mcp = this._config.consoleMcp;
    }
    if (this._config.consoleLogRetentionMs !== null) {
      runtimeOptions.console_log = {
        retention_ms: this._config.consoleLogRetentionMs,
      };
    }
    if (this._config.httpListen) {
      runtimeOptions.http_listen = this._config.httpListen;
    }
    if (this._config.httpPublicBaseUrl) {
      runtimeOptions.http_public_base_url = this._config.httpPublicBaseUrl;
    }
    if (typeof this._config.allowRemote === "boolean") {
      runtimeOptions.allow_remote = this._config.allowRemote;
    }
    if (this._config.consoleFetchTimeoutMs !== null) {
      runtimeOptions.console_fetch_timeout_ms =
        this._config.consoleFetchTimeoutMs;
    }
    if (this._config.demoLlm) {
      runtimeOptions.demo_llm = true;
    }
    if (this._config.memberCommsAddress) {
      runtimeOptions.member_comms_address = this._config.memberCommsAddress;
    }
    if (this._config.implicitDelegateIdleRetireSecs !== undefined) {
      runtimeOptions.implicit_delegate_idle_retire_secs =
        this._config.implicitDelegateIdleRetireSecs;
    }
    if (this._config.installedArtifacts !== undefined && this._config.installedArtifacts !== null) {
      runtimeOptions.installed_artifacts = this._config.installedArtifacts.map(
        toolArtifactRefToWire,
      );
    }
    if (this._config.maxSessions !== null) {
      runtimeOptions.max_sessions = this._config.maxSessions;
    }
    if (this._config.experimentalLiveConfig != null) {
      runtimeOptions.experimental_live = experimentalLiveGatewayConfigToWire(
        this._config.experimentalLiveConfig,
      );
    }
    if (this._config.openaiLiveConfig != null) {
      runtimeOptions.openai_live = openAiLiveGatewayConfigToWire(
        this._config.openaiLiveConfig,
      );
    }
    if (this._config.consoleVoiceConfig != null) {
      runtimeOptions.console_voice = openAiLiveGatewayConfigToWire(
        this._config.consoleVoiceConfig,
        "console_voice",
      );
    }
    const expectedRevision = this._config.declareSpecUpdateExpectedRevision;
    if (expectedRevision !== undefined && expectedRevision !== null) {
      runtimeOptions.mob_composition = { authority: "authoritative" };
      runtimeOptions.declare_spec_update = { expected_revision: expectedRevision };
    }
    params.runtime_options = runtimeOptions;
    if (this._config.persistentState) {
      params.persistent_state = this._config.persistentState;
    }
    const inFlightDrainMs = this._config.shutdownInFlightDrainMs;
    if (inFlightDrainMs !== undefined && inFlightDrainMs !== null) {
      params.shutdown_in_flight_drain_ms = inFlightDrainMs;
    }
    if (this._config.rosterProvider !== null) {
      params.has_roster_provider = true;
    }
    if (this._config.topologyProvider !== null) {
      params.has_topology_provider = true;
    }
    if (this._config.agentCustomizer !== null) {
      params.has_agent_customizer = true;
    }
    return params;
  }

  /** @internal */
  async _rpc(
    method: string,
    params?: Record<string, unknown>,
    options: RpcOptions = {},
  ): Promise<unknown> {
    if (!this._running) {
      throw new NotConnectedError(
        "runtime not started — no transport available",
      );
    }
    return this._rpcUnchecked(method, params, options);
  }

  /**
   * How long the transport waits for the answer of a request that names no
   * wait of its own, in milliseconds; `undefined` when the transport does
   * not say (or there is none).
   *
   * @internal
   */
  _transportRequestTimeoutMs(): number | undefined {
    const configured = (this._transport as { requestTimeoutMs?: unknown } | null)
      ?.requestTimeoutMs;
    return typeof configured === "number" && Number.isFinite(configured) ? configured : undefined;
  }

  private async _rpcUnchecked(
    method: string,
    params?: Record<string, unknown>,
    options: RpcOptions = {},
  ): Promise<unknown> {
    if (this._transport === null) {
      throw new NotConnectedError(
        "runtime not started — no transport available",
      );
    }
    const rid = nextRequestId(method);
    const request = buildJsonRpcRequest(rid, method, params ?? {});
    if (options.origin) {
      let reply: unknown;
      try {
        reply = await this._transport.sendAsync({ ...request }, { origin: options.origin });
      } catch {
        throw new TransportError("Instruction origin outcome unknown. Reconcile before retrying.");
      }
      return originResult(reply, rid, method);
    }
    const response = (await this._transport.sendAsync(
      request as unknown as Record<string, unknown>,
      { timeoutMs: options.transportTimeoutMs },
    )) as Record<string, unknown>;

    if ("error" in response) {
      throw rpcErrorFromPayload(response.error as Record<string, unknown>, rid, method);
    }
    return response.result;
  }

  /** Authenticated file transfers for the launch mob over this gateway's HTTP origin. */
  files(bearerToken: string): FilesClient {
    if (MOB_VIEWS.has(this)) {
      throw new NotConnectedError("File transfers require the launch mob");
    }
    return new FilesClient(() => this.rustHttpBaseUrl, bearerToken);
  }

  get rustHttpBaseUrl(): string | null {
    return this._rustHttpBase;
  }

  /**
   * Base URL for clients that reach the gateway through a proxy: the
   * `http_public_base_url` the launch advertised (see
   * `MetaBuilder.httpPublicBaseUrl`), falling back to `rustHttpBaseUrl`
   * when none was declared. The SDK's own SSE, multipart and console RPC
   * calls keep using `rustHttpBaseUrl`: this process spawned the gateway
   * and shares its network namespace, so the same-host form always answers.
   */
  get rustHttpPublicBaseUrl(): string | null {
    return this._rustHttpPublicBase ?? this._rustHttpBase;
  }

  /**
   * The address of the Console's MCP door, `POST /console/mcp`:
   * `rustHttpPublicBaseUrl` with the door's path, the address an MCP client
   * outside this process is given. `null` before a gateway is started. A
   * gateway serves the door only when its launch asked for it
   * (`MetaBuilder.consoleMcp`); whether this one does is its `console_mcp`
   * feature capability (`supportsConsoleMcp`).
   */
  get consoleMcpUrl(): string | null {
    const base = this.rustHttpPublicBaseUrl;
    return base ? `${base.replace(/\/+$/, "")}/console/mcp` : null;
  }

  setRustHttpBase(url: string): void {
    this._rustHttpBase = url;
  }

  /** @internal */
  _registerLiveOutputConsumer(
    channelId: string,
    consumer: (output: LiveAssistantOutputAddress) => void,
  ): () => void {
    return this._dispatcher.registerLiveOutputConsumer(channelId, consumer);
  }

  /**
   * The feature capabilities of the gateway behind the current transport,
   * read once per started transport.
   *
   * A gateway process does not change what it serves, so its answer is kept
   * for as long as its transport is the runtime's; a transport started later
   * is asked again. This is the gateway's build, not a fact of any mob.
   *
   * @internal
   */
  async _featureCapabilities(): Promise<ReadonlySet<string>> {
    const transport = this._transport;
    const kept = this._featureCapabilitiesRead;
    if (kept !== null && kept.transport === transport) return kept.features;
    const raw = await this._rpc("meta/capabilities");
    const listed =
      typeof raw === "object" && raw !== null
        ? (raw as Record<string, unknown>).feature_capabilities
        : undefined;
    const features = new Set<string>(
      Array.isArray(listed)
        ? listed.filter((feature): feature is string => typeof feature === "string")
        : [],
    );
    if (transport !== null) this._featureCapabilitiesRead = { transport, features };
    return features;
  }

  /**
   * Refuse `method`, typed, on a gateway that does not advertise
   * `capability`; `without` says what such a gateway would do.
   *
   * @internal
   */
  async _requireFeature(capability: string, method: string, without: string): Promise<void> {
    if (!(await this._featureCapabilities()).has(capability)) {
      throw new CapabilityUnavailableError(
        `capability ${capability} is not available: ${without}`,
        "",
        method,
        { capability },
      );
    }
  }

  /**
   * Refuse a launch that declared how much its event log keeps on a gateway
   * that does not read the declaration.
   *
   * `max_events`, `max_bytes` and `unbounded` are read by a gateway that
   * lists the `event_log_retention` feature capability. An earlier gateway
   * takes the declaration, ignores those keys and keeps every event: the
   * caller asked for a bound and would have none. The capability can only be
   * read once `meta/init` has settled, so the refusal comes after the
   * gateway started; the caller's start rejects with
   * {@link CapabilityUnavailableError} and the gateway is stopped.
   */
  private async _requireEventLogRetention(): Promise<void> {
    if (!this._config.eventLog) return;
    const declared = serializeConfig(this._config.eventLog);
    if (typeof declared !== "object" || declared === null) return;
    const named = EVENT_LOG_RETENTION_KEYS.filter(
      (key) => key in (declared as Record<string, unknown>),
    );
    if (named.length === 0) return;
    // The runtime takes no ordinary request before its start has ended: the
    // gateway is asked on the start's own path.
    const raw = await this._rpcUnchecked("meta/capabilities");
    const listed =
      typeof raw === "object" && raw !== null
        ? (raw as Record<string, unknown>).feature_capabilities
        : undefined;
    if (Array.isArray(listed) && listed.includes(EVENT_LOG_RETENTION)) return;
    throw new CapabilityUnavailableError(
      `capability ${EVENT_LOG_RETENTION} is not available: this gateway does not read ` +
        `${named.join(", ")} in the event log declaration and would keep every event`,
      "",
      "meta/init",
      { capability: EVENT_LOG_RETENTION },
    );
  }

  /** The handle of the mob the launch names. Its requests name no mob. */
  mobHandle(): MobHandle {
    return new MobHandle(this);
  }

  /**
   * The handle of the mob of this host with the id `mobId`.
   *
   * The same {@link MobHandle} as {@link mobHandle} returns, for a mob named
   * by its id: every call it makes carries `mob_id`. Obtaining it sends
   * nothing and loads nothing, and nothing says here whether the host has
   * such a mob: a call on a mob the host does not have rejects with
   * `RpcError` (`-32602`, data `kind` `foreign_mob_target`). {@link mobs}
   * lists and creates the mobs of the host.
   *
   * The gateway must advertise the `mob_addressing` feature capability: an
   * earlier gateway ignores `mob_id` and answers for its own mob, so without
   * the capability every call of the handle rejects with
   * {@link CapabilityUnavailableError} and sends nothing. The capability is
   * read once per started gateway.
   */
  mob(mobId: string): MobHandle {
    if (typeof mobId !== "string") throw new TypeError("mobId must be a string");
    return new MobHandle(mobView(this, mobId));
  }

  /**
   * Receive each `meta/decisions/notice` the stdio gateway writes for an open
   * durable decision: once when the gateway's runtime opens it, or once when
   * the connection starts for a decision already open, and once at the
   * host's first list of it. A question set a member asked (`kind`
   * `ask_user.questions`) arrives this way with no list call: read it with
   * `gatingQuestions()` on the handle of any mob this host serves (the open
   * sets are the host's: each such handle lists them all). That read returns
   * it on a launch with a roster only: on a launch without one a set the
   * store already holds is still noticed and the read returns none, so such
   * a notice is not a readable question. `event` is `held`
   * (nothing of its content shown) or `presented` (shown to the stdio
   * operator at a list, with the rendering). A `held` notice that arrived
   * before a handler was registered is kept (one per decision, the newest
   * 1024 decisions) and handed to the handler when it registers; an older
   * one comes again at the host's own list, so a host that registers late,
   * never lists and had more than 1024 decisions open before can miss the
   * oldest.
   */
  onDecisionNotice(handler: DecisionNoticeHandler): void {
    this._dispatcher.registerDecisionNoticeHandler(handler);
  }

  /**
   * Register or replace a named host runnable's handler. Registration survives
   * reconnecting this runtime. For a fresh process, use
   * `MetaBuilder.onScheduleFire` before `build()` starts the initial connection.
   * Pairs with `MetaBuilder.hostRunnables`. The handler receives
   * the raw occurrence (`schedule_id`, `occurrence_id`, `due_at`, optional
   * `payload`) and may be sync or async; throwing or rejecting fails the
   * durable occurrence attempt. Register before an existing schedule can
   * fire. Return values cross the callback bridge but are not stored as
   * schedule results; a handler returning nothing acknowledges completion.
   */
  onScheduleFire(name: string, handler: ScheduleFireHandler): void {
    this._dispatcher.registerScheduleFireHandler(name, handler);
  }

  sseBridge(): SseBridge {
    return new SseBridge(this);
  }

  async shutdown(): Promise<void> {
    // Close public RPC admission synchronously, even when teardown must wait
    // for an already-admitted connect to finish its ordered bootstrap.
    this._running = false;
    if (
      this._lifecycleTailIntent === "shutdown" &&
      this._lifecycleTailResult !== null
    ) {
      return this._lifecycleTailResult;
    }

    const previous = this._lifecycleTail;
    const sequence = ++this._lifecycleSequence;
    const operation = (async () => {
      await previous;
      this._running = false;
      const transport = this._transport;
      this._rustHttpBase = null;
      this._rustHttpPublicBase = null;
      // Public RPC admission is closed (`_running`); the transport stays this
      // runtime's until its stop fulfils, so a failed stop can be rejoined.
      if (transport !== null) await this._stopRetained(transport);
    })();

    const shutdown = operation.finally(() => {
      if (this._lifecycleSequence === sequence) {
        this._lifecycleTailResult = null;
        this._lifecycleTailIntent = null;
      }
    });
    this._lifecycleTailResult = shutdown;
    this._lifecycleTailIntent = "shutdown";
    this._lifecycleTail = shutdown.then(
      () => undefined,
      () => undefined,
    );
    return shutdown;
  }

  get isRunning(): boolean {
    return this._running;
  }

  // -- Identity-first APIs (REQ-47) -----------------------------------------

  /** Get agent snapshot by identity. */
  async agent(identity: string): Promise<MemberSnapshot> {
    const status = parseIdentityStatus(
      await this._rpc("meta/status_identity", { identity }),
    );
    return {
      agentIdentity: status.agentRuntimeId || status.identity,
      role: status.profile,
      state: status.lifecycleState,
      wiredTo: [],
      labels: status.labels,
    };
  }

  /**
   * Send content to an identity. Content can be a string or content blocks.
   *
   * With `{ trackTurn: true }` the admitted turn is tracked by ticket: the
   * result's `turnTicket` names THIS turn (see {@link waitForTurn}), or
   * `turnUnavailable` says why it could not be tracked. The returned
   * `completionBaseline` is an identity-wide barrier for
   * {@link waitForCompletion}. Never wait by comparing `outputPreview` text.
   *
   * A host that authored `content` from the identity's registered row
   * ({@link registeredSpec}) passes that row's `specDigest` as
   * `expectedSpecDigest`: the gateway re-checks it against the registered
   * row under the identity's lifecycle lock before delivery and throws
   * {@link RegisteredSpecChangedError}, with nothing submitted, when the row
   * changed.
   */
  async send(
    identity: string,
    content: string | DispatchContentBlock[],
    options?: {
      trackTurn?: boolean;
      expectedSpecDigest?: string;
      idempotencyKey?: undefined;
      /** An unkeyed send queues: `"queue"` is the default; a steer needs a key. */
      handlingMode?: "queue";
      /** An urgent notice is a keyed send's. */
      notice?: undefined;
    },
  ): Promise<SendResult>;
  /**
   * A keyed send: the gateway commits `content` as a member continuation
   * under `idempotencyKey`, which belongs to the identity (not a session),
   * and resolves the continuation's receipt with its current delivery
   * status. A retry under the same key never sends twice: it resolves the
   * first receipt, after a respawn, reset or gateway restart too, and other
   * content under the key is refused (`data.kind`
   * `input_idempotency_conflict`). Keys never expire. Follow an `admitted`
   * status with {@link sendStatus}. A key does not combine with `trackTurn`
   * or `expectedSpecDigest`. A gateway that does not advertise
   * `meta/send_status` would ignore the key, so the key is refused with
   * {@link CapabilityUnavailableError} before anything is sent.
   *
   * `handlingMode` is `"queue"` (the default) or `"steer"`, committed with
   * the content: `"steer"` delivers it into the identity's running turn at
   * its next boundary, or starts a turn when the identity is idle, and a
   * replay of the key in another mode is refused as other content is. A
   * steer requires a key: without one it is refused before any call. A
   * gateway that does not advertise the `keyed_send_handling_mode` feature
   * capability would ignore the mode and queue, so a keyed steer is refused
   * there with {@link CapabilityUnavailableError} before anything is sent.
   *
   * `notice: "urgent"` makes a keyed send the operator's urgent notice: the
   * member's next turn takes it before every other queued input and names
   * it, and {@link inputFacts} reads whether the member was told of it and
   * whether the member acknowledged it. A notice needs a key and never
   * steers; both are refused before any call. The gateway refuses a notice
   * for an identity that is externally bound or placed on another host,
   * and commits nothing. A gateway that does not advertise
   * `meta/input_facts` would ignore the notice and send ordinary work, so
   * the notice is refused there with {@link CapabilityUnavailableError}
   * before anything is sent.
   */
  async send(
    identity: string,
    content: string | DispatchContentBlock[],
    options: {
      idempotencyKey: string;
      handlingMode?: "queue" | "steer";
      trackTurn?: false;
      expectedSpecDigest?: undefined;
      notice?: "urgent";
    },
  ): Promise<KeyedSendResult>;
  async send(
    identity: string,
    content: string | DispatchContentBlock[],
    options: {
      trackTurn?: boolean;
      expectedSpecDigest?: string;
      idempotencyKey?: string;
      handlingMode?: "queue" | "steer";
      notice?: string;
    } = {},
  ): Promise<SendResult | KeyedSendResult> {
    if (options.notice !== undefined) {
      if (options.idempotencyKey === undefined) {
        throw new TypeError("notice needs idempotencyKey: an urgent notice is a keyed send");
      }
      if (options.handlingMode === "steer") {
        throw new TypeError(
          'notice does not combine with handlingMode "steer": an urgent notice is delivered at the member\'s next turn',
        );
      }
    }
    if (
      options.idempotencyKey !== undefined &&
      (options.trackTurn || options.expectedSpecDigest !== undefined)
    ) {
      const combined = options.trackTurn ? "trackTurn" : "expectedSpecDigest";
      throw new TypeError(`idempotencyKey does not combine with ${combined}`);
    }
    if (options.handlingMode !== undefined) {
      if (options.handlingMode !== "queue" && options.handlingMode !== "steer") {
        throw new TypeError('handlingMode must be "queue" or "steer"');
      }
      if (options.handlingMode === "steer" && options.idempotencyKey === undefined) {
        throw new TypeError('handlingMode "steer" needs idempotencyKey: an unkeyed send queues');
      }
    }
    const params: Record<string, unknown> = { identity };
    if (typeof content === "string") {
      params.content = content;
    } else {
      params.content = content.map(contentBlockToDict);
    }
    if (options.idempotencyKey !== undefined) {
      await this.requireKeyedSend(
        options.handlingMode === "steer",
        options.notice !== undefined,
      );
      params.idempotency_key = options.idempotencyKey;
      if (options.handlingMode !== undefined) {
        params.handling_mode = options.handlingMode;
      }
      if (options.notice !== undefined) {
        params.notice = options.notice;
      }
      return parseKeyedSendResult(await this._rpc("meta/send", params));
    }
    if (options.trackTurn) params.track_turn = true;
    if (options.expectedSpecDigest !== undefined) {
      params.expected_spec_digest = options.expectedSpecDigest;
    }
    return parseSendResult(await this._rpc("meta/send", params));
  }

  /**
   * Refuse a keyed send, typed, on a gateway that does not serve it: such a
   * gateway ignores `idempotency_key` and would send unkeyed. Keyed sends ship
   * with `meta/send_status`, so its advertisement is the gate. A keyed steer
   * also needs the `keyed_send_handling_mode` feature capability: a gateway
   * without it ignores the mode and queues. A keyed notice needs
   * `meta/input_facts`, which ships with it: a gateway without it ignores
   * the notice and sends ordinary work.
   */
  private async requireKeyedSend(steer = false, notice = false): Promise<void> {
    const raw = await this._rpc("meta/capabilities");
    const methods =
      typeof raw === "object" && raw !== null
        ? (raw as Record<string, unknown>).methods
        : undefined;
    if (!Array.isArray(methods) || !methods.includes("meta/send_status")) {
      throw new CapabilityUnavailableError(
        "this gateway does not serve keyed sends: it would ignore idempotency_key and send unkeyed",
        "",
        "meta/send",
        { requires: "meta/send_status" },
      );
    }
    if (notice && !methods.includes("meta/input_facts")) {
      throw new CapabilityUnavailableError(
        "this gateway does not serve urgent notices: it would ignore notice and send ordinary work",
        "",
        "meta/send",
        { requires: "meta/input_facts" },
      );
    }
    if (steer) {
      const features = (raw as Record<string, unknown>).feature_capabilities;
      if (!Array.isArray(features) || !features.includes(KEYED_SEND_HANDLING_MODE)) {
        throw new CapabilityUnavailableError(
          "this gateway does not serve keyed steers: it would ignore handling_mode and queue",
          "",
          "meta/send",
          { capability: KEYED_SEND_HANDLING_MODE },
        );
      }
    }
  }

  /**
   * The state of an input in a session `identity` has had (`meta/send_status`),
   * as meerkat's `session/input_status` reports it: follow a keyed send's
   * `admitted` status (its `sessionId` and `inputId`) to its terminal state.
   * Resolves `state: null` when the session holds no such input. A session
   * that is neither the identity's current session nor one it held before is
   * refused (`data.kind` `session_not_held_by_identity`).
   */
  async sendStatus(
    identity: string,
    sessionId: string,
    inputId: string,
  ): Promise<SendStatusResult> {
    return parseSendStatusResult(
      await this._rpc("meta/send_status", {
        identity,
        session_id: sessionId,
        input_id: inputId,
      }),
    );
  }

  /**
   * The facts of an input in a session `identity` has had
   * (`meta/input_facts`): whether it is an urgent operator notice and
   * whether the member was told of it, and whether the member
   * acknowledged it. Name the input as for {@link sendStatus}: a keyed
   * send's `admitted` status carries its `sessionId` and `inputId`.
   * Resolves `facts: null` when the session holds no such input. It is
   * refused exactly as {@link sendStatus} is. A fact reads `not_known` when
   * the runtime withheld it from the read.
   */
  async inputFacts(
    identity: string,
    sessionId: string,
    inputId: string,
  ): Promise<InputFactsResult> {
    return parseInputFactsResult(
      await this._rpc("meta/input_facts", {
        identity,
        session_id: sessionId,
        input_id: inputId,
      }),
    );
  }

  /**
   * The identity's REGISTERED roster row (`meta/registered_spec`): the full
   * row the gateway holds and delivers under, including
   * `additional_instructions`, with its canonical digest. Not the roster
   * provider's desired row and not proof that the member's actor adopted
   * every field. Informational: pass `specDigest` to {@link send} as
   * `expectedSpecDigest` and the gateway re-checks it before delivery.
   */
  async registeredSpec(identity: string): Promise<RegisteredSpec> {
    const raw = (await this._rpc("meta/registered_spec", { identity })) as Record<
      string,
      unknown
    >;
    return {
      identity: String(raw.identity ?? identity),
      spec: (raw.spec ?? {}) as Record<string, unknown>,
      specDigest: String(raw.spec_digest),
    };
  }

  /** Dispatch structured input to an identity (`trackTurn` as for {@link send}). */
  async dispatch(
    identity: string,
    input: DispatchInput,
    options?: { trackTurn?: boolean; expectedScope?: undefined },
  ): Promise<DispatchResult>;
  /**
   * Scope-bound dispatch: exact content to the session `expectedScope` (a
   * {@link DeliveryScope} from {@link status}, persisted beforehand) pins,
   * never materialized, repaired, retargeted or prepared. Needs both
   * `idempotencyKey` and `correlationId`, does not combine with `trackTurn`,
   * resolves the admission receipt, and throws {@link StaleScopeError} when
   * the scope moved. Recover a lost reply with {@link recoverDelivery} and
   * the same scope.
   */
  async dispatch(
    identity: string,
    input: DispatchInput,
    options: { trackTurn?: false; expectedScope: DeliveryScope },
  ): Promise<ScopedDispatchResult>;
  async dispatch(
    identity: string,
    input: DispatchInput,
    options: { trackTurn?: boolean; expectedScope?: DeliveryScope } = {},
  ): Promise<DispatchResult | ScopedDispatchResult> {
    const params: Record<string, unknown> = {
      identity,
      dispatch_input: dispatchInputToDict(input),
    };
    if (options.expectedScope !== undefined) {
      if (options.trackTurn) {
        throw new TypeError("expectedScope does not combine with trackTurn");
      }
      params.expected_scope = deliveryScopeToDict(options.expectedScope);
      return parseScopedDispatchResult(await this._rpc("meta/dispatch", params));
    }
    if (options.trackTurn) params.track_turn = true;
    return parseDispatchResult(await this._rpc("meta/dispatch", params));
  }

  /**
   * Read one scoped delivery's state from the scope's ORIGINAL session.
   * Never reads the identity's current session and never resubmits. `absent`
   * is an authoritative point-in-time miss and `unresolved` an unreachable
   * original owner; neither is permission to retry. `timeoutMs` bounds the
   * evidence read (gateway default when omitted).
   */
  async recoverDelivery(
    identity: string,
    scope: DeliveryScope,
    options: { idempotencyKey: string; correlationId: string; timeoutMs?: number },
  ): Promise<ScopedRecovery> {
    const params: Record<string, unknown> = {
      identity,
      scope: deliveryScopeToDict(scope),
      idempotency_key: options.idempotencyKey,
      correlation_id: options.correlationId,
    };
    if (options.timeoutMs !== undefined) {
      params.timeout_ms = Math.max(0, Math.floor(options.timeoutMs));
    }
    return parseScopedRecovery(await this._rpc("meta/recover_delivery", params));
  }

  /**
   * Read one ticketed turn (`meta/turn_result`): its state and, once
   * completed, its OWN output.
   */
  async turnResult(identity: string, ticket: string): Promise<TurnResult> {
    return parseTurnResult(
      await this._rpc("meta/turn_result", { identity, ticket }),
    );
  }

  /**
   * Wait for the turn `ticket` names and resolve ITS typed result.
   *
   * `ticket` is the `turnTicket` of a send/dispatch made with
   * `{ trackTurn: true }`. Unlike {@link waitForCompletion}, no other delivery
   * to this identity (a peer message, a scheduled turn, a fork completion
   * wake) can satisfy this wait, and the output is the turn's own.
   *
   * Resolves the completed {@link TurnResult}. Read `outputStatus` before
   * the text: only `text` carries `output` (`outputTruncated` says whether it
   * was cut); `empty` means the turn committed no text; `no_own_result` means
   * the runtime folded the input into a run already in progress or
   * deduplicated it onto an earlier admission; `unavailable` means the
   * gateway cannot report per-turn output. Throws {@link TurnFailedError}
   * when the turn failed, {@link TurnUnknownError} when the gateway knows no
   * such turn for this identity, and a timeout error.
   *
   * Event-driven: one server-side `meta/wait_for_turn`, which the gateway
   * answers when the ticket settles. `timeoutMs` is the deadline.
   * `pollIntervalMs` applies only against a gateway predating that method,
   * which is polled with `meta/turn_result` instead.
   */
  async waitForTurn(
    identity: string,
    ticket: string,
    options: { timeoutMs?: number; pollIntervalMs?: number } = {},
  ): Promise<TurnResult> {
    const timeoutMs = options.timeoutMs ?? 90_000;
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const raw = await this._serverWait(
        "meta/wait_for_turn",
        { identity, ticket },
        deadline - Date.now(),
      );
      if (raw === null) {
        return this._pollTurnCompat(identity, ticket, timeoutMs, options);
      }
      if (raw.wait === "shutting_down" && raw.state === "pending") {
        throw new WaitEndedError(identity, "shutting_down", `turn ${ticket}`);
      }
      // A server deadline shorter than ours (clamped) is re-issued.
      if (
        raw.wait === "timed_out" &&
        raw.state === "pending" &&
        deadline - Date.now() > 0
      ) {
        continue;
      }
      return settledTurn(identity, ticket, parseTurnResult(raw), timeoutMs);
    }
  }

  /**
   * Run a server-side wait (`meta/wait_for_completion`,
   * `meta/wait_for_turn`) with `timeoutMs` as the caller's deadline. The
   * gateway answers when the awaited change happens (it waits on the
   * runtime's typed change signal) or, typed, at the deadline. Resolves
   * `null` against a gateway predating the method.
   */
  private async _serverWait(
    method: string,
    params: Record<string, unknown>,
    timeoutMs: number,
  ): Promise<Record<string, unknown> | null> {
    const remaining = Math.max(0, Math.floor(timeoutMs));
    try {
      return asWireRecord(
        await this._rpc(
          method,
          { ...params, timeout_ms: remaining },
          { transportTimeoutMs: remaining + SERVER_WAIT_TRANSPORT_HEADROOM_MS },
        ),
      );
    } catch (err) {
      if (isRpcError(err) && err.code === JSONRPC_METHOD_NOT_FOUND) return null;
      throw err;
    }
  }

  /** Compatibility wait for a gateway predating `meta/wait_for_turn`. */
  private async _pollTurnCompat(
    identity: string,
    ticket: string,
    timeoutMs: number,
    options: { pollIntervalMs?: number },
  ): Promise<TurnResult> {
    const pollIntervalMs = options.pollIntervalMs ?? 500;
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const result = await this.turnResult(identity, ticket);
      const remaining = deadline - Date.now();
      if (result.state !== "pending" || remaining <= 0) {
        return settledTurn(identity, ticket, result, timeoutMs);
      }
      await new Promise((resolve) =>
        setTimeout(resolve, Math.min(pollIntervalMs, remaining)),
      );
    }
  }

  /**
   * Read the identity's completion cursor without touching its session.
   *
   * `meta/completion_cursor` is a cursor-only read: the gateway answers
   * from the identity's in-memory completion cursor and never reads the
   * member session. {@link inspectIdentity} does read it (an execution
   * snapshot on the member's session task), which a tight completion poll
   * must avoid because it can hold a staged run.
   *
   * Resolves `null` for a live alias with no identity authority (nothing
   * tracks its turns; do not read that as "no turns yet"). Against a gateway
   * predating the method this falls back to {@link inspectIdentity}.
   */
  async completionCursor(identity: string): Promise<CompletionCursor | null> {
    let raw: unknown;
    try {
      raw = await this._rpc("meta/completion_cursor", { identity });
    } catch (err) {
      if (isRpcError(err) && err.code === JSONRPC_METHOD_NOT_FOUND) {
        return (await this.inspectIdentity(identity)).completionCursor;
      }
      throw err;
    }
    return parseOptionalCompletionCursor(asWireRecord(raw).completion_cursor);
  }

  /**
   * Wait until every identity has completed at least one turn (its
   * autonomous kickoff turn).
   *
   * Event-driven: one server-side `meta/wait_for_completion` per identity
   * (no baseline), which the gateway answers when the first completion is
   * recorded. It never reads the member session and does not poll; an
   * identity that has not materialized yet is simply waited for. `timeoutMs`
   * is the overall deadline.
   *
   * Only as compatibility, a gateway predating the server-side wait, or a
   * live alias with no completion cursor, falls back to the old polling
   * proxy (`pollIntervalMs`): the cursor where one exists, else a non-null
   * `outputPreview`, which under-reports an agent whose kickoff turn
   * committed no assistant text.
   *
   * Throws naming the identities that did not become ready; an RPC error for
   * an identity (an invalid identity) is thrown as is.
   */
  async waitUntilReady(
    identities: string[],
    options: { timeoutMs?: number; pollIntervalMs?: number } = {},
  ): Promise<void> {
    const timeoutMs = options.timeoutMs ?? 60_000;
    const pollIntervalMs = options.pollIntervalMs ?? 1_500;
    const deadline = Date.now() + timeoutMs;
    /** `null` once ready, else why not. */
    const ready = async (identity: string): Promise<string | null> => {
      for (;;) {
        const raw = await this._serverWait(
          "meta/wait_for_completion",
          { identity },
          deadline - Date.now(),
        );
        if (raw === null || raw.outcome === "untracked") {
          return (await this._pollReadyCompat(identity, deadline, pollIntervalMs))
            ? null
            : "timed_out";
        }
        if (raw.outcome === "completed") return null;
        // A failed kickoff run is not readiness; a server deadline shorter
        // than ours (clamped) is re-issued. Both keep waiting while the
        // caller's deadline allows.
        if (
          (raw.outcome === "run_failed" || raw.outcome === "timed_out") &&
          deadline - Date.now() > 0
        ) {
          continue;
        }
        return String(raw.outcome);
      }
    };
    const results = await Promise.all(identities.map(ready));
    const remaining = identities
      .map((identity, index) => ({ identity, reason: results[index] }))
      .filter(({ reason }) => reason !== null)
      .map(({ identity, reason }) =>
        reason === "timed_out" ? identity : `${identity} (${reason})`,
      )
      .sort();
    if (remaining.length > 0) {
      throw new Error(
        `identities did not become ready within ${timeoutMs}ms: ` +
          `${remaining.join(", ")}`,
      );
    }
  }

  /**
   * Compatibility readiness poll for a gateway predating
   * `meta/wait_for_completion`, or a live alias with no cursor.
   */
  private async _pollReadyCompat(
    identity: string,
    deadline: number,
    pollIntervalMs: number,
  ): Promise<boolean> {
    for (;;) {
      try {
        const inspection = await this.inspectIdentity(identity);
        const cursor = inspection.completionCursor;
        if (cursor !== null ? cursor.turns > 0 : inspection.outputPreview !== null) {
          return true;
        }
      } catch {
        // Not ready yet; retried on the next poll.
      }
      const remaining = deadline - Date.now();
      if (remaining <= 0) return false;
      await new Promise((resolve) =>
        setTimeout(resolve, Math.min(pollIntervalMs, remaining)),
      );
    }
  }

  /**
   * Wait until a turn completes past `baseline`, returning the
   * `outputPreview` read at completion.
   *
   * `baseline` is the `completionBaseline` from {@link send} or
   * {@link dispatch}. This compares cursors, so two consecutive turns emitting
   * byte-identical text are still two distinct completions.
   *
   * IDENTITY-WIDE: any completion on this identity after `baseline`
   * satisfies the wait (a peer message, a scheduled turn, a fork completion
   * wake), and the returned preview is the session's latest output, not
   * necessarily your turn's. To wait for one specific turn, use
   * {@link waitForTurn} with a ticket, as {@link sendAndWait} does.
   *
   * Do not mix ticket waits and cursor waits on one identity: a ticket can
   * settle before the identity health monitor counts the same turn on the
   * cursor, so a later cursor wait can be satisfied by that earlier turn.
   *
   * Event-driven: one server-side `meta/wait_for_completion`, which the
   * gateway answers when a completion is recorded (it never reads the member
   * session and does not poll); the output is then read once. `timeoutMs` is
   * the deadline. `pollIntervalMs` applies only against a gateway predating
   * that method, which is polled instead.
   *
   * Throws if the wait times out, if the identity exposes no cursor, or if the
   * runtime incarnation changed — turn counts do not carry across
   * incarnations, so that is reported rather than guessed at either way.
   */
  async waitForCompletion(
    identity: string,
    baseline: CompletionCursor,
    options: { timeoutMs?: number; pollIntervalMs?: number } = {},
  ): Promise<string | null> {
    const timeoutMs = options.timeoutMs ?? 90_000;
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const raw = await this._serverWait(
        "meta/wait_for_completion",
        { identity, after: completionCursorToDict(baseline) },
        deadline - Date.now(),
      );
      if (raw === null) {
        await this._pollCursorPastCompat(identity, baseline, timeoutMs, options);
        return (await this.inspectIdentity(identity)).outputPreview;
      }
      const cursor = parseOptionalCompletionCursor(raw.completion_cursor);
      if (raw.outcome === "completed" && cursor !== null) {
        return (await this.inspectIdentity(identity)).outputPreview;
      }
      if (cursor === null || raw.outcome === "untracked") {
        throw new Error(
          `identity ${identity} reports no completion cursor; this is a live ` +
            `alias with no identity authority`,
        );
      }
      if (raw.outcome === "incarnation_changed") {
        throw new Error(
          `completion baseline ${baseline.epoch}:${baseline.turns} for ` +
            `identity ${identity} belongs to a superseded runtime ` +
            `incarnation (now ${cursor.epoch}:${cursor.turns}); capture a ` +
            `fresh baseline`,
        );
      }
      if (raw.outcome === "timed_out") {
        // A server deadline shorter than ours (clamped) is re-issued.
        if (deadline - Date.now() > 0) continue;
        throw new Error(
          `identity ${identity} did not complete a turn past ` +
            `${baseline.epoch}:${baseline.turns} within ${timeoutMs}ms`,
        );
      }
      throw new WaitEndedError(
        identity,
        String(raw.outcome),
        `baseline ${baseline.epoch}:${baseline.turns}`,
      );
    }
  }

  /**
   * Compatibility wait for a gateway predating
   * `meta/wait_for_completion`.
   */
  private async _pollCursorPastCompat(
    identity: string,
    baseline: CompletionCursor,
    timeoutMs: number,
    options: { pollIntervalMs?: number },
  ): Promise<void> {
    const pollIntervalMs = options.pollIntervalMs ?? 500;
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const cursor = await this.completionCursor(identity);
      if (cursor === null) {
        throw new Error(
          `identity ${identity} reports no completion cursor; the gateway ` +
            `predates the completion contract or this is a live alias with ` +
            `no identity authority`,
        );
      }
      const progress = completionProgressSince(cursor, baseline);
      if (progress === "completed") return;
      if (progress === "incarnation_changed") {
        throw new Error(
          `completion baseline ${baseline.epoch}:${baseline.turns} for ` +
            `identity ${identity} belongs to a superseded runtime ` +
            `incarnation (now ${cursor.epoch}:${cursor.turns}); capture a ` +
            `fresh baseline`,
        );
      }
      const remaining = deadline - Date.now();
      if (remaining <= 0) {
        throw new Error(
          `identity ${identity} did not complete a turn past ` +
            `${baseline.epoch}:${baseline.turns} within ${timeoutMs}ms`,
        );
      }
      await new Promise((resolve) =>
        setTimeout(resolve, Math.min(pollIntervalMs, remaining)),
      );
    }
  }

  /**
   * Send, then wait for the turn that send started and resolve its output.
   *
   * Resolves the text of {@link sendAndWaitOutcome}; use that method for the
   * typed {@link AwaitedTurn}, which says whether the text is attributed to
   * this send. The contract:
   *
   * - Tracked (a `turn_driven` member): the send carries a turn ticket and
   *   the wait is per-admission, so another delivery to this identity cannot
   *   satisfy it and the text is this turn's own committed output (`null`
   *   when it committed none). Text cut at the gateway's bound emits a
   *   `TurnOutputTruncatedWarning`; a turn that completed without output of
   *   its own resolves `null` with a `TurnOutputUnavailableWarning`.
   * - Untracked (an `autonomous_host` member, the default mode; an
   *   externally bound member; host human input; a bridge that cannot report
   *   output; `runtime_refused`; `session_rotated`; a gateway predating turn
   *   tickets): the call waits on the identity-wide completion cursor, as
   *   before, and emits a `TurnTrackingUnavailableWarning` naming the
   *   `turnUnavailable` code. That text is NOT attributed: another
   *   delivery's turn may have produced it (`AwaitedTurn.attributed` is
   *   `false` and `untrackedCode` carries the code).
   * - `requireAttribution: true` throws `TurnTrackingUnavailableError` in
   *   every untracked case.
   * - `not_delivered` (nothing ran) throws `TurnNotDeliveredError`.
   *
   * The send happens exactly once; nothing here ever resends. Every failure
   * after admission carries the send result as `admission`: a transport or
   * RPC failure of the exact-ticket wait is retried, for that ticket only,
   * until `timeoutMs` and then throws `PostAdmissionObservationError` (with
   * `ticket`); `TurnFailedError`, `TurnUnknownError`, `WaitEndedError` and
   * `TurnWaitTimeoutError` carry it. Warnings are Node process warnings
   * (`process.on("warning")`, whose `name` is the warning type).
   */
  async sendAndWait(
    identity: string,
    content: string | DispatchContentBlock[],
    options: AndWaitOptions = {},
  ): Promise<string | null> {
    return (await this.sendAndWaitOutcome(identity, content, options)).text;
  }

  /** {@link sendAndWait}, resolving the typed {@link AwaitedTurn}. */
  async sendAndWaitOutcome(
    identity: string,
    content: string | DispatchContentBlock[],
    options: AndWaitOptions = {},
  ): Promise<AwaitedTurn> {
    const result = await this.send(identity, content, { trackTurn: true });
    return this._awaitAdmitted(identity, result, "send", options);
  }

  /**
   * Dispatch, then wait for the turn it started and resolve its output (the
   * contract of {@link sendAndWait}; the typed form is
   * {@link dispatchAndWaitOutcome}).
   */
  async dispatchAndWait(
    identity: string,
    input: DispatchInput,
    options: AndWaitOptions = {},
  ): Promise<string | null> {
    return (await this.dispatchAndWaitOutcome(identity, input, options)).text;
  }

  /** {@link dispatchAndWait}, resolving the typed {@link AwaitedTurn}. */
  async dispatchAndWaitOutcome(
    identity: string,
    input: DispatchInput,
    options: AndWaitOptions = {},
  ): Promise<AwaitedTurn> {
    const result = await this.dispatch(identity, input, { trackTurn: true });
    return this._awaitAdmitted(identity, result, "dispatch", options);
  }

  private async _awaitAdmitted(
    identity: string,
    result: SendResult | DispatchResult,
    operation: string,
    options: AndWaitOptions,
  ): Promise<AwaitedTurn> {
    if (result.turnTicket != null) {
      const ticket = result.turnTicket;
      const turn = await this._observeAdmittedTurn(
        identity,
        result,
        ticket,
        operation,
        options,
      );
      return {
        text: textOfTurn(identity, turn, operation),
        attributed: true,
        admission: result,
        ticket,
        outputStatus: turn.outputStatus,
        untrackedCode: null,
      };
    }
    const unavailable = result.turnUnavailable;
    if (unavailable != null && !unavailable.delivered) {
      const refused = new TurnNotDeliveredError(
        identity,
        operation,
        unavailable.code,
        unavailable.reason,
      );
      refused.admission = result;
      throw refused;
    }
    const code = unavailable?.code ?? null;
    const reason = unavailable?.reason ?? null;
    if (options.requireAttribution === true) {
      throw new TurnTrackingUnavailableError(identity, operation, result, code, reason);
    }
    const detail =
      code !== null
        ? `${code}: ${reason}`
        : "the gateway returned no turn ticket (it predates turn tickets)";
    emitTurnWarning(
      "TurnTrackingUnavailableWarning",
      `${operation} for identity ${identity} could not track its own turn ` +
        `(${detail}); waiting on the identity-wide completion cursor ` +
        `instead, which another delivery's completion can also satisfy, so ` +
        `the result is not attributed to this delivery`,
    );
    let text: string | null;
    try {
      text = await this._waitForAdmission(
        identity,
        result.completionBaseline,
        operation,
        options,
      );
    } catch (err) {
      // RPC and transport failures are observation failures. The cursor
      // path's own errors (a wait that ended, the deadline, no baseline, a
      // superseded incarnation, a live alias, a raw transport timeout or
      // closed process) keep their type and semantics; each still carries
      // the admission, with no ticket, so the caller never redispatches.
      if (isRpcError(err) || err instanceof TransportError || err instanceof NotConnectedError) {
        throw new PostAdmissionObservationError(identity, operation, result, null, 1, err);
      }
      attachAdmission(err, result, null);
      throw err;
    }
    return {
      text,
      attributed: false,
      admission: result,
      ticket: null,
      outputStatus: null,
      untrackedCode: code,
    };
  }

  /**
   * Wait for an admitted delivery's own turn, by its ticket only. A
   * transport or RPC failure of the wait retries the same exact-ticket
   * observation, with bounded backoff, until the caller's deadline; the
   * delivery is never repeated. The turn's typed outcomes (failed, unknown,
   * wait ended, still pending at the deadline) are thrown with the admission
   * attached.
   */
  private async _observeAdmittedTurn(
    identity: string,
    result: SendResult | DispatchResult,
    ticket: string,
    operation: string,
    options: AndWaitOptions,
  ): Promise<TurnResult> {
    const timeoutMs = options.timeoutMs ?? 90_000;
    const deadline = Date.now() + timeoutMs;
    for (let attempts = 1; ; attempts += 1) {
      try {
        return await this.waitForTurn(identity, ticket, {
          timeoutMs: Math.max(0, deadline - Date.now()),
          pollIntervalMs: options.pollIntervalMs,
        });
      } catch (err) {
        if (isTurnOutcomeError(err)) {
          // A tracked outcome names its turn: a WaitEndedError gets the
          // top-level ticket too, for parity with the other outcomes.
          attachAdmission(err, result, ticket);
          throw err;
        }
        const remaining = deadline - Date.now();
        if (remaining <= 0) {
          throw new PostAdmissionObservationError(
            identity,
            operation,
            result,
            ticket,
            attempts,
            err,
          );
        }
        const backoff = Math.min(
          OBSERVATION_RETRY_INITIAL_MS * 2 ** Math.min(attempts - 1, 5),
          OBSERVATION_RETRY_MAX_MS,
          remaining,
        );
        await new Promise((resolve) => setTimeout(resolve, backoff));
      }
    }
  }

  private async _waitForAdmission(
    identity: string,
    baseline: CompletionCursor | null,
    operation: string,
    options: { timeoutMs?: number; pollIntervalMs?: number },
  ): Promise<string | null> {
    if (baseline === null) {
      throw new Error(
        `${operation} returned no completion_baseline for identity ` +
          `${identity}; the gateway predates the completion contract, so the ` +
          `turn cannot be awaited without an unsound text comparison`,
      );
    }
    return this.waitForCompletion(identity, baseline, options);
  }

  /**
   * The roster as the Console lists it (`meta/console/list_identities`):
   * one {@link ConsoleIdentityRecord} per member, with its current session
   * binding, its labels, its addressability and its health. This is the
   * supported identity to session map.
   *
   * `labels` are display data, as the Console shows them: under `role` the
   * member's role in its mob (the name of its profile), whatever label
   * named `role` the member carries. No label is instruction authority.
   *
   * The gateway serves it on its Console HTTP route alone, so the call
   * needs `rustHttpBaseUrl` (set once the gateway is started) and throws
   * {@link NotConnectedError} without it. The call carries no token, so
   * only a Console the host opened (`consoleAuthRequired(false)`) answers
   * it. A Console that requires a signed-in caller, which is the default,
   * refuses it with the gateway's error (an {@link RpcError}, `-32600`,
   * data `kind` `unauthenticated`).
   *
   * The listing is a read model, and for a moment after a change it can
   * lag: an answer can predate an agent created a moment before, or hold
   * only that agent's member record (its name in place of its display name
   * and of its runtime id, and no `memberId`). A caller that lists right
   * after a create reads again until the record names its `memberId`. Call
   * it outside build and tool callbacks, once around a start or a
   * reconcile, not per member build.
   */
  async listIdentities(): Promise<ConsoleIdentityRecord[]> {
    const raw = await this._consoleRpc("meta/console/list_identities", {});
    const listed =
      typeof raw === "object" && raw !== null
        ? (raw as Record<string, unknown>).identities
        : undefined;
    return (Array.isArray(listed) ? listed : [])
      .filter((record) => typeof record === "object" && record !== null)
      .map(parseConsoleIdentityRecord);
  }

  /**
   * One JSON-RPC call over the gateway's Console HTTP route
   * (`POST /console/rpc`), for a method that route alone serves.
   *
   * @internal
   */
  async _consoleRpc(method: string, params: Record<string, unknown>): Promise<unknown> {
    const baseUrl = this.rustHttpBaseUrl;
    if (baseUrl === null) {
      throw new NotConnectedError(
        `${method} is served over the Console HTTP route and requires rustHttpBaseUrl: ` +
          "start the gateway or call runtime.setRustHttpBase(...)",
      );
    }
    const id = nextRequestId(method);
    let response: Response;
    try {
      response = await fetch(`${baseUrl.replace(/\/$/, "")}/console/rpc`, {
        method: "POST",
        headers: { "content-type": "application/json", accept: "application/json" },
        body: JSON.stringify(buildJsonRpcRequest(id, method, params)),
      });
    } catch (error) {
      throw new TransportError(
        `console RPC ${method} failed: ${error instanceof Error ? error.message : String(error)}`,
        { cause: error },
      );
    }
    return consoleRouteResult(response, `console RPC ${method}`, id, method);
  }

  /** Subscribe to events for an identity. */
  async subscribe(identity: string): Promise<unknown> {
    return this._rpc("meta/subscribe", { identity });
  }

  /** Get identity status. */
  async status(identity: string): Promise<IdentityStatus> {
    return parseIdentityStatus(
      await this._rpc("meta/status_identity", { identity }),
    );
  }

  /** Respawn an identity (non-destructive recovery). */
  async respawn(identity: string): Promise<unknown> {
    return this._rpc("meta/respawn", { identity });
  }

  /** Retire an identity. */
  async retire(identity: string): Promise<unknown> {
    return this._rpc("meta/retire", { identity });
  }

  /**
   * Reset an identity: destructive, it continues on a fresh session.
   *
   * The reset is not refused while the member has work in flight, as `retire`
   * is. It cancels the run in flight (terminal `cancelled`, not requeued) and
   * cancels every input still queued on the member before the runtime starts
   * it (terminal `cancelled`, completion `runtime_terminated`; `abandoned` for
   * one Core still finds pending only when it archives the retired runtime;
   * one already started is cancelled as the run in flight is); nothing moves
   * to the fresh session, and the answer names none of them. A tracked turn
   * settles `failed` (`turnResult`), a keyed send's admitted pair reads
   * `cancelled` or `abandoned` (`sendStatus`), and an unkeyed, untracked send
   * has no per-input read: a `waitForCompletion` on its baseline ends
   * `incarnation_changed`.
   *
   * To reset only an idle member, call `retire` first: it rejects with
   * `IdentityHistoryUnavailableError` (`kind` `"identity_wake_retryable"`)
   * while the member is being woken or has work in flight, a queued input
   * included, and interrupts nothing. Once it succeeds, `reset` ends no work
   * unless a delivery woke the member in between. Do not decide a reset from
   * rows of Core's runtime store: they are not a supported surface.
   */
  async reset(identity: string): Promise<unknown> {
    return this._rpc("meta/reset", { identity });
  }

  /**
   * Append one keyed instruction activation to a member's current session.
   *
   * Host-only. `activation` is Meerkat's `InstructionActivationRequest`
   * (`revision`, `activation_id`, `expectation`, optional `supersedes`,
   * `body`). The activation is a new transcript row that the member's next
   * turn sees; history is never rewritten. Resolves to `{ identity, receipt }`,
   * where `receipt.disposition` is `"applied"` or `"duplicate"`.
   *
   * A refusal rejects with an RPC error whose `data.class` is `"admission"`
   * (plus `data.instruction_activation_code`, for example `"session_busy"` or
   * `"live_channel_open"`), `"session"` (plus `data.session_error_code` and,
   * when the request itself was refused, `data.instruction_activation_error_code`
   * such as `"digest_mismatch"` or `"effective_activation_conflict"`),
   * `"runtime"` or `"owner_task"`. Nothing is retried: on `session_busy` or
   * `live_channel_open`, retry at your own next boundary.
   *
   * A call made while the member is mid-turn BLOCKS until that turn
   * finalizes, so it can wait for a whole turn. It then applies at the
   * boundary, never inside the turn, or rejects with `session_busy` if more
   * runtime work is already queued there. `options.transportTimeoutMs` sets
   * how long this call waits for the reply; it defaults to the transport's
   * request timeout, so raise it for members with long turns. If the wait
   * times out, the activation may still apply at the boundary: re-send the
   * identical activation, which answers `"applied"`, `"duplicate"` or the
   * typed refusal.
   *
   * @deprecated Since 0.9.11: keep standing instructions with
   * {@link setInstruction}. This method keeps working.
   */
  async activateMemberInstruction(
    identity: string,
    activation: Record<string, unknown>,
    options: { transportTimeoutMs?: number } = {},
  ): Promise<Record<string, unknown>> {
    const raw = await this._rpc(
      "meta/member_activate_instruction",
      { identity, activation },
      { transportTimeoutMs: options.transportTimeoutMs },
    );
    return raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  }

  /**
   * Read the durable instruction activations of a member's current session.
   * Host-only. Resolves to `{ identity, page }` with Meerkat's
   * `InstructionActivationReadPage`.
   */
  async memberInstructionActivations(
    identity: string,
    query: { namespace?: string; key?: string; offset?: number; limit?: number } = {},
  ): Promise<Record<string, unknown>> {
    const params: Record<string, unknown> = { identity };
    for (const [name, value] of Object.entries(query)) {
      if (value !== undefined) params[name] = value;
    }
    const raw = await this._rpc("meta/member_instruction_activations", params);
    return raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  }

  /**
   * Write one operator instruction for the members `target` selects.
   *
   * Host-only. `target` is `{ kind: "mob" }` (every member of the gateway's
   * mob), `{ kind: "profile", profile }` or `{ kind: "member", identity }`.
   * A member target is for that member alone: Meta's verb refuses a target
   * that carries `include_forks`, and a record for a member and its forks is
   * written by a Rust host that embeds Meta, through the mob handle's
   * `set_operator_instruction` ({@link instructionStatus} shows it).
   * The slot is `namespace` (one your host owns) and `key`; `revision` is at
   * least 1 and strictly increasing per slot; `body` is the exact text, at
   * most 256 KiB. `options.contentSha256` (`"sha256:<hex>"` of the body),
   * when given, must be the body's.
   *
   * Resolves to Meerkat's write receipt once the record is durable:
   * `disposition` (`"committed"`, or `"duplicate"` for an exact repeat),
   * `generation` and `matched_members`. Each selected member receives the
   * instruction at its next run start, never inside a run;
   * {@link instructionStatus} reports it. A refusal rejects with an RPC
   * error whose `data.instruction_set_code` names it, for example
   * `"stale_revision"` or `"body_too_large"`.
   */
  async setInstruction(
    namespace: string,
    key: string,
    revision: number,
    body: string,
    target:
      | { kind: "mob" }
      | { kind: "profile"; profile: string }
      | { kind: "member"; identity: string },
    options: { contentSha256?: string } = {},
  ): Promise<Record<string, unknown>> {
    const params: Record<string, unknown> = {
      namespace,
      key,
      revision,
      body,
      target: { ...target },
    };
    if (options.contentSha256 !== undefined) params.content_sha256 = options.contentSha256;
    const raw = await this._rpc("meta/set_instruction", params);
    return raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  }

  /**
   * Revoke one operator instruction at a higher revision.
   *
   * Host-only. The record keeps its target; the members it selected drop the
   * instruction at their next run start. Resolves to Meerkat's write
   * receipt, as {@link setInstruction} does.
   */
  async revokeInstruction(
    namespace: string,
    key: string,
    revision: number,
  ): Promise<Record<string, unknown>> {
    const raw = await this._rpc("meta/revoke_instruction", { namespace, key, revision });
    return raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  }

  /**
   * Read the operator instructions of the gateway's mob and one page of
   * members.
   *
   * Host-only; read from committed state, so no member is woken. `namespace`
   * and `key` narrow the records; `identity` or `profile` narrows the
   * members; `offset` and `limit` (1 to 200, 100 by default) page them.
   * Resolves to `{ mob_id, generation, desired, members }` (plus
   * `next_offset` when there is another page): each record with its
   * `target`, and each member, named by its `identity`, with its delivery and
   * per-slot state. Advisory values such as a pending reason can be new to
   * this SDK: keep an unknown one as it is.
   */
  async instructionStatus(
    query: {
      namespace?: string;
      key?: string;
      identity?: string;
      profile?: string;
      offset?: number;
      limit?: number;
    } = {},
  ): Promise<Record<string, unknown>> {
    const params: Record<string, unknown> = {};
    for (const [name, value] of Object.entries(query)) {
      if (value !== undefined) params[name] = value;
    }
    const raw = await this._rpc("meta/instruction_status", params);
    return raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  }

  /**
   * Remove named ordinary System rows from a member's current session.
   *
   * Host-only. `remove` names each row as a member history read showed it:
   * `{ index, content_sha256 }`, its 0-based message index and
   * `sha256:<64 lowercase hex>` over the row's content as UTF-8 text. Only
   * ordinary System rows are removed; the rows after a removed one move up.
   * With `retireSupersededActivationBodies` the same commit also retires the
   * body of every superseded instruction activation (a key's newest body is
   * never retired). `expectedParentRevision` is an optional extra
   * compare-and-swap; the per-row digest is the main guard. `note` is the
   * audit note (the commit's reason kind is always `system-row-prune`). The
   * member is not woken and no model is called.
   *
   * Resolves to `{ identity, session_id, pruned, removed_rows,
   * retired_bodies, message_count, revision }` (plus `parent_revision` when
   * `pruned`); `pruned` is `false` when nothing was named and there was
   * nothing to retire. A refused row rejects with
   * {@link SystemRowPruneRefusedError} (`-32602`, with its `index` and
   * `cause`) and a stale `expectedParentRevision` with
   * {@link TranscriptRevisionConflictError} (`-32602`, with `expected` and
   * `actual`), nothing written. Chaining calls on the returned `revision`
   * fails whenever a turn ran in between: the per-row digest is the guard to
   * rely on, and a conflict means read the history again. A member running a
   * turn rejects with an RPC error `-32015`: retry when it is idle. A
   * session Core holds rejects with `IdentityWakeHeldError` (its `kind` and
   * `durableResumeHold` name the hold). Any other failure is an RPC error
   * `-32000`, its message naming the cause (no current session, a member
   * placed on another host, an archived session, a malformed document).
   */
  async pruneMemberSystemRows(
    identity: string,
    remove: ReadonlyArray<{ index: number; content_sha256: string }>,
    options: {
      retireSupersededActivationBodies?: boolean;
      expectedParentRevision?: string;
      note?: string;
    } = {},
  ): Promise<Record<string, unknown>> {
    const params: Record<string, unknown> = { identity, remove: [...remove] };
    if (options.retireSupersededActivationBodies) {
      params.retire_superseded_activation_bodies = true;
    }
    if (options.expectedParentRevision !== undefined) {
      params.expected_parent_revision = options.expectedParentRevision;
    }
    if (options.note !== undefined) params.note = options.note;
    const raw = await this._rpc("meta/prune_member_system_rows", params);
    return raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  }

  /**
   * Compact a member's conversation now.
   *
   * Host-only (`meta/compact_member`); the Console's RPC route does not
   * forward it. The member runs one maintenance turn that compacts its
   * conversation: the older turns are summarized and the most recent ones
   * are kept. The call costs one model turn and two in-place rebuilds of the
   * member, one before that turn and one after it, on the same conversation.
   * A `meta/compact_member` call that is admitted rebuilds the identity,
   * whether it then compacts, compacts nothing or fails. On a 0.9.15
   * gateway a completed call keeps an identity's listing and management
   * of the mobs it created with its own tools (one run; a call that
   * times out, or completes without compacting, rebuilds by the same
   * step: read from the source, not run), unless the same-session step
   * does not serve its member (see the RPC reference); against a
   * gateway on 0.9.9 through 0.9.14 the call costs it that, and
   * upgrading does not give it back (see the `meta/compact_member`
   * section of the RPC reference). Where the cost applies, have the
   * identity destroy a mob it created before the call if it must not be
   * left running unmanaged. Call it against a 0.9.15 gateway: on 0.9.9
   * through 0.9.14 a call that fails leaves the agent with the call's low
   * compaction threshold.
   * Against an earlier gateway a changed instruction that waits for a
   * compaction takes effect with it: an update answered
   * `applies_after_compaction` because the member's model takes a system
   * instruction only ahead of the conversation. The gateway now applies such
   * a change at the member's next run and needs no compaction for it.
   *
   * `options.floorTokens` is the member's compaction threshold for that one
   * turn, in tokens (gateway default 1024, a positive integer). A
   * conversation shorter than the floor is left as it is, so name a lower
   * floor for a shorter one; a conversation of only a few turns may not get
   * smaller whatever the floor, and the call can then fail with
   * `compact_member_completion_failed` (see the RPC reference). Always
   * check the result's `compaction_applied`:
   * `false` means the conversation holds no fewer messages than before the
   * call, so treat it as not compacted.
   *
   * `options.timeoutMs` (gateway default 60000) is how long the gateway
   * watches the maintenance turn. It bounds the watching, not the turn: past
   * it the call rejects even if the compaction completes later. The gateway
   * holds the call for longer than `timeoutMs` (a further 5 seconds of
   * watching, and the two rebuilds), so this call waits for the reply for
   * `timeoutMs` plus 30 seconds, whatever the transport's own request
   * timeout is. If that wait ends first, the call rejects with the
   * transport's timeout error and the gateway still owns the operation; a
   * second call for the member then rejects with `compact_member_busy` while
   * it does.
   *
   * Resolves to the gateway's result as it is: `{ identity, session_id,
   * floor_tokens, messages_before, messages_after, compaction_applied,
   * head_revision, last_rewrite_reason }`. The message counts,
   * `compaction_applied` and the revision facts are `null` when the gateway
   * has no transcript-edit service.
   *
   * A failure rejects with an RPC error (`-32000`) whose `data.kind` names
   * it, with `data.stage`, `data.operation_id` and `data.identity`:
   * `compact_member_busy` (a compaction already owns the member),
   * `compact_member_refused` (the member has no durable session),
   * `compact_member_timeout` (`stage` `"terminal_pending"`: the turn has not
   * ended, or its end is not known, and the gateway keeps the operation;
   * `"profile_restored"`: the turn completed after the deadline and the
   * member is back on its own threshold), `compact_member_completion_failed`
   * (the turn ended without success; `data.completion_type` says how),
   * `compact_member_superseded` (the member was rebuilt or replaced
   * meanwhile), `compact_member_admission_pending`,
   * `compact_member_admission_failed`, `compact_member_observation_failed`
   * and `compact_member_rebuild_failed`. The list is open: a kind or a stage
   * it does not name reaches the caller the same way, and a later release
   * may change which stage a failure reports. A gateway whose wiring cannot
   * serve the verb rejects with an RPC error `-32016` before anything
   * changes. A `timeoutMs` that is not a finite number of at least one
   * millisecond rejects with `RangeError` before any request.
   */
  async compactMember(
    identity: string,
    options: { floorTokens?: number; timeoutMs?: number } = {},
  ): Promise<Record<string, unknown>> {
    const { floorTokens, timeoutMs } = options;
    if (timeoutMs !== undefined && !(Number.isFinite(timeoutMs) && timeoutMs >= 1)) {
      throw new RangeError(
        "compactMember timeoutMs must be a finite number of at least 1 millisecond",
      );
    }
    const params: Record<string, unknown> = { identity };
    if (floorTokens !== undefined) params.floor_tokens = floorTokens;
    if (timeoutMs !== undefined) params.timeout_ms = Math.floor(timeoutMs);
    const watchedMs =
      timeoutMs === undefined ? COMPACT_MEMBER_DEFAULT_TIMEOUT_MS : Math.floor(timeoutMs);
    const raw = await this._rpc("meta/compact_member", params, {
      transportTimeoutMs: watchedMs + COMPACT_MEMBER_TRANSPORT_HEADROOM_MS,
    });
    return raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  }

  /**
   * Grant one of an identity's grant-gated tool names or tool families.
   *
   * Name exactly one of `tool` and `family`: the gate the member's next
   * build resolves (its profile's `tools.grant_gated` joined with its
   * role's) must name it. Bound the grant by exactly one of `durationMs` and
   * `expiresAtMs` (UNIX ms), at most the gateway's maximum lifetime.
   * `decisionRef` records your own reference to the decision you made before
   * issuing, as attribution. The grant applies across the member's respawns
   * and the gateway's restarts, opens the tool at the member's next model
   * request and wakes nothing. Resolves `{grant, applies}`: `applies` says
   * whether the grant applies to the member's running build (`"now"`,
   * `"not_mounted"` or `"at_next_build"`); it is advisory, and an older
   * gateway leaves it out. A refused request rejects with
   * {@link ToolGrantRequestRefusedError}.
   */
  async grantTool(
    identity: string,
    options: GrantToolOptions,
  ): Promise<Record<string, unknown>> {
    if ((options.tool === undefined) === (options.family === undefined)) {
      throw new TypeError("grantTool names exactly one of tool and family");
    }
    const params: Record<string, unknown> = {
      identity,
      target:
        options.tool !== undefined
          ? { kind: "tool", name: options.tool }
          : { kind: "family", family: options.family },
    };
    if (options.durationMs !== undefined) params.duration_ms = options.durationMs;
    if (options.expiresAtMs !== undefined) params.expires_at_ms = options.expiresAtMs;
    if (options.reason !== undefined) params.reason = options.reason;
    if (options.decisionRef !== undefined) params.decision_ref = options.decisionRef;
    const raw = await this._rpc("meta/tool_grants/grant", params);
    return raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  }

  /**
   * Revoke one of this gateway's identity grants. Idempotent: revoking a
   * grant that already ended answers it as it stands. Resolves
   * `{grant, changed}`; a grant this gateway's mob does not hold rejects
   * with {@link ToolGrantRequestRefusedError} (`not_found`).
   */
  async revokeToolGrant(
    grantId: string,
    options: { reason?: string } = {},
  ): Promise<Record<string, unknown>> {
    const params: Record<string, unknown> = { grant_id: grantId };
    if (options.reason !== undefined) params.reason = options.reason;
    const raw = await this._rpc("meta/tool_grants/revoke", params);
    return raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  }

  /**
   * List an identity's scoped tool grants, each due one read as expired.
   * Ended grants are listed only with `includeEnded`. Resolves
   * `{grants, unreadable?, gate?}`: for an identity on the mob's roster,
   * `gate` is the member's gate, `running` (what its live build gates and
   * the names it ignored as not mounted; `null` while no build of it is live
   * on the gateway) and `next_build` (the gate its next build resolves). The
   * gate is advisory, and an older gateway leaves it out.
   */
  async listToolGrants(
    identity: string,
    options: { includeEnded?: boolean } = {},
  ): Promise<Record<string, unknown>> {
    const raw = await this._rpc("meta/tool_grants/list", {
      identity,
      include_ended: options.includeEnded ?? false,
    });
    return raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  }

  /**
   * Read one page of an identity's grant audit log. Resolves
   * `{rows, unreadable?, next_sequence?}`; pass `next_sequence` as
   * `afterSequence` to read the next page.
   */
  async toolGrantAudit(
    identity: string,
    options: { afterSequence?: number; limit?: number } = {},
  ): Promise<Record<string, unknown>> {
    const params: Record<string, unknown> = { identity };
    if (options.afterSequence !== undefined) params.after_sequence = options.afterSequence;
    if (options.limit !== undefined) params.limit = options.limit;
    const raw = await this._rpc("meta/tool_grants/audit", params);
    return raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  }

  /**
   * List the installation realm's own MCP servers, for review. Resolves
   * `{servers, generation}`: the definitions the realm's own config document
   * lists (never the ones it inherits), which name their secret slots and
   * hold no value, and the document's generation, which
   * {@link MetaRuntime.realmMcpInstall} checks. Served by the stdio gateway
   * only.
   */
  async realmMcpServers(): Promise<Record<string, unknown>> {
    const raw = await this._rpc("meta/realm_mcp/servers", {});
    return raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  }

  /**
   * Add a reviewed server definition to the realm's own document, written
   * only while the document is still at `expectedGeneration` (the generation
   * {@link MetaRuntime.realmMcpServers} read) and lists no server of that
   * name. Resolves `{generation}`, the next one. Rejects with
   * {@link RealmMcpRefusedError} (`generation_conflict`, `server_exists`,
   * `invalid_server`, `no_document`) with nothing written, and with
   * {@link RealmMcpOutcomeUnknownError} when the write began and its result
   * is not known.
   */
  async realmMcpInstall(
    server: Record<string, unknown>,
    options: { expectedGeneration: number },
  ): Promise<Record<string, unknown>> {
    const raw = await this._rpc("meta/realm_mcp/install", {
      server,
      expected_generation: options.expectedGeneration,
    });
    return raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  }

  /**
   * Store the value of secret slot `env` of a reviewed definition. `server`
   * is the definition as {@link MetaRuntime.realmMcpServers} listed it: the
   * value binds to exactly that definition, and is refused
   * (`definition_changed`) once the document no longer lists it. Setting
   * again replaces the value. The value is sent once, in this request, and
   * appears in no answer or error. Resolves `{}`; rejects with
   * {@link RealmMcpUnavailableError} on a launch whose credential store did
   * not open.
   */
  async realmMcpSetSecret(
    server: Record<string, unknown>,
    env: string,
    value: string,
  ): Promise<Record<string, unknown>> {
    const raw = await this._rpc("meta/realm_mcp/set_secret", { server, env, value });
    return raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  }

  /**
   * Remove the value of secret slot `env` of a reviewed definition.
   * `removal` is `"current"` (the default: the document still lists exactly
   * the definition) or `"obsolete"` (cleanup after the definition was
   * replaced or removed: refused `still_current` while the document lists a
   * definition that launches as this one did). Resolves `{}`.
   */
  async realmMcpRemoveSecret(
    server: Record<string, unknown>,
    env: string,
    options: { removal?: "current" | "obsolete" } = {},
  ): Promise<Record<string, unknown>> {
    const removal = options.removal ?? "current";
    if (removal !== "current" && removal !== "obsolete") {
      throw new TypeError('realmMcpRemoveSecret removal is "current" or "obsolete"');
    }
    const raw = await this._rpc("meta/realm_mcp/remove_secret", { server, env, removal });
    return raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  }

  /**
   * Start the identity over: its earlier session is no longer resumed, and
   * its next session starts empty. A live identity moves to a fresh session
   * at once, without a wake; a retired identity stays retired and starts on
   * a fresh session at its next wake; an identity with no history is left
   * as it is. An unlisted or retired identity is never made live. The agent
   * keeps its name and its record: this never removes an agent. An identity
   * a host intent declaration manages is refused with
   * `IdentityHostAdoptedError` (-32053). An identity created at run time, or
   * adopted into the mob's identity store, starts over as a configured one
   * does.
   */
  async deleteIdentity(identity: string): Promise<unknown> {
    return this._rpc("meta/delete_identity", { identity });
  }

  /** Inspect an identity's execution state. */
  async inspectIdentity(identity: string): Promise<IdentityInspection> {
    return parseIdentityInspection(
      await this._rpc("meta/inspect_identity", { identity }),
    );
  }

  /** Re-run identity-first reconciliation. */
  async reconcileIdentity(): Promise<unknown> {
    return this._rpc("meta/reconcile_identity", {});
  }

  /** Identity bootstrap snapshot (`meta/status_identity_bootstrap`). */
  async identityBootstrapStatus(): Promise<IdentityBootstrapStatus> {
    return parseIdentityBootstrapStatus(
      await this._rpc("meta/status_identity_bootstrap", {}),
    );
  }

  /**
   * Wait for the identity bootstrap (`meta/wait_identity_bootstrap`):
   * `target` is `"materialized"` (default) or `"startup_ready"`. The gateway
   * answers when the barrier is terminal or at `timeoutMs`; each identity's
   * entry carries its typed `restore` progress during an eager pass.
   */
  async waitIdentityBootstrap(
    options: { target?: string; timeoutMs?: number } = {},
  ): Promise<IdentityBootstrapStatus> {
    const params: Record<string, unknown> = {};
    if (options.target !== undefined) params.target = options.target;
    let transportTimeoutMs: number | undefined;
    if (options.timeoutMs !== undefined) {
      params.timeout_ms = Math.max(0, Math.floor(options.timeoutMs));
      transportTimeoutMs =
        (params.timeout_ms as number) + SERVER_WAIT_TRANSPORT_HEADROOM_MS;
    }
    return parseIdentityBootstrapStatus(
      await this._rpc("meta/wait_identity_bootstrap", params, {
        transportTimeoutMs,
      }),
    );
  }
}

/** The typed result of a turn wait: its result, or the matching error. */
function settledTurn(
  identity: string,
  ticket: string,
  result: TurnResult,
  timeoutMs: number,
): TurnResult {
  if (result.state === "completed") return result;
  if (result.state === "failed") {
    throw new TurnFailedError(identity, ticket, result.error ?? "");
  }
  if (result.state === "unknown") {
    throw new TurnUnknownError(identity, ticket);
  }
  throw new TurnWaitTimeoutError(identity, ticket, timeoutMs);
}

// -- MobHandle ------------------------------------------------------------

/**
 * Proxy for the Meta RPC API. Returns typed result objects.
 *
 * @example
 * ```ts
 * const handle = runtime.mobHandle();
 * const members = await handle.listMembers();
 * await handle.send(members[0].agentIdentity, "Hello!");
 * ```
 */
const WITHOUT_MOB_ADDRESSING =
  "this gateway does not honour mob_id: it would ignore it and answer for its own mob";

/** The runtime and the mob of each view {@link mobView} made. */
const MOB_VIEWS = new WeakMap<
  MetaRuntime,
  { readonly runtime: MetaRuntime; readonly mobId: string }
>();

/** `params` naming `mobId`, unless they name a mob already. */
async function addressedParams(
  runtime: MetaRuntime,
  mobId: string,
  method: string,
  params?: Record<string, unknown>,
): Promise<Record<string, unknown>> {
  await runtime._requireFeature(MOB_ADDRESSING, method, WITHOUT_MOB_ADDRESSING);
  const addressed: Record<string, unknown> = { ...(params ?? {}) };
  if (addressed.mob_id === undefined || addressed.mob_id === null) {
    addressed.mob_id = mobId;
  }
  return addressed;
}

/**
 * A runtime as one mob of its host sees it: every request names the mob.
 *
 * The view of `runtime` for the mob `mobId` sends through the runtime's own
 * paths and adds `mob_id` on each of them: the JSON-RPC requests, the JSON
 * call on the Console route, the multipart upload and the event streams.
 * Before the first of them it has the runtime read the gateway's
 * `mob_addressing` capability (once per started transport) and refuses,
 * typed, without it. A request that names a mob already (a method's own
 * `mobId`) is sent as the caller wrote it.
 *
 * It holds no state: everything it reads is the runtime's, live (the runtime
 * is its prototype), and it is frozen, so it refuses every write. It is how
 * a {@link MobHandle} for a named mob reaches the wire; it is never handed
 * out.
 */
function mobView(runtime: MetaRuntime, mobId: string): MetaRuntime {
  const view = Object.create(runtime, {
    _rpc: {
      value: async (
        method: string,
        params?: Record<string, unknown>,
        options: RpcOptions = {},
      ): Promise<unknown> =>
        runtime._rpc(method, await addressedParams(runtime, mobId, method, params), options),
    },
    // No call of a handle takes this path today. The view answers for it all
    // the same, so that a call which takes it later names its mob.
    _consoleRpc: {
      value: async (method: string, params: Record<string, unknown>): Promise<unknown> =>
        runtime._consoleRpc(method, await addressedParams(runtime, mobId, method, params)),
    },
    sseBridge: { value: (): SseBridge => new SseBridge(runtime, mobId) },
  }) as MetaRuntime;
  MOB_VIEWS.set(view, { runtime, mobId });
  Object.freeze(view);
  return view;
}

export class MobHandle {
  /** @internal */
  constructor(private readonly _runtime: MetaRuntime) {}

  /**
   * The id of the mob this handle names; `null` for the handle of the mob
   * the launch names, whose requests name no mob.
   */
  get mobId(): string | null {
    return MOB_VIEWS.get(this._runtime)?.mobId ?? null;
  }

  // -- Status & capabilities ----------------------------------------------

  async status(): Promise<StatusResult> {
    return parseStatusResult(await this._runtime._rpc("meta/status"));
  }

  async capabilities(): Promise<CapabilitiesResult> {
    return parseCapabilitiesResult(
      await this._runtime._rpc("meta/capabilities"),
    );
  }

  async modelsCatalog(): Promise<ModelsCatalogResult> {
    return parseModelsCatalogResult(
      await this._runtime._rpc("meta/models/catalog"),
    );
  }

  /**
   * Meerkat's durable schedule tool definitions (`meta/schedule/tools`), the
   * base definitions a member whose profile sets `tools.schedule` is given.
   * Static: the gateway answers without a schedule store or host. Rejects on
   * a malformed result.
   */
  async scheduleTools(): Promise<ScheduleToolsResult> {
    return parseScheduleToolsResult(
      await this._runtime._rpc("meta/schedule/tools"),
    );
  }

  /**
   * Run the read-only storage doctor over a Meta state directory.
   *
   * `stateDir` is required until the gateway can report its own persistent
   * state directory (Phase M2); omitting it rejects with
   * `CapabilityUnavailableError`. `identity` narrows the continuity
   * checkpoint census to one identity.
   */
  async storageDoctor(options?: {
    stateDir?: string;
    identity?: string;
  }): Promise<StorageDoctorResult> {
    const params: Record<string, unknown> = {};
    if (options?.stateDir !== undefined) params.state_dir = options.stateDir;
    if (options?.identity !== undefined) params.identity = options.identity;
    return parseStorageDoctorResult(
      await this._runtime._rpc("meta/storage/doctor", params),
    );
  }

  async toolsCatalog(): Promise<MobpackToolsCatalogResult> {
    return parseMobpackToolsCatalogResult(
      await this._runtime._rpc("meta/tools/catalog"),
    );
  }

  async skillsCatalog(): Promise<MobpackSkillsCatalogResult> {
    return parseMobpackSkillsCatalogResult(
      await this._runtime._rpc("meta/skills/catalog"),
    );
  }

  async agentDefinitions(): Promise<MobpackAgentDefinitionsResult> {
    return parseMobpackAgentDefinitionsResult(
      await this._runtime._rpc("meta/agent_definitions/list"),
    );
  }

  async mobpackTemplates(): Promise<MobpackTemplatesResult> {
    return parseMobpackTemplatesResult(
      await this._runtime._rpc("meta/mobpacks/templates"),
    );
  }

  async mobpackCatalogs(): Promise<MobpackCatalogsResult> {
    return parseMobpackCatalogsResult(
      await this._runtime._rpc("meta/mobpacks/catalogs"),
    );
  }

  // -- Mobpack authoring ----------------------------------------------------

  /** Validate a mobpack authoring document. */
  async mobpackValidate(
    document: Record<string, unknown>,
    rkatValidate?: boolean,
  ): Promise<MobpackValidationResult> {
    const params: Record<string, unknown> = { document };
    if (rkatValidate !== undefined) params.rkat_validate = rkatValidate;
    return parseMobpackValidationResult(
      await this._runtime._rpc("meta/mobpacks/validate", params),
    );
  }

  /** Render the deployable source files (mob.toml etc.) for a document. */
  async mobpackSource(
    document: Record<string, unknown>,
  ): Promise<MobpackSourceResult> {
    return parseMobpackSourceResult(
      await this._runtime._rpc("meta/mobpacks/source", { document }),
    );
  }

  /** Export a mobpack document as a base64-encoded archive. */
  async mobpackExport(
    document: Record<string, unknown>,
  ): Promise<MobpackExportResult> {
    return parseMobpackExportResult(
      await this._runtime._rpc("meta/mobpacks/export", { document }),
    );
  }

  /** Import a mob.toml, mobpack archive, or editor document. */
  async mobpackImport(
    options: MobpackImportOptions,
  ): Promise<MobpackImportResult> {
    const params: Record<string, unknown> = {};
    if (options.mobToml !== undefined) params.mob_toml = options.mobToml;
    if (options.contentBase64 !== undefined) {
      params.content_base64 = options.contentBase64;
    }
    if (options.document !== undefined) params.document = options.document;
    if (options.sourceName !== undefined) {
      params.source_name = options.sourceName;
    }
    return parseMobpackImportResult(
      await this._runtime._rpc("meta/mobpacks/import", params),
    );
  }

  /** List mobpack draft registry rows. */
  async mobpackList(): Promise<MobpackDraftListResult> {
    return parseMobpackDraftListResult(
      await this._runtime._rpc("meta/mobpacks/list", {}),
    );
  }

  /** Fetch a single mobpack draft registry row by id. */
  async mobpackGet(draftId: string): Promise<MobpackDraftGetResult> {
    return parseMobpackDraftGetResult(
      await this._runtime._rpc("meta/mobpacks/get", { id: draftId }),
    );
  }

  /** Create a new mobpack draft from a starter template. */
  async mobpackCreate(
    options?: MobpackCreateOptions,
  ): Promise<MobpackDraftSaveResult> {
    const params: Record<string, unknown> = {};
    if (options?.template !== undefined) params.template = options.template;
    if (options?.name !== undefined) params.name = options.name;
    if (options?.trigger !== undefined) params.trigger = options.trigger;
    return parseMobpackDraftSaveResult(
      await this._runtime._rpc("meta/mobpacks/create", params),
    );
  }

  /** Save a mobpack draft, optionally guarded by revision/etag. */
  async mobpackSave(
    draftId: string,
    document: Record<string, unknown>,
    options?: MobpackSaveOptions,
  ): Promise<MobpackDraftSaveResult> {
    const params: Record<string, unknown> = { id: draftId, document };
    if (options?.validation !== undefined) {
      params.validation = options.validation;
    }
    if (options?.stage !== undefined) params.stage = options.stage;
    if (options?.expectedRevision !== undefined) {
      params.expected_revision = options.expectedRevision;
    }
    if (options?.expectedEtag !== undefined) {
      params.expected_etag = options.expectedEtag;
    }
    return parseMobpackDraftSaveResult(
      await this._runtime._rpc("meta/mobpacks/save", params),
    );
  }

  /** Delete a mobpack draft, optionally guarded by revision. */
  async mobpackDelete(
    draftId: string,
    expectedRevision?: number,
  ): Promise<MobpackDraftDeleteResult> {
    const params: Record<string, unknown> = { id: draftId };
    if (expectedRevision !== undefined) {
      params.expected_revision = expectedRevision;
    }
    return parseMobpackDraftDeleteResult(
      await this._runtime._rpc("meta/mobpacks/delete", params),
    );
  }

  /** Step a mobpack draft one entry back in its undo history. */
  async mobpackUndo(
    draftId: string,
    options?: MobpackHistoryOptions,
  ): Promise<MobpackDraftHistoryResult> {
    return parseMobpackDraftHistoryResult(
      await this._runtime._rpc(
        "meta/mobpacks/undo",
        mobpackHistoryParams(draftId, options),
      ),
    );
  }

  /** Step a mobpack draft one entry forward in its redo history. */
  async mobpackRedo(
    draftId: string,
    options?: MobpackHistoryOptions,
  ): Promise<MobpackDraftHistoryResult> {
    return parseMobpackDraftHistoryResult(
      await this._runtime._rpc(
        "meta/mobpacks/redo",
        mobpackHistoryParams(draftId, options),
      ),
    );
  }

  /** Apply a structured authoring operation to a mobpack document. */
  async mobpackApplyOperation(
    document: Record<string, unknown>,
    operation: Record<string, unknown>,
    expectedCatalogSnapshotId?: string,
  ): Promise<MobpackApplyOperationResult> {
    const params: Record<string, unknown> = { document, operation };
    if (expectedCatalogSnapshotId !== undefined) {
      params.expected_catalog_snapshot_id = expectedCatalogSnapshotId;
    }
    return parseMobpackApplyOperationResult(
      await this._runtime._rpc("meta/mobpacks/apply_operation", params),
    );
  }

  /** Preview the `rkat mob run` deploy command for a mobpack document. */
  async mobpackDeployCommand(
    document: Record<string, unknown>,
  ): Promise<MobpackDeployCommandResult> {
    return parseMobpackDeployCommandResult(
      await this._runtime._rpc("meta/mobpacks/deploy_command", { document }),
    );
  }

  /** Plan (and optionally execute) a mobpack deploy on the host. */
  async mobpackDeploy(
    document: Record<string, unknown>,
    execute?: boolean,
  ): Promise<MobpackDeployResult> {
    const params: Record<string, unknown> = { document };
    if (execute !== undefined) params.execute = execute;
    return parseMobpackDeployResult(
      await this._runtime._rpc("meta/mobpacks/deploy", params),
    );
  }

  // -- Spawn & reconcile --------------------------------------------------

  async spawn(spec: DiscoverySpec): Promise<SpawnResult> {
    return parseSpawnResult(
      await this._runtime._rpc(
        "meta/spawn_member",
        discoverySpecToDict(spec),
      ),
    );
  }

  async spawnMember(moduleId: string): Promise<SpawnResult> {
    return parseSpawnResult(
      await this._runtime._rpc("meta/spawn_member", { module_id: moduleId }),
    );
  }

  /**
   * Spawn a member from one of the mob's profiles.
   *
   * This is the member form of `meta/spawn_member`: `profile` names a
   * profile of the mob's definition, `meerkatId` names the member, and
   * `options.initialMessage` is the member's first message, when it has
   * one. The member is not a roster agent: nothing is declared, and the
   * member is gone once it is retired.
   *
   * `options.kickoffNotices` says whether the phases of the member's kickoff
   * are told to its wired peers. `"wired_peers"` is what a spawn that states
   * nothing does. `"off"` tells them nothing and changes nothing else: the
   * first message is recorded and run once as before, and the member's own
   * status holds the kickoff's phase. The option is per spawn and is
   * recorded with the member. A value outside the two throws a `TypeError`
   * before anything is sent. A gateway of 0.9.22 or earlier does not read
   * the option: the notices are sent there.
   */
  async spawnProfileMember(
    profile: string,
    meerkatId: string,
    options: ProfileMemberSpawnOptions = {},
  ): Promise<ProfileMemberSpawnResult> {
    const params: Record<string, unknown> = { profile, meerkat_id: meerkatId };
    if (options.initialMessage !== undefined) {
      params.initial_message = options.initialMessage;
    }
    if (options.kickoffNotices !== undefined) {
      if (!KICKOFF_NOTICES.includes(options.kickoffNotices)) {
        throw new TypeError(
          `kickoffNotices: expected "wired_peers" or "off", got ${JSON.stringify(options.kickoffNotices)}`,
        );
      }
      params.kickoff_notices = options.kickoffNotices;
    }
    return parseProfileMemberSpawnResult(
      await this._runtime._rpc("meta/spawn_member", params),
    );
  }

  async reconcile(modules: string[]): Promise<ReconcileResult> {
    return parseReconcileResult(
      await this._runtime._rpc("meta/reconcile", { modules }),
    );
  }

  // -- Event subscription -------------------------------------------------

  async subscribeEvents(
    scope = "mob",
    lastEventId?: string,
    agentId?: string,
  ): Promise<SubscribeResult> {
    const params: Record<string, unknown> = { scope };
    if (lastEventId !== undefined) params.last_event_id = lastEventId;
    if (agentId !== undefined) params.agent_id = agentId;
    return parseSubscribeResult(
      await this._runtime._rpc("meta/events/subscribe", params),
    );
  }

  async *subscribeAgent(
    memberId: string,
  ): AsyncGenerator<AgentEventEnvelope, void, undefined> {
    const bridge = this._runtime.sseBridge();
    for await (const sse of bridge.agentEvents(memberId)) {
      yield parseAgentEventFromSse(sse);
    }
  }

  async *subscribeMob(): AsyncGenerator<MobEventEnvelope, void, undefined> {
    const bridge = this._runtime.sseBridge();
    for await (const sse of bridge.mobEvents()) {
      yield parseMobEventFromSse(sse);
    }
  }

  /**
   * Query the operational events the gateway's event log keeps.
   *
   * `query.mobId` names the mob whose events are read, as on
   * {@link queryMobEvents}: the value you pass is sent as given; without
   * one the handle of a named mob sends its own id, and the handle of the
   * launch's own mob names no mob.
   *
   * A query that names a mob needs the gateway's `mob_addressing` feature
   * capability, on the handle of the launch's own mob too: an earlier
   * gateway would answer it without an error and for its own mob, so
   * without the capability the call rejects with
   * {@link CapabilityUnavailableError} and the query is not sent. A query
   * that names no mob on that handle reads no capability.
   *
   * **Paging.** `query.afterSeq` is the cursor: pass the `seq` of the last
   * row you read and the rows after it are returned in `seq` order. The log
   * keeps its newest rows within its limits (see the `eventLog` config
   * module), so a reader can fall behind the rows kept. It is then told,
   * never answered short: a query whose `afterSeq` is 1 or more rejects
   * with `EventLogHistoryTrimmedError` when a row it could have selected
   * was dropped after that cursor, and with `EventLogCursorAheadError` when
   * the cursor is past the newest row (a cursor kept from a gateway process
   * that has since stopped). Both are {@link EventLogCursorRefusedError};
   * its `resumeAfterSeq` is the cursor the gateway names to read on with:
   * pass it as the next query's `afterSeq` (`undefined` sends no cursor),
   * and that query is answered. A reader of a mob, a member or event types
   * that lost no row is not refused while other rows are dropped.
   *
   * **From the start.** A query with no `afterSeq` (or with 0) is answered
   * the rows the log holds, whether or not older rows were dropped. Pass
   * `{ requireComplete: true }` as the second argument when the answer must
   * hold the selection from its first row on, to sum it for one: the query
   * then rejects with `EventLogHistoryTrimmedError` (`afterSeq` 0) when
   * rows of its selection were dropped. A gateway without the
   * `event_log_retention` feature capability ignores the key, and it keeps
   * every event, so its answer is complete.
   *
   * A gateway with no event log configured answers an empty list: an empty
   * result does not show that no event happened.
   */
  async queryEvents(
    query?: EventQuery,
    options?: QueryEventsOptions,
  ): Promise<PersistedEvent[]> {
    const requireComplete = options?.requireComplete;
    if (requireComplete !== undefined && typeof requireComplete !== "boolean") {
      throw new TypeError("queryEvents: requireComplete must be a boolean");
    }
    const params = query ? eventQueryToDict(query) : {};
    if (requireComplete === true) params.require_complete = true;
    if (query?.mobId !== undefined && this.mobId === null) {
      // A named handle asks through its view; the launch's handle asks here.
      await this._runtime._requireFeature(
        MOB_ADDRESSING,
        "meta/query_events",
        WITHOUT_MOB_ADDRESSING,
      );
    }
    const raw = await this._runtime._rpc("meta/query_events", params);
    let events = raw;
    if (typeof raw === "object" && raw !== null) {
      const record = raw as Record<string, unknown>;
      if (record.status === "no_event_log_configured") {
        events = Array.isArray(record.events) ? record.events : [];
      }
    }
    if (Array.isArray(events)) {
      return events.map(parsePersistedEvent);
    }
    return [];
  }

  /**
   * Query structural mob events from the meerkat ledger. Pass the
   * highest seen `cursor` as `EventQuery.afterSeq` on the next call to
   * paginate. Without `afterSeq` the call returns the latest matching
   * events (default `limit = 256`).
   *
   * Throws {@link MobEventsStaleError} when `afterSeq` is past the
   * current ledger frontier; the exception carries `afterCursor` and
   * `latestCursor` so callers can rewind.
   */
  async queryMobEvents(query?: EventQuery): Promise<MobStructuralEvent[]> {
    const params = query ? eventQueryToDict(query) : {};
    try {
      const raw = await this._runtime._rpc("meta/mob_events/query", params);
      return extractMobStructuralEvents(raw);
    } catch (err) {
      if (isRpcError(err) && err.code === MOB_EVENTS_STALE_CURSOR_CODE) {
        throw MobEventsStaleError.fromRpcError(err);
      }
      throw err;
    }
  }

  /**
   * Replay structural mob events as an async iterator. Yields the
   * snapshot frame returned by `meta/mob_events/subscribe`. Live
   * tailing for production streaming uses the SSE bridge at
   * `/meta/mob_events/stream`.
   *
   * Throws {@link MobEventsStaleError} when `afterSeq` is past the
   * current ledger frontier.
   */
  async *subscribeMobEvents(
    query?: EventQuery,
  ): AsyncGenerator<MobStructuralEvent, void, undefined> {
    const params = query ? eventQueryToDict(query) : {};
    let raw: unknown;
    try {
      raw = await this._runtime._rpc("meta/mob_events/subscribe", params);
    } catch (err) {
      if (isRpcError(err) && err.code === MOB_EVENTS_STALE_CURSOR_CODE) {
        throw MobEventsStaleError.fromRpcError(err);
      }
      throw err;
    }
    for (const event of extractMobStructuralEvents(raw)) {
      yield event;
    }
  }

  // -- Messaging ----------------------------------------------------------

  async send(
    memberId: string,
    message: string | DispatchContentBlock[],
    options?: SendMessageOptions,
  ): Promise<SendMessageResult> {
    if (options?.memberMobId !== undefined && (options.attachments?.length ?? 0) > 0) {
      throw new TypeError(
        "attachments and memberMobId cannot be sent together: the upload door takes no member's mob",
      );
    }
    const params: Record<string, unknown> = { member_id: memberId };
    if (options?.memberMobId !== undefined) {
      params.member_mob_id = options.memberMobId;
    }
    if (options?.handlingMode) {
      params.handling_mode = options.handlingMode;
    }
    const uploads = options?.attachments?.map(normalizeBlobUpload) ?? [];
    if (typeof message === "string") {
      if (uploads.length > 0) {
        params.content = [
          ...(message.trim() ? [{ type: "text", text: message }] : []),
          ...uploads.map((upload) => ({
            type: "image_upload",
            upload_id: upload.uploadId,
            media_type: upload.mediaType,
            ...(upload.alt ? { alt: upload.alt } : {}),
          })),
        ];
      } else {
        params.message = message;
      }
    } else {
      params.content = [
        ...message.map(contentBlockToDict),
        ...uploads.map((upload) => ({
          type: "image_upload",
          upload_id: upload.uploadId,
          media_type: upload.mediaType,
          ...(upload.alt ? { alt: upload.alt } : {}),
        })),
      ];
    }
    if (uploads.length > 0) {
      return parseSendMessageResult(
        await this._multipartRpc("meta/send_message", params, uploads),
      );
    }
    return parseSendMessageResult(
      await this._runtime._rpc("meta/send_message", params),
    );
  }

  /** Alias for {@link send}. */
  sendMessage = this.send.bind(this);

  // -- The identity-first calls, for this handle's mob --------------------
  //
  // The runtime's calls by identity (`runtime.send`, `dispatch`,
  // `grantTool`, ...) address the mob the launch names. A handle offers
  // the same calls for its own mob, under the runtime's names and with the
  // runtime's own signatures. Two of those names the handle has already
  // for its mob-member calls (`send`, `status`), so the runtime's two are
  // here as `sendIdentity` and `statusIdentity`. `realmMcp*` are the
  // host's and stay on the runtime.

  /** A call of the runtime, made on this handle's runtime when it is called. */
  private _forward<K extends keyof MetaRuntime>(name: K): MetaRuntime[K] {
    return ((...args: unknown[]): unknown =>
      Reflect.apply(
        this._runtime[name] as (...given: unknown[]) => unknown,
        this._runtime,
        args,
      )) as MetaRuntime[K];
  }

  /**
   * Long-term agents of this handle's mob (`meta/identity/*`):
   * `MetaRuntime.identities`.
   */
  get identities(): IdentitiesHandle {
    return new IdentitiesHandle(this._runtime);
  }

  /**
   * Send to an identity of this handle's mob: `MetaRuntime.send`
   * (`meta/send`). The handle's own {@link send} is the mob-member send
   * (`meta/send_message`), so the runtime's call has this name here.
   */
  readonly sendIdentity = this._forward("send");

  /**
   * The status of an identity of this handle's mob: `MetaRuntime.status`
   * (`meta/status_identity`). The handle's own {@link status} is the
   * runtime status (`meta/status`), so the runtime's call has this name
   * here.
   */
  readonly statusIdentity = this._forward("status");

  /** The member snapshot of an identity, in this handle's mob: `MetaRuntime.agent`. */
  readonly agent = this._forward("agent");

  /** The state of an input a keyed send admitted, in this handle's mob: `MetaRuntime.sendStatus`. */
  readonly sendStatus = this._forward("sendStatus");

  /** The facts of an input, in this handle's mob: `MetaRuntime.inputFacts`. */
  readonly inputFacts = this._forward("inputFacts");

  /** Dispatch typed input to an identity, in this handle's mob: `MetaRuntime.dispatch`. */
  readonly dispatch = this._forward("dispatch");

  /** Recover the reply of a scope-bound dispatch, in this handle's mob: `MetaRuntime.recoverDelivery`. */
  readonly recoverDelivery = this._forward("recoverDelivery");

  /** The result of a tracked turn, in this handle's mob: `MetaRuntime.turnResult`. */
  readonly turnResult = this._forward("turnResult");

  /** Wait for a tracked turn, in this handle's mob: `MetaRuntime.waitForTurn`. */
  readonly waitForTurn = this._forward("waitForTurn");

  /** An identity's completion cursor, in this handle's mob: `MetaRuntime.completionCursor`. */
  readonly completionCursor = this._forward("completionCursor");

  /** Wait for an identity's next completion, in this handle's mob: `MetaRuntime.waitForCompletion`. */
  readonly waitForCompletion = this._forward("waitForCompletion");

  /** Wait until identities completed their kickoff turn, in this handle's mob: `MetaRuntime.waitUntilReady`. */
  readonly waitUntilReady = this._forward("waitUntilReady");

  /** Send and wait for the turn's output, in this handle's mob: `MetaRuntime.sendAndWait`. */
  readonly sendAndWait = this._forward("sendAndWait");

  /** Send and wait for the turn's outcome, in this handle's mob: `MetaRuntime.sendAndWaitOutcome`. */
  readonly sendAndWaitOutcome = this._forward("sendAndWaitOutcome");

  /** Dispatch and wait for the turn's output, in this handle's mob: `MetaRuntime.dispatchAndWait`. */
  readonly dispatchAndWait = this._forward("dispatchAndWait");

  /** Dispatch and wait for the turn's outcome, in this handle's mob: `MetaRuntime.dispatchAndWaitOutcome`. */
  readonly dispatchAndWaitOutcome = this._forward("dispatchAndWaitOutcome");

  /** Subscribe to an identity's events, in this handle's mob: `MetaRuntime.subscribe`. */
  readonly subscribe = this._forward("subscribe");

  /** The registered spec of an identity, in this handle's mob: `MetaRuntime.registeredSpec`. */
  readonly registeredSpec = this._forward("registeredSpec");

  /** Inspect an identity, in this handle's mob: `MetaRuntime.inspectIdentity`. */
  readonly inspectIdentity = this._forward("inspectIdentity");

  /** Respawn an identity, in this handle's mob: `MetaRuntime.respawn`. */
  readonly respawn = this._forward("respawn");

  /** Retire an identity, in this handle's mob: `MetaRuntime.retire`. */
  readonly retire = this._forward("retire");

  /** Reset an identity, in this handle's mob: `MetaRuntime.reset`. */
  readonly reset = this._forward("reset");

  /** Delete an identity, in this handle's mob: `MetaRuntime.deleteIdentity`. */
  readonly deleteIdentity = this._forward("deleteIdentity");

  /** Compact a member's conversation now, in this handle's mob: `MetaRuntime.compactMember`. */
  readonly compactMember = this._forward("compactMember");

  /** Reconcile the identities with the roster, in this handle's mob: `MetaRuntime.reconcileIdentity`. */
  readonly reconcileIdentity = this._forward("reconcileIdentity");

  /** The identity bootstrap's status, in this handle's mob: `MetaRuntime.identityBootstrapStatus`. */
  readonly identityBootstrapStatus = this._forward("identityBootstrapStatus");

  /** Wait for the identity bootstrap, in this handle's mob: `MetaRuntime.waitIdentityBootstrap`. */
  readonly waitIdentityBootstrap = this._forward("waitIdentityBootstrap");

  /** Activate an instruction for a member, in this handle's mob: `MetaRuntime.activateMemberInstruction`. */
  readonly activateMemberInstruction = this._forward("activateMemberInstruction");

  /** A member's instruction activations, in this handle's mob: `MetaRuntime.memberInstructionActivations`. */
  readonly memberInstructionActivations = this._forward("memberInstructionActivations");

  /** Set an operator instruction, in this handle's mob: `MetaRuntime.setInstruction`. */
  readonly setInstruction = this._forward("setInstruction");

  /** Revoke an operator instruction, in this handle's mob: `MetaRuntime.revokeInstruction`. */
  readonly revokeInstruction = this._forward("revokeInstruction");

  /** The operator instructions' status, in this handle's mob: `MetaRuntime.instructionStatus`. */
  readonly instructionStatus = this._forward("instructionStatus");

  /** Prune a member's system rows, in this handle's mob: `MetaRuntime.pruneMemberSystemRows`. */
  readonly pruneMemberSystemRows = this._forward("pruneMemberSystemRows");

  /** Grant an identity a tool, in this handle's mob: `MetaRuntime.grantTool`. */
  readonly grantTool = this._forward("grantTool");

  /** Revoke a tool grant, in this handle's mob: `MetaRuntime.revokeToolGrant`. */
  readonly revokeToolGrant = this._forward("revokeToolGrant");

  /** An identity's tool grants, in this handle's mob: `MetaRuntime.listToolGrants`. */
  readonly listToolGrants = this._forward("listToolGrants");

  /** The audit of an identity's tool grants, in this handle's mob: `MetaRuntime.toolGrantAudit`. */
  readonly toolGrantAudit = this._forward("toolGrantAudit");

  async getBlob(blobId: string): Promise<BlobGetResult> {
    return parseBlobGetResult(
      await this._runtime._rpc("meta/blob/get", { blob_id: blobId }),
    );
  }

  async uploadBlob(file: BlobUploadSource): Promise<BlobUploadResult> {
    const upload = normalizeBlobUpload(file, 0);
    return parseBlobUploadResult(
      await this._multipartRpc(
        "meta/blob/upload",
        {
          upload: {
            type: "image_upload",
            upload_id: upload.uploadId,
            media_type: upload.mediaType,
            ...(upload.alt ? { alt: upload.alt } : {}),
          },
        },
        [upload],
      ),
    );
  }

  async upload_blob(file: BlobUploadSource): Promise<BlobUploadResult> {
    return this.uploadBlob(file);
  }

  private async _multipartRpc(
    method: string,
    params: Record<string, unknown>,
    uploads: readonly NormalizedBlobUpload[],
  ): Promise<unknown> {
    const baseUrl = this._runtime.rustHttpBaseUrl;
    if (baseUrl === null) {
      throw new NotConnectedError(
        "multipart RPC requires rustHttpBaseUrl — start the gateway or call runtime.setRustHttpBase(...)",
      );
    }
    const view = MOB_VIEWS.get(this._runtime);
    const sent =
      view === undefined
        ? params
        : await addressedParams(view.runtime, view.mobId, method, params);
    const id = nextRequestId(method);
    const form = new FormData();
    form.append(
      "payload",
      JSON.stringify(buildJsonRpcRequest(id, method, sent)),
    );
    for (const upload of uploads) {
      const blob =
        upload.blob.type === upload.mediaType
          ? upload.blob
          : upload.blob.slice(0, upload.blob.size, upload.mediaType);
      form.append(`file:${upload.uploadId}`, blob, upload.filename);
    }
    const response = await fetch(
      `${baseUrl.replace(/\/$/, "")}/console/rpc/multipart`,
      {
        method: "POST",
        body: form,
      },
    );
    const responseText = await response.text();
    let body: Record<string, unknown> | null = null;
    if (responseText.trim() !== "") {
      try {
        body = JSON.parse(responseText) as Record<string, unknown>;
      } catch {
        if (!response.ok) {
          throw new TransportError(
            `multipart RPC failed (status=${response.status}): ${responseText}`,
          );
        }
        throw new TransportError("multipart RPC returned non-JSON response");
      }
    }
    if (!response.ok && body === null) {
      throw new TransportError(
        `multipart RPC failed (status=${response.status}): ${response.statusText}`,
      );
    }
    if (body === null) {
      throw new TransportError("multipart RPC returned an empty response");
    }
    if ("error" in body) {
      throw rpcErrorFromPayload(body.error as Record<string, unknown>, id, method);
    }
    if (!response.ok) {
      throw new TransportError(
        `multipart RPC failed (status=${response.status}): ${responseText}`,
      );
    }
    return body.result;
  }

  async ensureMember(
    memberId: string,
    role: string,
    options?: {
      labels?: Record<string, string>;
      context?: unknown;
      resumeSessionId?: string;
      additionalInstructions?: string[];
      runtimeMode?: "autonomous_host" | "turn_driven";
      backend?: "session" | "external";
      binding?: Record<string, unknown>;
    },
  ): Promise<MemberSnapshot> {
    const params: Record<string, unknown> = {
      role,
      agent_identity: memberId,
    };
    if (options?.labels) params.labels = options.labels;
    if (options?.context !== undefined) params.context = options.context;
    if (options?.resumeSessionId) {
      params.resume_session_id = options.resumeSessionId;
    }
    if (options?.additionalInstructions) {
      params.additional_instructions = options.additionalInstructions;
    }
    if (options?.runtimeMode) params.runtime_mode = options.runtimeMode;
    if (options?.backend) params.backend = options.backend;
    if (options?.binding) params.binding = options.binding;
    return parseMemberSnapshot(
      await this._runtime._rpc("meta/ensure_member", params),
    );
  }

  async findMembers(
    labelKey: string,
    labelValue: string,
  ): Promise<MemberSnapshot[]> {
    const raw = await this._runtime._rpc("meta/find_members", {
      label_key: labelKey,
      label_value: labelValue,
    });
    if (Array.isArray(raw)) {
      return raw.map(parseMemberSnapshot);
    }
    return [];
  }

  // -- Roster -------------------------------------------------------------

  async listMembers(): Promise<MemberSnapshot[]> {
    const raw = await this._runtime._rpc("meta/list_members");
    if (Array.isArray(raw)) {
      return raw.map(parseMemberSnapshot);
    }
    return [];
  }

  async getMember(memberId: string): Promise<MemberSnapshot> {
    return parseMemberSnapshot(
      await this._runtime._rpc("meta/get_member", { member_id: memberId }),
    );
  }

  async retireMember(memberId: string): Promise<void> {
    await this._runtime._rpc("meta/retire_member", {
      member_id: memberId,
    });
  }

  /**
   * Release a plain mob member (`meta/release_member`): the host closes the
   * member's live session while it is idle. The member stays seated on the
   * same session at the same generation, and its next delivery wakes it
   * there with its history. This is how a host recovers a member whose
   * sends are refused because the member that seated it was retired or
   * released (`RpcError.data.kind === "member_operation_owner_ended"`):
   * release it, then send its work again.
   *
   * A refusal is an `RpcError` that keeps the host's typed `data`:
   * `mob_lifecycle_operation_pending` with `retryable: true` and
   * `authority_retained: true` while the member has work in flight (call
   * again when it is idle), and `release_member_long_term_agent` for a
   * long-term agent, which is released by `retire`.
   *
   * `options.memberMobId` names the mob the member sits in when that is a
   * mob a member of this mob made with its own tools (`mob_create`): the
   * members such tools seat sit there, and no request reaches them by
   * `mob_id`. A mob no member of this mob made is refused
   * (`foreign_mob_target`).
   *
   * `options.expectedSessionId` makes the release conditional: the member
   * is released only while it is on exactly that session. When it is not
   * (another member holds the name now, or nobody does), the call releases
   * nobody and does nothing else, and answers `release === "stale"`. A
   * match is a release in its own right, not evidence of an earlier one. A
   * refusal of such a release is never a reason to ask again without
   * `expectedSessionId`: that would release whoever holds the name.
   */
  async releaseMember(
    memberId: string,
    options?: { memberMobId?: string; expectedSessionId?: string },
  ): Promise<MemberReleaseResult> {
    const params: Record<string, unknown> = { member_id: memberId };
    if (options?.memberMobId !== undefined) {
      params.member_mob_id = options.memberMobId;
    }
    if (options?.expectedSessionId !== undefined) {
      params.expected_session_id = options.expectedSessionId;
    }
    return parseMemberReleaseResult(
      await this._runtime._rpc("meta/release_member", params),
    );
  }

  /**
   * Respawn a member. On an identity-first gateway this is DESTRUCTIVE (a
   * fresh session under an advanced generation); to clear a
   * durability-degraded member without losing its transcript use
   * {@link reloadMember}.
   */
  async respawnMember(memberId: string): Promise<void> {
    await this._runtime._rpc("meta/respawn_member", {
      member_id: memberId,
    });
  }

  /**
   * Non-destructive cold reload of an identity's live member: same identity,
   * same durable session id, same generation. The repair for a
   * member whose sends fail with the reload-required class. Identity-first
   * gateways only.
   */
  async reloadMember(memberId: string): Promise<MemberReloadResult> {
    return parseMemberReloadResult(
      await this._runtime._rpc("meta/reload_member", { member_id: memberId }),
    );
  }

  /**
   * Lifecycle and delivery health for one identity, read in-process: unlike
   * {@link memberStatus} it never crosses the mob actor loop, so it answers
   * while the loop is stalled.
   */
  async memberHealth(memberId: string): Promise<MemberHealth> {
    return parseMemberHealth(
      await this._runtime._rpc("meta/member_health", { member_id: memberId }),
    );
  }

  async memberStatus(memberId: string): Promise<RichMemberSnapshot> {
    return parseRichMemberSnapshot(
      await this._runtime._rpc("meta/member_status", { member_id: memberId }),
    );
  }

  async identityResolvedTools(identity: string): Promise<readonly string[]> {
    const result = await this.identityResolvedToolsDetail(identity);
    return result.tools;
  }

  /**
   * The identity's resolved tools. A member live in this process answers its
   * live session's tools (`toolsSource` `"live"`). A member that is not
   * materialized answers, without being woken, the tools its last build on
   * its session had (`"recorded"`, with `recordRevision` and `publishedAtMs`), or
   * `"no_build_recorded"` with empty `tools` when no build of it is recorded
   * yet. `sessionId` is returned in every case.
   */
  async identityResolvedToolsDetail(identity: string): Promise<IdentityResolvedToolsResult> {
    return parseIdentityResolvedToolsResult(
      await this._runtime._rpc("meta/identity/resolved_tools", { identity }),
    );
  }

  /**
   * Materialize an identity's member without a turn and record its tools
   * (`meta/identity/warm`): the member is built, no input is delivered and
   * nothing is added to its transcript, and its live tools are written to its
   * tool record, so a later `identityResolvedToolsDetail` answers them without
   * a wake. Resolves once the member is live and the record is written; a
   * member that is already live is not built again. Rejects with the
   * gateway's typed refusal when the member cannot be materialized.
   */
  async identityWarm(identity: string): Promise<IdentityWarmResult> {
    return parseIdentityWarmResult(
      await this._runtime._rpc("meta/identity/warm", { identity }),
    );
  }

  /**
   * Meerkat's typed model-routing status for an identity's live session.
   *
   * Rejects if the runtime machine does not hold the session. The rejection
   * carries a machine-readable `reason` in its error data
   * (`runtime_unsupported`, `no_current_session`, `member_lookup_failed`,
   * `session_not_held`, `upstream_read_failed`, `invalid_identity`) so a
   * fleet sweep can classify an identity rather than only fail it.
   *
   * `no_current_session` covers BOTH an identity that was materialized and
   * never addressed (the normal state after a restart, not a defect) AND an
   * identity that does not exist at all. This surface cannot distinguish them,
   * so a sweep must assert it received a status for every identity it expected
   * rather than merely that nothing threw.
   */
  async identityRoutingStatus(identity: string): Promise<IdentityRoutingStatusResult> {
    return parseIdentityRoutingStatusResult(
      await this._runtime._rpc("meta/identity/routing_status", { identity }),
    );
  }

  /**
   * Force-cancel a running member immediately. A mob refusal rejects with
   * meerkat's typed code and data; a member whose runtime registration must be
   * reloaded first rejects with {@link MemberReloadRequiredError}.
   */
  async forceCancelMember(memberId: string): Promise<void> {
    await this._runtime._rpc("meta/force_cancel_member", {
      member_id: memberId,
    });
  }

  /**
   * Stop one exact run of a member (meerkat's run-fenced Stop). The member's
   * runtime stops `runId` and terminalizes every input already bound to it,
   * including durable steers that joined the run. Resolves to meerkat's typed
   * receipt: `outcome` is `stopped` (with `contributors`), `not_current` (the
   * run is no longer current; nothing was touched), or `not_stoppable`.
   */
  async stopMemberRun(
    memberId: string,
    runId: string,
    reason: string,
  ): Promise<MemberRunStopReceipt> {
    const raw = (await this._runtime._rpc("meta/stop_member_run", {
      member_id: memberId,
      run_id: runId,
      reason,
    })) as { receipt?: unknown };
    const receipt = raw?.receipt as MemberRunStopReceipt | undefined;
    if (
      !receipt ||
      typeof receipt !== "object" ||
      (receipt.outcome !== "stopped" &&
        receipt.outcome !== "not_current" &&
        receipt.outcome !== "not_stoppable")
    ) {
      throw new Error(`invalid meta/stop_member_run receipt: ${JSON.stringify(raw)}`);
    }
    return receipt;
  }

  /**
   * Wait until all current mob members are startup-ready for orchestration.
   *
   * Relays meerkat 0.6's `MobHandle::wait_for_ready`. Returns
   * `{ ready: [...], timeout: false }` on full convergence; on timeout
   * returns `{ ready: [], timeout: true }`. Pass `timeoutSeconds` to bound
   * the wait, or omit it to wait up to a generous server-side default ceiling
   * (~10 minutes); the wait returns as soon as members converge.
   */
  async waitReady(
    timeoutSeconds?: number,
  ): Promise<{ ready: unknown[]; timeout: boolean }> {
    const params: Record<string, unknown> = {};
    if (timeoutSeconds !== undefined) {
      params.timeout_ms = Math.round(timeoutSeconds * 1000);
    }
    const raw = await this._runtime._rpc("meta/wait_ready", params);
    if (typeof raw !== "object" || raw === null) {
      return { ready: [], timeout: false };
    }
    const r = raw as Record<string, unknown>;
    return {
      ready: Array.isArray(r.ready) ? r.ready : [],
      timeout: Boolean(r.timeout),
    };
  }

  // -- Flows --------------------------------------------------------------

  async cancelFlow(runId: string): Promise<void> {
    await this._runtime._rpc("meta/cancel_flow", { run_id: runId });
  }

  async flowStatus(runId: string): Promise<MobRunSnapshot | null> {
    const raw = await this._runtime._rpc("meta/flow_status", {
      run_id: runId,
    });
    if (raw === null) return null;
    if (
      typeof raw === "object" &&
      raw !== null &&
      (raw as Record<string, unknown>).status === "not_found"
    ) {
      return null;
    }
    return parseMobRunSnapshot(raw);
  }

  /**
   * List all configured flow IDs in this mob definition. Relays meerkat
   * 0.6's `MobHandle::list_flows`. Order is unspecified.
   */
  async listFlows(): Promise<string[]> {
    const raw = await this._runtime._rpc("meta/list_flows");
    if (Array.isArray(raw)) {
      return raw.map((id) => String(id));
    }
    if (typeof raw === "object" && raw !== null) {
      const flows = (raw as Record<string, unknown>).flows;
      if (Array.isArray(flows)) {
        return flows.map((id) => String(id));
      }
    }
    return [];
  }

  /**
   * List flow runs for this mob, optionally filtered to one `flowId`.
   * Relays `MobHandle::list_runs`. Each {@link MobRun} carries the full
   * meerkat ledger projection — `step_ledger`, `failure_ledger`,
   * `frames`, `loops`, `loop_iteration_ledger`, `flow_state`,
   * `activation_params`, etc. — verbatim from the wire JSON.
   */
  async listRuns(flowId?: string): Promise<MobRun[]> {
    const params: Record<string, unknown> = {};
    if (flowId !== undefined) params.flow_id = flowId;
    const raw = await this._runtime._rpc("meta/list_runs", params);
    let runs: unknown[] = [];
    if (Array.isArray(raw)) {
      runs = raw;
    } else if (typeof raw === "object" && raw !== null) {
      const maybe = (raw as Record<string, unknown>).runs;
      if (Array.isArray(maybe)) {
        runs = maybe;
      }
    }
    const result: MobRun[] = [];
    for (const entry of runs) {
      if (typeof entry === "object" && entry !== null) {
        result.push(parseMobRun(entry as Record<string, unknown>));
      }
    }
    return result;
  }

  /**
   * Start a flow run and return its run ID. Relays meerkat 0.6's
   * `MobHandle::run_flow`. `params` is forwarded verbatim as the flow's
   * activation params (any JSON value).
   *
   * `options.roleTargets` binds every role the flow's steps use to existing
   * members of this mob, for example `{reviewer: ["rev-a1", "rev-a2"]}`.
   * Each step then dispatches only to the bound members of its role that are
   * still active, never to another member of the role, and the run fails
   * (`insufficient_targets`) when they can no longer meet the step's
   * collection policy. The gateway must advertise the `flow_role_targets`
   * feature capability: without it this throws
   * {@link CapabilityUnavailableError} and starts nothing, since an older
   * gateway would ignore the binding and run the flow role-wide. A binding
   * the mob refuses throws {@link FlowRoleTargetsRefusedError}. A run the
   * gateway started without echoing the same binding is canceled, and
   * {@link FlowRoleTargetsNotAppliedError} is thrown.
   *
   * `options.idempotencyKey` admits the run once under a caller key: a replay
   * with the same key, params and role targets resolves to the same run,
   * also when the first answer was lost, and the same key with other params
   * or another binding throws {@link FlowRunIdempotencyConflictError} without
   * a second run. The gateway must advertise the `flow_run_idempotency_key`
   * feature capability: without it this throws
   * {@link CapabilityUnavailableError} and starts nothing, since an older
   * gateway would ignore the key.
   */
  async runFlow(
    flowId: string,
    params: unknown = null,
    options?: {
      readonly roleTargets?: Readonly<Record<string, readonly string[]>>;
      readonly idempotencyKey?: string;
    },
  ): Promise<string> {
    const rpcParams: Record<string, unknown> = { flow_id: flowId, params };
    let requested: Record<string, string[]> | null = null;
    if (options?.roleTargets !== undefined) {
      requested = roleTargetsRequest(options.roleTargets);
    }
    const idempotencyKey = options?.idempotencyKey;
    if (idempotencyKey !== undefined && typeof idempotencyKey !== "string") {
      throw new TypeError("idempotencyKey must be a string");
    }
    if (requested !== null || idempotencyKey !== undefined) {
      const capabilities = await this.capabilities();
      let missing: string | null = null;
      if (requested !== null && !supportsFlowRoleTargets(capabilities)) {
        missing = FLOW_ROLE_TARGETS;
      } else if (
        idempotencyKey !== undefined &&
        !supportsFlowRunIdempotencyKey(capabilities)
      ) {
        missing = FLOW_RUN_IDEMPOTENCY_KEY;
      }
      if (missing !== null) {
        throw new CapabilityUnavailableError(
          `capability ${missing} is not available`,
          "",
          "meta/run_flow",
          { capability: missing },
        );
      }
    }
    if (requested !== null) {
      rpcParams.role_targets = requested;
    }
    if (idempotencyKey !== undefined) {
      rpcParams.idempotency_key = idempotencyKey;
    }
    const raw = await this._runtime._rpc("meta/run_flow", rpcParams);
    const result =
      typeof raw === "object" && raw !== null
        ? (raw as Record<string, unknown>)
        : null;
    const runId = result?.run_id;
    if (result === null || typeof runId !== "string") {
      throw new Error(`unexpected run_flow response: ${JSON.stringify(raw)}`);
    }
    if (requested !== null) {
      const echoed = result.role_targets;
      if (!roleTargetsEchoed(requested, echoed)) {
        let cancelError: unknown = null;
        try {
          await this.cancelFlow(runId);
        } catch (error) {
          cancelError = error;
        }
        throw new FlowRoleTargetsNotAppliedError(
          `meta/run_flow started run ${runId} without echoing its role_targets; ` +
            (cancelError === null
              ? "the run was canceled"
              : `canceling it failed: ${String(cancelError)}`),
          runId,
          requested,
          echoed,
          cancelError,
        );
      }
    }
    return runId;
  }

  async collectCompleted(): Promise<Array<[string, RichMemberSnapshot]>> {
    const raw = await this._runtime._rpc("meta/collect_completed");
    const entries =
      typeof raw === "object" && raw !== null
        ? Array.isArray((raw as Record<string, unknown>).completed)
          ? ((raw as Record<string, unknown>).completed as unknown[])
          : []
        : Array.isArray(raw)
          ? raw
          : [];
    const result: Array<[string, RichMemberSnapshot]> = [];
    for (const entry of entries) {
      const record =
        typeof entry === "object" && entry !== null
          ? (entry as Record<string, unknown>)
          : {};
      const memberId = String(record.member_id ?? "");
      result.push([
        memberId,
        parseRichMemberSnapshot(record.snapshot ?? record),
      ]);
    }
    return result;
  }

  // -- Routing ------------------------------------------------------------

  async resolveRouting(
    recipient: string,
    options?: Record<string, unknown>,
  ): Promise<RoutingResolution> {
    return parseRoutingResolution(
      await this._runtime._rpc("meta/routing/resolve", {
        recipient,
        ...(options ?? {}),
      }),
    );
  }

  async listRoutes(): Promise<RuntimeRouteResult[]> {
    const raw = await this._runtime._rpc("meta/routing/routes/list");
    const routes =
      typeof raw === "object" && raw !== null
        ? (((raw as Record<string, unknown>).routes as unknown[]) ?? [])
        : [];
    return (routes as unknown[]).map(parseRuntimeRouteResult);
  }

  async addRoute(
    routeKey: string,
    recipient: string,
    sink: string,
    targetModule: string,
    channel?: string,
  ): Promise<RuntimeRouteResult> {
    const params: Record<string, unknown> = {
      route_key: routeKey,
      recipient,
      sink,
      target_module: targetModule,
    };
    if (channel !== undefined) params.channel = channel;
    const raw = await this._runtime._rpc("meta/routing/routes/add", params);
    const routeData =
      typeof raw === "object" && raw !== null
        ? ((raw as Record<string, unknown>).route ?? raw)
        : raw;
    return parseRuntimeRouteResult(routeData);
  }

  async deleteRoute(routeKey: string): Promise<RuntimeRouteResult> {
    const raw = await this._runtime._rpc("meta/routing/routes/delete", {
      route_key: routeKey,
    });
    const deletedData =
      typeof raw === "object" && raw !== null
        ? ((raw as Record<string, unknown>).deleted ?? raw)
        : raw;
    return parseRuntimeRouteResult(deletedData);
  }

  // -- Delivery -----------------------------------------------------------

  async sendDelivery(
    options: Record<string, unknown>,
  ): Promise<DeliveryResult> {
    return parseDeliveryResult(
      await this._runtime._rpc("meta/delivery/send", options),
    );
  }

  async deliveryHistory(
    recipient?: string,
    sink?: string,
    limit = 20,
  ): Promise<DeliveryHistoryResult> {
    const params: Record<string, unknown> = { limit };
    if (recipient !== undefined) params.recipient = recipient;
    if (sink !== undefined) params.sink = sink;
    return parseDeliveryHistoryResult(
      await this._runtime._rpc("meta/delivery/history", params),
    );
  }

  // -- Memory -------------------------------------------------------------

  /**
   * Query the operational memory assertion ledger.
   *
   * Pass `{ entity, topic, store }` for the Rust gateway's exact-filter
   * contract. The string overload is forwarded as `query`, which the gateway
   * applies as a case-insensitive substring filter across entity, topic, and
   * fact (reason for conflict signals), after the exact filters.
   */
  async memoryQuery(
    queryOrOptions?: string | {
      entity?: string;
      topic?: string;
      store?: string;
    },
    options?: Record<string, unknown>,
  ): Promise<MemoryQueryResult> {
    const params: Record<string, unknown> =
      typeof queryOrOptions === "string"
        ? { query: queryOrOptions, ...(options ?? {}) }
        : { ...(queryOrOptions ?? {}) };
    return parseMemoryQueryResult(
      await this._runtime._rpc("meta/memory/query", params),
    );
  }

  async memoryStores(): Promise<MemoryStoreInfo[]> {
    const raw = await this._runtime._rpc("meta/memory/stores");
    const stores =
      typeof raw === "object" && raw !== null
        ? (((raw as Record<string, unknown>).stores as unknown[]) ?? [])
        : [];
    return (stores as unknown[]).map(parseMemoryStoreInfo);
  }

  async memoryIndex(
    entity: string,
    topic: string,
    store: string,
    options?: Record<string, unknown>,
  ): Promise<MemoryIndexResult> {
    return parseMemoryIndexResult(
      await this._runtime._rpc("meta/memory/index", {
        entity,
        topic,
        store,
        ...(options ?? {}),
      }),
    );
  }

  async rememberAgentMemory(
    identity: string,
    memory: RememberAgentMemoryOptions,
  ): Promise<AgentMemoryRecord> {
    const params: Record<string, unknown> = {
      identity,
      title: memory.title,
      body: memory.body,
    };
    if (memory.realm !== undefined) params.realm = memory.realm;
    if (memory.tags !== undefined) params.tags = [...memory.tags];
    if (memory.reviewByMs !== undefined) params.review_by_ms = memory.reviewByMs;
    return parseAgentMemoryRecord(
      await this._runtime._rpc("meta/agent_memory/remember", params),
    );
  }

  async recallAgentMemory(
    identity: string,
    options: RecallAgentMemoryOptions = {},
  ): Promise<AgentMemoryRecord[]> {
    const params: Record<string, unknown> = { identity };
    if (options.realm !== undefined) params.realm = options.realm;
    if (options.selection !== undefined) params.selection = options.selection;
    if (options.queryText !== undefined) params.query_text = options.queryText;
    if (options.queryTerms !== undefined) params.query_terms = [...options.queryTerms];
    if (options.maxEntries !== undefined) params.max_entries = options.maxEntries;
    if (options.recordId !== undefined) params.record_id = options.recordId;
    const result = parseAgentMemoryRecallResult(
      await this._runtime._rpc("meta/agent_memory/recall", params),
    );
    return [...result.records];
  }

  /**
   * Withdraw a record from future recall. `memoryId` names one version: a
   * version an update replaced is withdrawn alone and the record stays recalled.
   * `options.recordId` withdraws the active version. If both IDs are given,
   * they must belong to the same record; pass `null` to use only `recordId`.
   * With bundled SQLite, keep the successful reply's `memoryId` for purge:
   * it identifies the revision actually withdrawn. A retry with `deleted: false`
   * does not recover a lost receipt. With a custom provider that does not return
   * the retired revision from its write, confirm that revision before purging.
   */
  async forgetAgentMemory(
    identity: string,
    memoryId: string | null,
    options: ForgetAgentMemoryOptions = {},
  ): Promise<AgentMemoryForgetResult> {
    if (memoryId === null && options.recordId === undefined) {
      throw new Error("forgetAgentMemory needs a memoryId or a recordId");
    }
    const params: Record<string, unknown> = { identity };
    if (memoryId !== null) params.memory_id = memoryId;
    if (options.recordId !== undefined) params.record_id = options.recordId;
    if (options.realm !== undefined) params.realm = options.realm;
    return parseAgentMemoryForgetResult(
      await this._runtime._rpc("meta/agent_memory/forget", params),
    );
  }

  /**
   * Retire a memory record of a shared scope: `{ kind: "mob", key }` (the
   * mob id) or `{ kind: "realm" }`. The record is tombstoned: no longer
   * recalled, injected or listed to agents; its text stays in the store
   * until it is purged. `deleted` is false for an unknown id, a record of
   * another scope, or a record already tombstoned. An identity's own
   * records are retired with `forgetAgentMemory`.
   */
  async forgetAgentMemoryInScope(
    scope: AgentMemorySharedScopeRef,
    memoryId: string,
    options: ForgetAgentMemoryOptions = {},
  ): Promise<AgentMemoryForgetResult> {
    const params: Record<string, unknown> = {
      scope: agentMemoryScopeWire(scope),
      memory_id: memoryId,
    };
    if (options.realm !== undefined) params.realm = options.realm;
    return parseAgentMemoryForgetResult(
      await this._runtime._rpc("meta/agent_memory/forget_in_scope", params),
    );
  }

  /**
   * Blank the content of a tombstoned memory record, for good. The scope is
   * `{ kind: "identity", key }`, `{ kind: "mob", key }` or
   * `{ kind: "realm" }`. The record must be tombstoned first (forget it); a
   * record in any other state is refused. Its title, description, body and
   * tags are blanked, and so are the earlier versions it replaced; the rows
   * stay, tombstoned. Copies made from the record (a promotion, a derived
   * record), any proposal made from it and session transcripts are not
   * touched.
   */
  async purgeAgentMemory(
    scope: AgentMemoryScopeRef,
    memoryId: string,
    options: ForgetAgentMemoryOptions = {},
  ): Promise<AgentMemoryPurgeResult> {
    const params: Record<string, unknown> = { memory_id: memoryId };
    // An identity's record is named as forget names it.
    if (scope.kind === "identity") {
      params.identity = scope.key;
    } else {
      params.scope = agentMemoryScopeWire(scope);
    }
    if (options.realm !== undefined) params.realm = options.realm;
    return parseAgentMemoryPurgeResult(
      await this._runtime._rpc("meta/agent_memory/purge", params),
    );
  }

  /**
   * List an identity's records under an open usage-audit verdict. The
   * memory steward's usage audit queues a `dead_weight` verdict on a record
   * that was put into turns while no reply depended on it. A page holds at
   * most `limit` records, the one that has waited longest first; pass a
   * page's `nextCursor` back as `cursor` to read on. Each record is whole,
   * with its usage figures and its open verdicts. A verdict's `rationale`
   * is model-written text over transcripts that can include untrusted
   * content: treat it as untrusted where it is shown to an agent.
   */
  async listAgentMemoryVerdicts(
    identity: string,
    options: ListAgentMemoryVerdictsOptions = {},
  ): Promise<AgentMemoryVerdictsPage> {
    const params: Record<string, unknown> = { identity };
    if (options.realm !== undefined) params.realm = options.realm;
    if (options.cursor !== undefined) params.cursor = options.cursor;
    if (options.limit !== undefined) params.limit = options.limit;
    return parseAgentMemoryVerdictsPage(
      await this._runtime._rpc("meta/agent_memory/verdicts", params),
    );
  }

  /**
   * Answer that an identity's record is kept, and say why. Every open
   * `dead_weight` verdict on the record's current version is settled with
   * the reason. `recordId` names the record; any of its versions' ids names
   * it. `kept` is false when the id names no record of the identity with a
   * current version. A keep recorded as the member's is not applied while
   * what that identity writes is held for review: `kept` is false, nothing
   * is settled and `notApplied` says why. The application's keep is always
   * applied. An update or a forget of the record settles its verdicts too.
   */
  async keepAgentMemory(
    identity: string,
    recordId: string,
    options: KeepAgentMemoryOptions,
  ): Promise<AgentMemoryKeepResult> {
    const params: Record<string, unknown> = {
      identity,
      record_id: recordId,
      reason: options.reason,
    };
    if (options.resolver !== undefined) params.resolver = options.resolver;
    if (options.realm !== undefined) params.realm = options.realm;
    return parseAgentMemoryKeepResult(
      await this._runtime._rpc("meta/agent_memory/keep", params),
    );
  }

  /**
   * Supersede a durable memory record within its lineage: the new
   * title/body/tags become the active record; the prior stays retrievable
   * with provenance and is no longer recalled. With the bundled store the
   * new record keeps what the call cannot name: the kind and the description
   * of the one it replaces, the tag that records how an agent learned the
   * fact, and, while the body is unchanged, the evidence and the
   * verification claim that back it.
   *
   * `memoryId` names the active version to replace. `memory.recordId` names
   * the record: its active version is edited, whichever version's id is
   * given. The result's `memoryId` is the new version's id and its
   * `recordId` the record's, which stays the same across updates.
   */
  async updateAgentMemory(
    identity: string,
    memoryId: string | null,
    memory: UpdateAgentMemoryOptions,
  ): Promise<AgentMemoryUpdateResult> {
    if (memoryId === null && memory.recordId === undefined) {
      throw new Error("updateAgentMemory needs a memoryId or a recordId");
    }
    const params: Record<string, unknown> = {
      identity,
      title: memory.title,
      body: memory.body,
    };
    if (memoryId !== null) params.memory_id = memoryId;
    if (memory.recordId !== undefined) params.record_id = memory.recordId;
    if (memory.realm !== undefined) params.realm = memory.realm;
    if (memory.tags !== undefined) params.tags = [...memory.tags];
    if (memory.reviewByMs !== undefined) params.review_by_ms = memory.reviewByMs;
    return parseAgentMemoryUpdateResult(
      await this._runtime._rpc("meta/agent_memory/update", params),
    );
  }

  /**
   * List durable memory record metadata (id/kind/title/description/age/rank
   * — never bodies). Tier "working_set" (default) returns the top-K ranked
   * records plus the recent/unranked slice; "full" returns everything. A
   * row of a record that holds a review-by time carries it as `reviewByMs`,
   * and the rows of records past their time come after the others.
   */
  async manifestAgentMemory(
    identity: string,
    options: ManifestAgentMemoryOptions = {},
  ): Promise<AgentMemoryRecordMeta[]> {
    const params: Record<string, unknown> = { identity };
    if (options.realm !== undefined) params.realm = options.realm;
    if (options.tier !== undefined) params.tier = options.tier;
    if (options.k !== undefined) params.k = options.k;
    const result = parseAgentMemoryManifestResult(
      await this._runtime._rpc("meta/agent_memory/manifest", params),
    );
    return [...result.records];
  }

  /**
   * List the promotions into shared memory that wait on a gate. A steward
   * dream that judges a note fit for a mob's shared memory raises a gate;
   * the promotion is committed only when the gate is approved
   * (`gatingDecide`, as the approver the gate names where it names one).
   * Each entry carries the gate's id, the approver it names and its
   * deadline, the steward's rationale and the source whole, oldest first.
   * A timeout approves nothing.
   *
   * The sources and rationales are content agents wrote, possibly from
   * sessions that read untrusted material: show them as data, and do not
   * paste them into an agent's ordinary input.
   */
  async pendingAgentMemoryPromotions(
    options: { realm?: string } = {},
  ): Promise<PendingMemoryPromotion[]> {
    const params: Record<string, unknown> = {};
    if (options.realm !== undefined) params.realm = options.realm;
    const result = parsePendingMemoryPromotionsResult(
      await this._runtime._rpc("meta/agent_memory/pending_promotions", params),
    );
    return [...result.promotions];
  }

  // -- Tools --------------------------------------------------------------

  async callTool(
    moduleId: string,
    tool: string,
    args?: Record<string, unknown>,
  ): Promise<CallToolResult> {
    const params: Record<string, unknown> = { module_id: moduleId, tool };
    if (args) params.arguments = args;
    return parseCallToolResult(
      await this._runtime._rpc("meta/call_tool", params),
    );
  }

  toolCaller(moduleId: string): ToolCaller {
    return new ToolCaller(this, moduleId);
  }

  async sessionStoreBigQuery(
    options: Record<string, unknown>,
  ): Promise<unknown> {
    return this._runtime._rpc("meta/session_store/bigquery", options);
  }

  // -- Gating -------------------------------------------------------------

  async gatingEvaluate(
    action: string,
    actorId: string,
    options?: Record<string, unknown>,
  ): Promise<GatingEvaluateResult> {
    return parseGatingEvaluateResult(
      await this._runtime._rpc(GatingMethod.Evaluate, {
        action,
        actor_id: actorId,
        ...(options ?? {}),
      }),
    );
  }

  async gatingPending(): Promise<GatingPendingEntry[]> {
    const raw = await this._runtime._rpc(GatingMethod.Pending);
    const entries =
      typeof raw === "object" && raw !== null
        ? (((raw as Record<string, unknown>).pending as unknown[]) ?? [])
        : [];
    return (entries as unknown[]).map(parseGatingPendingEntry);
  }

  /**
   * Approve, reject or escalate a pending gating action. A request that
   * names an approver takes that approver's decision only: a decision made
   * as another id is refused with an `RpcError` whose `data` is
   * `{ kind: "approver_mismatch" }`. Tell the refusal apart by that kind,
   * not by the message.
   */
  async gatingDecide(
    pendingId: string,
    decision: string,
    approverId: string,
    options?: Record<string, unknown>,
  ): Promise<GatingDecisionResult> {
    return parseGatingDecisionResult(
      await this._runtime._rpc(GatingMethod.Decide, {
        pending_id: pendingId,
        decision,
        approver_id: approverId,
        ...(options ?? {}),
      }),
    );
  }

  /**
   * Withdraw a pending request this host minted (`meta/gating/withdraw`).
   * Not a decision: the request leaves the queue with no approver, its audit
   * records `request_withdrawn` and nothing runs. An escalated request is
   * followed along its escalations to the live successor, which is
   * withdrawn; the result's `pendingId` names the id actually withdrawn. A
   * request already decided, timed out or withdrawn (or whose escalation
   * chain ended so) answers an unknown id. The owner retains every ID while
   * a chain stays open. For a legacy snapshot with missing escalation
   * records, use the current pending ID. Refresh pending requests before
   * retrying a withdrawal with an unconfirmed commit.
   */
  async gatingWithdraw(
    pendingId: string,
    reason?: string,
  ): Promise<GatingWithdrawResult> {
    return parseGatingWithdrawResult(
      await this._runtime._rpc(GatingMethod.Withdraw, {
        pending_id: pendingId,
        ...(reason === undefined ? {} : { reason }),
      }),
    );
  }

  async gatingAudit(limit = 100): Promise<GatingAuditEntry[]> {
    return (await this.gatingAuditPage(limit)).entries;
  }

  /** Resume with nextCursor. A gap means the cursor fell outside the retained log. */
  async gatingAuditPage(limit = 100, afterAuditId?: string): Promise<GatingAuditPage> {
    const params: Record<string, unknown> = { limit };
    if (afterAuditId !== undefined) params.after_audit_id = afterAuditId;
    const raw = await this._runtime._rpc(GatingMethod.Audit, params);
    const page = (raw ?? {}) as Record<string, unknown>;
    return {
      entries: Array.isArray(page.entries) ? page.entries.map(parseGatingAuditEntry) : [],
      nextCursor: typeof page.next_cursor === "string" ? page.next_cursor : null,
      gap: page.gap !== false,
      retention: typeof page.retention === "string" ? page.retention : "unknown",
    };
  }

  /**
   * List the open question sets agents asked with `ask_user`
   * (`meta/gating/questions`), soonest deadline first. A question set is not
   * part of `gatingPending()`. Answer one with `gatingAnswer()` or dismiss
   * it with `gatingDismiss()`; a set nobody answers ends `timed_out` at its
   * deadline.
   */
  async gatingQuestions(): Promise<GatingQuestionSet[]> {
    const raw = await this._runtime._rpc(GatingMethod.Questions);
    const entries =
      typeof raw === "object" && raw !== null
        ? (((raw as Record<string, unknown>).question_sets as unknown[]) ?? [])
        : [];
    return (entries as unknown[]).map(parseGatingQuestionSet);
  }

  /**
   * Answer an open question set (`meta/gating/decide` with `answers`); the
   * asking agent then receives the typed answers. `presentedDigest` is the
   * set's `subjectDigest`. `answers` holds one entry per answered question;
   * at least one is needed, and a question left out reaches the agent as
   * `unanswered`. The gateway refuses a set that is no longer open as
   * invalid params. A request for an open set that is at fault in one field
   * rejects with {@link DecisionFieldInvalidError}, which names the field
   * (for one answer, the question it answers) and the rule it breaks:
   * nothing was decided, and the same `pendingId` takes the corrected
   * request.
   */
  async gatingAnswer(
    pendingId: string,
    options: {
      approverId: string;
      presentedDigest: string;
      answers: readonly GatingQuestionAnswer[];
    },
  ): Promise<GatingQuestionSetResult> {
    if (options.answers.length === 0) {
      throw new Error("gatingAnswer needs at least one answer");
    }
    return parseGatingQuestionSetResult(
      await this._runtime._rpc(GatingMethod.Decide, {
        pending_id: pendingId,
        decision: GatingDecision.Approve,
        approver_id: options.approverId,
        presented_digest: options.presentedDigest,
        answers: options.answers.map(gatingQuestionAnswerToWire),
      }),
    );
  }

  /**
   * Dismiss an open question set (`meta/gating/decide` with `reject`): the
   * asking agent is told no answer is coming. `presentedDigest` is the
   * set's `subjectDigest`.
   */
  async gatingDismiss(
    pendingId: string,
    options: { approverId: string; presentedDigest: string },
  ): Promise<GatingQuestionSetResult> {
    return parseGatingQuestionSetResult(
      await this._runtime._rpc(GatingMethod.Decide, {
        pending_id: pendingId,
        decision: GatingDecision.Reject,
        approver_id: options.approverId,
        presented_digest: options.presentedDigest,
      }),
    );
  }

  /**
   * List the open alerts agents raised with `alert_user`
   * (`meta/gating/alerts`). An alert is not part of `gatingPending()` and
   * not part of `gatingQuestions()`. Acknowledge one with
   * `gatingAcknowledge()`; an alert nobody acknowledges ends `timed_out` at
   * its deadline. A gateway older than alerts answers method not found.
   */
  async gatingAlerts(): Promise<GatingAlert[]> {
    const raw = await this._runtime._rpc(GatingMethod.Alerts);
    const entries =
      typeof raw === "object" && raw !== null
        ? (((raw as Record<string, unknown>).alerts as unknown[]) ?? [])
        : [];
    return (entries as unknown[]).map(parseGatingAlert);
  }

  /**
   * Acknowledge an open alert (`meta/gating/decide` with `approve` and
   * nothing to answer): the agent that raised it is then told once that the
   * alert was acknowledged and when, never by whom. `presentedDigest` is the
   * alert's `subjectDigest`. An alert takes no other decision: there is no
   * call that rejects one. The gateway refuses an alert that is no longer
   * open as invalid params, and a request for an open alert that is at
   * fault in one field with {@link DecisionFieldInvalidError}.
   */
  async gatingAcknowledge(
    pendingId: string,
    options: { approverId: string; presentedDigest: string },
  ): Promise<GatingAlertResult> {
    return parseGatingAlertResult(
      await this._runtime._rpc(GatingMethod.Decide, {
        pending_id: pendingId,
        decision: GatingDecision.Approve,
        approver_id: options.approverId,
        presented_digest: options.presentedDigest,
      }),
    );
  }

  // -- Durable decisions (the stdio host's `meta/decisions/*`) --------------

  /**
   * One page of durable decisions, in decision id order. Before the gateway
   * answers, it writes one `meta/decisions/notice` for each open decision of
   * the page that no list on this connection has noticed yet (see
   * `MetaRuntime.onDecisionNotice`), and presents to the stdio operator those
   * the approver map lets it decide. The answer carries `decisions`,
   * `statuses`, `unreadable` and `next_after`.
   */
  async decisionsList(
    options: DecisionListOptions = {},
  ): Promise<Record<string, unknown>> {
    return (await this._runtime._rpc(
      "meta/decisions/list",
      decisionListParams(options),
    )) as Record<string, unknown>;
  }

  /** One durable decision (`{decision}`), with its held request when asked. */
  async decisionsGet(
    decisionId: string,
    options: { includeRequest?: boolean } = {},
  ): Promise<Record<string, unknown>> {
    const params: Record<string, unknown> = { decision_id: decisionId };
    if (options.includeRequest === true) params.include_request = true;
    return (await this._runtime._rpc("meta/decisions/get", params)) as Record<
      string,
      unknown
    >;
  }

  /** A decision's one canonical rendering and its parts for `maxPartBytes`. */
  async decisionsRendering(
    decisionId: string,
    options: { maxPartBytes?: number } = {},
  ): Promise<Record<string, unknown>> {
    const params: Record<string, unknown> = { decision_id: decisionId };
    if (options.maxPartBytes !== undefined) {
      params.max_part_bytes = options.maxPartBytes;
    }
    return (await this._runtime._rpc(
      "meta/decisions/rendering",
      params,
    )) as Record<string, unknown>;
  }

  /**
   * Record what the host presenter showed on its channel: the audience, the
   * subject digest, the parts shown, the channel and message references, and
   * the host clock reading `at_ms`.
   *
   * `presentation` is a `DecisionPresentation`, which was checked when it was
   * built, or a record in the gateway's own request shape, which is sent as
   * it is and read by the gateway alone.
   */
  async decisionsPresent(
    decisionId: string,
    presentation: DecisionPresentation | Record<string, unknown>,
  ): Promise<Record<string, unknown>> {
    return (await this._runtime._rpc("meta/decisions/present", {
      decision_id: decisionId,
      presentation: decisionPresentationWire(presentation),
    })) as Record<string, unknown>;
  }

  /** Withdraw an open decision as the host. */
  async decisionsWithdraw(decisionId: string): Promise<Record<string, unknown>> {
    return (await this._runtime._rpc("meta/decisions/withdraw", {
      decision_id: decisionId,
    })) as Record<string, unknown>;
  }

  /**
   * Decide an open decision. Without an attestation the stdio operator
   * decides, eligible only for a decision the gateway presented to it on this
   * connection; with one, a declared decision ingress attests the person who
   * decided. Refused while this SDK serves a host tool callback
   * (`DecideInsideToolCallbackError`): an agent's tool call never decides.
   */
  async decisionsDecide(
    decisionId: string,
    options: DecisionDecideOptions,
  ): Promise<Record<string, unknown>> {
    refuseInsideToolCallback();
    return (await this._runtime._rpc(
      "meta/decisions/decide",
      decisionDecideParams(decisionId, options),
    )) as Record<string, unknown>;
  }

  // -- WorkGraph ------------------------------------------------------------
  //
  // Goals, work items, and attention bindings (`meta/workgraph/*`). Wire
  // params are snake_case; option objects here are typed camelCase and
  // converted at the call site. See docs/design/workgraph-wire-contract.md.

  async workgraphSnapshot(
    options?: WorkGraphFilterOptions,
  ): Promise<WorkGraphSnapshotResult> {
    return parseWorkGraphSnapshotResult(
      await this._runtime._rpc(
        "meta/workgraph/snapshot",
        workGraphFilterOptionsToDict(options),
      ),
    );
  }

  async workgraphList(
    options?: WorkGraphFilterOptions,
  ): Promise<WorkGraphItem[]> {
    const result = parseWorkGraphItemsResult(
      await this._runtime._rpc(
        "meta/workgraph/list",
        workGraphFilterOptionsToDict(options),
      ),
    );
    return [...result.items];
  }

  async workgraphGet(
    id: string,
    options?: { namespace?: string },
  ): Promise<WorkGraphItem> {
    const params: Record<string, unknown> = { id };
    if (options?.namespace !== undefined) params.namespace = options.namespace;
    const raw = await this._runtime._rpc("meta/workgraph/get", params);
    return parseWorkGraphItem(asWireRecord(raw).item);
  }

  async workgraphReady(
    options?: WorkGraphReadyOptions,
  ): Promise<WorkGraphItem[]> {
    const result = parseWorkGraphItemsResult(
      await this._runtime._rpc(
        "meta/workgraph/ready",
        workGraphReadyOptionsToDict(options),
      ),
    );
    return [...result.items];
  }

  async workgraphEvents(
    options?: WorkGraphEventsOptions,
  ): Promise<WorkGraphEventEntry[]> {
    const raw = await this._runtime._rpc(
      "meta/workgraph/events",
      workGraphEventsOptionsToDict(options),
    );
    const events = asWireRecord(raw).events;
    return (Array.isArray(events) ? events : []).map(parseWorkGraphEventEntry);
  }

  async workgraphAttentionList(
    options?: WorkGraphAttentionListOptions,
  ): Promise<WorkGraphAttentionBinding[]> {
    const raw = await this._runtime._rpc(
      "meta/workgraph/attention/list",
      workGraphAttentionListOptionsToDict(options),
    );
    const attention = asWireRecord(raw).attention;
    return (Array.isArray(attention) ? attention : []).map(
      parseWorkGraphAttentionBinding,
    );
  }

  async workgraphGoalStatus(
    bindingId: string,
    options?: { namespace?: string },
  ): Promise<WorkGraphGoalResult> {
    const params: Record<string, unknown> = { binding_id: bindingId };
    if (options?.namespace !== undefined) params.namespace = options.namespace;
    return parseWorkGraphGoalResult(
      await this._runtime._rpc("meta/workgraph/goal/status", params),
    );
  }

  /** On finish-by mismatch, read the error's returnedItemId with workgraphGet;
   * the create may already have committed and must not be blindly repeated. */
  async workgraphCreate(
    title: string,
    options?: WorkGraphCreateOptions,
  ): Promise<WorkGraphItem> {
    const params = workGraphCreateOptionsToDict(options);
    params.title = title;
    const raw = await this._runtime._rpc("meta/workgraph/create", params);
    const item = asWireRecord(raw).item;
    verifyFinishBy(params.finish_by, item);
    return parseWorkGraphItem(item);
  }

  /** A finish-by mismatch preserves a valid returned item id/revision on the
   * error; use workgraphGet to inspect the possibly committed update.
   * The helper checks presence and type only: a target after a set, none
   * after a clear; it reads no timestamp.
   * The gateway refuses updates to terminal items before this check. */
  async workgraphUpdate(
    id: string,
    expectedRevision: number,
    options?: WorkGraphUpdateOptions,
  ): Promise<WorkGraphItem> {
    const params = workGraphUpdateOptionsToDict(options);
    params.id = id;
    params.expected_revision = expectedRevision;
    const raw = await this._runtime._rpc("meta/workgraph/update", params);
    const item = asWireRecord(raw).item;
    verifyFinishBy(params.finish_by, item, true);
    return parseWorkGraphItem(item);
  }

  async workgraphClaim(
    id: string,
    expectedRevision: number,
    owner: WorkGraphOwnerInput,
    options?: WorkGraphClaimOptions,
  ): Promise<WorkGraphItem> {
    const params = workGraphClaimOptionsToDict(options);
    params.id = id;
    params.expected_revision = expectedRevision;
    params.owner = workGraphOwnerInputToDict(owner);
    const raw = await this._runtime._rpc("meta/workgraph/claim", params);
    return parseWrittenWorkGraphItem(asWireRecord(raw));
  }

  async workgraphRelease(
    id: string,
    expectedRevision: number,
    options?: { namespace?: string },
  ): Promise<WorkGraphItem> {
    const params: Record<string, unknown> = {
      id,
      expected_revision: expectedRevision,
    };
    if (options?.namespace !== undefined) params.namespace = options.namespace;
    const raw = await this._runtime._rpc("meta/workgraph/release", params);
    return parseWrittenWorkGraphItem(asWireRecord(raw));
  }

  async workgraphClose(
    id: string,
    expectedRevision: number,
    options?: WorkGraphCloseOptions,
  ): Promise<WorkGraphItem> {
    const params = workGraphCloseOptionsToDict(options);
    params.id = id;
    params.expected_revision = expectedRevision;
    const raw = await this._runtime._rpc("meta/workgraph/close", params);
    return parseWrittenWorkGraphItem(asWireRecord(raw));
  }

  async workgraphBlock(
    id: string,
    expectedRevision: number,
    options?: { namespace?: string },
  ): Promise<WorkGraphItem> {
    const params: Record<string, unknown> = {
      id,
      expected_revision: expectedRevision,
    };
    if (options?.namespace !== undefined) params.namespace = options.namespace;
    const raw = await this._runtime._rpc("meta/workgraph/block", params);
    return parseWrittenWorkGraphItem(asWireRecord(raw));
  }

  /** Reopen a blocked WorkGraph item at the expected revision. */
  async workgraphUnblock(
    id: string,
    expectedRevision: number,
    options?: { namespace?: string },
  ): Promise<WorkGraphItem> {
    const params: Record<string, unknown> = {
      id,
      expected_revision: expectedRevision,
    };
    if (options?.namespace !== undefined) params.namespace = options.namespace;
    const raw = await this._runtime._rpc("meta/workgraph/unblock", params);
    return parseWrittenWorkGraphItem(asWireRecord(raw));
  }

  async workgraphLink(
    kind: string,
    fromId: string,
    toId: string,
    options?: { namespace?: string },
  ): Promise<WorkGraphEdge> {
    const params: Record<string, unknown> = {
      kind,
      from_id: fromId,
      to_id: toId,
    };
    if (options?.namespace !== undefined) params.namespace = options.namespace;
    const raw = await this._runtime._rpc("meta/workgraph/link", params);
    return parseWorkGraphEdge(asWireRecord(raw).edge);
  }

  async workgraphAddEvidence(
    id: string,
    expectedRevision: number,
    evidence: WorkGraphEvidenceInput,
    options?: { namespace?: string },
  ): Promise<WorkGraphItem> {
    const params: Record<string, unknown> = {
      id,
      expected_revision: expectedRevision,
      evidence: workGraphEvidenceInputToDict(evidence),
    };
    if (options?.namespace !== undefined) params.namespace = options.namespace;
    const raw = await this._runtime._rpc(
      "meta/workgraph/evidence/add",
      params,
    );
    return parseWrittenWorkGraphItem(asWireRecord(raw));
  }

  async workgraphEscalatePolicy(
    bindingId: string,
    id: string,
    expectedRevision: number,
    completionPolicy: unknown,
    options?: { namespace?: string },
  ): Promise<WorkGraphItem> {
    const params: Record<string, unknown> = {
      binding_id: bindingId,
      id,
      expected_revision: expectedRevision,
      completion_policy: completionPolicy,
    };
    if (options?.namespace !== undefined) params.namespace = options.namespace;
    const raw = await this._runtime._rpc(
      "meta/workgraph/policy/escalate",
      params,
    );
    return parseWrittenWorkGraphItem(asWireRecord(raw));
  }

  /** On finish-by mismatch, read the error's returnedItemId with workgraphGet;
   * the item and attention binding may already exist, so do not repeat create. */
  async workgraphGoalCreate(
    title: string,
    target: WorkGraphGoalTarget,
    options?: WorkGraphGoalCreateOptions,
  ): Promise<WorkGraphGoalResult> {
    const params = workGraphGoalCreateOptionsToDict(options);
    params.title = title;
    params.target = workGraphGoalTargetToDict(target);
    const raw = await this._runtime._rpc("meta/workgraph/goal/create", params);
    verifyFinishBy(params.finish_by, asWireRecord(raw).item);
    return parseWorkGraphGoalResult(raw);
  }

  async workgraphGoalConfirm(
    bindingId: string,
    expectedRevision: number,
    options?: WorkGraphGoalConfirmOptions,
  ): Promise<WorkGraphGoalResult> {
    const params = workGraphGoalConfirmOptionsToDict(options);
    params.binding_id = bindingId;
    params.expected_revision = expectedRevision;
    return parseWorkGraphGoalResult(
      await this._runtime._rpc("meta/workgraph/goal/confirm", params),
    );
  }

  async workgraphGoalRequestClose(
    bindingId: string,
    expectedRevision: number,
    options?: WorkGraphGoalRequestCloseOptions,
  ): Promise<WorkGraphGoalResult> {
    const params = workGraphGoalRequestCloseOptionsToDict(options);
    params.binding_id = bindingId;
    params.expected_revision = expectedRevision;
    return parseWorkGraphGoalResult(
      await this._runtime._rpc("meta/workgraph/goal/request_close", params),
    );
  }

  async workgraphAttentionPause(
    bindingId: string,
    expectedRevision: number,
    options?: WorkGraphAttentionPauseOptions,
  ): Promise<WorkGraphAttentionBinding> {
    const params = workGraphAttentionPauseOptionsToDict(options);
    params.binding_id = bindingId;
    params.expected_revision = expectedRevision;
    const raw = await this._runtime._rpc(
      "meta/workgraph/attention/pause",
      params,
    );
    return parseWorkGraphAttentionBinding(asWireRecord(raw).attention);
  }

  async workgraphAttentionResume(
    bindingId: string,
    expectedRevision: number,
    options?: { namespace?: string },
  ): Promise<WorkGraphAttentionBinding> {
    const params: Record<string, unknown> = {
      binding_id: bindingId,
      expected_revision: expectedRevision,
    };
    if (options?.namespace !== undefined) params.namespace = options.namespace;
    const raw = await this._runtime._rpc(
      "meta/workgraph/attention/resume",
      params,
    );
    return parseWorkGraphAttentionBinding(asWireRecord(raw).attention);
  }

  async workgraphAttentionReassign(
    bindingId: string,
    expectedRevision: number,
    target: WorkGraphGoalTarget,
    options?: { namespace?: string },
  ): Promise<WorkGraphAttentionReassignResult> {
    const params: Record<string, unknown> = {
      binding_id: bindingId,
      expected_revision: expectedRevision,
      target: workGraphGoalTargetToDict(target),
    };
    if (options?.namespace !== undefined) params.namespace = options.namespace;
    return parseWorkGraphAttentionReassignResult(
      await this._runtime._rpc("meta/workgraph/attention/reassign", params),
    );
  }

  /**
   * Prune TERMINAL (superseded/stopped) attention binding rows. The
   * workgraph event stream keeps the audit history; binding rows otherwise
   * grow monotonically with reassignment churn. Pass an RFC3339
   * `updatedBefore` to prune only rows last updated strictly before that
   * instant. Returns the number of rows pruned.
   */
  async workgraphAttentionPrune(options?: {
    updatedBefore?: string;
    namespace?: string;
  }): Promise<number> {
    const params: Record<string, unknown> = {};
    if (options?.updatedBefore !== undefined) {
      params.updated_before = options.updatedBefore;
    }
    if (options?.namespace !== undefined) params.namespace = options.namespace;
    const raw = await this._runtime._rpc(
      "meta/workgraph/attention/prune",
      params,
    );
    const pruned = asWireRecord(raw).pruned;
    return typeof pruned === "number" ? pruned : 0;
  }

  // -- Work orders ----------------------------------------------------------
  //
  // `meta/workgraph/orders/*` and `meta/workgraph/exchanges/*`. Option
  // objects are camelCase; the objects of Core's requests (an acceptor's
  // designation, a subject, terms) are sent as given, in wire form.

  /**
   * Offer a work order as the host, exactly once under `operationKey`
   * (`meta/workgraph/orders/offer`).
   *
   * `offer` is a {@link WorkOrderOffer} (`workOrderTransfer(...)`,
   * `workOrderAssign(...)`). Its acceptor is a member of this handle's mob
   * by name, or Core's designation of another owner of this graph.
   *
   * `operationKey` is yours and required: the SDK never makes one. The same
   * key and offer again resolve `replayed` with the first receipt and write
   * nothing, so a retry after a lost answer passes the key of the first
   * attempt; the same key with another offer resolves `conflict`. A refused
   * offer writes nothing and records no key: the same key is a new attempt
   * later.
   *
   * Rejects with {@link WorkOrderRefusedError} for a refusal. Every failure
   * on the acceptor's side is the one refusal `authority_not_live`.
   */
  async workgraphOrdersOffer(
    operationKey: string,
    offer: WorkOrderOffer,
  ): Promise<WorkOrderOutcome> {
    const params = workOrderOfferToDict(offer);
    params.operation_key = workOrderOperationKey(operationKey);
    return parseWorkOrderOutcome(
      await this._runtime._rpc("meta/workgraph/orders/offer", params),
    );
  }

  /**
   * One keyed input on an order that exists. The method names the input's
   * kind; `members` are the input's own, beside the key, the order and the
   * version that was read.
   */
  private async _workgraphOrderInput(
    method: string,
    operationKey: string,
    orderId: string,
    expectedVersion: number,
    members: Record<string, unknown>,
  ): Promise<WorkOrderOutcome> {
    const key = workOrderOperationKey(operationKey);
    if (typeof orderId !== "string") throw new TypeError("orderId must be a string");
    if (!Number.isSafeInteger(expectedVersion) || expectedVersion < 0) {
      throw new TypeError("expectedVersion must be a non-negative integer");
    }
    return parseWorkOrderOutcome(
      await this._runtime._rpc(method, {
        operation_key: key,
        order_id: orderId,
        expected_version: expectedVersion,
        ...members,
      }),
    );
  }

  /**
   * Withdraw an order the host offered, exactly once under `operationKey`
   * (`meta/workgraph/orders/withdraw`).
   *
   * `expectedVersion` is the order's `version` as it was read: an order
   * that moved since rejects with `stale_order_version`, whose details
   * carry `current`. `options.reason` says why, if stated: a note, or a
   * reason object ({@link workOrderReason}). `operationKey` is yours and
   * required, as for {@link workgraphOrdersOffer}. Only the order's offerer
   * withdraws it: its acceptor is refused `not_offerer`, and a caller that
   * is no party of the order `order_not_found`.
   */
  async workgraphOrdersWithdraw(
    operationKey: string,
    orderId: string,
    expectedVersion: number,
    options: WorkOrderInputOptions = {},
  ): Promise<WorkOrderOutcome> {
    return this._workgraphOrderInput(
      "meta/workgraph/orders/withdraw",
      operationKey,
      orderId,
      expectedVersion,
      workOrderInputToDict(options),
    );
  }

  /**
   * Accept an order offered to the host, exactly once under `operationKey`
   * (`meta/workgraph/orders/accept`).
   *
   * The caller must be the order's intended acceptor: find such orders with
   * `workgraphOrdersPending({ role: "acceptor" })`. The order's offerer is
   * refused `not_intended_acceptor`, and a caller that is no party of the
   * order `order_not_found`. The acceptance of a
   * transfer moves the whole item to the acceptor; of an assign it creates
   * the proposed item with the acceptor's claim. An offer that has run out
   * rejects with `offer_expired`, and an item that moved past the offered
   * revision with `item_revision_moved`.
   *
   * This call accepts for the host as a principal. A mob member accepts its
   * own orders through its tools, bound to its seat: no call speaks for a
   * member.
   */
  async workgraphOrdersAccept(
    operationKey: string,
    orderId: string,
    expectedVersion: number,
    options: { readonly extra?: WorkOrderInputOptions["extra"] } = {},
  ): Promise<WorkOrderOutcome> {
    return this._workgraphOrderInput(
      "meta/workgraph/orders/accept",
      operationKey,
      orderId,
      expectedVersion,
      workOrderInputToDict(options),
    );
  }

  /**
   * Decline an order offered to the host, exactly once under `operationKey`
   * (`meta/workgraph/orders/decline`).
   *
   * `reason` says why: a note for the offerer, or a reason object
   * ({@link workOrderReason}; an empty one states nothing). The caller must
   * be the order's intended acceptor, as for {@link workgraphOrdersAccept}.
   */
  async workgraphOrdersDecline(
    operationKey: string,
    orderId: string,
    expectedVersion: number,
    reason: WorkOrderReasonInput,
    options: { readonly extra?: WorkOrderInputOptions["extra"] } = {},
  ): Promise<WorkOrderOutcome> {
    if (reason === undefined || reason === null) {
      throw new TypeError("reason is required: a note or a reason object");
    }
    if (typeof options !== "object" || options === null) {
      throw new TypeError("options must be an object");
    }
    return this._workgraphOrderInput(
      "meta/workgraph/orders/decline",
      operationKey,
      orderId,
      expectedVersion,
      workOrderInputToDict({ ...options, reason }),
    );
  }

  /**
   * Close an accepted order the host holds, exactly once under
   * `operationKey` (`meta/workgraph/orders/close`).
   *
   * `outcome` is `completed`, `failed` or `cancelled` (`handed_over` cannot
   * be requested: a successor order's acceptance records it). `completed`
   * needs `options.evidence` (`evidence_required` otherwise): each entry is
   * the id of evidence already recorded on the subject item, or an evidence
   * object; an id the item does not hold rejects with `evidence_unknown`.
   * `options.reason` says why, for an unsuccessful closure. `options.result`
   * is a text for the other party, read as the closure's `result`: Core
   * takes it only with the outcome `completed` and answers invalid input
   * otherwise; it is sent only when given, and one that is empty is refused
   * before anything is sent. It is part of what the key stands for. The
   * caller must be the order's holder: the acceptor of an accepted order.
   */
  async workgraphOrdersClose(
    operationKey: string,
    orderId: string,
    expectedVersion: number,
    outcome: WorkOrderCloseOutcome | (string & {}),
    options: WorkOrderCloseOptions = {},
  ): Promise<WorkOrderOutcome> {
    if (typeof outcome !== "string") throw new TypeError("outcome must be a string");
    return this._workgraphOrderInput(
      "meta/workgraph/orders/close",
      operationKey,
      orderId,
      expectedVersion,
      workOrderInputToDict(options, outcome),
    );
  }

  /**
   * End an accepted order whose holder is gone, exactly once under
   * `operationKey` (`meta/workgraph/orders/sever`).
   *
   * It ends nothing a live holder holds: while the holder sits in the seat
   * the order pinned and holds the item, the sever rejects with
   * `order_state_mismatch` and writes nothing. It commits once the host
   * knows that seat has ended (the member was reset, respawned or retired)
   * or the holder's claim on the item is gone. What the commit records
   * follows from what it finds, never from the request: the receipt's
   * `input` is `sever` or `lapse`, and the order's state `severed` or
   * `lapsed`.
   *
   * The order's offerer may ask it, and so may an operator of the host: the
   * host's own connection, which this call uses, is one (read the order's
   * version with {@link workgraphOrdersGet} first). Without that
   * standing a caller that is no party of the order is answered
   * `order_not_found`, as for an order that does not exist.
   */
  async workgraphOrdersSever(
    operationKey: string,
    orderId: string,
    expectedVersion: number,
    options: WorkOrderInputOptions = {},
  ): Promise<WorkOrderOutcome> {
    return this._workgraphOrderInput(
      "meta/workgraph/orders/sever",
      operationKey,
      orderId,
      expectedVersion,
      workOrderInputToDict(options),
    );
  }

  /**
   * Read one order by its id (`meta/workgraph/orders/get`).
   *
   * An order the caller is no party of answers exactly like one that does
   * not exist (the refusal `order_not_found`), except for an operator of the
   * host, which reads any one order of the mob by its id. The host's own
   * connection, which this call uses, is one: that is how the host reads the
   * version a sever states for an order it is no party of. The exception is
   * this call's alone: {@link workgraphOrdersList} and
   * {@link workgraphOrdersPending} list only the orders the caller is a
   * party of. The key and digest of an input are in the read's decisions
   * only where the reader made the input.
   *
   * `options.exchange` names a pair the caller follows (see
   * {@link workgraphOrdersPairs}), at the handle of the pair's offering
   * mob: the read is then of an order that mob sent under the pair, reduced
   * to what the other side of the pair is told, and it says
   * `notYetCarried` where the host has not carried the offer yet. It is
   * sent only when given. A pair the caller does not follow here is
   * answered exactly as a pair that does not exist.
   */
  async workgraphOrdersGet(
    orderId: string,
    options: WorkOrderGetOptions = {},
  ): Promise<WorkOrderRead> {
    if (typeof orderId !== "string") throw new TypeError("orderId must be a string");
    if (typeof options !== "object" || options === null || Array.isArray(options)) {
      throw new TypeError("options must be an object");
    }
    const params: Record<string, unknown> = { order_id: orderId };
    if (options.exchange !== undefined) {
      if (typeof options.exchange !== "string") {
        throw new TypeError("exchange must be a string: a pair's id");
      }
      params.exchange = options.exchange;
    }
    return parseWorkOrderRead(await this._runtime._rpc("meta/workgraph/orders/get", params));
  }

  /**
   * List the host's orders through Core's filter
   * (`meta/workgraph/orders/list`). See {@link WorkOrderListOptions}.
   *
   * At the handle of a pair's offering mob, a list that names a pair the
   * caller follows in `options.exchange` (see {@link workgraphOrdersPairs})
   * and selects by nothing else lists the orders that mob sent under the
   * pair, each reduced to what the other side of the pair is told; the
   * page's `notYetCarried` then names those among them the host has not
   * carried yet. A filter that selects by anything else beside the pair is
   * served as the caller's own list.
   */
  async workgraphOrdersList(options?: WorkOrderListOptions): Promise<WorkOrderPage> {
    return parseWorkOrderPage(
      await this._runtime._rpc(
        "meta/workgraph/orders/list",
        workOrderListOptionsToDict(options),
      ),
    );
  }

  /**
   * List the host's orders that are still offered
   * (`meta/workgraph/orders/pending`).
   *
   * `options.role` is the part the caller plays in them: `offerer` (offered
   * by it) or `acceptor` (offered to it: the orders it may accept or
   * decline). It is sent only when given; the gateway reads `offerer`
   * otherwise.
   * An order listed here can have run out: read each order's `standing`.
   */
  async workgraphOrdersPending(options?: WorkOrderPendingOptions): Promise<WorkOrderPage> {
    return parseWorkOrderPage(
      await this._runtime._rpc(
        "meta/workgraph/orders/pending",
        workOrderPendingOptionsToDict(options),
      ),
    );
  }

  /**
   * List the pairs of the host's exchange in force that name this handle's
   * mob and that the caller follows (`meta/workgraph/orders/pairs`).
   *
   * A caller follows a pair where it may view both of its mobs; the host's
   * own connection, which this call uses, follows every pair. Each pair
   * comes with its id, the host's label for it, its two mobs and the side
   * this mob is on. The id is what {@link workgraphOrdersList} and
   * {@link workgraphOrdersGet} take as `exchange`, at the handle of the
   * pair's offering mob. A caller that follows none reads an empty list, as
   * on a host that declared no pair. The call sends no params and writes
   * nothing.
   */
  async workgraphOrdersPairs(): Promise<readonly WorkOrderFollowedPair[]> {
    return parseWorkOrderFollowedPairs(
      await this._runtime._rpc("meta/workgraph/orders/pairs", {}),
    );
  }

  /**
   * Read the host's applied exchange declaration
   * (`meta/workgraph/exchanges/get`): its rows, and for each member a row
   * names, as its acceptor (`members`) or as one that may offer under it
   * (`offerers`), whether an apply made in this load of its mob pinned its
   * seat, and why not otherwise.
   *
   * The exchange is the host's own, one for all its mobs: every handle reads
   * the same one.
   */
  async workgraphExchangesGet(): Promise<WorkOrderExchange> {
    return parseWorkOrderExchange(
      await this._runtime._rpc("meta/workgraph/exchanges/get", {}),
    );
  }

  /**
   * Apply an exchange declaration and pin, for this load of its mob, the
   * seat each member a row names has now, as its acceptor or as one that
   * may offer under it (`meta/workgraph/exchanges/apply`).
   *
   * `declaration` is the declaration as TOML text. `options.revision`, when
   * given, must be the declaration's own revision: a guard against applying
   * another text than the one meant. Resolves the applied declaration with
   * `outcome` `applied`, or `unchanged` for the declaration that was applied
   * already; either way its members are pinned again, which is how a member
   * seated after an apply, or a mob loaded again, is reached.
   *
   * Host call only: the gateway serves it on the host's connection and on
   * no other surface. Rejects with {@link WorkOrderExchangeError}: an older
   * revision or other content under the applied revision is
   * {@link WorkOrderExchangeApplyRefusedError}, and nothing changed.
   */
  async workgraphExchangesApply(
    declaration: string,
    options: { readonly revision?: number } = {},
  ): Promise<WorkOrderExchange> {
    if (typeof declaration !== "string") {
      throw new TypeError("declaration must be the exchange declaration as TOML text");
    }
    if (typeof options !== "object" || options === null) {
      throw new TypeError("options must be an object");
    }
    const params: Record<string, unknown> = { declaration };
    if (options.revision !== undefined) {
      if (!Number.isSafeInteger(options.revision)) {
        throw new TypeError("revision must be an integer");
      }
      params.revision = options.revision;
    }
    return parseWorkOrderExchange(
      await this._runtime._rpc("meta/workgraph/exchanges/apply", params),
    );
  }

  // -- Mob announcements ---------------------------------------------------
  //
  // `meta/mob_announcements/*`. Option objects are camelCase; the wire objects
  // a caller declares (a source's identity, observation, audience, routes,
  // ...) are sent as given, in wire (snake_case) form.

  private async _announcementRpc(
    method: string,
    params: Record<string, unknown>,
  ): Promise<Record<string, unknown>> {
    const full = `meta/mob_announcements/${method}`;
    let raw: unknown;
    try {
      raw = await this._runtime._rpc(full, definedParams(params));
    } catch (err) {
      if (
        isRpcError(err) &&
        err.code === JSONRPC_METHOD_NOT_FOUND &&
        !ANNOUNCEMENT_METHODS_BEFORE_SOURCES.has(full)
      ) {
        throw new RpcError(
          err.code,
          `Meta does not support sources: the gateway has no ${full}`,
          err.requestId,
          err.method || full,
          err.data,
        );
      }
      throw err;
    }
    return asWireRecord(raw);
  }

  /**
   * Announce as the host into a mob hosted here (this gateway's own by
   * default). `sourceKey` is the announcement's stable identity in its mob:
   * the same key with the same content replays (`replayed`), with other
   * content it is refused ({@link AnnouncementConflictError}).
   */
  async announce(
    sourceKey: string,
    topics: readonly string[],
    body: string,
    options: {
      readonly mobId?: string;
      readonly correlationId?: string;
      readonly causes?: readonly AnnouncementRef[];
    } = {},
  ): Promise<AnnounceResult> {
    return parseAnnounceResult(
      await this._announcementRpc("announce", {
        source_key: sourceKey,
        topics: [...topics],
        body,
        mob_id: options.mobId,
        correlation_id: options.correlationId,
        causes: options.causes?.map((cause) => ({ mob_id: cause.mobId, source_key: cause.sourceKey })),
      }),
    );
  }

  /** One announcement by its mob and source key, or `null`. */
  async announcementGet(mobId: string, sourceKey: string): Promise<Announcement | null> {
    const raw = await this._announcementRpc("get", { mob_id: mobId, source_key: sourceKey });
    return typeof raw.announcement === "object" && raw.announcement !== null
      ? parseAnnouncement(raw.announcement)
      : null;
  }

  /**
   * Create a subscription, or replace its selector at `expectedRevision`.
   * `mobs` are the mobs hosted here whose announcements it takes (this
   * gateway's own when absent); `start` is its start frontier, as the wire
   * takes it (now by default). `delivery` is `{await_handling: boolean}`:
   * whether the member's next batch waits until the turn of its previous one
   * has ended, for at most 15 minutes; left out, the gateway decides (on for
   * the triage member of a triage route that takes a selected topic, off
   * otherwise). `operationId` makes a retry safe.
   */
  async announcementSubscriptionPut(
    operationId: string,
    subscriptionId: string,
    member: AnnouncementMemberParam,
    topics: readonly string[],
    options: {
      readonly mobs?: readonly string[];
      readonly start?: unknown;
      readonly expectedRevision?: number;
      readonly delivery?: AnnouncementWireObject;
    } = {},
  ): Promise<AnnouncementSubscription> {
    const raw = await this._announcementRpc("subscriptions/put", {
      operation_id: operationId,
      subscription_id: subscriptionId,
      member: announcementMemberToWire(member),
      topics: [...topics],
      mobs: options.mobs === undefined ? undefined : [...options.mobs],
      start: options.start,
      expected_revision: options.expectedRevision,
      delivery: options.delivery === undefined ? undefined : { ...options.delivery },
    });
    return parseAnnouncementSubscription(raw.subscription);
  }

  /**
   * Create a role template, or replace its selector at `expectedRevision`:
   * `subscriptions/put` with `members` (`{mob_id, role}`) instead of one
   * member. Each member of the mob with the role captures through a child
   * subscription, made at the first announcement it matches. A template
   * starts now. Its id is at most 200 bytes, and a subscription and a role
   * template never share an id (`subscription_id_taken`). The subscription
   * verbs and `announcementSubscriptionGet` take its id. `delivery`
   * (`{await_handling: boolean}`) is every child's, as for
   * `announcementSubscriptionPut`; it is sent only when set.
   */
  async announcementRoleTemplatePut(
    operationId: string,
    templateId: string,
    members: AnnouncementRoleSelectorParam,
    topics: readonly string[],
    options: {
      readonly mobs?: readonly string[];
      readonly expectedRevision?: number;
      readonly delivery?: AnnouncementWireObject;
    } = {},
  ): Promise<AnnouncementRoleTemplate> {
    const raw = await this._announcementRpc("subscriptions/put", {
      operation_id: operationId,
      subscription_id: templateId,
      members: announcementRoleSelectorToWire(members),
      topics: [...topics],
      mobs: options.mobs === undefined ? undefined : [...options.mobs],
      expected_revision: options.expectedRevision,
      delivery: options.delivery === undefined ? undefined : { ...options.delivery },
    });
    return parseAnnouncementRoleTemplate(raw.subscription);
  }

  private async _announcementSubscriptionChange(
    change: "pause" | "resume" | "cancel",
    operationId: string,
    subscriptionId: string,
    expectedRevision: number,
  ): Promise<AnnouncementSubscriptionChange> {
    return parseAnnouncementSubscriptionChange(
      await this._announcementRpc(`subscriptions/${change}`, {
        operation_id: operationId,
        subscription_id: subscriptionId,
        expected_revision: expectedRevision,
      }),
    );
  }

  /** Pause a subscription: it keeps capturing and delivers nothing new until resumed. */
  async announcementSubscriptionPause(
    operationId: string,
    subscriptionId: string,
    expectedRevision: number,
  ): Promise<AnnouncementSubscriptionChange> {
    return this._announcementSubscriptionChange("pause", operationId, subscriptionId, expectedRevision);
  }

  /** Resume a paused subscription. */
  async announcementSubscriptionResume(
    operationId: string,
    subscriptionId: string,
    expectedRevision: number,
  ): Promise<AnnouncementSubscriptionChange> {
    return this._announcementSubscriptionChange("resume", operationId, subscriptionId, expectedRevision);
  }

  /**
   * Cancel a subscription; terminal. Sealed batches settle from their own
   * native evidence (`unresolvedBatches`).
   */
  async announcementSubscriptionCancel(
    operationId: string,
    subscriptionId: string,
    expectedRevision: number,
  ): Promise<AnnouncementSubscriptionChange> {
    return this._announcementSubscriptionChange("cancel", operationId, subscriptionId, expectedRevision);
  }

  /** A subscription (`null` when unknown) and why its member's deliveries wait, if they do. */
  async announcementSubscriptionGet(subscriptionId: string): Promise<AnnouncementSubscriptionView> {
    return parseAnnouncementSubscriptionView(
      await this._announcementRpc("subscriptions/get", { subscription_id: subscriptionId }),
    );
  }

  /** A page of subscriptions, optionally one member's, after a subscription id. */
  async announcementSubscriptionList(
    options: { readonly member?: AnnouncementMemberParam; readonly after?: string; readonly limit?: number } = {},
  ): Promise<AnnouncementSubscription[]> {
    const raw = await this._announcementRpc("subscriptions/list", {
      member: options.member === undefined ? undefined : announcementMemberToWire(options.member),
      after: options.after,
      limit: options.limit,
    });
    return Array.isArray(raw.subscriptions) ? raw.subscriptions.map(parseAnnouncementSubscription) : [];
  }

  /** A page of delivery batches, by member or subscription. */
  async announcementDeliveryList(
    options: {
      readonly member?: AnnouncementMemberParam;
      readonly subscriptionId?: string;
      readonly after?: string;
      readonly limit?: number;
    } = {},
  ): Promise<AnnouncementBatch[]> {
    const raw = await this._announcementRpc("deliveries/list", {
      member: options.member === undefined ? undefined : announcementMemberToWire(options.member),
      subscription_id: options.subscriptionId,
      after: options.after,
      limit: options.limit,
    });
    return Array.isArray(raw.deliveries) ? raw.deliveries.map(parseAnnouncementBatch) : [];
  }

  /** Read a batch and its native delivery status live, without changing anything. */
  async announcementDeliveryObserve(batchId: string): Promise<AnnouncementDeliveryObservation> {
    return parseAnnouncementDeliveryObservation(
      await this._announcementRpc("deliveries/observe", { batch_id: batchId }),
    );
  }

  /** Read a batch's native delivery status and settle the batch from that evidence. */
  async announcementDeliveryReconcile(batchId: string): Promise<AnnouncementDeliveryObservation> {
    return parseAnnouncementDeliveryObservation(
      await this._announcementRpc("deliveries/reconcile", { batch_id: batchId }),
    );
  }

  /**
   * Owe a batch's held items again, for the member's next batch, after a
   * fresh coverage check; only a batch whose handling is `unhandled` with
   * held items (`not_held` otherwise).
   */
  async announcementDeliveryRedeliver(operationId: string, batchId: string): Promise<AnnouncementBatchHandling> {
    const raw = await this._announcementRpc("deliveries/redeliver", { operation_id: operationId, batch_id: batchId });
    return parseAnnouncementBatchHandling(raw.handling);
  }

  /**
   * Settle a batch's held items as handled by an operator; only a batch
   * whose handling is `unhandled` with held items (`not_held` otherwise).
   */
  async announcementDeliveryDismiss(operationId: string, batchId: string): Promise<AnnouncementBatchHandling> {
    const raw = await this._announcementRpc("deliveries/dismiss", { operation_id: operationId, batch_id: batchId });
    return parseAnnouncementBatchHandling(raw.handling);
  }

  /**
   * Declare a source, replace its declaration at `expectedRevision`, or start
   * its next generation (`newGeneration`). `identity` is
   * `{provider, principal, scope}`, `observation` is `{baseline, deletions}`
   * and `audience` lists who may receive its items, all in wire form.
   * `routes` defaults to one direct route. `runner`
   * (`{host_runnable, every_seconds}`) names the host runnable a schedule
   * service runs to collect it.
   */
  async announcementSourcePut(
    operationId: string,
    sourceId: string,
    identity: AnnouncementWireObject,
    observation: AnnouncementWireObject,
    topics: readonly string[],
    audience: readonly AnnouncementWireObject[],
    options: {
      readonly mobId?: string;
      readonly expectedRevision?: number;
      readonly newGeneration?: boolean;
      readonly connection?: AnnouncementWireObject;
      readonly routes?: readonly AnnouncementWireObject[];
      readonly conversationMembers?: readonly AnnouncementMemberParam[];
      readonly start?: AnnouncementWireObject;
      readonly delivery?: AnnouncementWireObject;
      readonly healthPolicy?: AnnouncementWireObject;
      readonly runner?: AnnouncementWireObject;
    } = {},
  ): Promise<AnnouncementSourcePutResult> {
    return parseAnnouncementSourcePutResult(
      await this._announcementRpc("sources/put", {
        operation_id: operationId,
        source_id: sourceId,
        identity,
        observation,
        topics: [...topics],
        audience: [...audience],
        mob_id: options.mobId,
        expected_revision: options.expectedRevision,
        new_generation: options.newGeneration,
        connection: options.connection,
        routes: options.routes === undefined ? undefined : [...options.routes],
        conversation_members: options.conversationMembers?.map(announcementMemberToWire),
        start: options.start,
        delivery: options.delivery,
        health_policy: options.healthPolicy,
        runner: options.runner,
      }),
    );
  }

  private async _announcementSourceChange(
    change: "pause" | "resume" | "end",
    operationId: string,
    sourceId: string,
    expectedRevision: number,
    extra: Record<string, unknown>,
  ): Promise<AnnouncementSource> {
    const raw = await this._announcementRpc(`sources/${change}`, {
      operation_id: operationId,
      source_id: sourceId,
      expected_revision: expectedRevision,
      ...extra,
    });
    return parseAnnouncementSource(raw.source);
  }

  /** Pause a source: it takes no collector step until resumed and keeps its cursor. */
  async announcementSourcePause(
    operationId: string,
    sourceId: string,
    expectedRevision: number,
    options: { readonly mobId?: string } = {},
  ): Promise<AnnouncementSource> {
    return this._announcementSourceChange("pause", operationId, sourceId, expectedRevision, {
      mob_id: options.mobId,
    });
  }

  /** Resume a paused source from its kept cursor, or from a fresh baseline with `rebaseline`. */
  async announcementSourceResume(
    operationId: string,
    sourceId: string,
    expectedRevision: number,
    options: { readonly mobId?: string; readonly rebaseline?: boolean } = {},
  ): Promise<AnnouncementSource> {
    return this._announcementSourceChange("resume", operationId, sourceId, expectedRevision, {
      mob_id: options.mobId,
      rebaseline: options.rebaseline,
    });
  }

  /** End a source's generation. A later declaration starts the next one. */
  async announcementSourceEnd(
    operationId: string,
    sourceId: string,
    expectedRevision: number,
    options: { readonly mobId?: string } = {},
  ): Promise<AnnouncementSource> {
    return this._announcementSourceChange("end", operationId, sourceId, expectedRevision, {
      mob_id: options.mobId,
    });
  }

  /**
   * One source (`null` when the mob has none by that id), with its cursor
   * token and failure detail, and its streams when `includeStreams` is set.
   */
  async announcementSourceGet(
    sourceId: string,
    options: { readonly mobId?: string; readonly includeStreams?: boolean } = {},
  ): Promise<AnnouncementSourceView> {
    return parseAnnouncementSourceView(
      await this._announcementRpc("sources/get", {
        source_id: sourceId,
        mob_id: options.mobId,
        include_streams: options.includeStreams,
      }),
    );
  }

  /**
   * A page of a mob's sources. A list shows each principal as its kind and
   * digest only, and neither cursor tokens nor failure details.
   */
  async announcementSourceList(
    options: {
      readonly mobId?: string;
      readonly after?: string;
      readonly state?: "active" | "paused" | "ended" | (string & {});
      readonly limit?: number;
      /** Only sources with an open escalation. */
      readonly escalated?: boolean;
    } = {},
  ): Promise<AnnouncementSource[]> {
    const raw = await this._announcementRpc("sources/list", {
      mob_id: options.mobId,
      after: options.after,
      state: options.state,
      limit: options.limit,
      escalated: options.escalated,
    });
    return Array.isArray(raw.sources) ? raw.sources.map(parseAnnouncementSource) : [];
  }

  /**
   * One collector step: the items observed since the cursor, committed with
   * the next cursor at `expectedRevision` and `expectedVersion`, under
   * `principal` (wire form). The final page of a baseline, a backfill or a
   * stream onboarding says what it covered: `coverage: "complete"` or
   * `{gap: {reason}}`. A step that lost a race throws
   * {@link SourceVersionConflictError} or {@link SourceStaleRevisionError}
   * with the source's current position.
   */
  async announcementSourceAdvance(
    operationId: string,
    sourceId: string,
    expectedRevision: number,
    expectedVersion: number,
    principal: AnnouncementWireObject,
    nextCursor: string | null,
    options: {
      readonly mobId?: string;
      readonly page?: AnnouncementWireObject;
      readonly coverage?: "complete" | AnnouncementWireObject;
      readonly items?: readonly AnnouncementWireObject[];
      readonly streams?: readonly AnnouncementWireObject[];
      readonly rebaseline?: AnnouncementWireObject;
      readonly observed?: AnnouncementWireObject;
      readonly collectedAtMs?: number;
    } = {},
  ): Promise<SourceAdvanceResult> {
    return parseSourceAdvanceResult(
      await this._announcementRpc("sources/advance", {
        operation_id: operationId,
        source_id: sourceId,
        expected_revision: expectedRevision,
        expected_version: expectedVersion,
        principal,
        next_cursor: nextCursor,
        mob_id: options.mobId,
        page: options.page,
        coverage: options.coverage,
        items: options.items === undefined ? undefined : [...options.items],
        streams: options.streams === undefined ? undefined : [...options.streams],
        rebaseline: options.rebaseline,
        observed: options.observed,
        collected_at_ms: options.collectedAtMs,
      }),
    );
  }

  /**
   * Record a collector failure (`{class, retry_after_ms?, detail?}`), fenced
   * like a step.
   */
  async announcementSourceRecordFailure(
    operationId: string,
    sourceId: string,
    expectedRevision: number,
    expectedVersion: number,
    principal: AnnouncementWireObject,
    failure: AnnouncementWireObject,
    options: { readonly mobId?: string } = {},
  ): Promise<AnnouncementSource> {
    const raw = await this._announcementRpc("sources/record_failure", {
      operation_id: operationId,
      source_id: sourceId,
      expected_revision: expectedRevision,
      expected_version: expectedVersion,
      principal,
      failure,
      mob_id: options.mobId,
    });
    return parseAnnouncementSource(raw.source);
  }

  /** A member's backlog, why its deliveries wait, and its open escalations. */
  async announcementMemberGet(member: AnnouncementMemberParam): Promise<AnnouncementMemberView> {
    return parseAnnouncementMemberView(
      await this._announcementRpc("members/get", { member: announcementMemberToWire(member) }),
    );
  }

  /**
   * A page of the members with an active or paused subscription, a suspend
   * marker or an open escalation, in member order after `after`, or with
   * `escalated: true` only those with an open escalation.
   */
  async announcementMemberList(
    options: { readonly after?: AnnouncementMemberParam; readonly limit?: number; readonly escalated?: boolean } = {},
  ): Promise<AnnouncementMemberView[]> {
    const raw = await this._announcementRpc("members/list", {
      after: options.after === undefined ? undefined : announcementMemberToWire(options.after),
      limit: options.limit,
      escalated: options.escalated,
    });
    return Array.isArray(raw.members) ? raw.members.map(parseAnnouncementMemberView) : [];
  }

  /**
   * The escalation events after the event cursor `after` (from the first one
   * kept by default), or with `open: true` the open escalations. After a
   * reconnect, read on from the last cursor an `onError` escalation event or
   * this page's `next` named.
   */
  async announcementEscalationsList(
    options: { readonly after?: number; readonly limit?: number; readonly open?: boolean } = {},
  ): Promise<AnnouncementEscalationsPage> {
    return parseAnnouncementEscalationsPage(
      await this._announcementRpc("escalations/list", {
        after: options.after,
        limit: options.limit,
        open: options.open,
      }),
    );
  }

  /**
   * Apply declared sources and subscriptions now, and resolve what is
   * applied. `declarations` is `{revision, sources?, subscriptions?}` in wire
   * form, for a gateway that declares none or declares them inline;
   * `options.revision` defaults to its own. Called with neither, a gateway
   * whose declarations come from a sidecar file reads the file again. Any
   * other combination is `-32602`. A lower revision than the applied one
   * rejects with `AnnouncementRefusedError` `declaration_rollback`, and the
   * applied revision with other declarations `declaration_digest_conflict`.
   */
  async announcementDeclarationsApply(
    declarations?: AnnouncementWireObject,
    options: { readonly revision?: number } = {},
  ): Promise<AnnouncementDeclarationsView> {
    const revision =
      options.revision ?? (declarations === undefined ? undefined : declarations.revision);
    return parseAnnouncementDeclarationsView(
      await this._announcementRpc("declarations/apply", {
        revision,
        declarations: declarations === undefined ? undefined : { ...declarations },
      }),
    );
  }

  /** The applied declarations' revision (0 before any) and digest, and where each record they manage stands. */
  async announcementDeclarationsGet(): Promise<AnnouncementDeclarationsView> {
    return parseAnnouncementDeclarationsView(await this._announcementRpc("declarations/get", {}));
  }

  /** A page of a mob's counted source audit entries, by source, member, action, or any of them. */
  async announcementAuditList(
    options: {
      readonly mobId?: string;
      readonly sourceId?: string;
      readonly member?: AnnouncementMemberParam;
      readonly action?: string;
      readonly after?: number;
      readonly limit?: number;
    } = {},
  ): Promise<AnnouncementAuditEntry[]> {
    const raw = await this._announcementRpc("audit/list", {
      mob_id: options.mobId,
      source_id: options.sourceId,
      member: options.member === undefined ? undefined : announcementMemberToWire(options.member),
      action: options.action,
      after: options.after,
      limit: options.limit,
    });
    return Array.isArray(raw.entries) ? raw.entries.map(parseAnnouncementAuditEntry) : [];
  }

  // -- Live (realtime) sessions — meta/live/* (mobkit 0.7.31) ------------

  /**
   * Open a realtime (live) channel on a member's session. Returns the
   * transport bootstrap `{channel_id, transport: {type: "websocket", url,
   * token}, capabilities, continuity}`. The token is single-use with a
   * short TTL — hand the URL to the client immediately.
   */
  async liveOpen(
    identity: string,
    options?: Record<string, unknown>,
  ): Promise<Record<string, unknown>> {
    const raw = await this._runtime._rpc("meta/live/open", {
      identity,
      ...(options ?? {}),
    });
    return asWireRecord(raw);
  }

  /**
   * Execution identity opens require WebRTC and select it when omitted.
   * Ordinary opens keep the gateway transport default.
   */
  async liveOpenTyped(
    identity: string,
    executionIdentity?: LiveExecutionIdentityV1,
    options?: Record<string, unknown>,
  ): Promise<LiveChannelHandle | PendingLiveChannelHandle> {
    let advertisedFeatureCapabilities: readonly string[] = [];
    const params: Record<string, unknown> = {
      identity,
      ...(options ?? {}),
    };
    if (executionIdentity !== undefined) {
      if (params.identity !== identity) {
        throw new TypeError("experimental live/open cannot override the target identity");
      }
      if ("transport" in params && params.transport !== "webrtc") {
        throw new TypeError("experimental live/open requires transport='webrtc'");
      }
      params.transport = "webrtc";
      const forbidden = [
        "mode",
        "execution_mode",
        "profile",
        "profile_id",
        "execution_profile",
        "execution_profile_id",
        "delegation",
        "delegation_type",
        "delegation_model",
        "responses",
        "responses_model",
        "responses_tools",
        "responses_instructions",
        "bridge_model",
        "bridge_tools",
        "bridge_instructions",
        "auth_binding",
        "self_hosted_server_id",
        "provider_params",
        "tools",
        "instructions",
        "member_id",
        "session_id",
      ].find((field) => Object.prototype.hasOwnProperty.call(params, field));
      if (forbidden !== undefined) {
        throw new TypeError(`experimental live/open does not accept ${forbidden}`);
      }
      if (
        Object.prototype.hasOwnProperty.call(params, "model") ||
        Object.prototype.hasOwnProperty.call(params, "provider")
      ) {
        throw new TypeError(
          "executionIdentity conflicts with legacy top-level model/provider",
        );
      }
      const capabilities = await this.capabilities();
      advertisedFeatureCapabilities = capabilities.featureCapabilities;
      if (!supportsLiveExecutionIdentityV1(capabilities)) {
        throw new CapabilityUnavailableError(
          `capability ${LIVE_EXECUTION_IDENTITY_V1} is not available`,
          "",
          "meta/live/open",
          { capability: LIVE_EXECUTION_IDENTITY_V1 },
        );
      }
      Object.assign(
        params,
        liveOpenExecutionIdentityParams(executionIdentity),
      );
    }
    const raw = asWireRecord(
      await this._runtime._rpc("meta/live/open", params),
    );
    if (executionIdentity !== undefined) {
      const pending = parsePendingLiveChannelHandle(raw);
      if (pending.targetIdentity !== identity) {
        throw new TypeError(
          "strict meta/live/open returned a different target identity",
        );
      }
      if (!supportsLiveExecutionMode(
        { featureCapabilities: advertisedFeatureCapabilities },
        pending.executionMode,
      )) {
        throw new CapabilityUnavailableError(
          "resolved live execution mode is not advertised",
          "",
          "meta/live/open",
          { execution_mode: pending.executionMode },
        );
      }
      return pending;
    }
    return parseLiveChannelHandle({
      ...raw,
      target_identity: raw.target_identity ?? identity,
    });
  }

  async livePlaybackOwnerRegister(
    pending: PendingLiveChannelHandle,
  ): Promise<LivePlaybackOwnerReadiness> {
    const readiness = parseLivePlaybackOwnerReadiness(
      await this._runtime._rpc("meta/live/playback_owner/register", {
        identity: pending.targetIdentity,
        channel_id: pending.channelId,
        pending_receipt: pending.pendingReceipt,
      }),
    );
    if (readiness.channelId !== pending.channelId) {
      throw new TypeError("playback owner readiness channel mismatch");
    }
    return readiness;
  }

  async livePlaybackOwnerRevoke(
    pending: PendingLiveChannelHandle,
    readiness: LivePlaybackOwnerReadiness,
    active?: ActiveLiveChannelHandle,
  ): Promise<ExperimentalLiveChannelStatus> {
    if (readiness.channelId !== pending.channelId) {
      throw new TypeError("playback owner readiness channel mismatch");
    }
    const params: Record<string, unknown> = {
      identity: pending.targetIdentity,
      channel_id: pending.channelId,
      pending_receipt: pending.pendingReceipt,
      readiness_receipt: readiness.readinessReceipt,
    };
    if (active !== undefined) {
      activeLiveChannelHandleToWire(active);
      if (
        active.channelId !== pending.channelId ||
        active.targetIdentity !== pending.targetIdentity ||
        active.executionMode !== pending.executionMode
      ) {
        throw new TypeError("active playback owner does not match pending custody");
      }
      params.activation_receipt = active.activationReceipt;
    }
    const status = parseExperimentalLiveChannelStatus(
      await this._runtime._rpc("meta/live/playback_owner/revoke", params),
    );
    if (status.phase !== "revoked") {
      throw new TypeError("playback owner revoke did not return revoked custody");
    }
    return status;
  }

  async liveExperimentalStatus(
    handle: PendingLiveChannelHandle | ActiveLiveChannelHandle,
  ): Promise<ExperimentalLiveChannelStatus> {
    const params: Record<string, unknown> = {
      identity: handle.targetIdentity,
      channel_id: handle.channelId,
    };
    if ("pendingReceipt" in handle) {
      params.pending_receipt = handle.pendingReceipt;
    } else {
      params.activation_receipt = handle.activationReceipt;
    }
    const status = parseExperimentalLiveChannelStatus(
      await this._runtime._rpc("meta/live/status", params),
    );
    if (
      status.phase === "active" &&
      (status.handle.channelId !== handle.channelId ||
        status.handle.targetIdentity !== handle.targetIdentity ||
        status.handle.executionMode !== handle.executionMode)
    ) {
      throw new TypeError("active live handle does not match pending custody");
    }
    return status;
  }

  /** Connect over WebRTC. An explicit transport must be "webrtc". */
  async liveConnect(
    identity: string,
    executionIdentity: LiveExecutionIdentityV1,
    playbackOwner: LivePlaybackOwner,
    options?: Record<string, unknown> & {
      readonly activationPollIntervalMs?: number;
      readonly activationAttempts?: number;
    },
  ): Promise<ActiveLiveChannelConnection> {
    if (executionIdentity === undefined || executionIdentity === null) {
      throw new TypeError("liveConnect requires an executionIdentity");
    }
    const activationPollIntervalMs = options?.activationPollIntervalMs ?? 50;
    const activationAttempts = options?.activationAttempts ?? 200;
    if (!Number.isFinite(activationPollIntervalMs) || activationPollIntervalMs < 0) {
      throw new TypeError("activationPollIntervalMs must be non-negative");
    }
    if (!Number.isSafeInteger(activationAttempts) || activationAttempts <= 0) {
      throw new TypeError("activationAttempts must be a positive integer");
    }
    const openOptions: Record<string, unknown> = { ...(options ?? {}) };
    delete openOptions.activationPollIntervalMs;
    delete openOptions.activationAttempts;
    let pending: PendingLiveChannelHandle | undefined;
    try {
      const opened = await this.liveOpenTyped(
        identity,
        executionIdentity,
        openOptions,
      );
      if (!("pendingReceipt" in opened)) {
        throw new TypeError("experimental live/open did not return a pending handle");
      }
      pending = opened;
      if (pending.transport.transport !== "webrtc") {
        throw new TypeError("experimental live/open did not return a WebRTC bootstrap");
      }
      const offerSdp = await playbackOwner.prepare(pending);
      if (typeof offerSdp !== "string" || offerSdp.trim().length === 0) {
        throw new TypeError("playback owner returned an invalid SDP offer");
      }
      const readiness = await this.livePlaybackOwnerRegister(pending);
      const answerSdp = await this.liveWebrtcAnswerPending(
        pending,
        readiness,
        offerSdp,
      );
      await playbackOwner.acceptAnswer(answerSdp);
      for (let attempt = 0; attempt < activationAttempts; attempt += 1) {
        const status = await this.liveExperimentalStatus(pending);
        if (status.phase === "active") {
          await playbackOwner.activate(status.handle);
          const active = status.handle;
          const ownerPending = pending;
          let revocation: Promise<ExperimentalLiveChannelStatus> | undefined;
          const ownerLost = (): Promise<ExperimentalLiveChannelStatus> => {
            revocation ??= (async () => {
              const revoked = await this.livePlaybackOwnerRevoke(
                ownerPending,
                readiness,
                active,
              );
              try {
                await playbackOwner.abort();
              } catch {
                // Machine revocation has already removed active authority.
              }
              return revoked;
            })();
            return revocation;
          };
          const connection: ActiveLiveChannelConnection = {
            ...active,
            pendingReceipt: ownerPending.pendingReceipt,
            readinessReceipt: readiness.readinessReceipt,
            ownerLost,
            dispose: ownerLost,
          };
          if (playbackOwner.waitForLoss !== undefined) {
            void playbackOwner.waitForLoss().then(ownerLost, ownerLost).catch(() => {
              // The explicit connection lifecycle remains available for retry.
            });
          }
          return connection;
        }
        if (status.phase === "revoked" || status.phase === "closed") {
          throw new Error(
            `experimental live channel ${status.phase} before activation`,
          );
        }
        if (activationPollIntervalMs > 0) {
          await new Promise<void>((resolve) =>
            setTimeout(resolve, activationPollIntervalMs),
          );
        }
      }
      throw new Error("experimental live channel did not activate");
    } catch (error) {
      try {
        await playbackOwner.abort();
      } finally {
        if (pending !== undefined) {
          try {
            await this.liveClose(pending);
          } catch {
            // Preserve the activation error.
          }
        }
      }
      throw error;
    }
  }

  /** Complete the one-use WebRTC signaling bootstrap for a live channel. */
  async liveWebrtcAnswer(
    channelId: string,
    token: string,
    offerSdp: string,
  ): Promise<string> {
    const raw = asWireRecord(
      await this._runtime._rpc("live/webrtc/answer", {
        channel_id: channelId,
        token,
        offer_sdp: offerSdp,
      }),
    );
    if (typeof raw.answer_sdp !== "string") {
      throw new TypeError("live/webrtc/answer returned an invalid answer");
    }
    return raw.answer_sdp;
  }

  async liveWebrtcAnswerPending(
    pending: PendingLiveChannelHandle,
    readiness: LivePlaybackOwnerReadiness,
    offerSdp: string,
  ): Promise<string> {
    if (readiness.channelId !== pending.channelId) {
      throw new TypeError("playback owner readiness channel mismatch");
    }
    if (pending.transport.transport !== "webrtc") {
      throw new TypeError("pending handle is not a WebRTC bootstrap");
    }
    const raw = asWireRecord(
      await this._runtime._rpc("live/webrtc/answer", {
        identity: pending.targetIdentity,
        channel_id: pending.channelId,
        pending_receipt: pending.pendingReceipt,
        readiness_receipt: readiness.readinessReceipt,
        token: pending.transport.token,
        offer_sdp: offerSdp,
      }),
    );
    if (typeof raw.answer_sdp !== "string") {
      throw new TypeError("live/webrtc/answer returned an invalid answer");
    }
    return raw.answer_sdp;
  }

  /** Read retryably pending signaling without auto-renegotiating. */
  async liveReplacementRequired(
    active: ActiveLiveChannelHandle,
  ): Promise<LiveReplacementRequired> {
    activeLiveChannelHandleToWire(active);
    return parseLiveReplacementRequired(
      await this._runtime._rpc("meta/live/replacement_required", {
        identity: active.targetIdentity,
        channel_id: active.channelId,
        activation_receipt: active.activationReceipt,
      }),
    );
  }

  /**
   * Stream opaque assistant outputs with bounded, loss-intolerant delivery.
   * Closing the iterator closes the exact live channel.
   */
  async *liveOutputs(
    active: ActiveLiveChannelHandle,
    options?: { readonly capacity?: number },
  ): AsyncGenerator<LiveAssistantOutputAddress, void, void> {
    activeLiveChannelHandleToWire(active);
    const capacity = options?.capacity ?? 16;
    if (!Number.isSafeInteger(capacity) || capacity <= 0) {
      throw new TypeError("live output queue capacity must be a positive integer");
    }
    const items: LiveAssistantOutputAddress[] = [];
    const waiters: Array<(output: LiveAssistantOutputAddress) => void> = [];
    const unregister = this._runtime._registerLiveOutputConsumer(
      active.channelId,
      (output) => {
        const waiter = waiters.shift();
        if (waiter !== undefined) {
          waiter(output);
          return;
        }
        if (items.length >= capacity) {
          throw new Error(`live output consumer queue is full for ${active.channelId}`);
        }
        items.push(output);
      },
    );
    try {
      while (true) {
        const output = items.shift() ?? await new Promise<LiveAssistantOutputAddress>(
          (resolve) => waiters.push(resolve),
        );
        yield output;
      }
    } finally {
      unregister();
      await this.liveClose(active);
    }
  }

  /** Report measured playback completion for an exact opaque output. */
  async livePlaybackComplete(
    active: ActiveLiveChannelHandle,
    output: LiveAssistantOutputAddress,
  ): Promise<LivePlaybackCompleteResult> {
    activeLiveChannelHandleToWire(active);
    if (output.channelId !== active.channelId) {
      throw new TypeError("assistant output does not belong to active channel");
    }
    return parseLivePlaybackCompleteResult(
      await this._runtime._rpc("meta/live/playback_complete", {
        identity: active.targetIdentity,
        channel_id: active.channelId,
        activation_receipt: active.activationReceipt,
        output_id: output.outputId,
      }),
    );
  }

  async liveStatus(
    identity: string,
    options?: Record<string, unknown>,
  ): Promise<Record<string, unknown>> {
    const raw = await this._runtime._rpc("meta/live/status", {
      identity,
      ...(options ?? {}),
    });
    return asWireRecord(raw);
  }

  async liveClose(
    handle: string | PendingLiveChannelHandle | ActiveLiveChannelHandle,
    options?: Record<string, unknown>,
  ): Promise<Record<string, unknown>> {
    const params: Record<string, unknown> = {
      channel_id: typeof handle === "string" ? handle : handle.channelId,
      ...(options ?? {}),
    };
    if (typeof handle !== "string") {
      params.identity = handle.targetIdentity;
      if ("pendingReceipt" in handle) {
        params.pending_receipt = handle.pendingReceipt;
      } else {
        params.activation_receipt = handle.activationReceipt;
      }
    }
    const raw = await this._runtime._rpc("meta/live/close", params);
    return asWireRecord(raw);
  }

  /**
   * Send a still image into the member's open live channel (meerkat
   * 0.7.27+). `idempotencyKey` must be caller-stable within the session —
   * retries with the same key are exact-retry deduplicated.
   */
  async liveSendInputImage(
    identity: string,
    idempotencyKey: string,
    mime: string,
    dataBase64: string,
    options?: Record<string, unknown>,
  ): Promise<Record<string, unknown>> {
    const raw = await this._runtime._rpc("meta/live/send_input", {
      identity,
      chunk: {
        kind: "image",
        idempotency_key: idempotencyKey,
        mime,
        data: dataBase64,
      },
      ...(options ?? {}),
    });
    return asWireRecord(raw);
  }

  /**
   * Push refreshed mutable config (instructions/tools/audio) into an open
   * live channel without rebuilding the transport. Model/provider swaps
   * require close + reopen.
   */
  async liveRefresh(
    identity: string,
    options?: Record<string, unknown>,
  ): Promise<Record<string, unknown>> {
    const raw = await this._runtime._rpc("meta/live/refresh", {
      identity,
      ...(options ?? {}),
    });
    return asWireRecord(raw);
  }

  /** Truncate an exact opaque output at measured playback progress. */
  async liveTruncate(
    active: ActiveLiveChannelHandle,
    output: LiveAssistantOutputAddress,
    audioPlayedMs: number,
    options?: Record<string, unknown>,
  ): Promise<Record<string, unknown>> {
    activeLiveChannelHandleToWire(active);
    if (output.channelId !== active.channelId) {
      throw new TypeError("assistant output does not belong to active channel");
    }
    const raw = await this._runtime._rpc("meta/live/truncate", {
      identity: active.targetIdentity,
      channel_id: active.channelId,
      activation_receipt: active.activationReceipt,
      output_id: output.outputId,
      audio_played_ms: audioPlayedMs,
      ...(options ?? {}),
    });
    return asWireRecord(raw);
  }

  async liveRefreshActive(
    active: ActiveLiveChannelHandle,
    options?: Record<string, unknown>,
  ): Promise<Record<string, unknown>> {
    activeLiveChannelHandleToWire(active);
    return asWireRecord(
      await this._runtime._rpc("meta/live/refresh", {
        identity: active.targetIdentity,
        channel_id: active.channelId,
        activation_receipt: active.activationReceipt,
        ...(options ?? {}),
      }),
    );
  }

  async liveSendInputImageActive(
    active: ActiveLiveChannelHandle,
    idempotencyKey: string,
    mime: string,
    dataBase64: string,
  ): Promise<Record<string, unknown>> {
    activeLiveChannelHandleToWire(active);
    return asWireRecord(
      await this._runtime._rpc("meta/live/send_input", {
        identity: active.targetIdentity,
        channel_id: active.channelId,
        activation_receipt: active.activationReceipt,
        chunk: {
          kind: "image",
          idempotency_key: idempotencyKey,
          mime,
          data: dataBase64,
        },
      }),
    );
  }

  async liveCommitInputActive(
    active: ActiveLiveChannelHandle,
    options?: Record<string, unknown>,
  ): Promise<Record<string, unknown>> {
    activeLiveChannelHandleToWire(active);
    return asWireRecord(
      await this._runtime._rpc("meta/live/commit_input", {
        identity: active.targetIdentity,
        channel_id: active.channelId,
        activation_receipt: active.activationReceipt,
        ...(options ?? {}),
      }),
    );
  }

  async liveInterruptActive(
    active: ActiveLiveChannelHandle,
  ): Promise<Record<string, unknown>> {
    activeLiveChannelHandleToWire(active);
    return asWireRecord(
      await this._runtime._rpc("meta/live/interrupt", {
        identity: active.targetIdentity,
        channel_id: active.channelId,
        activation_receipt: active.activationReceipt,
      }),
    );
  }

  // -- Topology -----------------------------------------------------------

  async rediscover(): Promise<RediscoverReport | null> {
    const raw = await this._runtime._rpc("meta/rediscover");
    if (
      typeof raw === "object" &&
      raw !== null &&
      "status" in (raw as Record<string, unknown>)
    ) {
      return null;
    }
    return parseRediscoverReport(raw);
  }

  async reconcileEdges(): Promise<ReconcileEdgesReport> {
    return parseReconcileEdgesReport(
      await this._runtime._rpc("meta/reconcile_edges"),
    );
  }

  // -- Cross-mob ----------------------------------------------------------

  async listExternalMobs(): Promise<CrossMobContactEntry[]> {
    const raw = await this._runtime._rpc("meta/cross_mob/directory");
    const mobs =
      typeof raw === "object" && raw !== null
        ? Array.isArray((raw as Record<string, unknown>).mobs)
          ? ((raw as Record<string, unknown>).mobs as unknown[])
          : []
        : [];
    return mobs.map(parseCrossMobContactEntry);
  }

  async peerInfo(memberId: string): Promise<Record<string, string>> {
    const raw = await this._runtime._rpc("meta/cross_mob/peer_info", {
      member_id: memberId,
    });
    const out: Record<string, string> = {};
    if (typeof raw === "object" && raw !== null) {
      for (const [k, v] of Object.entries(raw as Record<string, unknown>)) {
        out[k] = String(v);
      }
    }
    return out;
  }

  async peerPubkey(): Promise<string> {
    const raw = await this._runtime._rpc("meta/peer_pubkey");
    return typeof raw === "object" && raw !== null
      ? String((raw as Record<string, unknown>).pubkey_b64 ?? "")
      : "";
  }

  async wireLocal(
    localMemberId: string,
    remoteCommsName: string,
    remotePeerId: string,
    remoteAddress: string,
    options?: {
      remotePubkeyB64?: string;
      /**
       * The wake contact the peer's gateway gave beside the member's
       * endpoint (`peerInfo`'s `wake_contact_*` values), passed on as it
       * was given.
       */
      remoteWakeContact?: {
        name: string;
        peerId: string;
        address: string;
        pubkeyB64: string;
      };
    },
  ): Promise<void> {
    const params: Record<string, unknown> = {
      local_member_id: localMemberId,
      remote_comms_name: remoteCommsName,
      remote_peer_id: remotePeerId,
      remote_address: remoteAddress,
    };
    if (options?.remotePubkeyB64) {
      params.remote_pubkey_b64 = options.remotePubkeyB64;
    }
    if (options?.remoteWakeContact) {
      params.remote_wake_contact_name = options.remoteWakeContact.name;
      params.remote_wake_contact_peer_id = options.remoteWakeContact.peerId;
      params.remote_wake_contact_address = options.remoteWakeContact.address;
      params.remote_wake_contact_pubkey_b64 =
        options.remoteWakeContact.pubkeyB64;
    }
    await this._runtime._rpc("meta/cross_mob/wire_local", params);
  }

  async unwireLocal(
    localMemberId: string,
    remoteCommsName: string,
    remotePeerId: string,
    remoteAddress: string,
    options?: { remotePubkeyB64?: string },
  ): Promise<void> {
    const params: Record<string, unknown> = {
      local_member_id: localMemberId,
      remote_comms_name: remoteCommsName,
      remote_peer_id: remotePeerId,
      remote_address: remoteAddress,
    };
    if (options?.remotePubkeyB64) {
      params.remote_pubkey_b64 = options.remotePubkeyB64;
    }
    await this._runtime._rpc("meta/cross_mob/unwire_local", params);
  }

  /**
   * Wire a local member to a member on another mob handle, both ways, so the
   * two can send each other ordinary peer messages.
   *
   * Two gateways (two processes, the usual case: every runtime starts its own
   * gateway): give the members of BOTH gateways a socket endpoint
   * (`memberCommsTcp()` on each builder). `peerInfo` then reports each
   * member's `dialable_address` and `pubkey_b64`, and each side is wired to
   * the other by that address and key (the member's own key, never the
   * gateway key of `peerPubkey`).
   *
   * When either answer has no `dialable_address`, each side is wired by the
   * in-process address with no key. That works when one process hosts both
   * mobs; otherwise the first `wireLocal` is refused in plain words and
   * nothing is wired.
   *
   * When the second `wireLocal` is refused, the first side is undone with
   * `unwireLocal` and the refusal is thrown. A side that was already wired to
   * that peer before the call is left as it was.
   *
   * Calling it again: for a pair that is already wired with the same
   * endpoints the call succeeds and changes nothing. A wire is never
   * replaced: when a side is already wired to that peer name with another
   * endpoint (another address, or another key after a respawn), its
   * `wireLocal` is refused in plain words and nothing changes. Call
   * `unwireLocal` on both sides first, each with the other member's current
   * `peerInfo`, then wire again.
   *
   * A member of a stopped mob still accepts a message through a wire; it is
   * handed the message when its mob resumes.
   *
   * What a wire survives: between two gateways, a wire survives a gateway
   * restart on persistent state only when each wired member's
   * `dialable_address` is the same after the restart. A member whose address
   * changed is restored `broken`, and its wires are dead. To recover:
   * `respawnMember` the broken member (it comes back active with its new
   * address, and on a fresh conversation: a respawn starts the member on a
   * new session); `unwireLocal` on the other gateway, with the respawned
   * member's current `peerInfo`; `unwireLocal` on the restarted gateway,
   * with the other member's current `peerInfo`; then `wireCrossMob` again.
   */
  async wireCrossMob(
    localMemberId: string,
    remoteMemberId: string,
    remoteHandle: MobHandle,
  ): Promise<void> {
    const localInfo = await this.peerInfo(localMemberId);
    const remoteInfo = await remoteHandle.peerInfo(remoteMemberId);
    const bySocket = [localInfo, remoteInfo].every(
      (info) => Boolean(info.dialable_address) && Boolean(info.pubkey_b64),
    );
    // The wake contact a gateway gives with a socket member's endpoint:
    // four values, present together or not at all (an older gateway gives
    // none, and none is passed on).
    const wakeContactOf = (info: Record<string, string>) =>
      info.wake_contact_name &&
      info.wake_contact_peer_id &&
      info.wake_contact_address &&
      info.wake_contact_pubkey_b64
        ? {
            name: info.wake_contact_name,
            peerId: info.wake_contact_peer_id,
            address: info.wake_contact_address,
            pubkeyB64: info.wake_contact_pubkey_b64,
          }
        : undefined;
    const describe = (
      info: Record<string, string>,
    ): [
      string,
      string,
      string,
      (
        | {
            remotePubkeyB64?: string;
            remoteWakeContact?: {
              name: string;
              peerId: string;
              address: string;
              pubkeyB64: string;
            };
          }
        | undefined
      ),
    ] =>
      bySocket
        ? [
            info.comms_name,
            info.peer_id,
            info.dialable_address,
            {
              remotePubkeyB64: info.pubkey_b64,
              remoteWakeContact: wakeContactOf(info),
            },
          ]
        : [info.comms_name, info.peer_id, info.address, undefined];
    const remotePeer = describe(remoteInfo);
    const localPeer = describe(localInfo);
    // A side that is wired to this peer already is not this call's to undo:
    // a refused second side must leave it as it was.
    const wiredBefore = (await this.getMember(localMemberId)).wiredTo.includes(
      remotePeer[0],
    );
    await this.wireLocal(localMemberId, ...remotePeer);
    try {
      await remoteHandle.wireLocal(remoteMemberId, ...localPeer);
    } catch (err) {
      if (wiredBefore) {
        throw err;
      }
      try {
        await this.unwireLocal(localMemberId, ...remotePeer);
      } catch {
        // Best-effort rollback; preserve the original remote error.
      }
      throw err;
    }
  }

  async sendCrossMob(
    remoteMemberId: string,
    remoteHandle: MobHandle,
    message: string | DispatchContentBlock[],
  ): Promise<SendMessageResult> {
    return remoteHandle.send(remoteMemberId, message);
  }

  // -- Helper members -----------------------------------------------------

  async spawnHelper(
    agentIdentity: string,
    task: string,
    resultLabel: string,
    maxTextBytes: number,
    options?: {
      role?: string;
      runtimeMode?: string;
      backend?: string;
    },
  ): Promise<HelperResult> {
    const helperOptions: Record<string, unknown> = {};
    if (options?.role) helperOptions.role = options.role;
    if (options?.runtimeMode) helperOptions.runtime_mode = options.runtimeMode;
    if (options?.backend) helperOptions.backend = options.backend;
    const params: Record<string, unknown> = {
      agent_identity: agentIdentity,
      task,
      result_label: resultLabel,
      max_text_bytes: maxTextBytes,
    };
    if (Object.keys(helperOptions).length > 0) params.options = helperOptions;
    return parseHelperResult(
      await this._runtime._rpc("meta/spawn_helper", params),
    );
  }

  async forkHelper(
    sourceMemberId: string,
    agentIdentity: string,
    task: string,
    resultLabel: string,
    maxTextBytes: number,
    options?: {
      forkContext?: Record<string, unknown>;
      role?: string;
      runtimeMode?: string;
      backend?: string;
    },
  ): Promise<HelperResult> {
    const helperOptions: Record<string, unknown> = {};
    if (options?.role) helperOptions.role = options.role;
    if (options?.runtimeMode) helperOptions.runtime_mode = options.runtimeMode;
    if (options?.backend) helperOptions.backend = options.backend;
    const params: Record<string, unknown> = {
      source_member_id: sourceMemberId,
      agent_identity: agentIdentity,
      task,
      result_label: resultLabel,
      max_text_bytes: maxTextBytes,
    };
    if (options?.forkContext) params.fork_context = options.forkContext;
    if (Object.keys(helperOptions).length > 0) params.options = helperOptions;
    return parseHelperResult(
      await this._runtime._rpc("meta/fork_helper", params),
    );
  }

  async attachSession(
    role: string,
    agentIdentity: string,
    sessionId: string,
  ): Promise<RichMemberSnapshot> {
    return parseRichMemberSnapshot(
      await this._runtime._rpc("meta/attach_existing_session", {
        role,
        agent_identity: agentIdentity,
        session_id: sessionId,
      }),
    );
  }

  // -- Mob/run labels — meta-side sidecar metadata ----------------------

  /**
   * Replace the label set associated with this mob.
   *
   * Meta owns these labels — they are separate from meerkat-mob's
   * member-level labels. Replacement is wholesale; pass `{}` to clear.
   */
  async setMobLabels(labels: Record<string, string>): Promise<void> {
    await this._runtime._rpc("meta/mob_labels/set", { labels });
  }

  /** Return the label set associated with this mob (or `{}`). */
  async getMobLabels(): Promise<Record<string, string>> {
    const raw = await this._runtime._rpc("meta/mob_labels/get");
    if (typeof raw !== "object" || raw === null) return {};
    const labels = (raw as Record<string, unknown>).labels;
    if (typeof labels !== "object" || labels === null) return {};
    const out: Record<string, string> = {};
    for (const [k, v] of Object.entries(labels as Record<string, unknown>)) {
      out[k] = String(v);
    }
    return out;
  }

  /** Remove the label set associated with this mob. */
  async deleteMobLabels(): Promise<void> {
    await this._runtime._rpc("meta/mob_labels/delete");
  }

  /**
   * Replace the label set associated with `runId` under this mob.
   * Replacement is wholesale (see {@link setMobLabels}).
   */
  async setRunLabels(
    runId: string,
    labels: Record<string, string>,
  ): Promise<void> {
    await this._runtime._rpc("meta/run_labels/set", {
      run_id: runId,
      labels,
    });
  }

  /** Return the label set for `runId` (or `{}`). */
  async getRunLabels(runId: string): Promise<Record<string, string>> {
    const raw = await this._runtime._rpc("meta/run_labels/get", {
      run_id: runId,
    });
    if (typeof raw !== "object" || raw === null) return {};
    const labels = (raw as Record<string, unknown>).labels;
    if (typeof labels !== "object" || labels === null) return {};
    const out: Record<string, string> = {};
    for (const [k, v] of Object.entries(labels as Record<string, unknown>)) {
      out[k] = String(v);
    }
    return out;
  }

  /** Remove the label set for `runId`. */
  async deleteRunLabels(runId: string): Promise<void> {
    await this._runtime._rpc("meta/run_labels/delete", { run_id: runId });
  }

  // -- Member hosts: bind, list and revoke on the running mob ------------

  /**
   * How long the transport waits for the answer of a bind or a revoke: its
   * own request timeout, and never less than `floorMs`, the time the gateway
   * may wait for the member host and a margin.
   */
  private _hostAnswerTransportTimeoutMs(floorMs: number): number {
    const configured = this._runtime._transportRequestTimeoutMs();
    return configured !== undefined && configured > floorMs ? configured : floorMs;
  }

  /**
   * List the member hosts this mob tracks (`meta/mob_hosts/list`).
   *
   * One {@link MobHostStatus} for each host a bind was started for: a bound
   * host with its endpoint, authority epoch and declared capabilities, and a
   * host whose bind is open, was refused or is unfinished
   * (`bindPhase === "requested"`) with none of them. The read asks no host
   * anything, changes nothing, and is served by a candidate launch. A mob no
   * host was bound to answers an empty list.
   */
  async hosts(): Promise<MobHostStatus[]> {
    return parseMobHosts(await this._runtime._rpc("meta/mob_hosts/list", {}));
  }

  /**
   * Bind a member host to this running mob (`meta/mob_hosts/bind`).
   *
   * `descriptor` is the binding descriptor the member host wrote when it
   * started (`rkat mob host --descriptor-out`), as the object its JSON
   * holds: `kind` (`"host"`), `address`, `identity`, `bootstrap_token` and,
   * for a host that serves live channels, `live_endpoint`. The mob and its
   * members are left as they are: nothing is stopped, recreated or built
   * again. The answer's `hostId` is the `placement` of an agent to be placed
   * on the host, and what {@link revokeHost} takes.
   *
   * The descriptor holds the host's one-time bootstrap token. It is sent
   * once, in this request, and nothing of it is kept: no property, no cache,
   * no log line. Read it from the host's file when you call this and do not
   * store it elsewhere.
   *
   * The call reaches what the gateway's own connection may do and no more.
   * What the mob answers is thrown as the `RpcError` the gateway answered,
   * with the mob's code, data and message. A candidate launch refuses every
   * bind (`-32047`, `kind` `candidate_launch`).
   *
   * A refusal binds nothing, and the mob keeps running. `-32026` with `data`
   * `{host: hostId}`: the bind made no connection to the descriptor's
   * address and nothing was sent. `-32602` with no data: the host rejected
   * it (a token that is not the host's or that an earlier bind used, or a
   * host another mob of the same id holds). `-32028`: the host has since
   * ended the binding the mob's entry was made against. After each the host
   * is listed as `requested`, and {@link revokeHost} clears it. The host
   * writes a new descriptor once a bind has used its token, so read the file
   * again for a bind after a revoke. Binding a host that is already bound to
   * this mob answers the same binding.
   *
   * An outcome that is not known is not a refusal: when the host's address
   * took the bind and no usable answer came, this throws
   * `MobHostOutcomeUncertainError`, the mob's actor has stopped, and the
   * gateway has to be started again before the mob takes any work. A bind of
   * the same host at the same address then settles it.
   *
   * The gateway waits for the member host before it answers, so the
   * transport waits at least 90 seconds for this answer. A caller whose wait
   * ends first reads {@link hosts} to learn what the mob holds.
   */
  async bindHost(descriptor: Readonly<Record<string, unknown>>): Promise<MobBindHostResult> {
    if (typeof descriptor !== "object" || descriptor === null || Array.isArray(descriptor)) {
      // Nothing of the argument is quoted: a caller may have passed the
      // descriptor's text, which holds the token.
      throw new TypeError(
        "descriptor must be the object of a member host's binding descriptor " +
          "(parse the file's JSON first)",
      );
    }
    return parseMobBindHostResult(
      await this._runtime._rpc(
        "meta/mob_hosts/bind",
        { descriptor: { ...descriptor } },
        {
          transportTimeoutMs: this._hostAnswerTransportTimeoutMs(
            MOB_HOST_BIND_TRANSPORT_FLOOR_MS,
          ),
        },
      ),
    );
  }

  /**
   * Revoke a member host of this running mob (`meta/mob_hosts/revoke`).
   *
   * `hostId` is the host's id, as {@link bindHost} and {@link hosts} answer
   * it. A bound host is told first and ends the members the mob placed on
   * it; the answer names them (`releasedMembers`). Their placement stays
   * recorded: the mob does not move them to another host. A host that is
   * only `requested` is cleared without a word to any host. The mob's other
   * members are left as they are.
   *
   * A candidate launch refuses every revoke (`-32047`, `kind`
   * `candidate_launch`), and what the mob answers is thrown as the `RpcError`
   * the gateway answered.
   *
   * A bound host that is down cannot be revoked: the mob ends a binding only
   * with the host's answer. The revoke is refused `-32026` with `data`
   * `{host: hostId}`, nothing was sent, the host stays `bound` and the mob
   * keeps running. The revoke is then owed: a bind of that host is refused
   * until it has gone through. Call this again once the host serves at its
   * address again. A gateway that is started again sends the owed revoke
   * itself, and tries again while nothing takes a connection at the host's
   * address: started while the host is down, it still lists the host as
   * bound, and the revoke is still owed.
   *
   * When the host's address took the revoke and no usable answer came, the
   * outcome is not known and this throws `MobHostOutcomeUncertainError`: the
   * mob's actor has stopped. The gateway that is started again sends the
   * revoke again itself, and the mob runs once the host answers it or
   * nothing listens at the host's address. While the host takes connections
   * and does not answer, the mob does not run.
   *
   * The gateway waits for a bound host to end its members before it answers,
   * so the transport waits at least 150 seconds for this answer. A caller
   * whose wait ends first reads {@link hosts} to learn whether the mob still
   * tracks the host.
   */
  async revokeHost(hostId: string): Promise<MobRevokeHostResult> {
    if (typeof hostId !== "string" || hostId === "") {
      throw new TypeError("hostId must be a non-empty string: a host's id");
    }
    return parseMobRevokeHostResult(
      await this._runtime._rpc(
        "meta/mob_hosts/revoke",
        { host_id: hostId },
        {
          transportTimeoutMs: this._hostAnswerTransportTimeoutMs(
            MOB_HOST_REVOKE_TRANSPORT_FLOOR_MS,
          ),
        },
      ),
    );
  }
}

// -- ToolCaller -----------------------------------------------------------

/**
 * Bound callable scoped to one MCP module.
 *
 * @example
 * ```ts
 * const gmail = handle.toolCaller("google-workspace");
 * const messages = await gmail.call("gmail_search", { query: "is:unread" });
 * ```
 */
export class ToolCaller {
  constructor(
    private readonly _mobHandle: MobHandle,
    private readonly _moduleId: string,
  ) {}

  async call(tool: string, args?: Record<string, unknown>): Promise<unknown> {
    const result = await this._mobHandle.callTool(this._moduleId, tool, args);
    return result.result;
  }
}

// -- SseBridge ------------------------------------------------------------

/**
 * `value` as the value of a URL query parameter, every reserved character
 * percent-encoded: `encodeURIComponent`, and the five characters it leaves
 * (`! * ' ( )`). Both SDKs write the same bytes for one id.
 */
function escapedQueryValue(value: string): string {
  return encodeURIComponent(value).replace(
    /[!*'()]/g,
    (reserved) => `%${reserved.charCodeAt(0).toString(16).toUpperCase()}`,
  );
}

/**
 * Bridge for streaming SSE from the Rust backend's HTTP server.
 */
export class SseBridge {
  /**
   * With `mobId` the two streams are the named mob's: their URLs carry
   * `?mob_id=`, after the gateway's `mob_addressing` capability was read.
   */
  constructor(
    private readonly _runtime: MetaRuntime,
    private readonly _mobId: string | null = null,
  ) {}

  private async _mobQuery(route: string): Promise<string> {
    if (this._mobId === null) return "";
    await this._runtime._requireFeature(MOB_ADDRESSING, route, WITHOUT_MOB_ADDRESSING);
    return `?mob_id=${escapedQueryValue(this._mobId)}`;
  }

  private _baseUrl(): string {
    const base = this._runtime.rustHttpBaseUrl;
    if (base === null) {
      throw new NotConnectedError(
        "SSE bridge requires rustHttpBaseUrl — set it via " +
          "runtime.setRustHttpBase('http://127.0.0.1:8081') or " +
          "ensure the Rust binary reports it during bootstrap",
      );
    }
    return base;
  }

  async *agentEvents(
    agentId: string,
  ): AsyncGenerator<SseEvent, void, undefined> {
    const url = `${this._baseUrl()}/agents/${agentId}/events`;
    yield* this._streamSse(url + (await this._mobQuery("GET /agents/{agent_id}/events")));
  }

  async *mobEvents(): AsyncGenerator<SseEvent, void, undefined> {
    const url = `${this._baseUrl()}/mob/events`;
    yield* this._streamSse(url + (await this._mobQuery("GET /mob/events")));
  }

  private async *_streamSse(
    url: string,
  ): AsyncGenerator<SseEvent, void, undefined> {
    // Pre-fix, breaking out of the consumer iterator left the
    // underlying http.ClientRequest open — sockets and Node refs
    // accumulated. Now: tie the request lifetime to the generator via
    // try/finally so consumer `break`/`throw`/`return` always destroys
    // the request.
    const { body, destroy } = await this._fetchSseStream(url);
    try {
      yield* parseSseStream(body);
    } finally {
      destroy();
    }
  }

  private _fetchSseStream(
    url: string,
  ): Promise<{ body: AsyncIterable<Uint8Array>; destroy: () => void }> {
    const parsed = new URL(url);
    const requester = parsed.protocol === "https:" ? httpsRequest : httpRequest;

    return new Promise((resolve, reject) => {
      const req = requester(
        url,
        { method: "GET", headers: { accept: "text/event-stream" } },
        (res) => {
          if (!res.statusCode || res.statusCode >= 400) {
            reject(
              new Error(
                `SSE request failed: ${res.statusCode} ${res.statusMessage}`,
              ),
            );
            res.resume();
            return;
          }

          // Convert Node readable stream to AsyncIterable<Uint8Array>
          const stream = (async function* () {
            for await (const chunk of res) {
              yield chunk instanceof Uint8Array
                ? chunk
                : new TextEncoder().encode(String(chunk));
            }
          })();

          resolve({
            body: stream,
            destroy: () => {
              req.destroy();
              res.destroy();
            },
          });
        },
      );

      req.on("error", reject);
      req.end();
    });
  }
}

/** One input that contributed to a stopped member run. */
export interface MemberRunStopContributor {
  input_id: string;
  completion:
    | "completed"
    | "completed_without_result"
    | "callback_pending"
    | "cancelled"
    | "abandoned"
    | "abandoned_with_error"
    | "completed_with_finalization_failure"
    | "runtime_terminated";
  terminal?: "completed" | "abandoned" | "superseded" | "coalesced" | "cancelled" | null;
}

/** meerkat's typed run-stop receipt, relayed verbatim by `meta/stop_member_run`. */
export type MemberRunStopReceipt =
  | { outcome: "stopped"; run_id: string; contributors: MemberRunStopContributor[] }
  | { outcome: "not_current"; run_id: string; current_run_id?: string | null }
  | { outcome: "not_stoppable"; run_id: string; state: MemberRuntimeState };

/** meerkat's public runtime state projection (`WireRuntimeState`). */
export type MemberRuntimeState =
  | "initializing"
  | "idle"
  | "attached"
  | "running"
  | "retired"
  | "stopped"
  | "destroyed";
