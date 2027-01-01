/**
 * Meerkat client — spawns rkat-rpc and communicates via JSON-RPC.
 *
 * @example
 * ```ts
 * import { MeerkatClient } from "@rkat/sdk";
 *
 * const client = new MeerkatClient();
 * await client.connect();
 *
 * const session = await client.createSession("Hello!");
 * console.log(session.text);
 *
 * const result = await session.turn("Tell me more");
 * console.log(result.text);
 *
 * for await (const event of session.stream("Explain in detail")) {
 *   if (event.type === "text_delta") {
 *     process.stdout.write(event.delta);
 *   }
 * }
 *
 * await session.archive();
 * await client.close();
 * ```
 */

import { spawn, type ChildProcess } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import {
  accessSync,
  chmodSync,
  closeSync,
  constants,
  createReadStream,
  existsSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readdirSync,
  renameSync,
  rmSync,
  statSync,
  unlinkSync,
  writeSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { createInterface, type Interface as ReadlineInterface } from "node:readline";
import { Buffer } from "node:buffer";
import {
  MeerkatError,
  CapabilityUnavailableError,
  meerkatErrorFromJsonRpcCode,
} from "./generated/errors.js";
import { BinaryIntegrityError } from "./binary-errors.js";
import {
  extractReleaseBinary,
  ReleaseArchiveError,
  ReleaseBinaryWriteError,
} from "./release-archive.js";
import { RKAT_RPC_DIGESTS, type RkatRpcDigests } from "./rkat-rpc-digests.js";
import { isCompatibleWith } from "./generated/version_compat.js";
import type {
  RpcMethodContracts,
  RpcMethodName,
} from "./generated/rpc_contracts.js";
import {
  CONTRACT_VERSION,
  type CallbackToolDefinition,
  type CreateSessionParams,
  type StartTurnParams,
  type AttentionBindingRequest,
  type CapabilitiesResponse,
  type ConfigPatchParams,
  type ConfigSetParams,
  type ConfigWriteResult,
  type CommsPeersResult,
  type CommsSendResult,
  type PeerDeliveryOutcome,
  type PeerIngressTerminalOutcomeKind,
  type InterruptResult,
  type MobStopMemberRunResult,
  type StopRunResult,
  type CompactSessionResult,
  type MobCompactMemberResult,
  type MobReportingMember,
  type MobRetireMemberResult,
  type MobReleaseMemberResult,
  type WireCompactionRequestOutcome,
  type RecallInputResult,
  type WireQueuedInputRecall,
  type WireRunStopReceipt,
  type JobsArtifactsParams,
  type JobsArtifactsResult,
  type JobsCancelParams,
  type JobsCancelResult,
  type JobsGetParams,
  type JobsGetResult,
  type MobMemberJobResult,
  type JobsHealthResult,
  type JobsListParams,
  type JobsListResult,
  type JobsProgressParams,
  type JobsProgressResult,
  type JobsResultParams,
  type JobsResultResult,
  type JobsRetryParams,
  type JobsRetryResult,
  type JobsSubscribeParams,
  type JobsSubscribeResult,
  type JobsUnsubscribeParams,
  type JobsUnsubscribeResult,
  type ServerCapabilities,
  type SkillEntry,
  type WorkEventsResult,
  type WorkItemsResult,
  type LiveChannelParams,
  type LiveCloseResult,
  type LiveBridgeEffectKind,
  type LiveBridgeEffectOutcome,
  type LiveCommitInputParams,
  type LiveOpenParams,
  type LiveOpenResult,
  type LivePlaybackCompleteParams,
  type LivePlaybackCompleteResult,
  type LiveRefreshResult,
  type LiveSendInputParams,
  type LiveMediaHealthParams,
  type LiveMediaHealthResult,
  type LiveStatusResult,
  type LiveTruncateParams,
  type LiveWebrtcAnswerParams,
  type LiveWebrtcAnswerResult,
  type MobFlowRunResult,
  type MobFlowStatusResult,
  type MobRunParams,
  type MobRunResult,
  type MobRunResultParams,
  type MobMemberParams,
  type MobMemberStatusResult,
  type MobMemberToolDeclarationResult,
  type MobApplyMemberToolDeclarationResult,
  type MobAdoptMemberIdentityDeclarationParams,
  type MobAdoptMemberIdentityDeclarationResult,
  type MobResolveIdentityConvergenceBlockResult,
  type MetaJobCancelAckParams,
  type MetaJobCheckpointParams,
  type MetaJobCompleteParams,
  type MetaJobFailParams,
  type MetaJobHeartbeatParams,
  type MetaJobMutationResult,
  type MetaJobProgressParams,
  type MobSpawnManyParams,
  type MobSpawnManyResult,
  type WireLiveAdapterObservation,
  type WireAuthBindingRef,
  type MobSpawnSpecParams,
  type MobTurnStartParams,
  type MonitorsStartParams,
  type MonitorsStartResult,
  type MobWireMembersBatchEdge as WireMobWireMembersBatchEdge,
  type MobRestoreRetryResult,
  type MobStandingResult,
  type MobRotateSupervisorResult,
  type MobClaimCallbackRouteResult,
  type MobConcludeObjectiveParams,
  type MobConcludeObjectiveResult,
  type McpAddParams,
  type McpLiveOpResponse,
  type McpReloadParams,
  type McpRemoveParams,
  type MobSpawnManyFailureCause,
  type MobSpawnManyResultEntry,
  type WireMobMemberStatus,
  type WireMemberProgressSnapshot,
  type WireIdentityConvergenceMode,
  type WireMemberToolDeclaration,
  type WireMemberLifecycleCapabilities,
  type WireNonPortableResourceKind,
  type WireMemberPreviewUnavailable,
  type WireMemberRegistrationHookCall,
  type WireMemberCustodyDeferralCause,
  type WireMemberCustodyRestore,
  type WireReachability,
  type ToolDispatchAdmissionSource,
  type ToolDispatchSettlementFailure,
  type ToolDispatchTerminalErrorKind,
  type ToolsRegisterParams,
  type ToolsRegisterResult,
  SkillListResponse,
} from "./generated/types.js";
import {
  parseLiveNotification,
  type LiveNotificationListener,
} from "./live_webrtc.js";
import {
  CONSENT_NOTICE_NOTIFICATION,
  parseConsentNotice,
  type ConsentNoticeListener,
} from "./consent.js";
import type {
  ApprovalDecideParams as RpcApprovalDecideParams,
  ApprovalGetParams as RpcApprovalGetParams,
  ApprovalListParams as RpcApprovalListParams,
  ApprovalListResult as RpcApprovalListResult,
  ApprovalRecord as RpcApprovalRecord,
  ApprovalRequestParams as RpcApprovalRequestParams,
  ArchiveSessionParams as RpcArchiveSessionParams,
  ArtifactDownloadParams as RpcArtifactDownloadParams,
  ArtifactDownloadResult as RpcArtifactDownloadResult,
  ArtifactIdParams as RpcArtifactIdParams,
  ArtifactListParams as RpcArtifactListParams,
  ArtifactListResult as RpcArtifactListResult,
  ArtifactRecord as RpcArtifactRecord,
  BindingIdParams as RpcBindingIdParams,
  BlobGetParams as RpcBlobGetParams,
  BlobPayload as RpcBlobPayload,
  CreateProfileParams as RpcCreateProfileParams,
  CreateScheduleRequest as RpcCreateScheduleRequest,
  DecisionGetParams as RpcDecisionGetParams,
  DecisionListParams as RpcDecisionListParams,
  DecisionListResult as RpcDecisionListResult,
  DecisionPresentationRequest as RpcDecisionPresentationRequest,
  DecisionPresentParams as RpcDecisionPresentParams,
  DecisionRenderingParams as RpcDecisionRenderingParams,
  DecisionRenderingResult as RpcDecisionRenderingResult,
  DecisionResult as RpcDecisionResult,
  DecisionWithdrawParams as RpcDecisionWithdrawParams,
  DeferredCreateResult as RpcDeferredCreateResult,
  DeviceCompleteParams as RpcDeviceCompleteParams,
  DeviceStartParams as RpcDeviceStartParams,
  EventsLatestCursorParams as RpcEventsLatestCursorParams,
  EventsLatestCursorResult as RpcEventsLatestCursorResult,
  EventsListSinceParams as RpcEventsListSinceParams,
  EventsListSinceResult as RpcEventsListSinceResult,
  EventsSnapshotParams as RpcEventsSnapshotParams,
  EventsSnapshotResult as RpcEventsSnapshotResult,
  ForkSessionAtParams as RpcForkSessionAtParams,
  ForkSessionReplaceParams as RpcForkSessionReplaceParams,
  GrantToolParams as RpcGrantToolParams,
  GrantToolResult as RpcGrantToolResult,
  HelpRequest as RpcHelpRequest,
  HelpResponse as RpcHelpResponse,
  InjectSystemContextParams as RpcInjectSystemContextParams,
  InjectSystemContextResult as RpcInjectSystemContextResult,
  InterruptParams as RpcInterruptParams,
  ListSessionTranscriptRevisionsParams as RpcListSessionTranscriptRevisionsParams,
  SessionInputStateParams as RpcSessionInputStateParams,
  SessionInputStateResult as RpcSessionInputStateResult,
  MobMemberInboxParams as RpcMobMemberInboxParams,
  MobMemberInboxResult,
  SessionNoActionRecordParams as RpcSessionNoActionRecordParams,
  ListSessionsParams as RpcListSessionsParams,
  ListSessionsResult as RpcListSessionsResult,
  ListToolGrantsParams as RpcListToolGrantsParams,
  ListToolGrantsResult as RpcListToolGrantsResult,
  LiveCommitInputResult as RpcLiveCommitInputResult,
  LiveInterruptResult as RpcLiveInterruptResult,
  LiveSendInputResult as RpcLiveSendInputResult,
  LiveTruncateResult as RpcLiveTruncateResult,
  LiveCloseResult as RpcLiveCloseResult,
  LiveOpenResult as RpcLiveOpenResult,
  LiveStatusResult as RpcLiveStatusResult,
  BridgeLiveControlOutcome as RpcBridgeLiveControlOutcome,
  BridgeLiveControlVerb as RpcBridgeLiveControlVerb,
  LoginCancelParams as RpcLoginCancelParams,
  LoginCompleteParams as RpcLoginCompleteParams,
  LoginStartParams as RpcLoginStartParams,
  MobBindHostParams as RpcMobBindHostParams,
  MobBindHostResult as RpcMobBindHostResult,
  MobGrantScopesParams as RpcMobGrantScopesParams,
  MobGrantScopesResult as RpcMobGrantScopesResult,
  MobGrantsResult as RpcMobGrantsResult,
  MobHardCancelParams as RpcMobHardCancelParams,
  MobHardCancelResult as RpcMobHardCancelResult,
  MobHostStatus as RpcMobHostStatus,
  MobHostsResult as RpcMobHostsResult,
  MobIdParams as RpcMobIdParams,
  MobMemberHistoryParams as RpcMobMemberHistoryParams,
  MobMemberHistoryResult as RpcMobMemberHistoryResult,
  MobMemberJobParams as RpcMobMemberJobParams,
  MobMemberLiveChannelParams as RpcMobMemberLiveChannelParams,
  MobMemberLiveControlParams as RpcMobMemberLiveControlParams,
  MobMemberLiveOpenParams as RpcMobMemberLiveOpenParams,
  MobMemberLiveStatusParams as RpcMobMemberLiveStatusParams,
  MobRevokeHostParams as RpcMobRevokeHostParams,
  MobRevokeHostResult as RpcMobRevokeHostResult,
  MobRevokeScopesParams as RpcMobRevokeScopesParams,
  MobRevokeScopesResult as RpcMobRevokeScopesResult,
  MobRouteInstallsResult as RpcMobRouteInstallsResult,
  WireHostBindingDescriptor as RpcWireHostBindingDescriptor,
  WireHostCapabilityFlags as RpcWireHostCapabilityFlags,
  WireRouteInstallObligation as RpcWireRouteInstallObligation,
  WireExternalRouteInstallObligation as RpcWireExternalRouteInstallObligation,
  ExportAtifParams as RpcExportAtifParams,
  ProvisionApiKeyParams as RpcProvisionApiKeyParams,
  ReadSessionHistoryParams as RpcReadSessionHistoryParams,
  ReadSessionParams as RpcReadSessionParams,
  ReadSessionTranscriptRevisionParams as RpcReadSessionTranscriptRevisionParams,
  RealmIdParams as RpcRealmIdParams,
  RequestToolGrantParams as RpcRequestToolGrantParams,
  RequestToolGrantResult as RpcRequestToolGrantResult,
  RestoreSessionTranscriptRevisionParams as RpcRestoreSessionTranscriptRevisionParams,
  RevokeToolGrantParams as RpcRevokeToolGrantParams,
  RevokeToolGrantResult as RpcRevokeToolGrantResult,
  RewriteSessionTranscriptParams as RpcRewriteSessionTranscriptParams,
  RuntimeHostCapabilities as RpcRuntimeHostCapabilities,
  RuntimeHostHealth as RpcRuntimeHostHealth,
  RuntimeHostInfo as RpcRuntimeHostInfo,
  Schedule as RpcSchedule,
  ScheduleToolCallParams as RpcScheduleToolCallParams,
  ScheduleToolsResult as RpcScheduleToolsResult,
  SessionExternalEventParams as RpcSessionExternalEventParams,
  SessionForkResult as RpcSessionForkResult,
  SessionPeerResponseTerminalParams as RpcSessionPeerResponseTerminalParams,
  SessionTranscriptRewriteResult as RpcSessionTranscriptRewriteResult,
  SystemPromptUpdateResult as RpcSystemPromptUpdateResult,
  ToolGrantAuditParams as RpcToolGrantAuditParams,
  ToolGrantAuditResult as RpcToolGrantAuditResult,
  UpdateSystemPromptParams as RpcUpdateSystemPromptParams,
  SetSessionInstructionParams as RpcSetSessionInstructionParams,
  RevokeSessionInstructionParams as RpcRevokeSessionInstructionParams,
  SessionInstructionStatusParams as RpcSessionInstructionStatusParams,
  SessionGuidanceStatusParams as RpcSessionGuidanceStatusParams,
  MobSetInstructionParams as RpcMobSetInstructionParams,
  MobRevokeInstructionParams as RpcMobRevokeInstructionParams,
  MobInstructionStatusParams as RpcMobInstructionStatusParams,
  WireDeviceCompleteResult as RpcWireDeviceCompleteResult,
  WireProvisionApiKeyResult as RpcWireProvisionApiKeyResult,
  WireRunResult as RpcWireRunResult,
  WireSessionTranscriptRevision as RpcWireSessionTranscriptRevision,
  WireSessionTranscriptRevisionList as RpcWireSessionTranscriptRevisionList,
  CommsPeersParams as RpcCommsPeersParams,
  CommsSendParams as RpcCommsSendParams,
  ListSchedulesParams as RpcListSchedulesParams,
  MobAppendSystemContextParams as RpcMobAppendSystemContextParams,
  MobAppendSystemContextResult as RpcMobAppendSystemContextResult,
  MobCancelAllWorkParams as RpcMobCancelAllWorkParams,
  MobCancelAllWorkResult as RpcMobCancelAllWorkResult,
  MobCancelWorkParams as RpcMobCancelWorkParams,
  MobCancelWorkResult as RpcMobCancelWorkResult,
  MobCreateParams as RpcMobCreateParams,
  MobCreateResult as RpcMobCreateResult,
  MobDestroyResult as RpcMobDestroyResult,
  MobEnsureMemberParams as RpcMobEnsureMemberParams,
  MobEnsureMemberResult as RpcMobEnsureMemberResult,
  MobEventsParams as RpcMobEventsParams,
  MobEventsResult as RpcMobEventsResult,
  MobFlowCancelParams as RpcMobFlowCancelParams,
  MobFlowCancelResult as RpcMobFlowCancelResult,
  MobFlowRunParams as RpcMobFlowRunParams,
  MobFlowStatusParams as RpcMobFlowStatusParams,
  MobFlowsResult as RpcMobFlowsResult,
  MobForceCancelResult as RpcMobForceCancelResult,
  MobForkHelperParams as RpcMobForkHelperParams,
  MobForkMemberParams as RpcMobForkMemberParams,
  MobForkMemberResult as RpcMobForkMemberResult,
  MobHelperResult as RpcMobHelperResult,
  MobIngressInteractionParams as RpcMobIngressInteractionParams,
  MobIngressInteractionResult as RpcMobIngressInteractionResult,
  MobLifecycleParams as RpcMobLifecycleParams,
  MobLifecycleResult as RpcMobLifecycleResult,
  MobListMembersMatchingParams as RpcMobListMembersMatchingParams,
  MobListMembersMatchingResult as RpcMobListMembersMatchingResult,
  MobListResult as RpcMobListResult,
  MobMemberSendParams as RpcMobMemberSendParams,
  MobMemberSendResult as RpcMobMemberSendResult,
  MobMembersResult as RpcMobMembersResult,
  MobProfileCreateParams as RpcMobProfileCreateParams,
  MobProfileDeleteParams as RpcMobProfileDeleteParams,
  MobProfileDeleteResult as RpcMobProfileDeleteResult,
  MobProfileListResult as RpcMobProfileListResult,
  MobProfileLookupResult as RpcMobProfileLookupResult,
  MobProfileNameParams as RpcMobProfileNameParams,
  MobProfileUpdateParams as RpcMobProfileUpdateParams,
  MobReconcileParams as RpcMobReconcileParams,
  MobReconcileResult as RpcMobReconcileResult,
  MobRespawnParams as RpcMobRespawnParams,
  MobRespawnResult as RpcMobRespawnResult,
  MobRetireResult as RpcMobRetireResult,
  MobSnapshotResult as RpcMobSnapshotResult,
  MobSpawnHelperParams as RpcMobSpawnHelperParams,
  MobSpawnParams as RpcMobSpawnParams,
  MobSpawnResult as RpcMobSpawnResult,
  MobStatusResult as RpcMobStatusResult,
  MobStreamCloseParams as RpcMobStreamCloseParams,
  MobStreamCloseResult as RpcMobStreamCloseResult,
  MobStreamCursor as RpcMobStreamCursor,
  MobStreamOpenParams as RpcMobStreamOpenParams,
  MobStreamOpenResult as RpcMobStreamOpenResult,
  MobSubmitWorkParams as RpcMobSubmitWorkParams,
  MobSubmitWorkResult as RpcMobSubmitWorkResult,
  MobUnwireParams as RpcMobUnwireParams,
  MobUnwireResult as RpcMobUnwireResult,
  MobWaitMembersResult as RpcMobWaitMembersResult,
  MobWaitParams as RpcMobWaitParams,
  MobWireMembersBatchParams as RpcMobWireMembersBatchParams,
  MobWireMembersBatchResult as RpcMobWireMembersBatchResult,
  MobWireParams as RpcMobWireParams,
  MobWireResult as RpcMobWireResult,
  ModelsCatalogResponse as RpcModelsCatalogResponse,
  RuntimeAcceptResult as RpcRuntimeAcceptResult,
  ScheduleIdParams as RpcScheduleIdParams,
  ScheduleListResult as RpcScheduleListResult,
  ScheduleOccurrencesParams as RpcScheduleOccurrencesParams,
  ScheduleOccurrencesResult as RpcScheduleOccurrencesResult,
  SessionStreamCloseParams as RpcSessionStreamCloseParams,
  SessionStreamCloseResult as RpcSessionStreamCloseResult,
  SessionStreamOpenParams as RpcSessionStreamOpenParams,
  SessionStreamOpenResult as RpcSessionStreamOpenResult,
  UpdateScheduleParams as RpcUpdateScheduleParams,
  WireAuthProfileCleared as RpcWireAuthProfileCleared,
  WireAuthProfileCreated as RpcWireAuthProfileCreated,
  WireAuthProfileDetail as RpcWireAuthProfileDetail,
  WireAuthProfilesList as RpcWireAuthProfilesList,
  WireAuthStatusDetail as RpcWireAuthStatusDetail,
  WireAuthStatusResultConnectorAuthStatus as RpcWireAuthStatusResultConnectorAuthStatus,
  WireAuthStatusResultMcpAuthStatus as RpcWireAuthStatusResultMcpAuthStatus,
  WireAuthLogoutResultMcpLoggedOut as RpcWireAuthLogoutResultMcpLoggedOut,
  WireConnectorSlot as RpcWireConnectorSlot,
  WireMcpAuthTarget as RpcWireMcpAuthTarget,
  WireDeviceStart as RpcWireDeviceStart,
  WireLoginCancelled as RpcWireLoginCancelled,
  WireLoginReady as RpcWireLoginReady,
  WireLoginStart as RpcWireLoginStart,
  WireRealmConnectionSet as RpcWireRealmConnectionSet,
  WireRealmList as RpcWireRealmList,
  WireSessionHistory as RpcWireSessionHistory,
  WireSessionInfo as RpcWireSessionInfo,
  WireContentBlock as RpcWireContentBlock,
  WireContentInput as RpcWireContentInput,
  WireTranscriptReplacement as RpcWireTranscriptReplacement,
  TranscriptRewriteMessage as RpcTranscriptRewriteMessage,
  MobProfileInput as RpcMobProfileInput,
  MobDefinitionInput as RpcMobDefinitionInput,
  MobMemberSpecWire as RpcMobMemberSpecWire,
  MobReconcileOptionsWire as RpcMobReconcileOptionsWire,
  ContentBlock as RpcCommsContentBlock,
  CommsPeerRequestParams as RpcCommsPeerRequestParams,
  WireMobDestroyReport,
} from "./generated/types.js";
import { DeferredSession, Session } from "./session.js";
import {
  Mob,
  type MemberDeliveryReceipt,
  type MemberInputAdmission,
  type MemberSendContinuation,
  type MemberSendContinuationStatus,
  type MemberSendOptions,
  type MobBoundedHelperResult,
  type MobHandlingMode,
  type MobForkHelperOptions,
  type MobForkMemberOptions,
  type MobHelperResult,
  type MobHelperOptions,
  type MobKickoffMemberSnapshot,
  type MobMemberCustodyDeferral,
  type MobMemberPreviewUnavailableUnknown,
  type MobKickoffWaitOptions,
  type MobMemberSnapshot,
  type MobPeerConnectivity,
  type MobPeerConnectivitySnapshot,
  type MobReadyMemberSnapshot,
  type MobReadyWaitOptions,
  type MobPeerTarget,
  type MobUnreachablePeer,
} from "./mob.js";
import { parseAgentEventEnvelope } from "./event-envelope.js";
import { isCommsSendErrorCode } from "./comms-errors.js";
import { parseMobDestroyReport } from "./mob-destroy-report.js";
import { parseSessionGuidanceStatus, type SessionGuidanceStatus } from "./guidance.js";
import {
  parseMobInstructionStatus,
  parseMobInstructionWriteResult,
  parseSessionInstructionStatus,
  parseSessionInstructionWriteResult,
  type InstructionTarget,
  type InstructionWriteOptions,
  type MobInstructionStatus,
  type MobInstructionStatusOptions,
  type MobInstructionWriteResult,
  type SessionInstructionStatus,
  type SessionInstructionWriteResult,
} from "./instructions.js";
import { EventStream, AsyncQueue } from "./streaming.js";
import { parseSkillResolutionFailure, parseUsage } from "./events.js";
import { parseReasoningEffortReport } from "./reasoning-effort.js";
import { parseMemberInbox } from "./member-inbox.js";
import { parseNoActionRecord } from "./no-action.js";
import type { RealtimeMessageOrigin } from "./events.js";
import { EventSubscription, type SubscriptionEvent, type SubscriptionItem } from "./subscription.js";
import type {
  AgentEventEnvelope,
  AttributedMobEvent,
  BlobPayload,
  Capability,
  CommsCommand,
  ConfigEnvelope,
  ContentInput,
  ContentBlock,
  CreateScheduleRequest,
  ForkAuthoredCacheBreakpoint,
  ForkCacheBreakpointBoundary,
  ForkCacheInheritance,
  ForkCacheInheritanceUnavailableReason,
  ForkCacheLoweredRequestEncoding,
  ForkCacheLoweredRequestProvenance,
  ForkCacheProvider,
  ForkCacheTtl,
  ForkCacheTtlUnknown,
  ForkPoint,
  HelpOptions,
  InstructionActivationIdentity,
  InstructionActivationKeyState,
  InstructionActivationReadOptions,
  InstructionActivationReadPage,
  InstructionActivationReceipt,
  InstructionActivationRecord,
  InstructionActivationRequest,
  InstructionRevisionRef,
  ModelProfile,
  ModelsCatalog,
  MobEventsOptions,
  MobEventsResult,
  MobControlScope,
  MobGrantRecord,
  MobCreateOptions,
  MobFlowStatus,
  MobLifecycleAction,
  MobMember,
  MobMemberRef,
  MobProfile,
  MobProfileDeleteResult,
  MobProfileLookupResult,
  MobRunResult as PublicMobRunResult,
  MobLifecycleFailure,
  MobSpawnResult,
  MobStatus,
  MobSummary,
  QuarantinedMobSummary,
  MobTurnStartOptions,
  MobWireMembersBatchEdgeInput,
  MobWireMembersBatchResult,
  PeerCorrelationId,
  PeerId,
  PeerResponseTerminalOptions,
  ResolvedModelCapabilities,
  RunResult,
  Schedule,
  ScheduleListOptions,
  ScheduleOccurrencesOptions,
  ScheduleOccurrencesResult,
  ScheduleToolCallRequest,
  ScheduleToolsResult,
  SchemaWarning,
  SessionAssistantBlock,
  SessionContentBlock,
  SessionContentInput,
  SessionForkResult,
  SessionHistory,
  SessionIngressOptions,
  SessionInfo,
  SessionListOptions,
  SessionMessage,
  SessionOptions,
  SessionTranscriptRevision,
  SessionTranscriptRevisionEntry,
  SessionTranscriptRevisionList,
  SessionTranscriptRewriteResult,
  SystemPromptUpdateOptions,
  SystemPromptUpdateResult,
  SystemPromptVersionIdentity,
  SessionToolResult,
  SkillKey,
  SkillRef,
  SkillRuntimeDiagnostics,
  SpawnManySpec,
  SpawnSpec,
  TranscriptForkOptions,
  TranscriptReplacement,
  TranscriptRewriteInputMessage,
  TranscriptRewriteMessage,
  TranscriptRewriteOptions,
  TranscriptRewriteReason,
  TranscriptRewriteSelection,
  UpdateScheduleRequest,
  TurnOptions,
  TurnToolOverlay,
  ToolCallDedupeKey,
  ToolCallRequester,
  Usage,
  ReadyWorkFilter,
  WireNoActionRecord,
  WorkGraphEventFilter,
  WorkGraphIdParams,
  WorkGraphItemLookupOptions,
  WorkGraphSnapshotFilter,
  WorkItemFilter,
  WorkOrderFilter,
  WorkOrderIdParams,
  WorkOrderRead,
  WorkOrdersResult,
  WorkRegisterCitation,
  WorkRegisterCiteParams,
  WorkRegisterInputParams,
  WorkRegisterOutcome,
  WorkRegisterReadback,
} from "./types.js";
import { parseWorkOrder, parseWorkOrdersResult } from "./work-orders.js";
import { WorkRegisterClient, type WorkRegisterTransport } from "./work-register-client.js";
import {
  parseAttentionListResult,
  parseGoalStatusResult,
  parseWorkGraphEvent,
  parseWorkGraphFeedPage,
  parseWorkGraphSnapshot,
  parseWorkItem,
  parseWorkWaitStatusPage,
  type WorkGraphFeedPage,
  type AttentionListRequest,
  type AttentionListResult,
  type GoalStatusRequest,
  type GoalStatusResult,
  type WorkGraphSnapshot,
  type WorkItem,
  type WorkWaitStatusPage,
  type WorkWaitStatusRequest,
} from "./generated/types.js";
import type {
  SystemNoticeBlock,
  SystemNoticeDirection,
  SystemNoticeKind,
  TranscriptUserRole,
  WireStopReason,
  WireTranscriptSource,
} from "./generated/types.js";

// Runtime domains mirror the generated unions, which are erased by TypeScript.
// Exhaustive tables make canonical additions a compile-time integration check.
const SYSTEM_NOTICE_KINDS = {
  generic: true,
  comms: true,
  external_event: true,
  mcp_pending: true,
  mcp: true,
  background_job: true,
  tool_scope: true,
  tool_scope_warning: true,
  auth_reauth_required: true,
  tool_process_recovery: true,
} as const satisfies Record<SystemNoticeKind, true>;

const SYSTEM_NOTICE_BLOCK_TYPES = {
  comms: true,
  external_event: true,
  tool_config: true,
  mcp: true,
  background_job: true,
  auth: true,
  runtime_notice: true,
  tool_process_interrupted: true,
  fork_boundary: true,
  unknown: true,
} as const satisfies Record<SystemNoticeBlock["type"], true>;

const SYSTEM_NOTICE_DIRECTIONS = {
  incoming: true,
  outgoing: true,
  internal: true,
} as const satisfies Record<SystemNoticeDirection, true>;

const TRANSCRIPT_SOURCE_KINDS = {
  spoken: true,
  spoken_unmeasured: true,
  unknown: true,
} as const satisfies Record<WireTranscriptSource["kind"], true>;

const WIRE_STOP_REASONS = {
  end_turn: true,
  tool_use: true,
  max_tokens: true,
  stop_sequence: true,
  content_filter: true,
  cancelled: true,
  refusal: true,
  pause_turn: true,
  context_window_exceeded: true,
} as const satisfies Record<WireStopReason, true>;

const TRANSCRIPT_USER_ROLES = {
  conversational: true,
  compaction_summary: true,
  injected_context: true,
} as const satisfies Record<TranscriptUserRole, true>;

const SETTLEMENT_ADMISSION_SOURCES = {
  configured_gate: true,
  context_gate: true,
  authorization_audit: true,
} as const satisfies Record<ToolDispatchAdmissionSource, true>;

const SETTLEMENT_EFFECT_KINDS = {
  model_computation: true,
  read_only_memory_snapshot: true,
  tool_dispatch: true,
  durable_memory_mutation: true,
  comms: true,
  helper_spawn: true,
  external_io: true,
} as const satisfies Record<LiveBridgeEffectKind, true>;

const SETTLEMENT_PHYSICAL_OUTCOMES = {
  committed: true,
  failed: true,
  unknown: true,
} as const satisfies Record<LiveBridgeEffectOutcome, true>;

const SETTLEMENT_FAILURE_KINDS = {
  not_found: true,
  unavailable: true,
  invalid_arguments: true,
  execution_failed: true,
  timeout: true,
  access_denied: true,
  authorization_refused: true,
  operation_observation_unavailable: true,
  operation_authorization_unavailable: true,
  review_unsatisfied: true,
  review_unavailable: true,
  policy_denied: true,
  policy_indeterminate: true,
  other: true,
  callback_pending: true,
  confinement_refused: true,
  hook_denied: true,
  hook_launch_refused: true,
  outcome_uncertain: true,
} as const satisfies Record<ToolDispatchTerminalErrorKind, true>;

const SETTLEMENT_FIELD_DOMAINS = {
  admission_source: Object.keys(SETTLEMENT_ADMISSION_SOURCES),
  effect_kind: Object.keys(SETTLEMENT_EFFECT_KINDS),
  physical_outcome: Object.keys(SETTLEMENT_PHYSICAL_OUTCOMES),
  failure_kind: Object.keys(SETTLEMENT_FAILURE_KINDS),
} as const;

// `delivery` on every peer `comms/send` receipt is the generated
// `PeerDeliveryOutcome`: a unit variant name, or `durably_resolved` carrying a
// `PeerIngressTerminalOutcomeKind`.
const PEER_DELIVERY_UNIT_OUTCOMES = {
  acked: true,
  volatile_handed_off: true,
  queued: true,
} as const satisfies Record<Extract<PeerDeliveryOutcome, string>, true>;

const PEER_INGRESS_TERMINAL_OUTCOMES = {
  accepted: true,
  deduplicated: true,
  rejected: true,
} as const satisfies Record<PeerIngressTerminalOutcomeKind, true>;

/**
 * The notification a stdio connection shows its operator a durable decision
 * with (`decision/notice`). This client has no listener for it and drops it.
 */
const DECISION_NOTICE_NOTIFICATION = "decision/notice";
/**
 * The first server contract that takes the provider-neutral
 * `reasoning_effort` parameter: the release that carries the option. This is
 * the one place the SDK names that release: the gate
 * (`requireReasoningEffortSupport`) and every doc comment refer to this
 * constant, and if the option's release moves, this constant moves with it.
 */
const REASONING_EFFORT_MIN_CONTRACT: readonly number[] = [0, 9, 15];
// Read by the SDK's own tests, which derive their server contracts from it.
// The package's entry point does not export it.
export { REASONING_EFFORT_MIN_CONTRACT };
const MEERKAT_REPO = "lukacf/meerkat";
const MEERKAT_RELEASE_BINARY = "rkat-rpc";
const MEERKAT_BINARY_CACHE_ROOT = path.join(
  os.homedir(),
  ".cache",
  "meerkat",
  "bin",
  MEERKAT_RELEASE_BINARY,
);
// A GitHub release download redirects once, to its asset host.
const RELEASE_DOWNLOAD_MAX_REDIRECTS = 5;
// The rkat-rpc release archives are about 100 MB; a far larger body is not one.
const RELEASE_ARCHIVE_MAX_BYTES = 256 * 1024 * 1024;
// The binary inside is about 400 MB; the reader stops at this size.
const RELEASE_BINARY_MAX_BYTES = 1024 * 1024 * 1024;
// The Linux release binaries are built against this glibc (see the deploying
// guide, "Linux glibc floor"); no musl target is published.
const RELEASE_GLIBC_FLOOR: readonly [number, number] = [2, 31];
const SHA256_HEX = /^[0-9a-f]{64}$/;

/** The C library of a Linux host, as far as it can be told. */
type HostLibc =
  | { family: "glibc"; version: readonly [number, number] | null }
  | { family: "musl" }
  | { family: "unknown" };

async function sha256File(file: string): Promise<string> {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(file)) hash.update(chunk as Buffer);
  return hash.digest("hex");
}
const MOB_SPAWN_MANY_FAILURE_CAUSES = new Set<string>([
  "profile_not_found",
  "member_not_found",
  "member_already_exists",
  "not_externally_addressable",
  "invalid_transition",
  "wiring_error",
  "bridge_command_rejected",
  "member_restore_failed",
  "missing_member_capability",
  "kickoff_wait_timed_out",
  "ready_wait_timed_out",
  "definition_error",
  "flow_not_found",
  "flow_failed",
  "run_not_found",
  "run_canceled",
  "flow_turn_timed_out",
  "frame_depth_limit_exceeded",
  "frame_atomic_persistence_unavailable",
  "spec_revision_conflict",
  "schema_validation",
  "insufficient_targets",
  "topology_violation",
  "bridge_delivery_rejected",
  "supervisor_escalation",
  "unsupported_for_mode",
  "reset_barrier",
  "storage_error",
  "session_error",
  "comms_error",
  "callback_pending",
  "stale_fence_token",
  "stale_event_cursor",
  "work_not_found",
  "internal",
]);
function isMobSpawnManyFailureCause(value: unknown): value is MobSpawnManyFailureCause {
  return typeof value === "string" && MOB_SPAWN_MANY_FAILURE_CAUSES.has(value);
}

/** The principal kinds the runtime's requester grammar names. */
const REQUESTER_PRINCIPAL_KINDS = new Set<string>([
  "human",
  "personal_agent",
  "shared_agent",
  "runtime_host",
  "service_account",
]);
/** A control character, as the runtime's identity check reads one. */
const REQUESTER_CONTROL_CHARACTER = /[\u0000-\u001f\u007f-\u009f]/;
/**
 * Whether `value` is an id the runtime accepts for a qualified principal or a
 * trust domain: a string that is not blank and holds no control character.
 */
function isRequesterIdentity(value: unknown): value is string {
  return (
    typeof value === "string" && value.trim() !== "" && !REQUESTER_CONTROL_CHARACTER.test(value)
  );
}

interface ResolvedBinary {
  command: string;
  useLegacySubcommand: boolean;
}

interface PlatformTarget {
  target: string;
  archiveExt: "tar.gz" | "zip";
  binaryName: string;
}

/** Options for connecting to the rkat-rpc runtime. */
export interface ConnectOptions {
  realmId?: string;
  instanceId?: string;
  realmBackend?: "jsonl" | "memory" | "sqlite";
  isolated?: boolean;
  stateRoot?: string;
  contextRoot?: string;
  userConfigRoot?: string;
  liveWs?: boolean;
  liveWebrtc?: boolean;
  liveToolTimeoutMs?: number;
}

/** Literal-safe options for opening a live channel on a mob member. */
export interface MobMemberLiveOpenOptions {
  turningMode?: RpcMobMemberLiveOpenParams["turning_mode"];
  transport?: RpcMobMemberLiveOpenParams["transport"];
  /**
   * Channel-scoped execution profile, as on `live/open`; for gpt-live-1
   * `{ version: "v1", profile_id: "openai.gpt-live-1.client-context.v1" }`.
   * Requires `transport: "webrtc"`, a server composed with an
   * execution-identity authority, and a member local to that server.
   */
  executionIdentity?: RpcMobMemberLiveOpenParams["execution_identity"];
}

/**
 * A mob member identity as the subject of its scoped tool grants: its grants
 * apply to the member's builds in the mob's running incarnation.
 */
export interface ToolGrantMemberSubject {
  mobId: string;
  identity: string;
}

/** The `tool_grants/*` subject a session id or a member identity names. */
function toolGrantSubject(
  subject: string | ToolGrantMemberSubject,
): RpcGrantToolParams["subject"] {
  return typeof subject === "string"
    ? { kind: "session", session_id: subject }
    : { kind: "identity", mob_id: subject.mobId, identity: subject.identity };
}

/**
 * The wire selector of `session/recall_input`. It names the input by
 * exactly one of its input id and its idempotency key; a key that is
 * `undefined` or `null` is not named. Throws `INVALID_ARGS`, before
 * anything is sent, for a selector that names both or neither.
 */
function recallSelectorToWire(selector: {
  inputId?: string | null;
  idempotencyKey?: string | null;
}): { by: "input_id" | "idempotency_key"; value: string } {
  const inputId = selector?.inputId ?? undefined;
  const idempotencyKey = selector?.idempotencyKey ?? undefined;
  if ((inputId === undefined) === (idempotencyKey === undefined)) {
    throw new MeerkatError(
      "INVALID_ARGS",
      "recallInput needs exactly one of selector.inputId and selector.idempotencyKey",
    );
  }
  return inputId !== undefined
    ? { by: "input_id", value: inputId }
    : { by: "idempotency_key", value: idempotencyKey as string };
}

/** Options for a mob member event subscription. */
export interface MobMemberEventsOptions {
  /**
   * Resume after this position: the `epoch` and `seq` of the last event
   * received (`subscription.lastEventEpoch` and `subscription.lastEventSeq`).
   * The stream first replays the events the member still retains after it;
   * a cursor of another sequence space replays the current space from its
   * earliest retained event. Without a cursor the stream is live.
   */
  cursor?: RpcMobStreamCursor;
}

interface WireSkillKey {
  [key: string]: string;
  source_uuid: string;
  skill_name: string;
}

interface WireSkillRef extends WireSkillKey {
  kind: "structured";
}

/**
 * Normalize a structured SkillRef to the bare SkillKey wire format.
 */
function normalizeSkillKey(ref: SkillRef): WireSkillKey {
  if (
    ref === null ||
    typeof ref !== "object" ||
    typeof ref.sourceUuid !== "string" ||
    typeof ref.skillName !== "string"
  ) {
    throw new Error("Skill references must be SkillKey objects");
  }
  return { source_uuid: ref.sourceUuid, skill_name: ref.skillName };
}

function skillKeysToWire(refs: SkillRef[] | undefined): WireSkillKey[] | undefined {
  if (!refs) return undefined;
  return refs.map(normalizeSkillKey);
}

function skillRefsToWire(refs: SkillRef[] | undefined): WireSkillRef[] | undefined {
  const keys = skillKeysToWire(refs);
  return keys?.map((key) => ({ kind: "structured", ...key }));
}

/**
 * The one projection of a public turn tool overlay onto the wire
 * (`PublicTurnToolOverlay`), shared by the normal, streaming and mob turn
 * paths so no field can be dropped on one of them. An absent plan is omitted,
 * keeping existing payloads unchanged.
 */
function turnToolOverlayToWire(overlay: TurnToolOverlay): Record<string, unknown> {
  const wire: Record<string, unknown> = {
    allowed_tools: overlay.allowedTools,
    blocked_tools: overlay.blockedTools,
  };
  if (overlay.toolChoicePlan !== undefined) {
    wire.tool_choice_plan = overlay.toolChoicePlan.map((choice) => ({ ...choice }));
  }
  return wire;
}

const MOB_CONTROL_SCOPES = new Set<MobControlScope>([
  "list",
  "read_history",
  "subscribe_events",
  "send_command",
  "cancel",
  "retire",
  "wire_topology",
  "live",
  "admin_host",
  "admin_grants",
]);

function setIfDefined<T extends object, K extends keyof T>(
  payload: T,
  key: K,
  value: T[K] | undefined,
): void {
  if (value !== undefined) {
    payload[key] = value;
  }
}

function toWireContentBlock(
  block: ContentBlock,
): RpcWireContentBlock & RpcCommsContentBlock {
  if (block.type === "text") return block;
  if (block.type === "image") {
    return block.source === "blob"
      ? block
      : { ...block, source: "inline" };
  }
  return block.source === "uri"
    ? block
    : { ...block, source: "inline" };
}

// The legacy options also target older servers. Forward them for the server's
// field-specific refusal without widening the generated turn/start contract.
function forwardTurnBuildSettings(params: StartTurnParams, options?: TurnOptions): void {
  if (!options) return;
  const settings: Pick<CreateSessionParams, "max_tokens" | "output_schema" | "structured_output_retries"> = {};
  if (options.maxTokens) settings.max_tokens = options.maxTokens;
  if (options.outputSchema) settings.output_schema = options.outputSchema;
  if (options.structuredOutputRetries != null) {
    settings.structured_output_retries = options.structuredOutputRetries;
  }
  Object.assign(params, settings);
}

function toWireContentInput(
  content: string | readonly ContentBlock[],
): RpcWireContentInput & CreateSessionParams["prompt"] {
  return typeof content === "string"
    ? content
    : content.map(toWireContentBlock);
}

type DeepMutable<T> = T extends readonly (infer Item)[]
  ? DeepMutable<Item>[]
  : T extends object
    ? { -readonly [Key in keyof T]: DeepMutable<T[Key]> }
    : T;

function toMutableWire<T>(value: T): DeepMutable<T> {
  if (Array.isArray(value)) {
    return value.map((item) => toMutableWire(item)) as DeepMutable<T>;
  }
  if (value !== null && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value).map(([key, item]) => [key, toMutableWire(item)]),
    ) as DeepMutable<T>;
  }
  return value as DeepMutable<T>;
}

function toWirePeerRequestParams(
  params: Extract<CommsCommand, { kind: "peer_request" }>["params"],
): RpcCommsPeerRequestParams {
  const mutable = toMutableWire(params);
  if (
    !("command" in params) ||
    params.command !== "deliver_member_input"
  ) {
    return mutable as RpcCommsPeerRequestParams;
  }
  return {
    ...mutable,
    content: toWireContentInput(params.content),
    injected_context: params.injected_context?.map(toWireContentInput),
  } as RpcCommsPeerRequestParams;
}

function toWireCommsSendParams(
  sessionId: string,
  command: CommsCommand,
): RpcCommsSendParams {
  switch (command.kind) {
    case "input":
    case "peer_message":
      return {
        ...command,
        session_id: sessionId,
        blocks: command.blocks?.map(toWireContentBlock),
      };
    case "peer_request":
      return {
        ...command,
        session_id: sessionId,
        params: toWirePeerRequestParams(command.params),
        blocks: command.blocks?.map(toWireContentBlock),
      };
    case "peer_lifecycle":
    case "peer_response":
      return { ...command, session_id: sessionId };
  }
}

function toWireMobProfile(profile: MobProfile): RpcMobProfileInput {
  const { resume_overrides, skills, ...rest } = profile;
  const payload: RpcMobProfileInput = { ...rest };
  setIfDefined(
    payload,
    "resume_overrides",
    resume_overrides ? [...resume_overrides] : undefined,
  );
  setIfDefined(payload, "skills", skills ? [...skills] : undefined);
  return payload;
}

function toWireMobDefinition(
  definition: MobCreateOptions["definition"],
): RpcMobDefinitionInput {
  const { models, flows, skills, ...rest } = definition;
  const payload: RpcMobDefinitionInput = {
    ...rest,
    profiles: Object.fromEntries(
      Object.entries(definition.profiles).map(([name, binding]) => [
        name,
        "realm_profile" in binding
          ? { realm_profile: binding.realm_profile }
          : toWireMobProfile(binding),
      ]),
    ),
  };
  setIfDefined(payload, "models", models ? { ...models } : undefined);
  setIfDefined(payload, "flows", flows ? { ...flows } : undefined);
  setIfDefined(payload, "skills", skills ? { ...skills } : undefined);
  return payload;
}

function mobSpawnPayload(mobId: string, spec: SpawnSpec): RpcMobSpawnParams {
  const payload: RpcMobSpawnParams = {
    mob_id: mobId,
    profile: spec.profile,
    agent_identity: spec.agentIdentity,
  };
  setIfDefined(payload, "initial_message", spec.initialMessage);
  setIfDefined(payload, "runtime_mode", spec.runtimeMode);
  setIfDefined(payload, "backend", spec.backend);
  setIfDefined(payload, "labels", spec.labels);
  setIfDefined(payload, "context", spec.context);
  setIfDefined(payload, "additional_instructions", spec.additionalInstructions);
  setIfDefined(payload, "placement", spec.placement);
  setIfDefined(payload, "binding", spec.binding);
  setIfDefined(payload, "shell_env", spec.shellEnv ? { ...spec.shellEnv } : undefined);
  setIfDefined(payload, "auto_wire_parent", spec.autoWireParent);
  setIfDefined(payload, "launch_mode", spec.launchMode);
  setIfDefined(payload, "tool_access_policy", spec.toolAccessPolicy);
  setIfDefined(payload, "inherited_tool_filter", spec.inheritedToolFilter);
  setIfDefined(payload, "override_profile", spec.overrideProfile);
  setIfDefined(payload, "model_override", spec.modelOverride);
  setIfDefined(payload, "auth_binding", spec.authBinding);
  setIfDefined(payload, "kickoff_notices", spec.kickoffNotices);
  return payload;
}

function mobSpawnManySpecPayload(spec: SpawnManySpec): MobSpawnSpecParams {
  const payload: MobSpawnSpecParams = {
    profile: spec.profile,
    agent_identity: spec.agentIdentity,
  };
  setIfDefined(payload, "initial_message", spec.initialMessage);
  setIfDefined(payload, "runtime_mode", spec.runtimeMode);
  setIfDefined(payload, "backend", spec.backend);
  setIfDefined(payload, "labels", spec.labels);
  setIfDefined(payload, "context", spec.context);
  setIfDefined(payload, "additional_instructions", spec.additionalInstructions);
  setIfDefined(payload, "placement", spec.placement);
  setIfDefined(payload, "auth_binding", spec.authBinding);
  setIfDefined(payload, "model_override", spec.modelOverride);
  setIfDefined(payload, "kickoff_notices", spec.kickoffNotices);
  return payload;
}

function mobTurnStartPayload(
  mobId: string,
  agentIdentity: string,
  prompt: ContentInput,
  options?: MobTurnStartOptions,
): MobTurnStartParams {
  const payload: MobTurnStartParams = {
    mob_id: mobId,
    agent_identity: agentIdentity,
    prompt: typeof prompt === "string"
      ? prompt
      : prompt.map((block) => ({ ...block })) as MobTurnStartParams["prompt"],
  };
  const wireRefs = skillRefsToWire(options?.skillRefs);
  if (wireRefs) {
    payload.skill_refs = wireRefs as MobTurnStartParams["skill_refs"];
  }
  if (options?.turnToolOverlay) {
    payload.turn_tool_overlay = turnToolOverlayToWire(
      options.turnToolOverlay,
    ) as MobTurnStartParams["turn_tool_overlay"];
  }
  setIfDefined(payload, "additional_instructions", options?.additionalInstructions);
  setIfDefined(
    payload,
    "injected_context",
    options?.injectedContext as MobTurnStartParams["injected_context"],
  );
  setIfDefined(payload, "transient_turn_context", options?.transientTurnContext);
  setIfDefined(payload, "keep_alive", options?.keepAlive);
  setIfDefined(payload, "model", options?.model);
  setIfDefined(payload, "provider", options?.provider);
  setIfDefined(payload, "self_hosted_server_id", options?.selfHostedServerId);
  setIfDefined(payload, "max_tokens", options?.maxTokens);
  setIfDefined(payload, "system_prompt", options?.systemPrompt);
  setIfDefined(payload, "output_schema", options?.outputSchema);
  setIfDefined(payload, "structured_output_retries", options?.structuredOutputRetries);
  setIfDefined(payload, "provider_params", options?.providerParams);
  setIfDefined(
    payload,
    "reasoning_effort",
    options?.reasoningEffort as MobTurnStartParams["reasoning_effort"],
  );
  setIfDefined(
    payload,
    "auth_binding",
    options?.authBinding as MobTurnStartParams["auth_binding"],
  );
  return payload;
}

function normalizeMobWireMembersBatchEdge(
  edge: MobWireMembersBatchEdgeInput,
): WireMobWireMembersBatchEdge {
  if (!Array.isArray(edge) && typeof edge === "object" && edge !== null) {
    const objectEdge = edge as { readonly a: string; readonly b: string };
    return { a: objectEdge.a, b: objectEdge.b };
  }
  const [a, b] = edge as readonly [string, string];
  return { a, b };
}

// How long a child that exited by itself gets for its stdout and stderr to
// close before its exit is settled anyway.
const CHILD_EXIT_PIPE_GRACE_MS = 1_000;

// How much of a child's stderr an error message carries, in UTF-16 units.
const CHILD_STDERR_TAIL_UNITS = 8_192;

/**
 * The last `CHILD_STDERR_TAIL_UNITS` units of a child's stderr, never starting
 * with the second half of a surrogate pair that the cut split.
 */
function childStderrTail(text: string): string {
  if (text.length <= CHILD_STDERR_TAIL_UNITS) return text;
  const tail = text.slice(-CHILD_STDERR_TAIL_UNITS);
  const first = tail.charCodeAt(0);
  return first >= 0xdc00 && first <= 0xdfff ? tail.slice(1) : tail;
}

export class MeerkatClient {
  private process: ChildProcess | null = null;
  // Permanent transport-failed state: once the JSONL framing is untrustworthy
  // (corrupted frame), every subsequent call must reject with this recorded
  // typed fault instead of writing into the condemned stream. Cleared only by
  // a fresh connect() (new process, new stream).
  private transportFault: MeerkatError | null = null;
  // Stops failTransport() started without waiting for them. close() waits for
  // every one still running, so it returns once each child it let go of has
  // exited.
  private readonly stoppingChildren = new Set<Promise<void>>();
  private processStderr = "";
  private requestId = 0;
  private _capabilities: Capability[] = [];
  private _methods = new Set<string>();
  private _serverContractVersion = "";
  private readonly rkatPath: string;
  private pendingRequests = new Map<
    number,
    { resolve: (value: Record<string, unknown>) => void; reject: (reason: unknown) => void }
  >();
  private eventQueues = new Map<string, AsyncQueue<Record<string, unknown> | null>>();
  private liveNotificationListeners = new Set<LiveNotificationListener>();
  private consentNoticeListeners = new Set<ConsentNoticeListener>();
  private streamQueues = new Map<string, AsyncQueue<SubscriptionItem>>();
  // Per-request_id stream subscriptions for createSessionStreaming calls whose
  // session_id is not yet bound. Keyed by the JSON-RPC request id so concurrent
  // creates are admitted and correlated independently instead of colliding on a
  // single client-local slot (which previously threw INVALID_STATE before the
  // server had any chance to admit or reject the second create).
  private pendingStreamQueues = new Map<number, AsyncQueue<Record<string, unknown> | null>>();
  // Pre-binding events keyed by session_id. session_id is globally unique per
  // session, so buffering by session_id correlates correctly even when several
  // streams are pending: each event lands under the session it names, and the
  // response that binds that session_id drains exactly its own buffer.
  private unmatchedStreamBuffer = new Map<string, Record<string, unknown>[]>();
  private unmatchedStandaloneStreamBuffer = new Map<string, SubscriptionEvent[]>();
  private unmatchedStandaloneStreamEnd = new Map<string, Record<string, unknown>>();
  private streamTerminalOutcomes = new Map<string, Record<string, unknown>>();
  private rl: ReadlineInterface | null = null;
  private toolHandlers = new Map<
    string,
    {
      description: string;
      inputSchema: Record<string, unknown>;
      handler: (
        args: Record<string, unknown>,
        dedupeKey?: ToolCallDedupeKey,
        requester?: ToolCallRequester,
      ) => Promise<string | ContentBlock[]>;
    }
  >();
  // Typed faults from post-connect tool registration. `registerTool` is sync and
  // the server round-trip is detached, so a genuine server rejection cannot be
  // surfaced to the synchronous caller. Recording it here makes the
  // silent-never-registers failure programmatically distinguishable instead of
  // being swallowed by a best-effort `.catch(() => {})`.
  private toolRegistrationErrors = new Map<string, MeerkatError>();

  readonly #registerClient = new WorkRegisterClient((method, params) => this.request(method, params));

  /**
   * Use a host-authenticated RPC transport for register calls only. The
   * caller owns the connection. This factory never starts a subprocess.
   * Stock stdio connections cannot submit register inputs.
   */
  static forWorkRegister(request: WorkRegisterTransport): WorkRegisterClient {
    return new WorkRegisterClient(request);
  }

  constructor(rkatPath = "rkat-rpc") {
    this.rkatPath = rkatPath;
  }

  /**
   * Register a callback tool handler.
   *
   * @example
   * ```ts
   * client.registerTool("search", "Search the web", { type: "object" }, async (args) => {
   *   return `Results for ${args.q}`;
   * });
   * ```
   *
   * Handlers may return a plain string or a `ContentBlock[]` for multimodal
   * tool results. Block arrays are forwarded faithfully to the runtime as
   * `WireToolResultContent` (no string coercion).
   *
   * A handler's optional second argument is the call's
   * {@link ToolCallDedupeKey}, present when an agent-loop round dispatched
   * the call. A resumed run that dispatches the same call again passes the
   * same key.
   *
   * Its optional third argument is the {@link ToolCallRequester} of the run
   * the call serves, when the run has one. The runtime sets it from the run's
   * admitted inputs, never from the arguments, so a tool that acts in one
   * person's name can refuse every other requester.
   */
  registerTool(
    name: string,
    description: string,
    inputSchema: Record<string, unknown>,
    handler: (
      args: Record<string, unknown>,
      dedupeKey?: ToolCallDedupeKey,
      requester?: ToolCallRequester,
    ) => Promise<string | ContentBlock[]>,
  ): void {
    this.toolHandlers.set(name, { description, inputSchema, handler });
    // A fresh declaration supersedes any stale fault from a prior failed attempt.
    this.toolRegistrationErrors.delete(name);
    // If already connected, register the new tool with the server immediately.
    if (this.process?.stdin) {
      void this.registerToolWithServer(name, description, inputSchema);
    }
  }

  /**
   * Send a single post-connect tool registration and resolve its outcome
   * without swallowing genuine faults.
   *
   * Benign disconnect/shutdown faults are tolerated: the local
   * `toolHandlers` registry still holds the definition and the next
   * `connect()` re-sends it, so the tool is not lost. A genuine server
   * rejection or protocol fault is a real failure that cannot reach the
   * synchronous `registerTool` caller, so we record it as an inspectable
   * typed fault (queryable via {@link toolRegistrationError}), marking the
   * tool unconfirmed. This replaces the previous `.catch(() => {})` that
   * laundered every failure into silence. The recorded fault is the
   * propagation channel: re-throwing on this detached promise would surface
   * only as an unhandled rejection (the caller is sync), so the typed record
   * is the observable signal instead.
   */
  private async registerToolWithServer(
    name: string,
    description: string,
    inputSchema: Record<string, unknown>,
  ): Promise<void> {
    try {
      const params: ToolsRegisterParams = {
        tools: [{ name, description, input_schema: inputSchema }],
      };
      const result = await this.request(
        "tools/register",
        params,
      );
      void result.registered;
    } catch (error) {
      const fault =
        error instanceof MeerkatError
          ? error
          : new MeerkatError(
              "TOOL_REGISTRATION_FAILED",
              `Tool ${name} registration failed: ${String(error)}`,
            );
      // Clean shutdown / disconnect is genuinely benign — the registry already
      // holds the definition and a future connect() will re-send it.
      const BENIGN_CODES = new Set([
        "CLIENT_CLOSED",
        "CONNECTION_CLOSED",
        "NOT_CONNECTED",
        "PROCESS_EXITED",
        "PROCESS_ERROR",
      ]);
      if (BENIGN_CODES.has(fault.code)) {
        return;
      }
      // Genuine server rejection / protocol fault: record the typed fault as
      // caller-inspectable state so the tool is programmatically known to be
      // unconfirmed. The synchronous `registerTool` caller cannot observe a
      // rejection on this detached promise, so the recorded fault — not a
      // re-throw — is the surfaced signal.
      this.toolRegistrationErrors.set(name, fault);
      return;
    }
    // Success: a prior failed attempt's fault no longer applies.
    this.toolRegistrationErrors.delete(name);
  }

  /**
   * Return the typed fault recorded for a tool whose post-connect registration
   * was rejected by the server, or `undefined` if the tool's most recent
   * registration attempt succeeded (or has not completed yet). Lets callers
   * distinguish a tool that silently never registered from one that is live.
   */
  toolRegistrationError(name: string): MeerkatError | undefined {
    return this.toolRegistrationErrors.get(name);
  }

  // -- Connection ---------------------------------------------------------

  async connect(options?: ConnectOptions): Promise<this> {
    if (options?.realmId && options?.isolated) {
      throw new MeerkatError("INVALID_ARGS", "realmId and isolated cannot both be set");
    }

    const resolved = await MeerkatClient.resolveBinaryPath(this.rkatPath);
    // An override or downloaded path belongs to this attempt only.
    const command = resolved.command;

    const hasAdvancedOptions = Boolean(
      options?.isolated
        || options?.realmId
        || options?.instanceId
        || options?.realmBackend
        || options?.stateRoot
        || options?.contextRoot
        || options?.userConfigRoot
        || options?.liveWs
        || options?.liveWebrtc,
    );
    if (resolved.useLegacySubcommand && hasAdvancedOptions) {
      throw new MeerkatError(
        "LEGACY_BINARY_UNSUPPORTED",
        "Realm/context options require the standalone rkat-rpc binary. Install rkat-rpc and retry.",
      );
    }
    const args = MeerkatClient.buildArgs(resolved.useLegacySubcommand, options);

    this.process = spawn(command, args, {
      stdio: ["pipe", "pipe", "pipe"],
    });
    // Fresh process, fresh stream: clear any recorded transport fault.
    this.transportFault = null;
    const child = this.process;
    this.processStderr = "";
    // Decoded as one stream: a character split across two pipe reads stays
    // whole instead of becoming U+FFFD.
    child.stderr?.setEncoding("utf8");
    child.stderr?.on("data", (chunk: string) => {
      this.processStderr = childStderrTail(this.processStderr + chunk);
    });
    // A write that meets a child whose input is gone fails on the stream,
    // after the call that made it has returned, and a failed read ends a
    // stream without a word to any caller. Node raises a stream 'error' that
    // nobody listens to as an uncaught exception in the host program, so
    // each of the child's streams has a listener. The child has exited or is
    // exiting in nearly every case: its exit then settles every pending
    // call with PROCESS_EXITED and its stderr, as before. A child that still
    // runs after the grace has a stream this client can no longer use: the
    // client fails closed, as it does for a corrupted frame.
    let streamFailed = false;
    const onStreamFailed = (what: string) => (error: Error) => {
      if (streamFailed || this.process !== child) return;
      streamFailed = true;
      const grace = setTimeout(() => {
        if (this.process !== child || child.exitCode !== null || child.signalCode !== null) {
          return;
        }
        this.failTransport(
          new MeerkatError(
            "PROTOCOL_ERROR",
            `${what} failed (${error.message}) while ${command} kept running: ` +
              "its stream can no longer be used",
          ),
        );
      }, CHILD_EXIT_PIPE_GRACE_MS);
      grace.unref();
    };
    child.stdin?.on("error", onStreamFailed("A write to the child's input"));
    child.stdout?.on("error", onStreamFailed("Reading the child's output"));
    // The stderr tail only ends early.
    child.stderr?.on("error", () => {});
    child.once("error", (error) => {
      if (this.process === child) {
        this.process = null;
        this.rejectPendingRequests(
          new MeerkatError("PROCESS_ERROR", `Failed to start ${command}: ${error.message}`),
        );
        this.closeQueues();
      }
    });
    // An unexpected exit settles on "close", once the child's stdout and
    // stderr have ended, so the error carries all of stderr. A descendant
    // that inherited those pipes can keep them open after the child has
    // exited, so the exit settles anyway after a short grace, and the pipes
    // are destroyed so they cannot keep the caller's process alive. Whichever
    // comes first settles it.
    let exitGrace: ReturnType<typeof setTimeout> | undefined;
    const settleExit = (code: number | null, signal: NodeJS.Signals | null) => {
      clearTimeout(exitGrace);
      if (this.process !== child) return;
      this.process = null;
      this.rl?.close();
      this.rl = null;
      const suffix = this.processStderr.trim() ? `: ${this.processStderr.trim()}` : "";
      this.rejectPendingRequests(
        new MeerkatError(
          "PROCESS_EXITED",
          `${command} exited before replying (code ${code ?? "null"}, signal ${signal ?? "null"})${suffix}`,
        ),
      );
      this.closeQueues();
    };
    child.once("exit", (code, signal) => {
      // close() and failTransport() drop the child before it exits.
      if (this.process !== child) return;
      exitGrace = setTimeout(() => {
        settleExit(code, signal);
        child.stdout?.destroy();
        child.stderr?.destroy();
      }, CHILD_EXIT_PIPE_GRACE_MS);
    });
    child.once("close", settleExit);

    this.rl = createInterface({ input: this.process.stdout! });
    this.rl.on("line", (line: string) => this.handleLine(line, child));
    // The interface raises its input's error again as its own.
    this.rl.on("error", onStreamFailed("Reading the child's output"));

    try {
      return await this.finishConnect();
    } catch (error) {
      // A refused handshake can leave the child waiting for more input.
      // A concurrent close and retry may already have replaced this child.
      if (this.process === child) await this.close();
      throw error;
    }
  }

  private async finishConnect(): Promise<this> {
    // Handshake — `initialize` returns the generated `ServerCapabilities`
    // contract; fields are validated below.
    const initResult = (await this.request("initialize", {})) as Partial<ServerCapabilities> &
      Record<string, unknown>;
    const serverVersion = String(initResult.contract_version ?? "");
    this._serverContractVersion = serverVersion;
    if (!MeerkatClient.checkVersionCompatible(serverVersion, CONTRACT_VERSION)) {
      throw new MeerkatError(
        "VERSION_MISMATCH",
        `Server version ${serverVersion} incompatible with SDK ${CONTRACT_VERSION}`,
      );
    }
    this._methods = new Set(
      Array.isArray(initResult.methods)
        ? initResult.methods.map((method) => String(method))
        : [],
    );

    // Fetch capabilities — generated `CapabilitiesResponse` contract.
    const capsResult = (await this.request("capabilities/get", {})) as Partial<CapabilitiesResponse> &
      Record<string, unknown>;
    if (!Array.isArray(capsResult.capabilities)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid capabilities/get response: capabilities must be a list",
      );
    }
    this._capabilities = capsResult.capabilities.map((cap) =>
      MeerkatClient.parseWireCapabilityEntry(cap),
    );

    // Register callback tools if any were declared.
    if (this.toolHandlers.size > 0) {
      const tools: CallbackToolDefinition[] = Array.from(this.toolHandlers.entries()).map(
        ([name, { description, inputSchema }]) => ({
          name,
          description,
          input_schema: inputSchema,
        }),
      );
      const params: ToolsRegisterParams = { tools };
      const result = await this.request(
        "tools/register",
        params,
      );
      void result.registered;
      // The bulk re-send confirmed every declared tool; drop stale per-tool faults.
      this.toolRegistrationErrors.clear();
    }

    return this;
  }

  async close(): Promise<void> {
    if (this.rl) {
      this.rl.close();
      this.rl = null;
    }
    const process = this.process;
    this.process = null;
    // Retire this connection's work before yielding. A reconnect can admit
    // new work while the original child is still being reaped.
    this.rejectPendingRequests(new MeerkatError("CLIENT_CLOSED", "Client closed"));
    this.closeQueues();
    // A child a protocol error already let go of may still be stopping (one
    // that ignores SIGTERM is killed only after 5 s): wait for it as well.
    await Promise.all([
      process ? MeerkatClient.stopChild(process) : undefined,
      ...this.stoppingChildren,
    ]);
  }

  /**
   * Stop a child this client has let go of: end its stdin, signal it, and
   * wait for it to exit, killing it with SIGKILL after 5 s; then destroy its
   * stdio, so nothing the child started can keep the caller's process alive
   * through those pipes. Never rejects: a kill that fails settles the wait.
   */
  private static async stopChild(process: ChildProcess): Promise<void> {
    process.stdin?.end();
    // Settle on the child's exit, not its "close": a descendant that
    // inherited the child's stdio can hold those pipes open long after the
    // child is gone. A child that has already exited settles at once.
    const exited =
      process.exitCode != null || process.signalCode != null
        ? Promise.resolve()
        : once(process, "exit").then(
            () => undefined,
            () => undefined,
          );
    process.kill();
    // Cancel the 5 s cap once the child has exited: a pending timer keeps
    // the caller's Node process alive until it fires.
    const cap = new AbortController();
    const timeout = delay(5000, "timeout" as const, { signal: cap.signal });
    const outcome = await Promise.race([exited, timeout]);
    cap.abort();
    if (outcome === "timeout" && process.exitCode == null && process.signalCode == null) {
      process.kill("SIGKILL");
      await exited;
    }
    process.stdin?.destroy();
    process.stdout?.destroy();
    process.stderr?.destroy();
  }

  private rejectPendingRequests(reason: unknown): void {
    for (const [, pending] of this.pendingRequests) {
      pending.reject(reason);
    }
    this.pendingRequests.clear();
  }

  /**
   * Surface a typed transport/protocol fault to every pending caller and
   * stream consumer. Used when the read loop encounters a corrupted frame and
   * the stream can no longer be trusted, so callers fail closed instead of
   * hanging on a dropped response. Also used when the child's input or
   * output failed and the child kept running.
   */
  private failTransport(reason: unknown): void {
    if (!this.transportFault) {
      this.transportFault =
        reason instanceof MeerkatError
          ? reason
          : new MeerkatError("PROTOCOL_ERROR", String(reason));
    }
    this.rejectPendingRequests(reason);
    this.closeQueues();
    // Fail closed: the stream is condemned, so the process goes with it —
    // leaving it alive would let later calls write into framing we just
    // classified as untrustworthy.
    if (this.rl) {
      this.rl.close();
      this.rl = null;
    }
    const process = this.process;
    this.process = null;
    if (process) {
      process.stdin?.destroy();
      // Stopped as close() stops it, without waiting for it here: a child
      // that ignores SIGTERM is killed after 5 s, and its pipes are let go.
      // A later close() waits for this stop. stopChild() never rejects.
      const stopping = MeerkatClient.stopChild(process);
      this.stoppingChildren.add(stopping);
      void stopping.then(() => this.stoppingChildren.delete(stopping));
    }
  }

  private closeQueues(): void {
    for (const [, queue] of this.eventQueues) {
      queue.put(null);
    }
    this.eventQueues.clear();
    for (const [, queue] of this.streamQueues) {
      queue.put(null);
    }
    this.streamQueues.clear();
    this.streamTerminalOutcomes.clear();
    for (const [, queue] of this.pendingStreamQueues) {
      queue.put(null);
    }
    this.pendingStreamQueues.clear();
    this.unmatchedStreamBuffer.clear();
  }

  // -- Session lifecycle --------------------------------------------------

  /**
   * Create a new session, run the first turn, and return a {@link Session}.
   *
   * @example
   * ```ts
   * const session = await client.createSession("Summarise this project", {
   *   model: "claude-sonnet-5-5",
   * });
   * console.log(session.text);
   * ```
   */
  async createSession(
    prompt: string | ContentBlock[],
    options?: SessionOptions,
  ): Promise<Session> {
    this.requireGrantGateSupport(options);
    this.requireReasoningEffortSupport(options?.reasoningEffort);
    const params = MeerkatClient.buildCreateParams(prompt, options);
    this.optOutOfTurnSessionEvents(params);
    const raw = await this.request("session/create", params);
    const result = MeerkatClient.parseRunResult(raw);
    return new Session(this, result);
  }

  /**
   * Create a new session and stream typed events from the first turn.
   *
   * Returns an {@link EventStream} `AsyncIterable<AgentEvent>`.
   */
  createSessionStreaming(
    prompt: string | ContentBlock[],
    options?: SessionOptions,
  ): EventStream {
    if (!this.process?.stdin) {
      throw new MeerkatError("NOT_CONNECTED", "Client not connected");
    }

    this.requireGrantGateSupport(options);
    this.requireReasoningEffortSupport(options?.reasoningEffort);
    const params = MeerkatClient.buildCreateParams(prompt, options);
    this.requestId++;
    const requestId = this.requestId;

    // Per-request_id subscription: concurrent createSessionStreaming calls each
    // get their own pending queue keyed by request id, so a second create is no
    // longer rejected by a client-local singleton invariant. Admission/rejection
    // is left to the server.
    const queue = new AsyncQueue<Record<string, unknown> | null>();
    this.pendingStreamQueues.set(requestId, queue);
    const responsePromise = this.registerRequest(requestId);

    // When response arrives, bind this request's queue to its session_id.
    const wrappedPromise = responsePromise.then((result) => {
      const sid = String(result.session_id ?? "");
      if (sid) {
        // Drain only this session's pre-binding buffer — events are buffered by
        // session_id, so concurrent pending streams do not cross-deliver.
        const buffered = this.unmatchedStreamBuffer.get(sid) ?? [];
        for (const evt of buffered) {
          queue.put(evt);
        }
        this.unmatchedStreamBuffer.delete(sid);
        this.eventQueues.set(sid, queue);
      }
      this.pendingStreamQueues.delete(requestId);
      return result;
    }, (error) => {
      // The server rejected this create: tear down only this request's pending
      // subscription so its consumer fails closed, and leave any concurrent
      // pending streams untouched.
      this.pendingStreamQueues.delete(requestId);
      queue.put(null);
      throw error;
    });

    const rpcRequest = { jsonrpc: "2.0", id: requestId, method: "session/create", params };
    this.process.stdin!.write(JSON.stringify(rpcRequest) + "\n");

    return new EventStream({
      sessionId: "",
      eventQueue: queue,
      responsePromise: wrappedPromise,
      parseResult: MeerkatClient.parseRunResult,
    });
  }

  /**
   * Create a new session without running the first turn.
   *
   * Returns a {@link DeferredSession} whose `startTurn()` executes the first
   * turn with optional per-turn overrides.
   */
  async createDeferredSession(
    prompt: string | ContentBlock[],
    options?: SessionOptions,
  ): Promise<DeferredSession> {
    this.requireGrantGateSupport(options);
    this.requireReasoningEffortSupport(options?.reasoningEffort);
    const params = MeerkatClient.buildCreateParams(prompt, options);
    params.initial_turn = "deferred";
    const raw = await this.request("session/create", params);
    const context = "Invalid session/create deferred response";
    return new DeferredSession(
      this,
      MeerkatClient.requireStringField(raw, "session_id", context),
      MeerkatClient.optionalStringField(raw, "session_ref", context),
    );
  }

  async askHelp(question: string, options?: HelpOptions): Promise<RunResult> {
    const params: RpcHelpRequest = { question };
    if (options?.prompt !== undefined) params.prompt = options.prompt;
    if (options?.executionMode !== undefined) {
      params.execution_mode = options.executionMode;
    }
    if (options?.model !== undefined) params.model = options.model;
    if (options?.provider !== undefined) params.provider = options.provider;
    if (options?.maxTokens !== undefined) params.max_tokens = options.maxTokens;
    const raw = await this.request("help/ask", params);
    return MeerkatClient.parseRunResult(raw);
  }

  // -- Session queries ----------------------------------------------------

  async listSessions(options?: SessionListOptions): Promise<SessionInfo[]> {
    const params: Record<string, unknown> = {};
    if (options?.labels) params.labels = options.labels;
    if (options?.limit !== undefined) params.limit = options.limit;
    if (options?.offset !== undefined) params.offset = options.offset;
    const result = await this.request("session/list", params);
    const sessions = MeerkatClient.requireRecordArray(
      result.sessions,
      "Invalid session/list response",
    );
    return sessions.map((s) => MeerkatClient.parseSessionSummary(s));
  }

  async readSession(sessionId: string): Promise<SessionInfo> {
    const raw = await this.request("session/read", { session_id: sessionId });
    return MeerkatClient.parseSessionInfo(raw);
  }

  /** Whether the server reports a contract version of at least `minimum`. */
  private serverContractAtLeast(minimum: readonly number[]): boolean {
    const core = this._serverContractVersion.split("-", 1)[0].split("+", 1)[0];
    const parts = core.split(".").map((part) => Number(part));
    const valid = core.length > 0 && parts.every((part) => Number.isInteger(part));
    let atLeast = valid;
    if (valid) {
      for (let index = 0; index < minimum.length; index += 1) {
        const part = parts[index] ?? 0;
        if (part !== minimum[index]) {
          atLeast = part > minimum[index];
          break;
        }
      }
    }
    return atLeast;
  }

  /**
   * Ask the server not to write this turn's events as `session/event`: a call
   * that does not stream its turn reads only the run result, so those copies
   * would be parsed and dropped. Sent only to a server whose contract (0.9.5
   * or later) takes the field; an older server refuses it on `turn/start`.
   */
  private optOutOfTurnSessionEvents(params: CreateSessionParams | StartTurnParams): void {
    if (this.serverContractAtLeast([0, 9, 5])) {
      params.session_events = false;
    }
  }

  /**
   * Refuse a caller idempotency key before sending it to a server that would
   * drop it: before contract 0.9.5 `session/external_event` ignores the field
   * and admits the call unkeyed.
   */
  private requireCallerIdempotencyKeySupport(): void {
    const minimum = [0, 9, 5];
    if (!this.serverContractAtLeast(minimum)) {
      throw new CapabilityUnavailableError(
        "CAPABILITY_UNAVAILABLE",
        `idempotencyKey needs a server contract >= ${minimum.join(".")}; `
          + `this server reports ${this._serverContractVersion || "none"}`,
      );
    }
  }

  /**
   * Refuse a grant gate before sending it to a server that would drop it:
   * before contract 0.9.9 (released 0.9.8 included) `session/create` ignores
   * `grant_gated_tools` and builds the session with the gated tools ungated.
   */
  private requireGrantGateSupport(options?: SessionOptions): void {
    if (options?.grantGatedTools == null) return;
    const minimum = [0, 9, 9];
    if (!this.serverContractAtLeast(minimum)) {
      throw new CapabilityUnavailableError(
        "CAPABILITY_UNAVAILABLE",
        `grantGatedTools needs a server contract >= ${minimum.join(".")}; `
          + `this server reports ${this._serverContractVersion || "none"}`,
      );
    }
  }

  /**
   * Refuse a reasoning effort level before sending it to a server that
   * would drop it: before the contract that carries the option
   * (`REASONING_EFFORT_MIN_CONTRACT`) `session/create` ignores
   * `reasoning_effort` (the session then runs with no level, silently) and
   * `turn/start` and `mob/turn_start` refuse it.
   */
  private requireReasoningEffortSupport(reasoningEffort: unknown): void {
    if (reasoningEffort == null) return;
    const minimum = REASONING_EFFORT_MIN_CONTRACT;
    if (!this.serverContractAtLeast(minimum)) {
      throw new CapabilityUnavailableError(
        "CAPABILITY_UNAVAILABLE",
        `reasoningEffort needs a server contract >= ${minimum.join(".")}; `
          + `this server reports ${this._serverContractVersion || "none"}`,
      );
    }
  }

  /**
   * Append a durable external event input to a session runtime.
   *
   * With `idempotencyKey` a retry admits nothing new: it answers
   * `outcome_type` `deduplicated` naming the first admission in
   * `existing_id`. The same key with other event content is refused with
   * the typed `INPUT_IDEMPOTENCY_CONFLICT`. Object key order inside `payload`
   * does not matter. The key is scoped to the session and kept for its life;
   * it needs a server contract of 0.9.5 or later.
   */
  async sendExternalEvent(
    sessionId: string,
    eventType: string,
    payload: unknown,
    options?: { blocks?: ContentBlock[]; idempotencyKey?: string },
  ): Promise<Record<string, unknown>> {
    const params: RpcSessionExternalEventParams = {
      session_id: sessionId,
      kind: "generic_json",
      event_type: eventType,
      payload,
    };
    if (options?.blocks !== undefined) {
      params.blocks = options.blocks.map(toWireContentBlock);
    }
    if (options?.idempotencyKey !== undefined) {
      this.requireCallerIdempotencyKeySupport();
      params.idempotency_key = options.idempotencyKey;
    }
    return this.request("session/external_event", params);
  }

  async sendPeerResponseTerminal(
    sessionId: string,
    peerId: PeerId,
    requestId: PeerCorrelationId,
    status: "completed" | "failed" | "cancelled",
    result: unknown,
    options?: PeerResponseTerminalOptions,
  ): Promise<Record<string, unknown>> {
    const params: RpcSessionPeerResponseTerminalParams = {
      session_id: sessionId,
      peer_id: peerId,
      request_id: requestId,
      status,
      result,
    };
    if (options?.displayName !== undefined) {
      params.display_name = options.displayName;
    }
    return this.request("session/peer_response_terminal", params);
  }

  async injectContext(
    sessionId: string,
    text: string,
    options?: SessionIngressOptions,
  ): Promise<RpcInjectSystemContextResult> {
    const params: RpcInjectSystemContextParams = {
      session_id: sessionId,
      content: { type: "text", text },
    };
    if (options?.source !== undefined) {
      params.source = options.source;
    }
    if (options?.idempotencyKey !== undefined) {
      params.idempotency_key = options.idempotencyKey;
    }
    const result = await this.request("session/inject_context", params);
    const status = MeerkatClient.requireClosedStringField(
      result,
      "status",
      ["applied", "duplicate"],
      "Invalid session/inject_context response",
    ) as RpcInjectSystemContextResult["status"];
    return { status };
  }

  /**
   * Read an input's stored runtime state (terminal outcome, run
   * association) by canonical input id or by the caller-supplied
   * idempotency key. Returns `null` when no input matches — the durable
   * reconciliation query for interrupted work after a host restart.
   */
  async inputState(
    sessionId: string,
    selector: { inputId: string } | { idempotencyKey: string },
  ): Promise<Record<string, unknown> | null> {
    const params: RpcSessionInputStateParams = {
      session_id: sessionId,
      selector:
        "inputId" in selector
          ? { by: "input_id", value: selector.inputId }
          : { by: "idempotency_key", value: selector.idempotencyKey },
    };
    const result = await this.request("session/input_status", params);
    return (result.state as Record<string, unknown> | undefined) ?? null;
  }

  /**
   * Read the session's record of a run that ended by declaring no action.
   *
   * The answer is the record, with the id of its run (`run_id`) beside the
   * declared `reason`, or `null`. With `runId` given, the record is answered
   * only if it is that run's; another run's record is never answered in its
   * place. Without it, the answer is the one record the session's stored
   * document holds, and its `run_id` says which run that is: compare it
   * with the run you mean. A later run that has stored nothing and that
   * the answering server does not host is not known to the read, so the
   * record can name an earlier run than the session's newest.
   *
   * `null` means that nothing is on record for the question asked: the run
   * did not declare, or the session holds no record for that run. The
   * answer does not tell the two apart. A session whose first turn has not
   * run answers `null`; an unknown session is refused as any other read of
   * it.
   *
   * `reason` is the word the server sent, unchanged. The words this SDK
   * knows are `NO_ACTION_REASONS` (`isKnownNoActionReason` narrows to
   * them); a word outside them is a reason a later server added, not an
   * error. The record shows the session's stored document; it does not say
   * who wrote it.
   */
  async noActionRecord(
    sessionId: string,
    options?: { runId?: string },
  ): Promise<WireNoActionRecord | null> {
    const params: RpcSessionNoActionRecordParams = { session_id: sessionId };
    // A run id that is `undefined` or `null` names no run.
    const runId = options?.runId;
    if (runId !== undefined && runId !== null) {
      params.run_id = runId;
    }
    const result = await this.request("session/no_action_record", params);
    return parseNoActionRecord(result.record, "Invalid session/no_action_record response");
  }

  async readSessionHistory(
    sessionId: string,
    options?: { offset?: number; limit?: number },
  ): Promise<SessionHistory> {
    const params: RpcReadSessionHistoryParams = {
      session_id: sessionId,
      offset: options?.offset ?? 0,
    };
    if (options?.limit !== undefined) {
      params.limit = options.limit;
    }
    const raw = await this.request("session/history", params);
    return MeerkatClient.parseSessionHistory(raw);
  }

  /** Export the session's durable event log as an ATIF trajectory. */
  async exportSessionAtif(
    sessionId: string,
    options?: { agentName?: string; agentVersion?: string; modelName?: string },
  ): Promise<Record<string, unknown>> {
    const params: RpcExportAtifParams = { session_id: sessionId };
    if (options?.agentName !== undefined) {
      params.agent_name = options.agentName;
    }
    if (options?.agentVersion !== undefined) {
      params.agent_version = options.agentVersion;
    }
    if (options?.modelName !== undefined) {
      params.model_name = options.modelName;
    }
    const result = await this.request("session/export_atif", params);
    return MeerkatClient.requireRecord(
      result,
      "result",
      "Invalid session/export_atif response",
    );
  }

  async readSessionTranscriptRevision(
    sessionId: string,
    revision: string,
    options?: { offset?: number; limit?: number },
  ): Promise<SessionTranscriptRevision> {
    const params: RpcReadSessionTranscriptRevisionParams = {
      session_id: sessionId,
      revision,
      offset: options?.offset ?? 0,
    };
    if (options?.limit !== undefined) {
      params.limit = options.limit;
    }
    const raw = await this.request("session/transcript_revision", params);
    return MeerkatClient.parseSessionTranscriptRevision(raw);
  }

  async listSessionTranscriptRevisions(
    sessionId: string,
    options?: { offset?: number; limit?: number },
  ): Promise<SessionTranscriptRevisionList> {
    const params: RpcListSessionTranscriptRevisionsParams = {
      session_id: sessionId,
    };
    if (options?.offset !== undefined) {
      params.offset = options.offset;
    }
    if (options?.limit !== undefined) {
      params.limit = options.limit;
    }
    const raw = await this.request("session/transcript_revisions", params);
    return MeerkatClient.parseSessionTranscriptRevisionList(raw);
  }

  async forkSessionAt(
    sessionId: string,
    messageIndex: number,
    options?: TranscriptForkOptions,
  ): Promise<SessionForkResult> {
    const params: RpcForkSessionAtParams = {
      session_id: sessionId,
      message_index: messageIndex,
    };
    if (options?.runningBehavior !== undefined) {
      params.running_behavior = options.runningBehavior;
    }
    if (options?.toolAccessPolicy !== undefined) {
      params.tool_access_policy = options.toolAccessPolicy;
    }
    if (options?.inheritedInstructions !== undefined) {
      params.inherited_instructions = options.inheritedInstructions;
    }
    const raw = await this.request("session/fork_at", params);
    return MeerkatClient.parseSessionForkResult(raw);
  }

  async forkSessionReplace(
    sessionId: string,
    messageIndex: number,
    replacement: TranscriptReplacement,
    options?: TranscriptForkOptions,
  ): Promise<SessionForkResult> {
    const params: RpcForkSessionReplaceParams = {
      session_id: sessionId,
      message_index: messageIndex,
      replacement: MeerkatClient.serializeTranscriptReplacement(replacement),
    };
    if (options?.runningBehavior !== undefined) {
      params.running_behavior = options.runningBehavior;
    }
    if (options?.toolAccessPolicy !== undefined) {
      params.tool_access_policy = options.toolAccessPolicy;
    }
    if (options?.inheritedInstructions !== undefined) {
      params.inherited_instructions = options.inheritedInstructions;
    }
    const raw = await this.request("session/fork_replace", params);
    return MeerkatClient.parseSessionForkResult(raw);
  }

  async rewriteSessionTranscript(
    sessionId: string,
    selection: TranscriptRewriteSelection,
    replacement: readonly TranscriptRewriteInputMessage[],
    reason: TranscriptRewriteReason,
    options?: TranscriptRewriteOptions,
  ): Promise<SessionTranscriptRewriteResult> {
    const params: RpcRewriteSessionTranscriptParams = {
      session_id: sessionId,
      selection,
      replacement: replacement.map((message) =>
        MeerkatClient.serializeTranscriptRewriteMessage(message),
      ),
      reason,
    };
    if (options?.actor !== undefined) {
      params.actor = options.actor;
    }
    if (options?.expectedParentRevision !== undefined) {
      params.expected_parent_revision = options.expectedParentRevision;
    }
    if (options?.runningBehavior !== undefined) {
      params.running_behavior = options.runningBehavior;
    }
    const raw = await this.request("session/rewrite_transcript", params);
    return MeerkatClient.parseSessionTranscriptRewriteResult(raw);
  }

  async updateSystemPrompt(
    sessionId: string,
    key: string,
    content: string,
    options?: SystemPromptUpdateOptions,
  ): Promise<SystemPromptUpdateResult> {
    const params: RpcUpdateSystemPromptParams = {
      session_id: sessionId,
      key,
      content,
    };
    if (options?.expectedVersion !== undefined) {
      params.expected_version = options.expectedVersion;
    }
    if (options?.targetMessageIndex !== undefined) {
      params.target_message_index = options.targetMessageIndex;
    }
    if (options?.actor !== undefined) {
      params.actor = options.actor;
    }
    if (options?.expectedParentRevision !== undefined) {
      params.expected_parent_revision = options.expectedParentRevision;
    }
    const raw = await this.request(
      "session/update_system_prompt",
      params,
    );
    return MeerkatClient.parseSystemPromptUpdateResult(raw);
  }

  async activateInstruction(
    sessionId: string,
    activation: InstructionActivationRequest,
  ): Promise<InstructionActivationReceipt> {
    const raw = await this.request("session/activate_instruction", {
      session_id: sessionId,
      activation: MeerkatClient.serializeInstructionActivationRequest(activation),
    });
    return MeerkatClient.parseInstructionActivationReceipt(raw);
  }

  async instructionActivations(
    sessionId: string,
    options?: InstructionActivationReadOptions,
  ): Promise<InstructionActivationReadPage> {
    const params: {
      session_id: string;
      namespace?: string;
      key?: string;
      offset?: number;
      limit?: number;
    } = { session_id: sessionId };
    if (options?.namespace !== undefined) params.namespace = options.namespace;
    if (options?.key !== undefined) params.key = options.key;
    if (options?.offset !== undefined) params.offset = options.offset;
    if (options?.limit !== undefined) params.limit = options.limit;
    const raw = await this.request("session/instruction_activations", params);
    return MeerkatClient.parseInstructionActivationReadPage(raw);
  }

  // -- Operator instructions ------------------------------------------------

  /**
   * Record one session-owned operator instruction: the slot's body at a
   * revision, applied at the session's next fresh run start. A mob member's
   * session is refused `owned_by_mob`: write to it with
   * {@link setMobInstruction} and a member target. A refusal rejects with
   * `MeerkatError`; {@link instructionSetCode} reads its closed code.
   */
  async setSessionInstruction(
    sessionId: string,
    namespace: string,
    key: string,
    revision: number,
    body: string,
    options?: InstructionWriteOptions,
  ): Promise<SessionInstructionWriteResult> {
    const params: RpcSetSessionInstructionParams = {
      session_id: sessionId,
      namespace,
      key,
      revision,
      body,
    };
    if (options?.contentSha256 !== undefined) params.content_sha256 = options.contentSha256;
    const raw = await this.request("session/set_instruction", params);
    return parseSessionInstructionWriteResult(raw, "Invalid session/set_instruction response");
  }

  /** Revoke one session-owned operator instruction at a higher revision. */
  async revokeSessionInstruction(
    sessionId: string,
    namespace: string,
    key: string,
    revision: number,
  ): Promise<SessionInstructionWriteResult> {
    const params: RpcRevokeSessionInstructionParams = {
      session_id: sessionId,
      namespace,
      key,
      revision,
    };
    const raw = await this.request("session/revoke_instruction", params);
    return parseSessionInstructionWriteResult(raw, "Invalid session/revoke_instruction response");
  }

  /** Read a session's committed operator-instruction state without materializing it. */
  async sessionInstructionStatus(sessionId: string): Promise<SessionInstructionStatus> {
    const params: RpcSessionInstructionStatusParams = { session_id: sessionId };
    const raw = await this.request("session/instruction_status", params);
    return parseSessionInstructionStatus(raw, "Invalid session/instruction_status response");
  }

  /**
   * Read where a session stands with each guidance the product gives it,
   * from its committed document, without materializing the session.
   */
  async sessionGuidanceStatus(sessionId: string): Promise<SessionGuidanceStatus> {
    const params: RpcSessionGuidanceStatusParams = { session_id: sessionId };
    const raw = await this.request("session/guidance_status", params);
    return parseSessionGuidanceStatus(raw, "Invalid session/guidance_status response");
  }

  /**
   * Write one operator instruction for the members `target` selects:
   * `{ kind: "mob" }`, `{ kind: "profile", profile }` or
   * `{ kind: "member", agent_identity }`, the last optionally with
   * `include_forks: true` for the member and the forks of its fork family.
   * Resolves once the record is in the
   * mob's journal; delivery to the members is asynchronous (see
   * {@link mobInstructionStatus}).
   */
  async setMobInstruction(
    mobId: string,
    namespace: string,
    key: string,
    revision: number,
    body: string,
    target: InstructionTarget,
    options?: InstructionWriteOptions,
  ): Promise<MobInstructionWriteResult> {
    const params: RpcMobSetInstructionParams = {
      mob_id: mobId,
      namespace,
      key,
      revision,
      body,
      target,
    };
    if (options?.contentSha256 !== undefined) params.content_sha256 = options.contentSha256;
    const raw = await this.request("mob/set_instruction", params);
    return parseMobInstructionWriteResult(raw, "Invalid mob/set_instruction response");
  }

  /** Revoke one operator instruction of a mob at a higher revision; the record keeps its target. */
  async revokeMobInstruction(
    mobId: string,
    namespace: string,
    key: string,
    revision: number,
  ): Promise<MobInstructionWriteResult> {
    const params: RpcMobRevokeInstructionParams = { mob_id: mobId, namespace, key, revision };
    const raw = await this.request("mob/revoke_instruction", params);
    return parseMobInstructionWriteResult(raw, "Invalid mob/revoke_instruction response");
  }

  /**
   * Read a mob's operator-instruction records and one page of members
   * (`limit` 1 to 200, 100 when absent), without waking a member.
   */
  async mobInstructionStatus(
    mobId: string,
    options?: MobInstructionStatusOptions,
  ): Promise<MobInstructionStatus> {
    const params: RpcMobInstructionStatusParams = { mob_id: mobId };
    if (options?.namespace !== undefined) params.namespace = options.namespace;
    if (options?.key !== undefined) params.key = options.key;
    if (options?.agentIdentity !== undefined) params.agent_identity = options.agentIdentity;
    if (options?.profile !== undefined) params.profile = options.profile;
    if (options?.offset !== undefined) params.offset = options.offset;
    if (options?.limit !== undefined) params.limit = options.limit;
    const raw = await this.request("mob/instruction_status", params);
    return parseMobInstructionStatus(raw, "Invalid mob/instruction_status response");
  }

  async restoreSessionTranscriptRevision(
    sessionId: string,
    revision: string,
    reason: TranscriptRewriteReason,
    options?: TranscriptRewriteOptions,
  ): Promise<SessionTranscriptRewriteResult> {
    const params: RpcRestoreSessionTranscriptRevisionParams = {
      session_id: sessionId,
      revision,
      reason,
    };
    if (options?.actor !== undefined) {
      params.actor = options.actor;
    }
    if (options?.expectedParentRevision !== undefined) {
      params.expected_parent_revision = options.expectedParentRevision;
    }
    if (options?.runningBehavior !== undefined) {
      params.running_behavior = options.runningBehavior;
    }
    const raw = await this.request("session/restore_transcript_revision", params);
    return MeerkatClient.parseSessionTranscriptRewriteResult(raw);
  }

  // -- Capabilities -------------------------------------------------------

  get capabilities(): readonly Capability[] {
    return this._capabilities;
  }

  hasCapability(capabilityId: string): boolean {
    if (capabilityId === "mob") {
      return (
        this._methods.has("mob/create")
        || this._methods.has("mob/list")
      );
    }
    return this._capabilities.some(
      (c) => c.id === capabilityId && c.status === "Available",
    );
  }

  requireCapability(capabilityId: string): void {
    if (!this.hasCapability(capabilityId)) {
      throw new CapabilityUnavailableError(
        "CAPABILITY_UNAVAILABLE",
        `Capability '${capabilityId}' is not available`,
      );
    }
  }

  // -- Config -------------------------------------------------------------

  async getConfig(): Promise<ConfigEnvelope> {
    // The wire body IS the generated `ConfigEnvelope` contract.
    return (await this.request("config/get", {})) as unknown as ConfigEnvelope;
  }

  async setConfig(
    config: Record<string, unknown>,
    options?: { expectedGeneration?: number },
  ): Promise<ConfigWriteResult> {
    const params: ConfigSetParams & Record<string, unknown> = { config };
    if (options?.expectedGeneration !== undefined) {
      params.expected_generation = options.expectedGeneration;
    }
    // The wire body IS the generated `ConfigWriteResult` contract (envelope
    // plus the live-propagation report).
    return (await this.request("config/set", params)) as unknown as ConfigWriteResult;
  }

  async patchConfig(
    patch: Record<string, unknown>,
    options?: { expectedGeneration?: number },
  ): Promise<ConfigWriteResult> {
    const params: ConfigPatchParams & Record<string, unknown> = { patch };
    if (options?.expectedGeneration !== undefined) {
      params.expected_generation = options.expectedGeneration;
    }
    return (await this.request("config/patch", params)) as unknown as ConfigWriteResult;
  }

  async mcpAdd(params: McpAddParams): Promise<McpLiveOpResponse> {
    const raw = await this.request("mcp/add", params);
    return MeerkatClient.parseMcpLiveOpResponse(raw);
  }

  async mcpRemove(params: McpRemoveParams): Promise<McpLiveOpResponse> {
    const raw = await this.request("mcp/remove", params);
    return MeerkatClient.parseMcpLiveOpResponse(raw);
  }

  async mcpReload(params: McpReloadParams): Promise<McpLiveOpResponse> {
    const raw = await this.request(
      "mcp/reload",
      params,
    );
    return MeerkatClient.parseMcpLiveOpResponse(raw);
  }

  // snake_case aliases for parity with other SDKs/surfaces
  async mcp_add(params: McpAddParams): Promise<McpLiveOpResponse> {
    return this.mcpAdd(params);
  }

  async mcp_remove(params: McpRemoveParams): Promise<McpLiveOpResponse> {
    return this.mcpRemove(params);
  }

  async mcp_reload(params: McpReloadParams): Promise<McpLiveOpResponse> {
    return this.mcpReload(params);
  }

  // -- Skills ---------------------------------------------------------------

  async listSkills(): Promise<SkillEntry[]> {
    const result = await this.request("skills/list", {});
    MeerkatClient.requireRecordArray(result.skills, "Invalid skills/list response");
    const envelope = result as unknown as SkillListResponse;
    return envelope.skills;
  }

  async getBlob(blobId: string): Promise<BlobPayload> {
    const result = await this.request("blob/get", { blob_id: blobId });
    const context = "Invalid blob/get response";
    return {
      blobId: MeerkatClient.requireStringField(result, "blob_id", context),
      mediaType: MeerkatClient.requireStringField(result, "media_type", context),
      dataBase64: MeerkatClient.requireStringField(result, "data", context),
    };
  }

  async getRuntimeHostInfo(): Promise<Record<string, unknown>> {
    return this.request("runtime/host_info", {});
  }

  async getRuntimeHostCapabilities(): Promise<Record<string, unknown>> {
    return this.request("runtime/capabilities", {});
  }

  async getRuntimeHostHealth(): Promise<Record<string, unknown>> {
    return this.request("runtime/health", {});
  }

  async jobsGet(params: JobsGetParams): Promise<JobsGetResult> {
    return this.request("jobs/get", { ...params }) as Promise<JobsGetResult>;
  }

  async jobsList(params: JobsListParams): Promise<JobsListResult> {
    return this.request("jobs/list", { ...params }) as Promise<JobsListResult>;
  }

  async jobsCancel(params: JobsCancelParams): Promise<JobsCancelResult> {
    return this.request("jobs/cancel", { ...params }) as Promise<JobsCancelResult>;
  }

  async jobsProgress(params: JobsProgressParams): Promise<JobsProgressResult> {
    return this.request("jobs/progress", { ...params }) as Promise<JobsProgressResult>;
  }

  async jobsResult(params: JobsResultParams): Promise<JobsResultResult> {
    return this.request("jobs/result", { ...params }) as Promise<JobsResultResult>;
  }

  async jobsArtifacts(params: JobsArtifactsParams): Promise<JobsArtifactsResult> {
    return this.request("jobs/artifacts", { ...params }) as Promise<JobsArtifactsResult>;
  }

  async jobsRetry(params: JobsRetryParams): Promise<JobsRetryResult> {
    return this.request("jobs/retry", { ...params }) as Promise<JobsRetryResult>;
  }

  async jobsHealth(): Promise<JobsHealthResult> {
    return this.request("jobs/health", {}) as Promise<JobsHealthResult>;
  }

  async jobsSubscribe(params: JobsSubscribeParams): Promise<JobsSubscribeResult> {
    return this.request("jobs/subscribe", { ...params }) as Promise<JobsSubscribeResult>;
  }

  async jobsUnsubscribe(params: JobsUnsubscribeParams): Promise<JobsUnsubscribeResult> {
    return this.request("jobs/unsubscribe", { ...params }) as Promise<JobsUnsubscribeResult>;
  }

  async monitorsStart(params: MonitorsStartParams): Promise<MonitorsStartResult> {
    return this.request("monitors/start", { ...params }) as Promise<MonitorsStartResult>;
  }

  async metaJobHeartbeat(
    params: MetaJobHeartbeatParams,
  ): Promise<MetaJobMutationResult> {
    return this.request("meta/jobs/heartbeat", { ...params }) as Promise<MetaJobMutationResult>;
  }

  async metaJobProgress(
    params: MetaJobProgressParams,
  ): Promise<MetaJobMutationResult> {
    return this.request("meta/jobs/progress", { ...params }) as Promise<MetaJobMutationResult>;
  }

  async metaJobCheckpoint(
    params: MetaJobCheckpointParams,
  ): Promise<MetaJobMutationResult> {
    return this.request("meta/jobs/checkpoint", { ...params }) as Promise<MetaJobMutationResult>;
  }

  async metaJobComplete(
    params: MetaJobCompleteParams,
  ): Promise<MetaJobMutationResult> {
    return this.request("meta/jobs/complete", { ...params }) as Promise<MetaJobMutationResult>;
  }

  async metaJobFail(
    params: MetaJobFailParams,
  ): Promise<MetaJobMutationResult> {
    return this.request("meta/jobs/fail", { ...params }) as Promise<MetaJobMutationResult>;
  }

  async metaJobCancelAck(
    params: MetaJobCancelAckParams,
  ): Promise<MetaJobMutationResult> {
    return this.request("meta/jobs/cancel_ack", { ...params }) as Promise<MetaJobMutationResult>;
  }

  async requestApproval(
    params: RpcApprovalRequestParams,
  ): Promise<RpcApprovalRecord> {
    return this.request("approval/request", params);
  }

  async listApprovals(
    params: RpcApprovalListParams = {},
  ): Promise<RpcApprovalListResult> {
    return this.request("approval/list", params);
  }

  async getApproval(
    params: RpcApprovalGetParams,
  ): Promise<RpcApprovalRecord> {
    return this.request("approval/get", params);
  }

  async decideApproval(
    params: RpcApprovalDecideParams,
  ): Promise<RpcApprovalRecord> {
    return this.request("approval/decide", params);
  }

  /**
   * Grant one of a subject's grant-gated tool names, a gated built-in tool
   * family, or a gated MCP server (`{ mcpServer, serverTools? }`: every tool
   * the server provides, or only the named ones), for a bounded window:
   * `{ durationMs }` from the server's clock or
   * `{ expiresAtMs }` (UNIX ms), at most the server's maximum lifetime. The
   * subject is a session id, or a mob member identity
   * (`{ mobId, identity }`), whose grant applies to the member's builds in
   * the mob's running incarnation, across respawns. The session's build, or
   * the member's gate (its profile's joined with its role's), must gate the
   * target; a family grant's `target.names` are the names the server took
   * for it, and an identity grant's `applies` says whether the member's
   * running build gates the target. `options.scope` `"current_run"` also
   * scopes the grant to the run the subject is running now (an identity's:
   * the run of the session its member holds on the server): it opens the
   * target in that run only and ends with it; a subject that runs no turn
   * refuses it (the request refusal `run_not_active`: `data.kind`
   * `"tool_grant_request_refused"`, `data.tool_grant_request_refusal.kind`
   * `"run_not_active"`). Omitted, or `"window"`, the grant lasts for its
   * window. `options.decisionRef` records the host's reference to the
   * decision it made before issuing, as attribution. Throws `INVALID_ARGS`
   * unless the target names exactly one of `tool`, `family` and `mcpServer`
   * (`serverTools` only with `mcpServer`), and the window exactly one of
   * `durationMs` and `expiresAtMs`.
   */
  async grantTool(
    subject: string | ToolGrantMemberSubject,
    target:
      | { tool: string; family?: never; mcpServer?: never; serverTools?: never }
      | { family: string; tool?: never; mcpServer?: never; serverTools?: never }
      | { mcpServer: string; serverTools?: string[]; tool?: never; family?: never },
    window:
      | { durationMs: number; expiresAtMs?: never }
      | { expiresAtMs: number; durationMs?: never },
    options?: { reason?: string; scope?: "window" | "current_run"; decisionRef?: string },
  ): Promise<RpcGrantToolResult> {
    const { tool, family, mcpServer, serverTools } = target as {
      tool?: string;
      family?: string;
      mcpServer?: string;
      serverTools?: string[];
    };
    const named = [tool, family, mcpServer].filter((value) => value !== undefined).length;
    if (named !== 1 || (serverTools !== undefined && mcpServer === undefined)) {
      throw new MeerkatError(
        "INVALID_ARGS",
        "grantTool needs exactly one of target.tool, target.family and target.mcpServer",
      );
    }
    const { durationMs, expiresAtMs } = window as { durationMs?: number; expiresAtMs?: number };
    if ((durationMs === undefined) === (expiresAtMs === undefined)) {
      throw new MeerkatError(
        "INVALID_ARGS",
        "grantTool needs exactly one of window.durationMs and window.expiresAtMs",
      );
    }
    let wireTarget: RpcGrantToolParams["target"];
    if (tool !== undefined) {
      wireTarget = { kind: "tool", name: tool };
    } else if (family !== undefined) {
      wireTarget = { kind: "family", family };
    } else {
      wireTarget =
        serverTools === undefined
          ? { kind: "mcp_server", server: mcpServer as string }
          : { kind: "mcp_server", server: mcpServer as string, tools: [...serverTools] };
    }
    const params: RpcGrantToolParams = {
      subject: toolGrantSubject(subject),
      target: wireTarget,
    };
    if (durationMs !== undefined) {
      params.duration_ms = durationMs;
    } else {
      params.expires_at_ms = expiresAtMs;
    }
    if (options?.reason !== undefined) params.reason = options.reason;
    if (options?.scope !== undefined) params.scope = { kind: options.scope };
    if (options?.decisionRef !== undefined) params.decision_ref = options.decisionRef;
    return this.request("tool_grants/grant", params);
  }

  /**
   * Ask for a grant of a subject's grant-gated tool name or tool family that
   * a person approves. The subject is a session id, or a mob member identity
   * (`{ mobId, identity }`), as for `grantTool`. `target` names exactly one
   * of `tool` and `family`, as for `grantTool`; `durationMs` bounds the grant
   * from its issuance, at most the server's maximum lifetime;
   * `options.scope` `"current_run"` also scopes it to the run the subject is
   * running now (an identity's: the run of the session its member holds on
   * the server). The server holds a
   * durable decision of kind `tool_grant.issue` and issues nothing: once a
   * person approves the decision, the server issues the grant under the id
   * the result names. The result is the request as a list shows it (status
   * `requested`) and its decision. A server whose persistence keeps no
   * durable decisions answers capability unavailable. Needs a Meerkat 0.9.11
   * or newer server: an older one answers method not found (`-32601`),
   * raised as an error that names the method.
   * Throws `INVALID_ARGS` unless the target names exactly one of `tool` and
   * `family`.
   */
  async requestToolGrant(
    subject: string | ToolGrantMemberSubject,
    target: { tool: string; family?: never } | { family: string; tool?: never },
    durationMs: number,
    options?: { reason?: string; scope?: "window" | "current_run" },
  ): Promise<RpcRequestToolGrantResult> {
    const { tool, family } = target as { tool?: string; family?: string };
    if ((tool === undefined) === (family === undefined)) {
      throw new MeerkatError(
        "INVALID_ARGS",
        "requestToolGrant needs exactly one of target.tool and target.family",
      );
    }
    const params: RpcRequestToolGrantParams = {
      subject: toolGrantSubject(subject),
      target:
        tool !== undefined
          ? { kind: "tool", name: tool }
          : { kind: "family", family: family as string },
      duration_ms: durationMs,
    };
    if (options?.scope !== undefined) params.scope = { kind: options.scope };
    if (options?.reason !== undefined) params.reason = options.reason;
    return this.request("tool_grants/request", params).catch(
      MeerkatClient.decisionMethodServed("tool_grants/request"),
    );
  }

  /**
   * Revoke a scoped tool grant before its deadline. Idempotent: revoking a
   * grant that already ended answers it as it stands, with `changed` false.
   */
  async revokeToolGrant(
    grantId: string,
    options?: { reason?: string },
  ): Promise<RpcRevokeToolGrantResult> {
    const params: RpcRevokeToolGrantParams = { grant_id: grantId };
    if (options?.reason !== undefined) params.reason = options.reason;
    return this.request("tool_grants/revoke", params);
  }

  /**
   * List a subject's scoped tool grants (a session id, or a mob member
   * identity `{ mobId, identity }`, whose retired history stays readable),
   * each due grant settled as expired first. Ended (expired, revoked or
   * run-ended) grants are listed only with `includeEnded`; `unreadable`
   * names any stored grant the server cannot read. For a member identity in
   * the mob's roster the result also carries `gate`: `running`, what the
   * member's live build gates and the names it ignored as not mounted
   * (`null` when no build of it is live on the server), and `next_build`,
   * the gate its next build resolves. The gate is advisory. On a 0.9.11 or
   * newer server that keeps durable decisions, the subject's grant requests
   * (`requestToolGrant`) follow its grants: open and approved ones as
   * `requested` and, with `includeEnded`, recently declined ones as
   * `declined`.
   */
  async listToolGrants(
    subject: string | ToolGrantMemberSubject,
    options?: { includeEnded?: boolean },
  ): Promise<RpcListToolGrantsResult> {
    const params: RpcListToolGrantsParams = {
      subject: toolGrantSubject(subject),
    };
    if (options?.includeEnded !== undefined) params.include_ended = options.includeEnded;
    return this.request("tool_grants/list", params);
  }

  /**
   * Read a page of the audit log of a subject's scoped tool grants (a
   * session id, or a mob member identity `{ mobId, identity }`), in sequence
   * order. While the result carries `next_sequence`, pass it as the next
   * page's `afterSequence`. A row the server cannot read is named in
   * `unreadable`.
   */
  async toolGrantAudit(
    subject: string | ToolGrantMemberSubject,
    options?: { afterSequence?: number; limit?: number },
  ): Promise<RpcToolGrantAuditResult> {
    const params: RpcToolGrantAuditParams = {
      subject: toolGrantSubject(subject),
    };
    if (options?.afterSequence !== undefined) params.after_sequence = options.afterSequence;
    if (options?.limit !== undefined) params.limit = options.limit;
    return this.request("tool_grants/audit", params);
  }

  /**
   * List a page of the server's durable decisions, in decision id order.
   * Every given filter must match; `requester` is a principal key. A page
   * holds 100 decisions unless `limit` asks for another size, at most 500.
   * While the result carries `next_after`, pass it as the next page's
   * `after`. A server whose persistence keeps no durable decisions answers
   * capability unavailable. Needs a Meerkat 0.9.11 or newer server: an
   * older one answers method not found (`-32601`), raised as a
   * `MeerkatError` that names the method.
   *
   * A list on the stdio connection this client opens is more than a read
   * when the server is a Unix build with local authorization: before it
   * answers, the server shows the connection's operator each decision of the
   * page that is open, waits for a human and is held for an approver id the
   * operator acts for (once per connection), and records each presentation.
   * Such a decision that opens while the connection is open is shown at
   * once, without a list. The server writes a `decision/notice` for each
   * decision it shows; this client drops those notices.
   */
  async listDecisions(options?: {
    kind?: string;
    phase?: RpcDecisionListParams["phase"];
    approverId?: string;
    requester?: string;
    after?: string;
    limit?: number;
  }): Promise<RpcDecisionListResult> {
    const params: RpcDecisionListParams = {};
    if (options?.kind !== undefined) params.kind = options.kind;
    if (options?.phase !== undefined) params.phase = options.phase;
    if (options?.approverId !== undefined) params.approver_id = options.approverId;
    if (options?.requester !== undefined) params.requester = options.requester;
    if (options?.after !== undefined) params.after = options.after;
    if (options?.limit !== undefined) params.limit = options.limit;
    return this.request("decision/list", params).catch(
      MeerkatClient.decisionMethodServed("decision/list"),
    );
  }

  /**
   * Read one durable decision, its expiry recorded once its deadline
   * passed. The held request is in the answer only with `includeRequest`.
   * Needs a Meerkat 0.9.11 or newer server: an older one answers method not
   * found (`-32601`), raised as a `MeerkatError` that names the method.
   */
  async getDecision(
    decisionId: string,
    options?: { includeRequest?: boolean },
  ): Promise<RpcDecisionResult> {
    const params: RpcDecisionGetParams = { decision_id: decisionId };
    if (options?.includeRequest) params.include_request = true;
    return this.request("decision/get", params).catch(
      MeerkatClient.decisionMethodServed("decision/get"),
    );
  }

  /**
   * Read a durable decision's rendering and its canonical parts for a part
   * size; without `maxPartBytes` the rendering is one part. Needs a Meerkat
   * 0.9.11 or newer server: an older one answers method not found
   * (`-32601`), raised as a `MeerkatError` that names the method.
   */
  async decisionRendering(
    decisionId: string,
    options?: { maxPartBytes?: number },
  ): Promise<RpcDecisionRenderingResult> {
    const params: RpcDecisionRenderingParams = { decision_id: decisionId };
    if (options?.maxPartBytes !== undefined) params.max_part_bytes = options.maxPartBytes;
    return this.request("decision/rendering", params).catch(
      MeerkatClient.decisionMethodServed("decision/rendering"),
    );
  }

  /**
   * Record what a host presenter showed of a durable decision: the audience,
   * the subject digest shown, the parts shown, the channel and message
   * references and the host clock reading `at_ms`; a summary a surface with
   * a size limit showed adds the `link` it carried (`reference` and
   * `served_digest`). It counts only when it shows every canonical part, or
   * its link served the held rendering, to the party that decides now. Needs
   * a Meerkat 0.9.11 or newer server: an older one answers method not found
   * (`-32601`), raised as a `MeerkatError` that names the method.
   */
  async presentDecision(
    decisionId: string,
    presentation: RpcDecisionPresentationRequest,
  ): Promise<RpcDecisionResult> {
    const params: RpcDecisionPresentParams = { decision_id: decisionId, presentation };
    return this.request("decision/present", params).catch(
      MeerkatClient.decisionMethodServed("decision/present"),
    );
  }

  /**
   * Withdraw an open durable decision as the host; a decision no longer
   * open is refused with the `not_open` decision refusal. Needs a Meerkat
   * 0.9.11 or newer server: an older one answers method not found
   * (`-32601`), raised as a `MeerkatError` that names the method.
   */
  async withdrawDecision(decisionId: string): Promise<RpcDecisionResult> {
    const params: RpcDecisionWithdrawParams = { decision_id: decisionId };
    return this.request("decision/withdraw", params).catch(
      MeerkatClient.decisionMethodServed("decision/withdraw"),
    );
  }

  /**
   * The `decision/*` methods need a 0.9.11 or newer server. The SDK sets no
   * contract floor for them: an older server answers method not found
   * (`-32601`), which already fails closed, in words that need not name the
   * method. Raise that answer as an error that names it.
   */
  private static decisionMethodServed(method: string): (error: unknown) => never {
    return (error: unknown) => {
      if (error instanceof MeerkatError && error.code === "-32601") {
        throw new MeerkatError(
          error.code,
          `${method} needs a Meerkat 0.9.11 or newer server: ${error.message}`,
          error.details,
        );
      }
      throw error;
    };
  }

  async listArtifacts(
    params: RpcArtifactListParams = {},
  ): Promise<RpcArtifactListResult> {
    return this.request("artifact/list", params);
  }

  async getArtifact(
    params: RpcArtifactIdParams,
  ): Promise<RpcArtifactRecord> {
    return this.request("artifact/get", params);
  }

  async downloadArtifact(
    params: RpcArtifactDownloadParams,
  ): Promise<RpcArtifactDownloadResult> {
    return this.request("artifact/download", params);
  }

  async latestEventCursor(
    params: RpcEventsLatestCursorParams,
  ): Promise<RpcEventsLatestCursorResult> {
    return this.request("events/latest_cursor", params);
  }

  async listEventsSince(
    params: RpcEventsListSinceParams,
  ): Promise<RpcEventsListSinceResult> {
    return this.request("events/list_since", params);
  }

  async eventSnapshot(
    params: RpcEventsSnapshotParams,
  ): Promise<RpcEventsSnapshotResult> {
    return this.request("events/snapshot", params);
  }

  async getModelsCatalog(): Promise<ModelsCatalog> {
    const result = await this.request("models/catalog", {});
    return MeerkatClient.parseModelsCatalog(result);
  }

  async createSchedule(request: CreateScheduleRequest): Promise<Schedule> {
    const result = await this.request("schedule/create", MeerkatClient.toWireCreateScheduleRequest(request));
    return MeerkatClient.parseSchedule(result);
  }

  async getSchedule(scheduleId: string): Promise<Schedule> {
    const result = await this.request("schedule/get", { schedule_id: scheduleId });
    return MeerkatClient.parseSchedule(result);
  }

  async listSchedules(_options?: ScheduleListOptions): Promise<Schedule[]> {
    const params: Record<string, unknown> = {};
    if (_options?.labels) params.labels = _options.labels;
    if (_options?.limit !== undefined) params.limit = _options.limit;
    if (_options?.offset !== undefined) params.offset = _options.offset;
    const result = await this.request("schedule/list", params);
    const data = MeerkatClient.requireRecord(
      result,
      "response",
      "Invalid schedule/list response",
    );
    const schedules = MeerkatClient.requireRecordArray(
      data.schedules,
      "Invalid schedule/list response: schedules",
    );
    return schedules.map((schedule) => MeerkatClient.parseSchedule(schedule));
  }

  async updateSchedule(request: UpdateScheduleRequest): Promise<Schedule> {
    const params = {
      schedule_id: request.scheduleId,
      ...MeerkatClient.toWireUpdateSchedulePatch(request.update),
    };
    const result = await this.request("schedule/update", params);
    return MeerkatClient.parseSchedule(result);
  }

  async pauseSchedule(scheduleId: string): Promise<Schedule> {
    const result = await this.request("schedule/pause", { schedule_id: scheduleId });
    return MeerkatClient.parseSchedule(result);
  }

  async resumeSchedule(scheduleId: string): Promise<Schedule> {
    const result = await this.request("schedule/resume", { schedule_id: scheduleId });
    return MeerkatClient.parseSchedule(result);
  }

  async deleteSchedule(scheduleId: string): Promise<Schedule> {
    const result = await this.request("schedule/delete", { schedule_id: scheduleId });
    return MeerkatClient.parseSchedule(result);
  }

  async listScheduleOccurrences(
    scheduleId: string,
    options?: ScheduleOccurrencesOptions,
  ): Promise<ScheduleOccurrencesResult> {
    const params: RpcScheduleOccurrencesParams = { schedule_id: scheduleId };
    if (options?.includeTerminal !== undefined) {
      params.include_terminal = options.includeTerminal;
    }
    const result = await this.request("schedule/occurrences", params);
    const data = MeerkatClient.requireRecord(
      result,
      "response",
      "Invalid schedule/occurrences response",
    );
    const occurrences = MeerkatClient.requireRecordArray(
      data.occurrences,
      "Invalid schedule/occurrences response: occurrences",
    ).map((occurrence) => MeerkatClient.parseScheduleOccurrence(occurrence));
    return { occurrences };
  }

  async listScheduleTools(): Promise<ScheduleToolsResult> {
    const result = await this.request("schedule/tools", {});
    const data = MeerkatClient.requireRecord(
      result,
      "response",
      "Invalid schedule/tools response",
    );
    const tools = MeerkatClient.requireRecordArray(
      data.tools,
      "Invalid schedule/tools response: tools",
    );
    return { tools };
  }

  async callScheduleTool(request: ScheduleToolCallRequest): Promise<Record<string, unknown>> {
    const result = await this.request("schedule/call", {
      name: request.name,
      arguments: request.arguments ?? {},
    });
    return MeerkatClient.requireRecord(
      result,
      "result",
      "Invalid schedule/call response",
    );
  }

  async getWorkGraphItem(
    itemId: string,
    options?: WorkGraphItemLookupOptions,
  ): Promise<WorkItem> {
    const params: WorkGraphIdParams = { id: itemId };
    if (options?.realmId !== undefined) {
      params.realm_id = options.realmId;
    }
    if (options?.namespace !== undefined) {
      params.namespace = options.namespace;
    }
    const result = await this.request("workgraph/get", params);
    return parseWorkItem(result);
  }

  async listWorkGraphItems(filter: WorkItemFilter = {}): Promise<WorkItemsResult> {
    const result = await this.request("workgraph/list", filter);
    const items: WorkItemsResult["items"] = MeerkatClient.requireRecordArray(
      result.items,
      "Invalid workgraph item list",
    ).map((entry) => parseWorkItem(entry));
    return { items };
  }

  async listReadyWorkGraphItems(filter: ReadyWorkFilter = {}): Promise<WorkItemsResult> {
    const result = await this.request("workgraph/ready", filter);
    const items: WorkItemsResult["items"] = MeerkatClient.requireRecordArray(
      result.items,
      "Invalid workgraph item list",
    ).map((entry) => parseWorkItem(entry));
    return { items };
  }

  async getWorkGraphSnapshot(
    filter: WorkGraphSnapshotFilter = {},
  ): Promise<WorkGraphSnapshot> {
    const result = await this.request("workgraph/snapshot", filter);
    return parseWorkGraphSnapshot(result);
  }

  async listWorkGraphEvents(filter: WorkGraphEventFilter = {}): Promise<WorkEventsResult> {
    const result = await this.request("workgraph/events", filter);
    const events: WorkEventsResult["events"] = MeerkatClient.requireRecordArray(
      result.events,
      "Invalid workgraph event list",
    ).map((entry) => parseWorkGraphEvent(entry));
    return { events };
  }

  /**
   * Read WorkGraph events with what the store recorded beside each.
   *
   * The same `workgraph/events` method that {@link listWorkGraphEvents}
   * reads, answered as a page of `WorkGraphEventRecord`: an event's own
   * members with its `actor` (the host's key of the caller whose call wrote
   * it) and, for an update that changed the item's labels, its
   * `previous_labels`. Both are absent where nothing was recorded, and on
   * every event of a server that predates them.
   */
  async listWorkGraphEventRecords(filter: WorkGraphEventFilter = {}): Promise<WorkGraphFeedPage> {
    const result = await this.request("workgraph/events", filter);
    return parseWorkGraphFeedPage(result);
  }

  async getWorkGraphGoalStatus(params: GoalStatusRequest): Promise<GoalStatusResult> {
    const result = await this.request("workgraph/goal/status", params);
    return parseGoalStatusResult(result);
  }

  async listWorkGraphAttention(
    params: AttentionListRequest = {},
  ): Promise<AttentionListResult> {
    const result = await this.request("workgraph/attention/list", params);
    return parseAttentionListResult(result);
  }

  /**
   * Read how WorkGraph waits and their wakes stand.
   *
   * With no params the answer lists, newest first, the waits that are still
   * waiting and the waits that owe a wake. `waiter` keeps the waits of one
   * waiter, `item_id` the waits on one item and `owed_only` the waits that
   * owe a wake. A wait that ended and owes nothing is read by its `wait_id`.
   * A row holds the wait's own facts: what it waits for, its deadline, how
   * it stands, and how each of its two wakes stands.
   */
  async listWorkGraphWaits(
    params: WorkWaitStatusRequest = {},
  ): Promise<WorkWaitStatusPage> {
    const result = await this.request("workgraph/waits", params);
    return parseWorkWaitStatusPage(result);
  }

  /**
   * Read one work order, as the party the host bound may have it.
   *
   * The RPC serves order reads only, each made for the party the HOST bound
   * on the server's WorkGraph service; no request names the party. It is
   * served where a host binds one (a gateway's own authenticated door, a mob
   * host for its members): a plain `rkat-rpc` binds none and refuses
   * `actor_required`. An order the party is no party of is refused
   * `order_not_found`, exactly as one that does not exist (an operator the
   * host marked reads any one order by its id).
   * {@link workOrderRefusal} reads the typed refusal from the thrown
   * `MeerkatError`.
   *
   * The order's `state` and `kind` and each party's `kind` are closed: a
   * value this SDK does not know fails the read (`INVALID_RESPONSE`). A
   * decision carries the key and digest of its input only where the reader
   * made that input.
   */
  async getWorkGraphOrder(orderId: string): Promise<WorkOrderRead> {
    const params: WorkOrderIdParams = { order_id: orderId };
    const result = await this.request("workgraph/orders/get", params);
    return parseWorkOrder(result);
  }

  /**
   * List one page of the bound party's work orders that the filter selects,
   * newest first.
   *
   * Only orders the party the host bound is a party of are ever listed,
   * whatever the filter names; `mine` narrows them to the part it plays
   * (`acceptor`, `offerer` or `holder`). `next_cursor` is set while orders
   * remain after the page: pass it back as the filter's `cursor`. Served
   * where a host binds a party, as {@link MeerkatClient.getWorkGraphOrder}:
   * a plain `rkat-rpc` refuses `actor_required`. Each order is read as that
   * method reads it.
   */
  async listWorkGraphOrders(filter: WorkOrderFilter = {}): Promise<WorkOrdersResult> {
    const result = await this.request("workgraph/orders/list", filter);
    return parseWorkOrdersResult(result);
  }

  /**
   * Read one responsibility of the responsibility register, as the party the
   * host bound takes part in it.
   *
   * Name the responsibility by its id (`{ responsibilityId }`) or by the
   * work item it stands for (`{ workId }`): exactly one of the two, and a
   * target that names both or neither throws `INVALID_ARGS` before anything
   * is sent. The readback is the whole of what stands: the responsibility
   * with its parties, the role the reader has (`reader_role`), what was
   * delegated, every operative ruling with its exceptions, every superseded
   * ruling with the one that replaced it, the lapsed, revoked, spent and
   * deleted rulings, and the proposals.
   *
   * The server binds the caller for all register calls. It is served where a
   * host binds one: a plain `rkat-rpc` binds none and refuses
   * `actor_required`. A responsibility the party takes no part in is refused
   * `responsibility_not_found`, exactly as one that does not exist.
   * {@link workRegisterRefusal} reads the typed refusal from the thrown
   * `MeerkatError`. The register is unstable: its names and shapes may
   * change in any release.
   *
   * The roles, the states, a ruling's verdict and each party's `kind` are
   * closed: a value this SDK does not know fails the read
   * (`INVALID_RESPONSE`). The source of a decision grant is kept as the
   * server sent it.
   */
  async readWorkGraphRegister(
    target: { responsibilityId: string } | { workId: string },
  ): Promise<WorkRegisterReadback> {
    return this.#registerClient.readWorkGraphRegister(target);
  }

  /**
   * Submit one keyed input as the party the host bound. Use
   * {@link MeerkatClient.forWorkRegister} with a participant connection.
   * Plain stdio refuses writes with `actor_required`. Use the responsibility
   * version from a fresh read for every step except opening a responsibility.
   * Retrying the same input with the same key returns its original receipt
   * while the caller can still read it. Reusing a key for a different input
   * returns a conflict and the step that owns the key. No retry is automatic.
   * {@link workRegisterRefusal} reads a refusal from the thrown MeerkatError.
   */
  async submitWorkGraphRegisterInput(params: WorkRegisterInputParams): Promise<WorkRegisterOutcome> {
    return this.#registerClient.submitWorkGraphRegisterInput(params);
  }

  /** Recheck a pinned decision with the host's current source. This grants no permission. */
  async citeWorkGraphInstruction(target: WorkRegisterCiteParams): Promise<WorkRegisterCitation> {
    return this.#registerClient.citeWorkGraphInstruction(target);
  }

  async subscribeSessionEvents(sessionId: string): Promise<EventSubscription<AgentEventEnvelope>> {
    return this.openEventSubscription(
      "session/stream_open",
      { session_id: sessionId },
      "session/stream_close",
      MeerkatClient.parseAgentEventEnvelope,
    );
  }

  async createMob(options: MobCreateOptions): Promise<Mob> {
    this.requireCapability("mob");
    const result = await this.request("mob/create", {
      definition: toWireMobDefinition(options.definition),
    });
    return new Mob(
      this,
      MeerkatClient.requireStringField(
        result,
        "mob_id",
        "Invalid mob/create response",
      ),
      MeerkatClient.requireStringField(
        result,
        "claim_token",
        "Invalid mob/create response",
      ),
    );
  }

  mob(mobId: string): Mob {
    return new Mob(this, mobId);
  }

  async listMobs(): Promise<MobSummary[]> {
    this.requireCapability("mob");
    const result = await this.request("mob/list", {});
    const mobs = MeerkatClient.requireRecordArray(result.mobs, "Invalid mob/list response");
    const context = "Invalid mob/list response entry";
    return mobs.map((mob) => {
      const summary: MobSummary = {
        mobId: MeerkatClient.requireStringField(mob, "mob_id", context),
        status: MeerkatClient.requireStringField(
          mob,
          "status",
          context,
        ),
      };
      const failure = MeerkatClient.parseMobLifecycleFailure(mob.failure, context);
      return failure === undefined ? summary : { ...summary, failure };
    });
  }

  /**
   * The typed failure of a `mob/list` row. Present means the mob's actor has
   * stopped; `status` is the last machine phase. Absent or `null` yields
   * `undefined`.
   */
  private static parseMobLifecycleFailure(
    raw: unknown,
    context: string,
  ): MobLifecycleFailure | undefined {
    if (raw === undefined || raw === null) {
      return undefined;
    }
    const failureContext = `${context}: failure`;
    const record = MeerkatClient.requireRecord(raw, "failure", context);
    const code = record.code;
    if (code !== undefined && code !== null && typeof code !== "string") {
      throw new MeerkatError("INVALID_RESPONSE", `${failureContext}: code must be a string`);
    }
    return {
      cause: MeerkatClient.requireStringField(record, "cause", failureContext),
      message: MeerkatClient.requirePresentStringField(record, "message", failureContext),
      ...(typeof code === "string" ? { code } : {}),
      ...(record.structured_data === undefined || record.structured_data === null
        ? {}
        : { structuredData: record.structured_data }),
    };
  }

  /**
   * List the persisted mobs whose stores did not restore, one `mob/list`
   * `quarantined` row each. A quarantined mob's store is kept exactly as
   * found and no actor runs for it; every call that addresses its id fails
   * with the `mob_quarantined` refusal (read it with `mobQuarantined`).
   * Re-attempt a restore after a repair with `mobRestoreRetry`. Empty when
   * every store restored.
   */
  async listQuarantinedMobs(): Promise<QuarantinedMobSummary[]> {
    this.requireCapability("mob");
    const result = await this.request("mob/list", {});
    const raw: unknown = result.quarantined;
    if (raw === undefined || raw === null) {
      return [];
    }
    const rows = MeerkatClient.requireRecordArray(raw, "Invalid mob/list response");
    const context = "Invalid mob/list quarantined entry";
    return rows.map((row) => {
      const code = MeerkatClient.optionalStringField(row, "code", context);
      return {
        mobId: MeerkatClient.requireStringField(row, "mob_id", context),
        quarantineClass: MeerkatClient.requireStringField(row, "class", context),
        retryable: MeerkatClient.requireBooleanField(row, "retryable", context),
        retrying:
          row.retrying === undefined
            ? false
            : MeerkatClient.requireBooleanField(row, "retrying", context),
        attempts:
          row.attempts === undefined
            ? 0
            : MeerkatClient.requireNonNegativeIntegerField(row, "attempts", context),
        message: MeerkatClient.requirePresentStringField(row, "message", context),
        ...(code === undefined ? {} : { code }),
        ...(row.structured_data === undefined || row.structured_data === null
          ? {}
          : { structuredData: row.structured_data }),
      };
    });
  }

  /**
   * Re-attempt the restore of a quarantined persisted mob, for example after
   * its store was repaired. Wraps the `mob/restore_retry` RPC: answers
   * `{mob_id, outcome}` with `outcome` `"restored"` (the mob is managed
   * again), `"held"` (a child mob held until its owner resolves),
   * `"settled"` (the store held no mob any more) or `"not_quarantined"`. A
   * re-attempt that fails rejects with the `mob_quarantined` refusal again
   * (read it with `mobQuarantined`), and the mob stays listed by
   * `listQuarantinedMobs` with its attempts counted.
   */
  async mobRestoreRetry(mobId: string): Promise<MobRestoreRetryResult> {
    const result = await this.request("mob/restore_retry", { mob_id: mobId });
    return result as unknown as MobRestoreRetryResult;
  }

  /**
   * Where a mob stands. Wraps the `mob/standing` RPC: answers
   * `{mob_id, standing, reason?, causes?, counts?, composed?}`. For a served mob
   * `standing` is `"busy"`, `"idle"`, `"finished"` (`reason` `"completed"`
   * or `"destroyed"`), `"closed"` (`reason` says why admission closed;
   * closed is not finished), `"stopped"` or `"unknown"`. `"idle"` is said
   * only on evidence: nothing is in flight and every piece of evidence the
   * observation reads was read, found nothing and held still. A quiet
   * running mob whose evidence was not all read answers `"unknown"`, and
   * `causes` names each piece that could not be read, could not be
   * validated or was lost. `counts` are the idle close's four counts, as
   * diagnostics: all four at zero is not by itself idle. A mob that is not
   * served answers why (`"dormant"`, `"loading"`, `"unloading"`, `"held"`,
   * `"quarantined"`, `"changed"`, `"set_incomplete"`, `"absent"`) without
   * counts; the read loads nothing. A mob whose actor does not answer within
   * the server's bound answers `"unknown"` with the cause
   * `"observation_timed_out"`. While a member of the mob owns a mob with
   * members of its own, the mob by itself answers `"unknown"` with the cause
   * `"owned_mob_members_unread"`; the host reads the mob together with the
   * mobs its members own or created and, when it could read them all,
   * answers `"idle"` when they are all quiet and nothing moved while they
   * were read, or `"busy"` when one of them is working. Such an
   * answer carries `composed`, with what the mob said by itself
   * (`own_standing`, `own_causes`), and its `counts` are still the mob's
   * own. An answer without `composed` is the mob's own, with one
   * exception: `"unknown"` with `"owned_mob_members_unread"` is also the
   * host's word when the mob by itself reads idle and a mob one of its
   * members created could not be read with it (it is not loaded, for
   * one). Read the causes of
   * an answer from its own `causes`: a composed answer has none, and
   * `composed.own_causes` are what the mob said by itself, not a reason why
   * the answer is unknown. The three vocabularies may grow: a word this SDK
   * does not know is returned as sent; treat it as unknown, never as idle,
   * with or without `composed`. Needs the console owner, as `mob/list`
   * does.
   */
  async mobStanding(mobId: string): Promise<MobStandingResult> {
    const result = await this.request("mob/standing", { mob_id: mobId });
    return result as unknown as MobStandingResult;
  }

  async mobStatus(mobId: string): Promise<{ mobId: string; status: string }> {
    const result = await this.request("mob/status", { mob_id: mobId });
    const context = "Invalid mob/status response";
    const record = MeerkatClient.requireRecord(result, "result", context);
    const status = MeerkatClient.requireStringField(record, "status", context);
    const responseMobId = MeerkatClient.requireStringField(record, "mob_id", context);
    return { mobId: responseMobId, status };
  }

  async listMobMembers(mobId: string): Promise<MobMember[]> {
    const result = await this.request("mob/members", { mob_id: mobId });
    const members = MeerkatClient.requireRecordArray(
      result.members,
      "Invalid mob/members response",
    );
    return members.map((member) => {
      const agentIdentity = String(member.agent_identity ?? "");
      const memberRef =
        typeof member.member_ref === "string" && member.member_ref.length > 0
          ? member.member_ref
          : undefined;
      if (!agentIdentity || !memberRef) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          "Invalid mob/members response: missing identity-native member fields",
        );
      }
      return {
        agentIdentity,
        memberRef,
        profile: MeerkatClient.requireStringField(
          member,
          "role",
          "Invalid mob/members response: missing role",
        ),
        peerId: member.peer_id != null ? String(member.peer_id) : undefined,
        externalPeerSpecs:
          member.external_peer_specs && typeof member.external_peer_specs === "object"
            ? Object.fromEntries(
                Object.entries(member.external_peer_specs as Record<string, unknown>).map(
                  ([key, value]) => [key, (value ?? {}) as Record<string, unknown>],
                ),
              )
            : undefined,
        runtimeMode: member.runtime_mode != null ? String(member.runtime_mode) : undefined,
        wiredTo: Array.isArray(member.wired_to)
          ? member.wired_to.map((peer) => String(peer))
          : undefined,
        labels: member.labels && typeof member.labels === "object"
          ? Object.fromEntries(
              Object.entries(member.labels as Record<string, unknown>).map(([key, value]) => [key, String(value)]),
            )
          : undefined,
        status:
          member.status != null
            ? MeerkatClient.parseWireMobMemberStatus(
                member.status,
                "Invalid mob/members response: invalid member status",
              )
            : undefined,
        error: member.error != null ? String(member.error) : undefined,
        isFinal: member.is_final != null ? Boolean(member.is_final) : undefined,
      };
    });
  }

  async sendMobMemberContent(
    mobId: string,
    agentIdentity: string,
    content: string | ContentBlock[],
    options?: MemberSendOptions,
  ): Promise<MemberDeliveryReceipt> {
    if (options?.idempotencyKey !== undefined) {
      this.requireCallerIdempotencyKeySupport();
    }
    const result = await this.request("mob/member_send", {
      mob_id: mobId,
      agent_identity: agentIdentity,
      content: toWireContentInput(content),
      handling_mode: options?.handlingMode,
      render_metadata: options?.renderMetadata,
      ...(options?.idempotencyKey !== undefined
        ? { idempotency_key: options.idempotencyKey }
        : {}),
    });
    const memberRef =
      typeof result.member_ref === "string" && result.member_ref.length > 0
        ? result.member_ref
        : undefined;
    if (!memberRef) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mob/member_send response: missing member_ref",
      );
    }
    const resolvedMobId = MeerkatClient.parseRequiredString(
      result.mob_id,
      "Invalid mob/member_send response: missing mob_id",
    );
    if (resolvedMobId !== mobId) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mob/member_send response: mob_id mismatch",
      );
    }
    const receipt: MemberDeliveryReceipt = {
      mobId: resolvedMobId,
      agentIdentity: MeerkatClient.parseRequiredString(
        result.agent_identity,
        "Invalid mob/member_send response: missing agent_identity",
      ),
      memberRef,
      handlingMode: MeerkatClient.parseWireHandlingMode(
        result.handling_mode,
        "Invalid mob/member_send response: missing or unknown handling_mode",
      ),
    };
    if (result.continuation !== undefined && result.continuation !== null) {
      receipt.continuation = MeerkatClient.parseMemberSendContinuation(result.continuation);
    } else if (options?.idempotencyKey !== undefined) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mob/member_send response: a keyed send answers its continuation",
      );
    }
    if (result.admission !== undefined && result.admission !== null) {
      receipt.admission = MeerkatClient.parseMemberInputAdmission(result.admission);
    }
    return receipt;
  }

  private static parseMemberInputAdmission(raw: unknown): MemberInputAdmission {
    const context = "Invalid mob/member_send response: invalid admission";
    if (typeof raw !== "object" || raw === null) {
      throw new MeerkatError("INVALID_RESPONSE", context);
    }
    const record = raw as Record<string, unknown>;
    if (
      typeof record.session_id !== "string"
      || record.session_id.length === 0
      || typeof record.input_id !== "string"
      || record.input_id.length === 0
    ) {
      throw new MeerkatError("INVALID_RESPONSE", context);
    }
    return { sessionId: record.session_id, inputId: record.input_id };
  }

  private static parseMemberSendContinuation(raw: unknown): MemberSendContinuation {
    const context = "Invalid mob/member_send response: invalid continuation";
    if (typeof raw !== "object" || raw === null) {
      throw new MeerkatError("INVALID_RESPONSE", context);
    }
    const record = raw as Record<string, unknown>;
    const status = record.status as Record<string, unknown> | undefined;
    if (
      typeof record.delivery_id !== "string"
      || record.delivery_id.length === 0
      || typeof record.committed_at_ms !== "number"
      || !Number.isInteger(record.committed_at_ms)
      || typeof status !== "object"
      || status === null
    ) {
      throw new MeerkatError("INVALID_RESPONSE", context);
    }
    let parsed: MemberSendContinuationStatus;
    switch (status.state) {
      case "pending":
        parsed = { state: "pending" };
        break;
      case "stranded":
        parsed = { state: "stranded" };
        break;
      case "admitted":
        if (typeof status.session_id !== "string" || typeof status.input_id !== "string") {
          throw new MeerkatError("INVALID_RESPONSE", context);
        }
        parsed = { state: "admitted", sessionId: status.session_id, inputId: status.input_id };
        break;
      case "refused":
        if (typeof status.reason !== "string") {
          throw new MeerkatError("INVALID_RESPONSE", context);
        }
        parsed = { state: "refused", reason: status.reason };
        break;
      default:
        throw new MeerkatError("INVALID_RESPONSE", context);
    }
    return {
      deliveryId: record.delivery_id,
      committedAtMs: record.committed_at_ms,
      status: parsed,
    };
  }

  async spawnMobMember(
    mobId: string,
    options: SpawnSpec,
  ): Promise<MobSpawnResult> {
    const result = await this.request("mob/spawn", mobSpawnPayload(mobId, options));
    const memberRef =
      typeof result.member_ref === "string" && result.member_ref.length > 0
        ? result.member_ref
        : undefined;
    if (!memberRef) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mob/spawn response: missing member_ref",
      );
    }
    return {
      mobId: MeerkatClient.parseRequiredString(
        result.mob_id,
        "Invalid mob/spawn response: missing mob_id",
      ),
      agentIdentity: MeerkatClient.parseRequiredString(
        result.agent_identity,
        "Invalid mob/spawn response: missing agent_identity",
      ),
      memberRef,
    };
  }

  async spawnMobMembers(
    mobId: string,
    specs: SpawnManySpec[],
  ): Promise<MobSpawnManyResultEntry[]> {
    const params: MobSpawnManyParams = {
      mob_id: mobId,
      specs: specs.map(mobSpawnManySpecPayload),
    };
    const result = await this.request(
      "mob/spawn_many",
      params,
    );
    if (!Array.isArray(result.results)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mob/spawn_many response: results must be a list",
      );
    }
    const entries = result.results as unknown[];
    return entries.map((entry) => {
      if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          "Invalid mob/spawn_many response: malformed result entry",
        );
      }
      const record = entry as Record<string, unknown>;
      const entryKeys = Object.keys(record);
      if (
        entryKeys.some((key) => key !== "status" && key !== "result") ||
        "ok" in record ||
        "error" in record ||
        "agent_identity" in record ||
        "member_ref" in record
      ) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          "Invalid mob/spawn_many response: legacy result carrier fields are not allowed",
        );
      }
      const status = record.status;
      const rawResult = record.result;
      if (status !== "spawned" && status !== "failed") {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          "Invalid mob/spawn_many response: invalid result status",
        );
      }
      if (!rawResult || typeof rawResult !== "object" || Array.isArray(rawResult)) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          "Invalid mob/spawn_many response: missing result payload",
        );
      }
      const resultRecord = rawResult as Record<string, unknown>;
      if (status === "spawned") {
        if (Object.keys(resultRecord).some((key) => key !== "agent_identity" && key !== "member_ref")) {
          throw new MeerkatError(
            "INVALID_RESPONSE",
            "Invalid mob/spawn_many response: spawned result has unknown fields",
          );
        }
        const agentIdentity = resultRecord.agent_identity;
        const memberRef = resultRecord.member_ref;
        if (typeof agentIdentity !== "string" || agentIdentity.length === 0) {
          throw new MeerkatError(
            "INVALID_RESPONSE",
            "Invalid mob/spawn_many response: spawned result missing agent_identity",
          );
        }
        if (typeof memberRef !== "string" || memberRef.length === 0) {
          throw new MeerkatError(
            "INVALID_RESPONSE",
            "Invalid mob/spawn_many response: spawned result missing member_ref",
          );
        }
        return {
          status,
          result: {
            agent_identity: agentIdentity,
            member_ref: memberRef,
          },
        };
      }
      if (
        Object.keys(resultRecord).some(
          (key) => key !== "cause" && key !== "message" && key !== "structured_data",
        )
      ) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          "Invalid mob/spawn_many response: failed result has unknown fields",
        );
      }
      const cause = resultRecord.cause;
      if (!isMobSpawnManyFailureCause(cause)) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          "Invalid mob/spawn_many response: failed result has invalid cause",
        );
      }
      const message = resultRecord.message;
      if (typeof message !== "string" || message.length === 0) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          "Invalid mob/spawn_many response: failed result missing message",
        );
      }
      return {
        status,
        result: {
          cause,
          message,
          structured_data: resultRecord.structured_data,
        },
      };
    });
  }

  async retireMobMember(mobId: string, agentIdentity: string): Promise<void> {
    await this.request("mob/retire", {
      mob_id: mobId,
      agent_identity: agentIdentity,
    });
  }

  /**
   * Retire a mob member (`mob/retire`) and resolve the answer.
   * `retireMobMember` makes the same call and resolves nothing.
   * `reporting_members` of the answer names the members whose dispatched
   * work reported to the retired member's session (members it seated with
   * its member tools). Their dispatches are refused until the host releases
   * each (`releaseMobMember`); the retire released none of them. Only
   * members of mobs the caller may list are named.
   */
  async retireMobMemberWithResult(
    mobId: string,
    agentIdentity: string,
  ): Promise<MobRetireMemberResult> {
    const result = await this.request("mob/retire", {
      mob_id: mobId,
      agent_identity: agentIdentity,
    });
    const context = "Invalid mob/retire response";
    if (typeof result.retired !== "boolean") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: missing retired`);
    }
    return {
      retired: result.retired,
      reporting_members: MeerkatClient.parseMobReportingMembers(
        result.reporting_members,
        context,
      ),
    };
  }

  /**
   * Release an idle member's live session in the host process
   * (`mob/release_member`). The member stays seated on its session,
   * generation and fence, and its next delivery wakes it on that session, as
   * its own operation owner. The member must be idle: one with work in
   * flight is refused with a retryable error and nothing is interrupted.
   *
   * `reporting_members` of the answer names the members whose dispatched
   * work reported to the released member's session. Their dispatches are
   * refused until the host releases each of them too, after this member;
   * this release released none of them. Only members of mobs the caller may
   * list are named.
   *
   * Without `expectedSessionId` the call is the ordinary release of the
   * member that holds the seat. With it the member is released only while it
   * is on that session; otherwise the call releases nobody and does nothing
   * else (`release` is `"stale"`).
   *
   * `release` of the answer says what the call did to the member:
   * `"released"` (its live session was closed, or the release set out to
   * close it and found it already gone or being closed by another call),
   * `"nothing_to_release"` (it held nothing live, or the host closes no
   * member) or `"stale"`.
   * `session_id` is that member's session, absent for `"stale"` and for a
   * caller that may not list the mob.
   *
   * `mob_kept` is true when this release recorded that the member's mob
   * stands although the session of the member that created it is archived;
   * such a mob is otherwise destroyed at the host's next start.
   * `keep_not_recorded` is present when the call went on to that record and
   * did not make it, with why (`reason`). It says what this call did not
   * record, nothing of what a later start does. On a mob that is running
   * the ordinary release made again records it.
   *
   * The words are read as the host sent them: a word this SDK does not know
   * is passed on, never read as released or as kept.
   */
  async releaseMobMember(
    mobId: string,
    agentIdentity: string,
    expectedSessionId?: string,
  ): Promise<MobReleaseMemberResult> {
    const result = await this.request("mob/release_member", {
      mob_id: mobId,
      agent_identity: agentIdentity,
      ...(expectedSessionId !== undefined ? { expected_session_id: expectedSessionId } : {}),
    });
    const context = "Invalid mob/release_member response";
    if (typeof result.mob_id !== "string" || typeof result.agent_identity !== "string") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: missing mob_id or agent_identity`);
    }
    if (typeof result.release !== "string") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: missing release`);
    }
    if (result.mob_kept !== undefined && typeof result.mob_kept !== "boolean") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: mob_kept is not a boolean`);
    }
    if (
      result.session_id !== undefined &&
      result.session_id !== null &&
      typeof result.session_id !== "string"
    ) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: session_id is not a string`);
    }
    const released: MobReleaseMemberResult = {
      mob_id: result.mob_id,
      agent_identity: result.agent_identity,
      release: result.release as MobReleaseMemberResult["release"],
      reporting_members: MeerkatClient.parseMobReportingMembers(
        result.reporting_members,
        context,
      ),
      mob_kept: result.mob_kept === true,
    };
    if (typeof result.session_id === "string") {
      released.session_id = result.session_id;
    }
    const keep = result.keep_not_recorded as { reason?: unknown } | null | undefined;
    if (keep !== undefined && keep !== null) {
      if (typeof keep !== "object" || typeof keep.reason !== "string") {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: keep_not_recorded carries no reason`,
        );
      }
      released.keep_not_recorded = {
        reason: keep.reason as NonNullable<
          MobReleaseMemberResult["keep_not_recorded"]
        >["reason"],
      };
    }
    return released;
  }

  /**
   * The `reporting_members` rows of a retire or a release answer. A host
   * that does not send the field answers no rows.
   */
  private static parseMobReportingMembers(raw: unknown, context: string): MobReportingMember[] {
    if (raw === undefined) {
      return [];
    }
    if (!Array.isArray(raw)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: reporting_members is not an array`);
    }
    return raw.map((row, index) => {
      const entry = MeerkatClient.requireRecord(row, `reporting_members[${index}]`, context);
      if (typeof entry.mob_id !== "string" || typeof entry.agent_identity !== "string") {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: reporting_members[${index}] is missing mob_id or agent_identity`,
        );
      }
      return { mob_id: entry.mob_id, agent_identity: entry.agent_identity };
    });
  }

  /**
   * Record (full-replace) a principal's control-scope grant
   * (`mob/grant_scopes`).
   */
  async grantMobScopes(
    mobId: string,
    principal: string,
    scopes: MobControlScope[],
    expiresAtMs?: number,
  ): Promise<MobGrantRecord> {
    const result = await this.request("mob/grant_scopes", {
      mob_id: mobId,
      principal,
      scopes,
      ...(expiresAtMs !== undefined ? { expires_at_ms: expiresAtMs } : {}),
    });
    const context = "Invalid mob/grant_scopes response";
    const record = MeerkatClient.requireRecord(result.record, "record", context);
    return MeerkatClient.decodeMobGrantRecord(record, context);
  }

  /**
   * Revoke scopes from a principal's grant (`mob/revoke_scopes`); omit
   * `scopes` to revoke the entire grant. Returns whether the grant record
   * was removed entirely — revoking never-granted scopes is an idempotent
   * no-op (`false`).
   */
  async revokeMobScopes(
    mobId: string,
    principal: string,
    scopes?: MobControlScope[],
  ): Promise<boolean> {
    const result = await this.request("mob/revoke_scopes", {
      mob_id: mobId,
      principal,
      ...(scopes !== undefined ? { scopes } : {}),
    });
    if (typeof result.removed !== "boolean") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mob/revoke_scopes response: missing removed",
      );
    }
    return result.removed;
  }

  /**
   * List raw control-scope grant records (`mob/grants`). Expired rows
   * preserve the generated `expires_at_ms` wire field verbatim.
   */
  async listMobGrants(mobId: string): Promise<MobGrantRecord[]> {
    const result = await this.request("mob/grants", { mob_id: mobId });
    const context = "Invalid mob/grants response";
    const grants = result.grants;
    if (!Array.isArray(grants)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: missing grants`);
    }
    return grants.map((entry) =>
      MeerkatClient.decodeMobGrantRecord(
        MeerkatClient.requireObject(entry, context),
        context,
      ),
    );
  }

  private static requireObject(
    value: unknown,
    context: string,
  ): Record<string, unknown> {
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: expected an object entry`,
      );
    }
    return value as Record<string, unknown>;
  }

  private static decodeMobGrantRecord(
    record: Record<string, unknown>,
    context: string,
  ): MobGrantRecord {
    const principal = MeerkatClient.requireStringField(
      record,
      "principal",
      context,
    );
    const scopes = record.scopes;
    if (
      !Array.isArray(scopes) ||
      scopes.some(
        (scope) =>
          typeof scope !== "string" ||
          !MOB_CONTROL_SCOPES.has(scope as MobControlScope),
      )
    ) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: record scopes must use the closed control-scope vocabulary`,
      );
    }
    let expiresAtMs: number | undefined;
    if (Object.prototype.hasOwnProperty.call(record, "expires_at_ms")) {
      expiresAtMs = MeerkatClient.requireNonNegativeIntegerField(
        record,
        "expires_at_ms",
        context,
      );
    }
    return {
      principal,
      scopes: scopes as MobControlScope[],
      ...(expiresAtMs !== undefined ? { expires_at_ms: expiresAtMs } : {}),
    };
  }

  // ─── Multi-host console verbs (phase 7, DEC-P7A-9) ────────────────────

  /** Read one member's durable tool declaration and fresh convergence. */
  async mobMemberToolDeclaration(
    mobId: string,
    agentIdentity: string,
  ): Promise<MobMemberToolDeclarationResult> {
    return this.request("mob/member_tool_declaration", {
      mob_id: mobId,
      agent_identity: agentIdentity,
    });
  }

  /** Apply one revision-fenced durable member-tool declaration. */
  async applyMobMemberToolDeclaration(
    mobId: string,
    agentIdentity: string,
    requestId: string,
    expectedIntentRevision: number,
    declaration: WireMemberToolDeclaration,
    convergence: WireIdentityConvergenceMode,
  ): Promise<MobApplyMemberToolDeclarationResult> {
    return this.request("mob/apply_member_tool_declaration", {
      mob_id: mobId,
      agent_identity: agentIdentity,
      request_id: requestId,
      expected_intent_revision: expectedIntentRevision,
      declaration,
      convergence,
    });
  }

  /** Adopt one already-realized member under an explicit expected-absent declaration. */
  async adoptMobMemberIdentityDeclaration(
    params: MobAdoptMemberIdentityDeclarationParams,
  ): Promise<MobAdoptMemberIdentityDeclarationResult> {
    return this.request("mob/adopt_member_identity_declaration", params);
  }

  /** Continue blocked identity convergence under exact revision fences. */
  async resolveMobIdentityConvergenceBlock(
    mobId: string,
    agentIdentity: string,
    requestId: string,
    expectedDesiredRevision: number,
    observedActiveRevision: number,
    convergence: WireIdentityConvergenceMode,
  ): Promise<MobResolveIdentityConvergenceBlockResult> {
    return this.request("mob/resolve_identity_convergence_block", {
      mob_id: mobId,
      agent_identity: agentIdentity,
      request_id: requestId,
      expected_desired_revision: expectedDesiredRevision,
      observed_active_revision: observedActiveRevision,
      convergence,
    });
  }

  /**
   * Read a mob member transcript page by identity (`mob/member_history`).
   * One shape local and remote; the envelope carries typed placement +
   * provenance facts.
   */
  async mobMemberHistory(
    mobId: string,
    agentIdentity: string,
    opts?: { fromIndex?: number; limit?: number },
  ): Promise<RpcMobMemberHistoryResult> {
    const result = await this.request("mob/member_history", {
      mob_id: mobId,
      agent_identity: agentIdentity,
      ...(opts?.fromIndex !== undefined ? { from_index: opts.fromIndex } : {}),
      ...(opts?.limit !== undefined ? { limit: opts.limit } : {}),
    });
    const context = "Invalid mob/member_history response";
    const page = MeerkatClient.requireRecord(result.page, "page", context);
    const messages = MeerkatClient.requireRecordArray(
      page.messages,
      `${context}: page.messages`,
    );
    messages.forEach((message, index) =>
      MeerkatClient.validateWireHistoryRow(
        message,
        `${context}: page.messages[${index}]`,
      ),
    );
    MeerkatClient.requireBooleanField(page, "complete", `${context}: page`);
    const fromIndex = MeerkatClient.requireNonNegativeIntegerField(
      page,
      "from_index",
      `${context}: page`,
    );
    const messageCount = MeerkatClient.requireNonNegativeIntegerField(
      page,
      "message_count",
      `${context}: page`,
    );
    const hasNextIndex = Object.prototype.hasOwnProperty.call(page, "next_index");
    if (hasNextIndex) {
      MeerkatClient.requireNonNegativeIntegerField(
        page,
        "next_index",
        `${context}: page`,
      );
    }
    const pageEnd = fromIndex + messages.length;
    if (pageEnd > messageCount) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: page ends beyond message_count`,
      );
    }
    const complete = page.complete as boolean;
    if (complete !== (pageEnd === messageCount)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: complete must match whether the page reaches message_count`,
      );
    }
    if (complete && hasNextIndex) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: complete page must not carry next_index`,
      );
    }
    if (!complete) {
      if (messages.length === 0) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: incomplete page must make progress`,
        );
      }
      if (!hasNextIndex || page.next_index !== pageEnd) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: incomplete page next_index must equal served end`,
        );
      }
    }
    MeerkatClient.requireNonNegativeIntegerField(result, "generation", context);
    const provenance = MeerkatClient.requireStringField(result, "provenance", context);
    if (provenance !== "host_claimed" && provenance !== "controlling_host_verified") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: unsupported provenance ${JSON.stringify(provenance)}`,
      );
    }
    const placement = MeerkatClient.optionalStringField(result, "placement", context);
    if (placement === "") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: placement must be non-empty`,
      );
    }
    return result as unknown as RpcMobMemberHistoryResult;
  }

  /**
   * Read one durable job of a mob member by member (`mob/member_job`).
   *
   * `memberRef` is the opaque handle returned by spawn and member-list
   * responses. A mob member's background shell jobs are recorded under its
   * mob's realm tag, which {@link jobsGet} does not read; this call reads
   * one such job, also after the member is retired. It answers only a job
   * whose origin session the mob's own records hold for that member. Every
   * other case (an unknown job, a job of another member or another mob, a
   * member or a mob that does not exist, a caller the mob does not let read
   * the member's history) rejects with the same `MeerkatError` that
   * {@link jobsGet} rejects with for an unknown job id. The caller's
   * principal must hold the mob's `ReadHistory` and `SubscribeEvents`
   * scopes. The answer holds `job`, as {@link jobsGet} answers it, and
   * `cancel_cause`: why the job's cancel was requested, where the request
   * named a cause (`"origin_session_archived"` where the archive of the
   * session that started the job was the first to ask it to end, from that
   * request on, before the job has ended as well as after). The vocabulary
   * may grow; a word this
   * SDK does not know is kept as it came. A server of an
   * earlier release answers it as an unknown method.
   */
  async mobMemberJob(memberRef: MobMemberRef, jobId: string): Promise<MobMemberJobResult> {
    const params: RpcMobMemberJobParams = {
      member_ref: memberRef,
      job_id: jobId,
    };
    return this.request("mob/member_job", params) as Promise<MobMemberJobResult>;
  }

  /** List tracked member hosts with bind phase and declared capabilities. */
  async mobHosts(mobId: string): Promise<RpcMobHostStatus[]> {
    const result = await this.request("mob/hosts", { mob_id: mobId });
    const hosts = result.hosts;
    if (!Array.isArray(hosts)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mob/hosts response: missing hosts",
      );
    }
    return hosts.map((row, index) =>
      MeerkatClient.parseMobHostStatus(
        row,
        `Invalid mob/hosts response: hosts[${index}]`,
      ),
    );
  }

  /** Outstanding cross-host route-install obligations. */
  async mobRouteInstalls(mobId: string): Promise<RpcMobRouteInstallsResult> {
    const result = await this.request("mob/route_installs", { mob_id: mobId });
    const context = "Invalid mob/route_installs response";
    const outstanding = MeerkatClient.requireRecordArray(
      result.outstanding,
      `${context}: outstanding`,
    );
    outstanding.forEach((row, index) =>
      MeerkatClient.parseRouteInstallObligation(
        row,
        `${context}: outstanding[${index}]`,
      ),
    );
    // Omitted on the wire when empty (and by servers that predate it).
    if (result.outstanding_external !== undefined) {
      const outstandingExternal = MeerkatClient.requireRecordArray(
        result.outstanding_external,
        `${context}: outstanding_external`,
      );
      outstandingExternal.forEach((row, index) =>
        MeerkatClient.parseExternalRouteInstallObligation(
          row,
          `${context}: outstanding_external[${index}]`,
        ),
      );
    }
    MeerkatClient.requireBooleanField(result, "complete", context);
    return result as unknown as RpcMobRouteInstallsResult;
  }

  /** Bind a member-host daemon from its binding descriptor. */
  async bindMobHost(
    mobId: string,
    descriptor: RpcWireHostBindingDescriptor,
  ): Promise<RpcMobBindHostResult> {
    const result = await this.request("mob/bind_host", {
      mob_id: mobId,
      descriptor,
    });
    const context = "Invalid mob/bind_host response";
    MeerkatClient.requireStringField(result, "host_id", context);
    MeerkatClient.requireNonNegativeIntegerField(result, "authority_epoch", context);
    const capabilities = MeerkatClient.parseMobHostCapabilities(
      result.capabilities,
      `${context}: capabilities`,
    );
    return { ...result, capabilities } as unknown as RpcMobBindHostResult;
  }

  /** Revoke a bound (or bind-requested) member host. */
  async revokeMobHost(
    mobId: string,
    hostId: string,
  ): Promise<RpcMobRevokeHostResult> {
    const result = await this.request("mob/revoke_host", {
      mob_id: mobId,
      host_id: hostId,
    });
    const context = "Invalid mob/revoke_host response";
    MeerkatClient.requireStringField(result, "host_id", context);
    MeerkatClient.requireStringArray(result.released_members, `${context}: released_members`);
    return result as unknown as RpcMobRevokeHostResult;
  }

  /** Hard-cancel a mob member; `reason` is required. */
  async hardCancelMobMember(
    mobId: string,
    agentIdentity: string,
    reason: string,
  ): Promise<boolean> {
    const result = await this.request("mob/hard_cancel_member", {
      mob_id: mobId,
      agent_identity: agentIdentity,
      reason,
    });
    if (typeof result.cancelled !== "boolean") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mob/hard_cancel_member response: missing cancelled",
      );
    }
    return result.cancelled;
  }

  /**
   * Stop one exact run of a mob member (run-fenced Stop). A stale `runId`
   * returns a `not_current` receipt and never interrupts newer work.
   */
  async stopMobMemberRun(
    mobId: string,
    agentIdentity: string,
    runId: string,
    reason: string,
  ): Promise<MobStopMemberRunResult> {
    const result = await this.request("mob/stop_member_run", {
      mob_id: mobId,
      agent_identity: agentIdentity,
      run_id: runId,
      reason,
    });
    const context = "Invalid mob/stop_member_run response";
    if (typeof result.mob_id !== "string" || typeof result.agent_identity !== "string") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: missing mob_id or agent_identity`);
    }
    return {
      mob_id: result.mob_id,
      agent_identity: result.agent_identity,
      receipt: MeerkatClient.parseRunStopReceipt(result.receipt, context),
    };
  }

  /**
   * Ask a live mob member's next compaction check to compact. The member is
   * not respawned and its compaction thresholds do not change. The outcome
   * is `requested`, or `already_requested` when a request no check consumed
   * yet was already recorded. A dormant member is refused, never woken.
   */
  async compactMobMember(
    mobId: string,
    agentIdentity: string,
  ): Promise<MobCompactMemberResult> {
    const result = await this.request("mob/compact_member", {
      mob_id: mobId,
      agent_identity: agentIdentity,
    });
    const context = "Invalid mob/compact_member response";
    if (typeof result.mob_id !== "string" || typeof result.agent_identity !== "string") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: missing mob_id or agent_identity`);
    }
    return {
      mob_id: result.mob_id,
      agent_identity: result.agent_identity,
      outcome: MeerkatClient.parseCompactionRequestOutcome(result.outcome, context),
    };
  }

  /**
   * Open a live realtime channel on a mob member. The member's mob checks
   * the member first, and the member's own live host serves the transport
   * or refuses it typed. A WebRTC bootstrap's offer is answered with
   * `liveWebrtcAnswer` on this connection.
   */
  async openMobMemberLive(
    mobId: string,
    agentIdentity: string,
    opts?: MobMemberLiveOpenOptions,
  ): Promise<RpcLiveOpenResult> {
    const result = await this.request("mob/member_live_open", {
      mob_id: mobId,
      agent_identity: agentIdentity,
      ...(opts?.turningMode !== undefined ? { turning_mode: opts.turningMode } : {}),
      ...(opts?.transport !== undefined ? { transport: opts.transport } : {}),
      ...(opts?.executionIdentity !== undefined
        ? { execution_identity: opts.executionIdentity }
        : {}),
    });
    return MeerkatClient.parseLiveOpenResult(
      result,
      "Invalid mob/member_live_open response",
    );
  }

  /** Close one named live channel on a mob member. */
  async closeMobMemberLive(
    mobId: string,
    agentIdentity: string,
    channelId: string,
  ): Promise<RpcLiveCloseResult> {
    const result = await this.request("mob/member_live_close", {
      mob_id: mobId,
      agent_identity: agentIdentity,
      channel_id: channelId,
    });
    return MeerkatClient.parseLiveCloseResult(result);
  }

  /** Read live channel status for a mob member. */
  async mobMemberLiveStatus(
    mobId: string,
    agentIdentity: string,
    channelId?: string,
  ): Promise<RpcLiveStatusResult> {
    const result = await this.request("mob/member_live_status", {
      mob_id: mobId,
      agent_identity: agentIdentity,
      ...(channelId !== undefined ? { channel_id: channelId } : {}),
    });
    return MeerkatClient.parseLiveStatusResult(
      result,
      "Invalid mob/member_live_status response",
    );
  }

  /** Drive one turn-level live control verb on a member channel. */
  async controlMobMemberLive(
    mobId: string,
    agentIdentity: string,
    channelId: string,
    verb: RpcBridgeLiveControlVerb,
  ): Promise<RpcBridgeLiveControlOutcome> {
    const result = await this.request("mob/member_live_control", {
      mob_id: mobId,
      agent_identity: agentIdentity,
      channel_id: channelId,
      verb,
    });
    const context = "Invalid mob/member_live_control response";
    const resultVerb = MeerkatClient.requireStringField(result, "verb", context);
    const status = MeerkatClient.requireStringField(result, "status", context);
    const expectedStatus: Record<string, string> = {
      commit_input: "committed",
      interrupt: "interrupted",
      truncate: "truncated",
      refresh: "queued",
    };
    if (expectedStatus[resultVerb] !== status || resultVerb !== verb.verb) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: mismatched verb/status outcome`,
      );
    }
    return result as unknown as RpcBridgeLiveControlOutcome;
  }

  async respawnMobMember(
    mobId: string,
    agentIdentity: string,
    initialMessage?: string | ContentBlock[],
  ): Promise<{
    status: "completed" | "topology_restore_failed";
    receipt: {
      agentIdentity: string;
      memberRef: MobMemberRef;
    };
    failedPeerIds?: string[];
  }> {
    const result = await this.request("mob/respawn", {
      mob_id: mobId,
      agent_identity: agentIdentity,
      initial_message:
        initialMessage === undefined ? undefined : toWireContentInput(initialMessage),
    });
    const respawnContext = "Invalid mob/respawn response";
    const respawnRecord = MeerkatClient.requireRecord(result, "result", respawnContext);
    const status = MeerkatClient.requireStringField(
      respawnRecord,
      "status",
      respawnContext,
    );
    if (status !== "completed" && status !== "topology_restore_failed") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mob/respawn response: invalid status",
      );
    }
    const rawFailed = Array.isArray(result.failed_peer_ids)
      ? result.failed_peer_ids
      : [];
    const receipt = result.receipt as Record<string, unknown> | undefined;
    if (!receipt || typeof receipt !== "object") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mob/respawn response: missing receipt",
      );
    }
    const memberRef =
      typeof receipt.member_ref === "string" && receipt.member_ref.length > 0
        ? receipt.member_ref
        : undefined;
    if (!memberRef) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mob/respawn response: receipt missing member_ref",
      );
    }
    return {
      status,
      receipt: {
        agentIdentity:
          receipt.identity != null ? String(receipt.identity) : agentIdentity,
        memberRef,
      },
      failedPeerIds: rawFailed.map((peerId) => String(peerId)),
    };
  }

  async forceCancelMobMember(mobId: string, agentIdentity: string): Promise<void> {
    await this.request("mob/force_cancel", {
      mob_id: mobId,
      agent_identity: agentIdentity,
    });
  }

  async mobTurnStart(
    mobId: string,
    agentIdentity: string,
    prompt: ContentInput,
    options?: MobTurnStartOptions,
  ): Promise<Record<string, unknown>> {
    this.requireReasoningEffortSupport(options?.reasoningEffort);
    const payload = mobTurnStartPayload(mobId, agentIdentity, prompt, options);
    // A non-streaming member turn: opt out of its session/event copies, as
    // `optOutOfTurnSessionEvents` does for `turn/start`.
    if (this.serverContractAtLeast([0, 9, 5])) {
      payload.session_events = false;
    }
    return await this.request("mob/turn_start", payload);
  }

  /**
   * Read what a mob member was sent (`mob/member_inbox`). See
   * `Mob.memberInbox`.
   */
  async mobMemberInbox(
    mobId: string,
    agentIdentity: string,
    options?: { endedTail?: number },
  ): Promise<MobMemberInboxResult> {
    const params: RpcMobMemberInboxParams = {
      mob_id: mobId,
      agent_identity: agentIdentity,
    };
    // An ended tail that is `undefined` or `null` is left to the server.
    const endedTail = options?.endedTail;
    if (endedTail !== undefined && endedTail !== null) {
      params.ended_tail = endedTail;
    }
    const result = await this.request("mob/member_inbox", params);
    return parseMemberInbox(result, "Invalid mob/member_inbox response");
  }

  async mobMemberStatus(
    mobId: string,
    agentIdentity: string,
  ): Promise<MobMemberSnapshot> {
    const params: MobMemberParams = {
      mob_id: mobId,
      agent_identity: agentIdentity,
    };
    const result = await this.request("mob/member_status", params);
    const snapshot: MobMemberSnapshot = {
      status: MeerkatClient.parseWireMobMemberStatus(
        result.status,
        "Invalid mob/member_status response: missing or invalid status",
      ),
      // The opaque member handle is runtime-owned: read it from the payload
      // rather than synthesizing it client-side from {mobId, agentIdentity}.
      memberRef: MeerkatClient.requireStringField(
        result,
        "member_ref",
        "Invalid mob/member_status response",
      ),
      outputPreview: result.output_preview != null ? String(result.output_preview) : undefined,
      error: result.error != null ? String(result.error) : undefined,
      tokensUsed: MeerkatClient.requireNonNegativeIntegerField(
        result,
        "tokens_used",
        "Invalid mob/member_status response",
      ),
      isFinal: MeerkatClient.requireBooleanField(
        result,
        "is_final",
        "Invalid mob/member_status response",
      ),
      peerConnectivity: MeerkatClient.parseMobPeerConnectivity(
        result.peer_connectivity,
        "Invalid mob/member_status response",
      ),
      resolvedCapabilities: MeerkatClient.parseResolvedModelCapabilities(
        result.resolved_capabilities,
      ),
      currentSessionId:
        typeof result.current_session_id === "string" && result.current_session_id.length > 0
          ? result.current_session_id
          : undefined,
    };
    if (result.kickoff !== undefined && result.kickoff !== null) {
      snapshot.kickoff = MeerkatClient.requireRecord(
        result.kickoff,
        "kickoff",
        "Invalid mob/member_status response",
      );
    }
    if (Object.prototype.hasOwnProperty.call(result, "external_member")) {
      snapshot.externalMember = result.external_member;
    }
    if (result.progress !== undefined && result.progress !== null) {
      snapshot.progress = MeerkatClient.parseMemberProgressSnapshot(
        result.progress,
        "Invalid mob/member_status response",
      );
    }
    snapshot.placement = MeerkatClient.optionalStringField(
      result,
      "placement",
      "Invalid mob/member_status response",
    );
    snapshot.controlReachability = MeerkatClient.parseWireReachability(
      result.control_reachability,
      "control_reachability",
    );
    snapshot.commsReachability = MeerkatClient.parseWireReachability(
      result.comms_reachability,
      "comms_reachability",
    );
    if (result.last_seen_ms != null) {
      snapshot.lastSeenMs = MeerkatClient.requireNonNegativeIntegerField(
        result,
        "last_seen_ms",
        "Invalid mob/member_status response",
      );
    }
    snapshot.freshnessReason = MeerkatClient.optionalStringField(
      result,
      "freshness_reason",
      "Invalid mob/member_status response",
    );
    snapshot.lifecycleCapabilities = MeerkatClient.parseMemberLifecycleCapabilities(
      result.lifecycle_capabilities,
    );
    snapshot.nonPortableDisabled = MeerkatClient.parseNonPortableDisabled(
      result.non_portable_disabled,
    );
    const previewUnavailable = MeerkatClient.parseWireMemberPreviewUnavailable(
      result.preview_unavailable,
      "Invalid mob/member_status response",
    );
    if (previewUnavailable !== undefined) {
      snapshot.previewUnavailable = previewUnavailable;
    }
    const registrationRefusal = MeerkatClient.parseWireMemberRegistrationRefusal(
      result.registration_refusal,
      "Invalid mob/member_status response",
    );
    if (registrationRefusal !== undefined) {
      snapshot.registrationRefusal = registrationRefusal;
    }
    const custodyDeferred = MeerkatClient.parseWireMemberCustodyDeferral(
      result.custody_deferred,
      "Invalid mob/member_status response",
    );
    if (custodyDeferred !== undefined) {
      snapshot.custodyDeferred = custodyDeferred;
    }
    return snapshot;
  }

  /**
   * Point-in-time aggregate of a mob's status plus its member list.
   * Wraps the `mob/snapshot` RPC.
   */
  async mobSnapshot(mobId: string): Promise<{
    mobId: string;
    status: string;
    members: unknown[];
  }> {
    const result = await this.request("mob/snapshot", { mob_id: mobId });
    const snapshotRecord = MeerkatClient.requireRecord(
      result,
      "result",
      "Invalid mob/snapshot response",
    );
    if (!Array.isArray(result.members)) {
      throw new Error("Invalid mob/snapshot response: missing members");
    }
    return {
      mobId: MeerkatClient.requireStringField(
        result,
        "mob_id",
        "Invalid mob/snapshot response: missing mob_id",
      ),
      status: MeerkatClient.requireStringField(
        snapshotRecord,
        "status",
        "Invalid mob/snapshot response: missing status",
      ),
      members: result.members,
    };
  }

  /**
   * Destroy a mob and surface the structured `MobDestroyReport`.
   * Wraps the `mob/destroy` RPC. Unlike `mob/lifecycle`
   * with `action: "destroy"`, this dedicated endpoint has a predictable
   * response shape that does not require branching on an action string.
   * A refusal `kind` this SDK does not know reads as `{ kind: "unknown" }`.
   * A destroy that did not finish rejects with code
   * `mob_destroy_incomplete`; `mobDestroyIncompleteReport(err)` reads its
   * report.
   */
  async mobDestroy(mobId: string): Promise<{
    mobId: string;
    ok: boolean;
    destroyReport: WireMobDestroyReport;
  }> {
    const result = await this.request("mob/destroy", { mob_id: mobId });
    if (
      typeof result.ok !== "boolean" ||
      !result.destroy_report ||
      typeof result.destroy_report !== "object"
    ) {
      throw new Error(
        "Invalid mob/destroy response: missing ok or destroy_report",
      );
    }
    const destroyReport = parseMobDestroyReport(result.destroy_report);
    if (destroyReport === undefined) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mob/destroy response: malformed destroy_report",
      );
    }
    return {
      mobId: MeerkatClient.requireStringField(
        result,
        "mob_id",
        "Invalid mob/destroy response: missing mob_id",
      ),
      ok: result.ok,
      destroyReport,
    };
  }

  /**
   * Rotate the supervisor bridge for all members of a mob.
   * Wraps the `mob/rotate_supervisor` RPC. Returns the
   * full `SupervisorRotationReport` so operators can inspect per-member
   * rotation outcomes instead of getting a bare `ok: true`.
   */
  async mobRotateSupervisor(mobId: string): Promise<MobRotateSupervisorResult> {
    const result = await this.request("mob/rotate_supervisor", { mob_id: mobId });
    return result as unknown as MobRotateSupervisorResult;
  }

  /**
   * Claim a mob's member callback route for this connection.
   * Wraps the `mob/claim_callback_route` RPC. A mob restored after a restart,
   * or one whose owning connection closed, has no callback route: its
   * members' callback tools fail `tool_unavailable` until a connection claims
   * it with the mob's claim token, the one `createMob` returned to its
   * creator (`Mob.claimToken`); a lost token cannot be minted again, so a
   * creator that must claim after a restart persists it (destroying and
   * creating the mob again is the only recovery). After the claim, its live
   * and future members call the tools this connection registered. A claim is refused with
   * `-32002`, its reason in `data.reason`: `claim_token_mismatch` for another
   * token, `not_claimable` for a mob created without one, and
   * `held_by_open_connection` while the connection that holds the route is
   * still open.
   */
  async mobClaimCallbackRoute(
    mobId: string,
    claimToken: string,
  ): Promise<MobClaimCallbackRouteResult> {
    const result = await this.request("mob/claim_callback_route", {
      mob_id: mobId,
      claim_token: claimToken,
    });
    MeerkatClient.requireStringField(
      result,
      "mob_id",
      "Invalid mob/claim_callback_route response",
    );
    return result as unknown as MobClaimCallbackRouteResult;
  }

  /**
   * Submit a unit of work to a mob member through the work lane.
   * Wraps the `mob/submit_work` RPC. Work lane was
   * Rust-only prior to this; `origin` is `"external"` for
   * user-originated turns and `"internal"` for mob-orchestration work.
   * When `workRef` is omitted the server generates a fresh UUID.
   * `injectedContext` carries host-attached ambient context delivered as
   * separate typed transcript messages immediately before the work content
   * (queue-mode turn-driven delivery only; steer and autonomous-inbox
   * dispatch reject it fail-closed).
   */
  async mobSubmitWork(args: {
    memberRef: string;
    content: ContentInput;
    workRef?: string;
    origin?: "external" | "internal";
    injectedContext?: ContentInput[];
    transientTurnContext?: string;
    objectiveId?: string;
  }): Promise<{ mobId: string; workRef: string; memberRef: string; objectiveId?: string }> {
    const params: RpcMobSubmitWorkParams = {
      member_ref: args.memberRef,
      content: toWireContentInput(args.content),
      origin: args.origin ?? "external",
    };
    if (args.workRef !== undefined) {
      params.work_ref = args.workRef;
    }
    if (args.injectedContext !== undefined && args.injectedContext.length > 0) {
      params.injected_context = args.injectedContext.map(toWireContentInput);
    }
    if (args.transientTurnContext !== undefined) {
      params.transient_turn_context = args.transientTurnContext;
    }
    if (args.objectiveId !== undefined) {
      params.objective_id = args.objectiveId;
    }
    const result = await this.request("mob/submit_work", params);
    return {
      mobId: MeerkatClient.requireStringField(
        result,
        "mob_id",
        "Invalid mob/submit_work response: missing mob_id",
      ),
      workRef: MeerkatClient.requireStringField(
        result,
        "work_ref",
        "Invalid mob/submit_work response: missing work_ref",
      ),
      memberRef: MeerkatClient.requireStringField(
        result,
        "member_ref",
        "Invalid mob/submit_work response: missing member_ref",
      ),
      ...(typeof result.objective_id === "string"
        ? { objectiveId: result.objective_id }
        : {}),
    };
  }

  /** Conclude a machine-owned kickoff objective for a pre-addressed member. */
  async mobConcludeObjective(args: {
    memberRef: string;
    objectiveId: string;
    outcome: string;
  }): Promise<MobConcludeObjectiveResult> {
    const params: MobConcludeObjectiveParams = {
      member_ref: args.memberRef,
      objective_id: args.objectiveId,
      outcome: args.outcome,
    };
    const result = await this.request("mob/conclude_objective", params);
    return {
      member_ref: MeerkatClient.requireStringField(result, "member_ref", "Invalid mob/conclude_objective response"),
      objective_id: MeerkatClient.requireStringField(result, "objective_id", "Invalid mob/conclude_objective response"),
      concluded: MeerkatClient.requireBooleanField(result, "concluded", "Invalid mob/conclude_objective response"),
    };
  }

  /**
   * Always refused: the server does not cancel one unit of work.
   * Wraps the `mob/cancel_work` RPC. The server refuses every call and
   * cancels nothing; the submitted unit runs on. The returned promise
   * rejects with a `MeerkatError`, with `code` `"-32602"` for an otherwise
   * valid call. To cancel all of a member's work, use
   * {@link mobCancelAllWork}.
   */
  async mobCancelWork(mobId: string, workRef: string): Promise<{ ok: boolean }> {
    const result = await this.request("mob/cancel_work", {
      mob_id: mobId,
      work_ref: workRef,
    });
    const context = "Invalid mob/cancel_work response";
    MeerkatClient.requireStringField(result, "mob_id", context);
    const ok = MeerkatClient.requireBooleanField(result, "ok", context);
    return { ok };
  }

  /**
   * Cancel all in-flight work for a specific mob member.
   * Wraps the `mob/cancel_all_work` RPC.
   */
  async mobCancelAllWork(args: {
    memberRef: string;
  }): Promise<{ ok: boolean }> {
    const result = await this.request("mob/cancel_all_work", {
      member_ref: args.memberRef,
    });
    const context = "Invalid mob/cancel_all_work response";
    MeerkatClient.requireStringField(result, "mob_id", context);
    const ok = MeerkatClient.requireBooleanField(result, "ok", context);
    return { ok };
  }

  async waitMobKickoff(
    mobId: string,
    options?: MobKickoffWaitOptions,
  ): Promise<MobKickoffMemberSnapshot[]> {
    const params: RpcMobWaitParams = { mob_id: mobId };
    if (options?.memberIds !== undefined) {
      params.member_ids = options.memberIds;
    }
    if (options?.timeoutMs !== undefined) {
      params.timeout_ms = options.timeoutMs;
    }
    const result = await this.request("mob/wait_kickoff", params);
    const members = MeerkatClient.requireRecordArray(
      result.members,
      "Invalid mob/wait_kickoff response",
    );
    return members.map((member) => {
      const agentIdentity = String(member.agent_identity ?? "");
      if (!agentIdentity) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          "Invalid mob/wait_kickoff response: member missing agent_identity",
        );
      }
      const status = MeerkatClient.requireStringField(
        member,
        "status",
        "Invalid mob/wait_kickoff response",
      );
      const tokensUsed = MeerkatClient.requireNonNegativeIntegerField(
        member,
        "tokens_used",
        "Invalid mob/wait_kickoff response",
      );
      const isFinal = MeerkatClient.requireBooleanField(
        member,
        "is_final",
        "Invalid mob/wait_kickoff response",
      );
      const previewUnavailable = MeerkatClient.parseWireMemberPreviewUnavailable(
        member.preview_unavailable,
        "Invalid mob/wait_kickoff response",
      );
      const registrationRefusal = MeerkatClient.parseWireMemberRegistrationRefusal(
        member.registration_refusal,
        "Invalid mob/wait_kickoff response",
      );
      const custodyDeferred = MeerkatClient.parseWireMemberCustodyDeferral(
        member.custody_deferred,
        "Invalid mob/wait_kickoff response",
      );
      return {
        agentIdentity,
        status,
        outputPreview:
          member.output_preview != null ? String(member.output_preview) : undefined,
        error: member.error != null ? String(member.error) : undefined,
        tokensUsed,
        isFinal,
        peerConnectivity: MeerkatClient.parseMobPeerConnectivity(
          member.peer_connectivity,
          "Invalid mob/wait_kickoff response",
        ),
        ...(previewUnavailable !== undefined ? { previewUnavailable } : {}),
        ...(registrationRefusal !== undefined ? { registrationRefusal } : {}),
        ...(custodyDeferred !== undefined ? { custodyDeferred } : {}),
      };
    });
  }

  async waitMobReady(
    mobId: string,
    options?: MobReadyWaitOptions,
  ): Promise<MobReadyMemberSnapshot[]> {
    const params: RpcMobWaitParams = { mob_id: mobId };
    if (options?.memberIds !== undefined) {
      params.member_ids = options.memberIds;
    }
    if (options?.timeoutMs !== undefined) {
      params.timeout_ms = options.timeoutMs;
    }
    const result = await this.request("mob/wait_ready", params);
    const members = MeerkatClient.requireRecordArray(
      result.members,
      "Invalid mob/wait_ready response",
    );
    return members.map((member) => {
      const agentIdentity = String(member.agent_identity ?? "");
      if (!agentIdentity) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          "Invalid mob/wait_ready response: member missing agent_identity",
        );
      }
      const status = MeerkatClient.requireStringField(
        member,
        "status",
        "Invalid mob/wait_ready response",
      );
      const tokensUsed = MeerkatClient.requireNonNegativeIntegerField(
        member,
        "tokens_used",
        "Invalid mob/wait_ready response",
      );
      const isFinal = MeerkatClient.requireBooleanField(
        member,
        "is_final",
        "Invalid mob/wait_ready response",
      );
      const previewUnavailable = MeerkatClient.parseWireMemberPreviewUnavailable(
        member.preview_unavailable,
        "Invalid mob/wait_ready response",
      );
      const registrationRefusal = MeerkatClient.parseWireMemberRegistrationRefusal(
        member.registration_refusal,
        "Invalid mob/wait_ready response",
      );
      const custodyDeferred = MeerkatClient.parseWireMemberCustodyDeferral(
        member.custody_deferred,
        "Invalid mob/wait_ready response",
      );
      return {
        agentIdentity,
        status,
        outputPreview:
          member.output_preview != null ? String(member.output_preview) : undefined,
        error: member.error != null ? String(member.error) : undefined,
        tokensUsed,
        isFinal,
        peerConnectivity: MeerkatClient.parseMobPeerConnectivity(
          member.peer_connectivity,
          "Invalid mob/wait_ready response",
        ),
        ...(previewUnavailable !== undefined ? { previewUnavailable } : {}),
        ...(registrationRefusal !== undefined ? { registrationRefusal } : {}),
        ...(custodyDeferred !== undefined ? { custodyDeferred } : {}),
      };
    });
  }

  async wait_mob_kickoff(
    mobId: string,
    options?: MobKickoffWaitOptions,
  ): Promise<MobKickoffMemberSnapshot[]> {
    return this.waitMobKickoff(mobId, options);
  }

  async wait_mob_ready(
    mobId: string,
    options?: MobReadyWaitOptions,
  ): Promise<MobReadyMemberSnapshot[]> {
    return this.waitMobReady(mobId, options);
  }

  async spawnMobHelper(
    mobId: string,
    prompt: string,
    options: MobHelperOptions,
  ): Promise<MobHelperResult> {
    const roleName = options?.roleName ?? options?.profileName;
    const result = await this.request("mob/spawn_helper", {
      mob_id: mobId,
      prompt,
      result_label: options.resultLabel,
      max_text_bytes: options.maxTextBytes,
      agent_identity: options?.agentIdentity,
      role_name: roleName,
      model_override: options?.modelOverride,
      auth_binding: options?.authBinding,
      runtime_mode: options?.runtimeMode,
      backend: options?.backend,
    });
    return MeerkatClient.parseMobHelperResult(
      result,
      "Invalid mob/spawn_helper response",
    );
  }

  async forkMobHelper(
    mobId: string,
    sourceMemberId: string,
    prompt: string,
    options: MobForkHelperOptions,
  ): Promise<MobHelperResult> {
    const roleName = options?.roleName ?? options?.profileName;
    const result = await this.request("mob/fork_helper", {
      mob_id: mobId,
      source_member_id: sourceMemberId,
      prompt,
      result_label: options.resultLabel,
      max_text_bytes: options.maxTextBytes,
      agent_identity: options?.agentIdentity,
      role_name: roleName,
      model_override: options?.modelOverride,
      auth_binding: options?.authBinding,
      fork_context: options?.forkContext,
      runtime_mode: options?.runtimeMode,
      backend: options?.backend,
    });
    return MeerkatClient.parseMobHelperResult(
      result,
      "Invalid mob/fork_helper response",
    );
  }

  /**
   * Fork a member's session at a message boundary into a new member. The new
   * member `agentIdentity` holds the source's messages before
   * `options.messageIndex` (its committed end when absent) and takes the
   * source member's profile and runtime mode unless named. A source whose
   * turn is in flight is refused with `SESSION_BUSY`, and nothing is seated.
   */
  async forkMobMember(
    mobId: string,
    sourceMemberId: string,
    agentIdentity: string,
    options?: MobForkMemberOptions,
  ): Promise<RpcMobForkMemberResult> {
    const params: RpcMobForkMemberParams = {
      mob_id: mobId,
      source_member_id: sourceMemberId,
      agent_identity: agentIdentity,
    };
    if (options?.messageIndex != null) params.message_index = options.messageIndex;
    if (options?.profile != null) params.profile = options.profile;
    if (options?.runtimeMode != null) params.runtime_mode = options.runtimeMode;
    const result = (await this.request("mob/fork_member", params)) as unknown as Record<
      string,
      unknown
    >;
    const context = "Invalid mob/fork_member response";
    for (const field of ["agent_identity", "member_ref", "session_id", "source_session_id"]) {
      if (typeof result[field] !== "string" || result[field] === "") {
        throw new MeerkatError("INVALID_RESPONSE", `${context}: missing ${field}`);
      }
    }
    const messageCount = result.message_count;
    if (typeof messageCount !== "number" || !Number.isSafeInteger(messageCount) || messageCount < 0) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: message_count must be a non-negative integer`,
      );
    }
    return result as unknown as RpcMobForkMemberResult;
  }

  async wireMobMembers(mobId: string, member: string, peer: MobPeerTarget): Promise<void> {
    const payload =
      typeof peer === "string"
        ? { member, peer: { local: peer } }
        : { member, peer };
    await this.request("mob/wire", { mob_id: mobId, ...payload });
  }

  async mobWireMembersBatch(
    mobId: string,
    edges: readonly MobWireMembersBatchEdgeInput[],
  ): Promise<MobWireMembersBatchResult> {
    const result = await this.request("mob/wire_members_batch", {
      mob_id: mobId,
      edges: edges.map(normalizeMobWireMembersBatchEdge),
    });
    return MeerkatClient.parseMobWireMembersBatchReport(result);
  }

  async unwireMobMembers(mobId: string, member: string, peer: MobPeerTarget): Promise<void> {
    const payload =
      typeof peer === "string"
        ? { member, peer: { local: peer } }
        : { member, peer };
    await this.request("mob/unwire", { mob_id: mobId, ...payload });
  }

  async mobLifecycle(mobId: string, action: MobLifecycleAction): Promise<void> {
    await this.request("mob/lifecycle", { mob_id: mobId, action });
  }

  async appendMobSystemContext(
    mobId: string,
    agentIdentity: string,
    text: string,
    options?: { source?: string; idempotencyKey?: string },
  ): Promise<Record<string, unknown>> {
    return this.request("mob/append_system_context", {
      mob_id: mobId,
      agent_identity: agentIdentity,
      text,
      source: options?.source,
      idempotency_key: options?.idempotencyKey,
    });
  }

  async readMobEvents(
    mobId: string,
    options?: MobEventsOptions,
  ): Promise<MobEventsResult> {
    const params: RpcMobEventsParams = { mob_id: mobId };
    if (options?.afterCursor !== undefined) {
      params.after_cursor = options.afterCursor;
    }
    if (options?.limit !== undefined) {
      params.limit = options.limit;
    }
    const result = await this.request("mob/events", params);
    if (
      typeof result !== "object" ||
      result === null ||
      Array.isArray(result) ||
      !Object.hasOwn(result, "events") ||
      !Array.isArray(result.events)
    ) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mob/events response: events must be an array",
        result,
      );
    }
    const events = result.events;
    return { events };
  }

  async mobIngressInteraction(
    params: RpcMobIngressInteractionParams,
  ): Promise<RpcMobIngressInteractionResult> {
    return this.request("mob/ingress_interaction", params);
  }

  async createMobProfile(name: string, profile: MobProfile): Promise<MobProfileLookupResult> {
    const raw = await this.request("mob/profile/create", {
      name,
      profile: toWireMobProfile(profile),
    });
    return MeerkatClient.parseMobProfileLookup(raw);
  }

  async getMobProfile(name: string): Promise<MobProfileLookupResult> {
    const raw = await this.request("mob/profile/get", { name });
    return MeerkatClient.parseMobProfileLookup(raw);
  }

  async listMobProfiles(): Promise<MobProfileLookupResult[]> {
    const raw = await this.request("mob/profile/list", {});
    const profiles = MeerkatClient.requireRecordArray(
      raw.profiles,
      "Invalid mob/profile/list response",
    );
    return profiles.map((profile) => MeerkatClient.parseMobProfileLookup(profile));
  }

  async updateMobProfile(
    name: string,
    profile: MobProfile,
    expectedRevision: number,
  ): Promise<MobProfileLookupResult> {
    const raw = await this.request("mob/profile/update", {
      name,
      profile: toWireMobProfile(profile),
      expected_revision: expectedRevision,
    });
    return MeerkatClient.parseMobProfileLookup(raw);
  }

  async deleteMobProfile(
    name: string,
    expectedRevision: number,
  ): Promise<MobProfileDeleteResult> {
    const raw = await this.request("mob/profile/delete", {
      name,
      expected_revision: expectedRevision,
    });
    if (typeof raw.name !== "string" || typeof raw.deleted_revision !== "number") {
      throw new Error(
        "Invalid mob/profile/delete response: missing name or deleted_revision",
      );
    }
    return {
      name: raw.name,
      deletedRevision: raw.deleted_revision,
    };
  }

  async listMobFlows(mobId: string): Promise<string[]> {
    const result = await this.request("mob/flows", { mob_id: mobId });
    const context = "Invalid mob/flows response";
    MeerkatClient.requireStringField(result, "mob_id", context);
    return MeerkatClient.requireStringArrayField(result, "flows", context);
  }

  async runMobFlow(mobId: string, flowId: string, params: Record<string, unknown> = {}): Promise<string> {
    const result = await this.request("mob/flow_run", { mob_id: mobId, flow_id: flowId, params });
    return MeerkatClient.requireStringField(
      result,
      "run_id",
      "Invalid mob/flow_run response: missing run_id",
    );
  }

  async runMob(
    mobId: string,
    params: Record<string, unknown> = {},
    options: { prompt?: string; flowId?: string } = {},
  ): Promise<string> {
    const payload: MobRunParams = { mob_id: mobId, params };
    if (options.prompt !== undefined) payload.prompt = options.prompt;
    if (options.flowId !== undefined) payload.flow_id = options.flowId;
    const result = (await this.request("mob/run", payload)) as MobFlowRunResult;
    if (typeof result.run_id !== "string" || result.run_id.length === 0) {
      throw new Error("Invalid mob/run response: missing run_id");
    }
    return result.run_id;
  }

  async getMobFlowStatus(mobId: string, runId: string): Promise<MobFlowStatus | null> {
    const result = (await this.request("mob/flow_status", {
      mob_id: mobId,
      run_id: runId,
    })) as MobFlowStatusResult;
    return result.run == null
      ? null
      : {
          run: result.run as unknown as Record<string, unknown>,
          execution_binding: result.execution_binding ?? null,
        };
  }

  async getMobRunResult(mobId: string, runId: string): Promise<PublicMobRunResult | null> {
    const params: MobRunResultParams = { mob_id: mobId, run_id: runId };
    const result = (await this.request("mob/run_result", params)) as MobRunResult;
    return result.run == null
      ? null
      : { run: result.run as unknown as Record<string, unknown> };
  }

  async cancelMobFlow(mobId: string, runId: string): Promise<void> {
    await this.request("mob/flow_cancel", { mob_id: mobId, run_id: runId });
  }

  async subscribeMobEvents(mobId: string): Promise<EventSubscription<AttributedMobEvent>> {
    return this.openEventSubscription(
      "mob/stream_open",
      { mob_id: mobId },
      "mob/stream_close",
      MeerkatClient.parseAttributedMobEvent,
    );
  }

  async subscribeMobMemberEvents(
    mobId: string,
    agentIdentity: string,
    options?: MobMemberEventsOptions,
  ): Promise<EventSubscription<AgentEventEnvelope>> {
    const params: RpcMobStreamOpenParams = { mob_id: mobId, agent_identity: agentIdentity };
    if (options?.cursor != null) {
      params.cursor = { epoch: options.cursor.epoch, seq: options.cursor.seq };
    }
    return this.openEventSubscription(
      "mob/stream_open",
      params,
      "mob/stream_close",
      MeerkatClient.parseAgentEventEnvelope,
    );
  }

  private async openEventSubscription<T>(
    openMethod: "session/stream_open",
    params: RpcSessionStreamOpenParams,
    closeMethod: "session/stream_close",
    parse: (raw: Record<string, unknown>) => T,
  ): Promise<EventSubscription<T>>;
  private async openEventSubscription<T>(
    openMethod: "mob/stream_open",
    params: RpcMobStreamOpenParams,
    closeMethod: "mob/stream_close",
    parse: (raw: Record<string, unknown>) => T,
  ): Promise<EventSubscription<T>>;
  private async openEventSubscription<T>(
    openMethod: "session/stream_open" | "mob/stream_open",
    params: RpcSessionStreamOpenParams | RpcMobStreamOpenParams,
    closeMethod: "session/stream_close" | "mob/stream_close",
    parse: (raw: Record<string, unknown>) => T,
  ): Promise<EventSubscription<T>> {
    const result = this.process?.stdin
      ? await (async () => {
          this.requestId++;
          const requestId = this.requestId;
          const responsePromise = this.registerRequest<
            RpcSessionStreamOpenResult | RpcMobStreamOpenResult
          >(requestId);
          const rpcRequest = { jsonrpc: "2.0", id: requestId, method: openMethod, params };
          this.process!.stdin!.write(JSON.stringify(rpcRequest) + "\n");
          return responsePromise;
        })()
      : openMethod === "session/stream_open"
        ? await this.request("session/stream_open", params as RpcSessionStreamOpenParams)
        : await this.request("mob/stream_open", params as RpcMobStreamOpenParams);
    const streamId = String(result.stream_id ?? "");
    if (!streamId) {
      throw new MeerkatError("INVALID_RESPONSE", `${openMethod} did not return stream_id`);
    }
    const queue = new AsyncQueue<SubscriptionItem>();
    this.streamQueues.set(streamId, queue);
    const buffered = this.unmatchedStandaloneStreamBuffer.get(streamId) ?? [];
    for (const event of buffered) {
      queue.put(event);
    }
    this.unmatchedStandaloneStreamBuffer.delete(streamId);
    const terminal = this.unmatchedStandaloneStreamEnd.get(streamId);
    if (terminal != null) {
      this.unmatchedStandaloneStreamEnd.delete(streamId);
      queue.put({ terminalOutcome: terminal });
    }
    return new EventSubscription<T>({
      streamId,
      queue,
      closeRemote: async (id: string) => {
        // Await stream-close authority before tearing down local dispatch:
        // a rejected close must leave the subscription delivering events.
        if (closeMethod === "session/stream_close") {
          await this.request("session/stream_close", { stream_id: id });
        } else {
          await this.request("mob/stream_close", { stream_id: id });
        }
        this.streamQueues.delete(id);
      },
      parseEvent: parse,
      getTerminalOutcome: () => this.streamTerminalOutcomes.get(streamId),
    });
  }

  private static parseAgentEventEnvelope(raw: Record<string, unknown>): AgentEventEnvelope {
    return parseAgentEventEnvelope(raw);
  }

  private static parseRequiredString(raw: unknown, context: string): string {
    if (typeof raw === "string" && raw.length > 0) {
      return raw;
    }
    throw new MeerkatError("INVALID_RESPONSE", context);
  }

  private static parseBoundedHelperResult(
    raw: unknown,
    context: string,
  ): MobBoundedHelperResult {
    const record = MeerkatClient.requireRecord(raw, "bounded_result", context);
    const status = MeerkatClient.requireStringField(record, "status", context);
    const allowedStatuses = new Set([
      "completed",
      "completed_truncated",
      "failed",
      "failed_truncated",
      "in_progress",
      "in_progress_truncated",
      "unavailable",
      "unavailable_truncated",
    ]);
    if (!allowedStatuses.has(status)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: unsupported bounded_result status ${status}`,
      );
    }
    return {
      label: MeerkatClient.requireStringField(record, "label", context),
      status: status as MobBoundedHelperResult["status"],
      text: MeerkatClient.requirePresentStringField(record, "text", context),
    };
  }

  private static parseMobHelperResult(
    result: Record<string, unknown>,
    context: string,
  ): MobHelperResult {
    const output = MeerkatClient.requirePresentStringField(result, "output", context);
    const tokensUsed = MeerkatClient.requireNonNegativeIntegerField(
      result,
      "tokens_used",
      context,
    );
    const agentIdentity = MeerkatClient.requireStringField(
      result,
      "agent_identity",
      context,
    );
    const memberRef = MeerkatClient.requireStringField(result, "member_ref", context);
    const boundedResult = MeerkatClient.parseBoundedHelperResult(
      result.bounded_result,
      context,
    );
    const sessionId = MeerkatClient.requireStringField(result, "session_id", context);
    const usageRaw = MeerkatClient.requireRecord(result.usage, "usage", context);
    const usage: Usage = {
      inputTokens: MeerkatClient.requireNonNegativeIntegerField(
        usageRaw,
        "input_tokens",
        context,
        "usage.input_tokens",
      ),
      outputTokens: MeerkatClient.requireNonNegativeIntegerField(
        usageRaw,
        "output_tokens",
        context,
        "usage.output_tokens",
      ),
      ...(usageRaw.cache_creation_tokens != null
        ? {
            cacheCreationTokens: MeerkatClient.requireNonNegativeIntegerField(
              usageRaw,
              "cache_creation_tokens",
              context,
              "usage.cache_creation_tokens",
            ),
          }
        : {}),
      ...(usageRaw.cache_read_tokens != null
        ? {
            cacheReadTokens: MeerkatClient.requireNonNegativeIntegerField(
              usageRaw,
              "cache_read_tokens",
              context,
              "usage.cache_read_tokens",
            ),
          }
        : {}),
    };
    const retirementError = MeerkatClient.optionalStringField(
      result,
      "retirement_error",
      context,
    );
    return {
      output,
      tokensUsed,
      agentIdentity,
      memberRef,
      boundedResult,
      sessionId,
      usage,
      turns: MeerkatClient.requireNonNegativeIntegerField(result, "turns", context),
      toolCalls: MeerkatClient.requireNonNegativeIntegerField(result, "tool_calls", context),
      ...(retirementError !== undefined ? { retirementError } : {}),
    };
  }

  private static parseAttributedMobEvent(raw: Record<string, unknown>): AttributedMobEvent {
    const context = "Invalid attributed mob event";
    // The runtime wire shape (meerkat-mob AttributedEvent) carries a typed
    // source `{ identity, generation }` (AgentRuntimeId) and a `role`
    // (ProfileName) string — NOT free-form `source`/`profile` strings. Mirror
    // the web SDK `parseAttributedEventItem`/`parseAttributedSource`: validate
    // the source record (require non-empty `identity` + non-negative integer
    // `generation`) and the `role` field, throwing on absence/malformation.
    // The public `AttributedMobEvent` TS type exposes `source: string` /
    // `profile: string`, so the validated `identity` is projected into
    // `source` and the validated `role` into `profile`. Nothing is coalesced
    // to "" — absent/unknown fields fail closed.
    const source = MeerkatClient.requireRecord(raw.source, "source", context);
    const identity = MeerkatClient.requireStringField(source, "identity", context);
    const generation = MeerkatClient.requireNumberField(
      source,
      "generation",
      context,
    );
    if (!Number.isSafeInteger(generation) || generation < 0) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: source generation must be a non-negative integer`,
      );
    }
    const role = MeerkatClient.requireStringField(raw, "role", context);
    return {
      source: identity,
      profile: role,
      envelope: MeerkatClient.parseAgentEventEnvelope(
        MeerkatClient.requireRecord(raw.envelope, "envelope", context),
      ),
    };
  }

  // -- Internal methods used by Session -----------------------------------

  /** @internal */
  async _startTurn(
    sessionId: string,
    prompt: string | ContentBlock[],
    options?: TurnOptions,
  ): Promise<RunResult> {
    this.requireReasoningEffortSupport(options?.reasoningEffort);
    const params: StartTurnParams = { session_id: sessionId, prompt: toWireContentInput(prompt) };
    if (options?.injectedContext != null) {
      params.injected_context = options.injectedContext.map(toWireContentInput);
    }
    if (options?.transientTurnContext != null) {
      params.transient_turn_context = options.transientTurnContext;
    }
    const wireRefs = skillRefsToWire(options?.skillRefs);
    if (wireRefs) {
      params.skill_refs = wireRefs;
    }
    if (options?.turnToolOverlay) {
      params.turn_tool_overlay = turnToolOverlayToWire(options.turnToolOverlay);
    }
    if (options?.additionalInstructions != null) {
      params.additional_instructions = options.additionalInstructions;
    }
    if (options?.keepAlive != null) params.keep_alive = options.keepAlive;
    if (options?.model) params.model = options.model;
    if (options?.provider) params.provider = options.provider;
    if (options?.selfHostedServerId != null) {
      params.self_hosted_server_id = options.selfHostedServerId;
    }
    if (options?.systemPrompt !== undefined) {
      params.system_prompt = options.systemPrompt;
    }
    forwardTurnBuildSettings(params, options);
    if (options?.providerParams) params.provider_params = options.providerParams;
    if (options?.reasoningEffort != null) params.reasoning_effort = options.reasoningEffort;
    if (options?.authBinding != null) params.auth_binding = options.authBinding;
    this.optOutOfTurnSessionEvents(params);
    const raw = await this.request("turn/start", params);
    return MeerkatClient.parseRunResult(raw);
  }

  /** @internal */
  _startTurnStreaming(
    sessionId: string,
    prompt: string | ContentBlock[],
    options?: TurnOptions,
    session?: Session,
  ): EventStream {
    if (!this.process?.stdin) {
      throw new MeerkatError("NOT_CONNECTED", "Client not connected");
    }
    this.requireReasoningEffortSupport(options?.reasoningEffort);

    this.requestId++;
    const requestId = this.requestId;

    const queue = new AsyncQueue<Record<string, unknown> | null>();
    this.eventQueues.set(sessionId, queue);

    const responsePromise = this.registerRequest(requestId);
    const params: StartTurnParams = { session_id: sessionId, prompt: toWireContentInput(prompt) };
    if (options?.injectedContext != null) {
      params.injected_context = options.injectedContext.map(toWireContentInput);
    }
    if (options?.transientTurnContext != null) {
      params.transient_turn_context = options.transientTurnContext;
    }
    const wireRefs = skillRefsToWire(options?.skillRefs);
    if (wireRefs) {
      params.skill_refs = wireRefs;
    }
    if (options?.turnToolOverlay) {
      params.turn_tool_overlay = turnToolOverlayToWire(options.turnToolOverlay);
    }
    if (options?.additionalInstructions != null) {
      params.additional_instructions = options.additionalInstructions;
    }
    if (options?.keepAlive != null) params.keep_alive = options.keepAlive;
    if (options?.model) params.model = options.model;
    if (options?.provider) params.provider = options.provider;
    if (options?.selfHostedServerId != null) {
      params.self_hosted_server_id = options.selfHostedServerId;
    }
    if (options?.systemPrompt !== undefined) {
      params.system_prompt = options.systemPrompt;
    }
    forwardTurnBuildSettings(params, options);
    if (options?.providerParams) params.provider_params = options.providerParams;
    if (options?.reasoningEffort != null) params.reasoning_effort = options.reasoningEffort;
    if (options?.authBinding != null) params.auth_binding = options.authBinding;

    const rpcRequest = { jsonrpc: "2.0", id: requestId, method: "turn/start", params };
    this.process.stdin!.write(JSON.stringify(rpcRequest) + "\n");

    return new EventStream({
      sessionId,
      eventQueue: queue,
      responsePromise,
      parseResult: MeerkatClient.parseRunResult,
      session,
    });
  }


  /** @internal */
  async _interrupt(sessionId: string): Promise<InterruptResult> {
    return (await this.request("turn/interrupt", {
      session_id: sessionId,
    })) as unknown as InterruptResult;
  }

  /** @internal Run-fenced Stop of one exact run. */
  async _stopRun(
    sessionId: string,
    runId: string,
    reason: string,
  ): Promise<StopRunResult> {
    const result = await this.request("turn/stop_run", {
      session_id: sessionId,
      run_id: runId,
      reason,
    });
    const context = "Invalid turn/stop_run response";
    if (typeof result.session_id !== "string") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: missing session_id`);
    }
    return {
      session_id: result.session_id,
      receipt: MeerkatClient.parseRunStopReceipt(result.receipt, context),
    };
  }

  /** @internal Ask the session's next compaction check to compact. */
  async _compact(sessionId: string): Promise<CompactSessionResult> {
    const result = await this.request("session/compact", {
      session_id: sessionId,
    });
    const context = "Invalid session/compact response";
    if (typeof result.session_id !== "string") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: missing session_id`);
    }
    return {
      session_id: result.session_id,
      outcome: MeerkatClient.parseCompactionRequestOutcome(result.outcome, context),
    };
  }

  /** Validate a compaction request's outcome (a closed vocabulary). */
  private static parseCompactionRequestOutcome(
    raw: unknown,
    context: string,
  ): WireCompactionRequestOutcome {
    if (raw !== "requested" && raw !== "already_requested") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: outcome must be 'requested' or 'already_requested'`,
      );
    }
    return raw;
  }

  /**
   * Validate the run-stop receipt discriminator. `stopped` carries the
   * contributors, `not_current` the current run (if any), and
   * `not_stoppable` the runtime state that refused the stop.
   */
  private static parseRunStopReceipt(raw: unknown, context: string): WireRunStopReceipt {
    if (typeof raw !== "object" || raw === null) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: receipt must be an object`);
    }
    const receipt = raw as Record<string, unknown>;
    if (typeof receipt.run_id !== "string") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: receipt.run_id must be a string`);
    }
    switch (receipt.outcome) {
      case "stopped": {
        const contributors = receipt.contributors;
        if (
          !Array.isArray(contributors) ||
          !contributors.every(
            (row) =>
              typeof row === "object" &&
              row !== null &&
              typeof (row as Record<string, unknown>).input_id === "string" &&
              typeof (row as Record<string, unknown>).completion === "string",
          )
        ) {
          throw new MeerkatError(
            "INVALID_RESPONSE",
            `${context}: stopped receipt contributors are malformed`,
          );
        }
        break;
      }
      case "not_current":
        if (
          receipt.current_run_id !== undefined &&
          receipt.current_run_id !== null &&
          typeof receipt.current_run_id !== "string"
        ) {
          throw new MeerkatError("INVALID_RESPONSE", `${context}: current_run_id must be a string`);
        }
        break;
      case "not_stoppable":
        if (typeof receipt.state !== "string") {
          throw new MeerkatError("INVALID_RESPONSE", `${context}: not_stoppable receipt needs a state`);
        }
        break;
      default:
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: unknown receipt outcome ${String(receipt.outcome)}`,
        );
    }
    return receipt as unknown as WireRunStopReceipt;
  }

  /**
   * @internal Withdraw one input of the session, only while it is still
   * queued. The selector has `session/input_status`'s wire form. It names
   * exactly one of `inputId` and `idempotencyKey`, and one that names both
   * or neither throws `INVALID_ARGS` before anything is sent.
   */
  async _recallInput(
    sessionId: string,
    selector:
      | { inputId: string; idempotencyKey?: never }
      | { idempotencyKey: string; inputId?: never },
  ): Promise<RecallInputResult> {
    const result = await this.request("session/recall_input", {
      session_id: sessionId,
      selector: recallSelectorToWire(selector),
    });
    const context = "Invalid session/recall_input response";
    if (typeof result.session_id !== "string") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: missing session_id`);
    }
    return {
      session_id: result.session_id,
      recall: MeerkatClient.parseQueuedInputRecall(result.recall, context),
    };
  }

  /**
   * Validate the recall answer's discriminator. `abandoned` carries the
   * attempt count, `not_queued` the input's phase (and the run that holds
   * it), and `already_terminal` the terminal class.
   */
  private static parseQueuedInputRecall(raw: unknown, context: string): WireQueuedInputRecall {
    if (typeof raw !== "object" || raw === null) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: recall must be an object`);
    }
    const recall = raw as Record<string, unknown>;
    if (typeof recall.input_id !== "string") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: recall.input_id must be a string`);
    }
    switch (recall.outcome) {
      case "abandoned": {
        const attempts = recall.attempt_count ?? 0;
        if (typeof attempts !== "number" || !Number.isInteger(attempts) || attempts < 0) {
          throw new MeerkatError(
            "INVALID_RESPONSE",
            `${context}: attempt_count must be a non-negative integer`,
          );
        }
        recall.attempt_count = attempts;
        break;
      }
      case "not_queued":
        if (typeof recall.phase !== "string") {
          throw new MeerkatError("INVALID_RESPONSE", `${context}: a not_queued recall needs a phase`);
        }
        if (
          recall.run_id !== undefined &&
          recall.run_id !== null &&
          typeof recall.run_id !== "string"
        ) {
          throw new MeerkatError("INVALID_RESPONSE", `${context}: run_id must be a string`);
        }
        break;
      case "already_terminal":
        if (typeof recall.terminal !== "string") {
          throw new MeerkatError(
            "INVALID_RESPONSE",
            `${context}: an already_terminal recall needs a terminal`,
          );
        }
        break;
      default:
        if (typeof recall.outcome !== "string" || recall.outcome.length === 0) {
          throw new MeerkatError(
            "INVALID_RESPONSE",
            `${context}: recall.outcome must be a string`,
          );
        }
        // An outcome this SDK does not know is kept as it is: the list of
        // outcomes can grow, and the caller reads the string it got.
        break;
    }
    return recall as unknown as WireQueuedInputRecall;
  }

  /** @internal */
  async _archive(sessionId: string): Promise<void> {
    await this.request("session/archive", { session_id: sessionId });
  }

  private static retiredRuntimeSessionControlError(): MeerkatError {
    return new MeerkatError(
      "METHOD_NOT_FOUND",
      "Retired runtime session control methods are no longer supported by the public RPC surface.",
    );
  }

  /**
   * @internal
   * @deprecated Retired runtime/session control RPC method; always fails before transport.
   */
  async _runtimeStatus(_params: Record<string, unknown>): Promise<never> {
    throw MeerkatClient.retiredRuntimeSessionControlError();
  }

  /**
   * @internal
   * @deprecated Retired runtime/session control RPC method; always fails before transport.
   */
  async _runtimeSubmit(_params: Record<string, unknown>): Promise<never> {
    throw MeerkatClient.retiredRuntimeSessionControlError();
  }

  /**
   * @internal
   * @deprecated Retired runtime/session control RPC method; always fails before transport.
   */
  async _runtimeSubmission(_params: Record<string, unknown>): Promise<never> {
    throw MeerkatClient.retiredRuntimeSessionControlError();
  }

  /**
   * @internal
   * @deprecated Retired runtime/session control RPC method; always fails before transport.
   */
  async _runtimeSubmissions(_params: Record<string, unknown>): Promise<never> {
    throw MeerkatClient.retiredRuntimeSessionControlError();
  }

  /**
   * @internal
   * @deprecated Retired runtime/session control RPC method; always fails before transport.
   */
  async _runtimeRetire(_params: Record<string, unknown>): Promise<never> {
    throw MeerkatClient.retiredRuntimeSessionControlError();
  }

  /**
   * @internal
   * @deprecated Retired runtime/session control RPC method; always fails before transport.
   */
  async _runtimeReset(_params: Record<string, unknown>): Promise<never> {
    throw MeerkatClient.retiredRuntimeSessionControlError();
  }

  /** @internal */
  async _send(sessionId: string, command: CommsCommand): Promise<CommsSendResult> {
    return this.send(sessionId, command);
  }

  /** @internal */
  async _peers(
    sessionId: string,
  ): Promise<CommsPeersResult> {
    return this.peers(sessionId);
  }

  /**
   * Send a typed comms command. Invalid discriminators (`source`, `stream`,
   * `handling_mode`, `status`) are rejected at the server's typed-serde
   * boundary.
   */
  async send(sessionId: string, command: CommsCommand): Promise<CommsSendResult> {
    const result = await this.request(
      "comms/send",
      toWireCommsSendParams(sessionId, command),
    );
    return MeerkatClient.parseCommsSendReceipt(result);
  }

  async peers(
    sessionId: string,
  ): Promise<CommsPeersResult> {
    const result = await this.request("comms/peers", { session_id: sessionId });
    if (!Array.isArray(result.peers)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid comms/peers response: missing peers",
      );
    }
    return { peers: result.peers } as CommsPeersResult;
  }

  /** Idempotent spawn: spawns or returns the existing member entry. */
  async mobEnsureMember(
    mobId: string,
    spec: RpcMobMemberSpecWire,
  ): Promise<RpcMobEnsureMemberResult> {
    return await this.request("mob/ensure_member", {
      mob_id: mobId,
      spec,
    });
  }

  /**
   * Declarative reconcile: converge roster to the desired spec list. A mob
   * that does not run (stopped, completed or destroyed) refuses it with an
   * error, as it refuses a spawn, and spawns or retires nothing; resume a
   * stopped mob first.
   */
  async mobReconcile(
    mobId: string,
    desired: RpcMobMemberSpecWire[],
    options?: RpcMobReconcileOptionsWire,
  ): Promise<RpcMobReconcileResult> {
    const params: RpcMobReconcileParams = { mob_id: mobId, desired };
    if (options !== undefined) params.options = options;
    return await this.request("mob/reconcile", params);
  }

  /** Label-filtered member listing. */
  async mobListMembersMatching(
    mobId: string,
    filter: Record<string, unknown>,
  ): Promise<Record<string, unknown>> {
    return await this.request("mob/list_members_matching", {
      mob_id: mobId,
      filter,
    });
  }

  // -- Live multimodal adapter (`live/*`) ---------------------------------
  //
  // Typed wrappers over the `live/*` JSON-RPC surface (enabled when the
  // server configures at least one live transport). Result types come from `meerkat-contracts`
  // schemas regenerated into `./generated/types.ts`. See I52/I53.

  async liveOpen(params: LiveOpenParams): Promise<LiveOpenResult> {
    const result = await this.request("live/open", params);
    return MeerkatClient.parseLiveOpenResult(result, "Invalid live/open response");
  }

  async liveWebrtcAnswer(
    params: LiveWebrtcAnswerParams,
  ): Promise<LiveWebrtcAnswerResult> {
    const result = await this.request(
      "live/webrtc/answer",
      params,
    );
    return result as unknown as LiveWebrtcAnswerResult;
  }

  async liveStatus(params: LiveChannelParams): Promise<LiveStatusResult> {
    const result = await this.request(
      "live/status",
      params,
    );
    return MeerkatClient.parseLiveStatusResult(result, "Invalid live/status response");
  }

  /**
   * Receive the server's channel-scoped `live/*` notifications
   * (`live/assistant_output_available`, `live/media_health_requested`,
   * `live/assistant_playback_hint`). Returns an unsubscribe function.
   * Notifications that arrive with no listener are dropped; a method this
   * SDK build does not know is ignored. A throwing listener does not stop
   * the others or the transport.
   */
  onLiveNotification(listener: LiveNotificationListener): () => void {
    this.liveNotificationListeners.add(listener);
    return () => {
      this.liveNotificationListeners.delete(listener);
    };
  }

  /**
   * Receive each `approval/consent_notice`: one recorded R3 human consent
   * transition of an approval this connection's approver decides (served
   * by a stock governed pipe). Returns an unsubscribe function. Notices
   * that arrive with no listener are dropped, a malformed one or a kind
   * this SDK build does not know is ignored, and a throwing listener does
   * not stop the others or the transport. A notice grants nothing.
   */
  onConsentNotice(listener: ConsentNoticeListener): () => void {
    this.consentNoticeListeners.add(listener);
    return () => {
      this.consentNoticeListeners.delete(listener);
    };
  }

  private dispatchConsentNotice(params: unknown): void {
    const notice = parseConsentNotice(params);
    if (notice === undefined) {
      return;
    }
    for (const listener of [...this.consentNoticeListeners]) {
      try {
        listener(notice);
      } catch {
        // A listener fault is the listener's own; the transport goes on.
      }
    }
  }

  private dispatchLiveNotification(method: string, params: unknown): void {
    const notification = parseLiveNotification(method, params);
    if (notification === undefined) {
      return;
    }
    for (const listener of [...this.liveNotificationListeners]) {
      try {
        listener(notification);
      } catch {
        // A listener fault is the listener's own; the transport goes on.
      }
    }
  }

  /**
   * Answer a `live/media_health_requested` notification with raw
   * decoded-audio counters (channel media start to now). The runtime judges
   * them; on `media_fault` it has already closed the channel, and
   * `reopen_recommended` says whether to reopen with the retained context.
   */
  async liveMediaHealth(
    params: LiveMediaHealthParams,
  ): Promise<LiveMediaHealthResult> {
    const result = await this.request("live/media_health", params);
    return result as unknown as LiveMediaHealthResult;
  }

  async liveClose(params: LiveChannelParams): Promise<LiveCloseResult> {
    const result = await this.request("live/close", params);
    return MeerkatClient.parseLiveCloseResult(result);
  }

  async liveSendInput(params: LiveSendInputParams): Promise<void> {
    await this.request("live/send_input", params);
  }

  /**
   * T11: typed helper to build an image `LiveInputChunkWire` and send it
   * via `live/send_input`. `idempotencyKey` is required, caller-stable, and
   * session-scoped. Replaying the same key with the same MIME and bytes is
   * safe; reusing it for different content is rejected. `mime` is the IANA
   * MIME type. Adapter support is provider-specific; OpenAI Realtime currently
   * accepts `image/png` and `image/jpeg`. `dataBase64` is the raw image bytes
   * encoded as standard base64. Promise resolution proves queue acceptance,
   * not durable commit; wait for `user_content_committed` carrying the same
   * key. Check `image_in` in the
   * `live/open` capabilities before sending. Adapters or model bindings that
   * do not implement image input reject with
   * `LiveAdapterErrorCode::ConfigRejected { reason:
   * "image_input_not_implemented" }`.
   */
  async liveSendInputImage(
    channelId: string,
    idempotencyKey: string,
    mime: string,
    dataBase64: string,
  ): Promise<void> {
    await this.request("live/send_input", {
      channel_id: channelId,
      chunk: {
        kind: "image",
        idempotency_key: idempotencyKey,
        mime,
        data: dataBase64,
      },
    });
  }

  /**
   * T11: typed helper to build a video-frame `LiveInputChunkWire` and
   * send it via `live/send_input`. `codec` is the frame encoding (`vp8`,
   * `vp9`, `h264`, `image/jpeg` for keyframe-as-image transports, …);
   * `dataBase64` is the encoded frame bytes encoded as standard base64;
   * `timestampMs` is the presentation timestamp the adapter will stamp
   * into the provider envelope so frames remain ordered. Adapters that do
   * not implement video input reject with
   * `LiveAdapterErrorCode::ConfigRejected { reason:
   * "video_frame_input_not_implemented" }`.
   */
  async liveSendInputVideoFrame(
    channelId: string,
    codec: string,
    dataBase64: string,
    timestampMs: number,
  ): Promise<void> {
    await this.request("live/send_input", {
      channel_id: channelId,
      chunk: {
        kind: "video_frame",
        codec,
        data: dataBase64,
        timestamp_ms: timestampMs,
      },
    });
  }

  async liveCommitInput(params: LiveCommitInputParams): Promise<void> {
    await this.request("live/commit_input", params);
  }

  async liveInterrupt(params: LiveChannelParams): Promise<void> {
    await this.request("live/interrupt", params);
  }

  async liveTruncate(params: LiveTruncateParams): Promise<void> {
    await this.request("live/truncate", params);
  }

  async livePlaybackComplete(
    params: LivePlaybackCompleteParams,
  ): Promise<LivePlaybackCompleteResult> {
    const result = await this.request("live/playback_complete", params);
    return MeerkatClient.parseLivePlaybackCompleteResult(result);
  }


  /**
   * Apply mutable session config (instructions / tools / audio) to an open
   * live channel. Wraps `live/refresh`.
   *
   * **Does NOT replay canonical history.** Refresh enqueues a single
   * `session.update` carrying the latest projection snapshot's mutable
   * config fields. History seeding is owned by `live/open`; refresh is
   * config-only by design.
   *
   * Close and reopen to change model or provider identity or replay rewritten
   * history. Refresh does not make those changes in place.
   *
   * A `status` of `"queued"` means the host accepted the command. This SDK
   * rejects a missing or unknown status.
   * Queue acceptance does not confirm that the provider applied the update.
   * Neither the WebSocket nor the WebRTC data channel sends a refresh success
   * receipt. A scoped `command_rejected` can arrive without closing the channel.
   * A terminal adapter error closes the channel without forwarding that error
   * observation. A disconnect alone does not identify the cause.
   */
  async liveRefresh(params: LiveChannelParams): Promise<LiveRefreshResult> {
    const result = await this.request(
      "live/refresh",
      params,
    );
    return MeerkatClient.parseLiveRefreshResult(result);
  }

  /**
   * The `dedupe_key` of a `tool/execute` request. Unknown fields are
   * ignored; an absent value, or one that is not a complete key, is
   * `undefined`: the key is advisory and never fails the call.
   */
  static parseToolCallDedupeKey(raw: unknown): ToolCallDedupeKey | undefined {
    if (raw === null || typeof raw !== "object" || Array.isArray(raw)) {
      return undefined;
    }
    const value = raw as Record<string, unknown>;
    const { run_id, round, call_id, call_digest } = value;
    if (
      typeof run_id !== "string" ||
      typeof round !== "number" ||
      !Number.isSafeInteger(round) ||
      round < 0 ||
      typeof call_id !== "string" ||
      typeof call_digest !== "string"
    ) {
      return undefined;
    }
    return { run_id, round, call_id, call_digest };
  }

  /**
   * The `requester` of a `tool/execute` request: the original requester of
   * the run the call serves, read as the runtime's grammar reads it. An
   * absent or malformed value is `undefined`, no requester, which a
   * person-scoped tool refuses. Malformed is anything the runtime refuses: a
   * principal kind outside `human`, `personal_agent`, `shared_agent`,
   * `runtime_host` and `service_account`; a qualification that is null, has
   * an unknown kind, or carries a field its kind does not have; a blank trust
   * domain or one with a control character; and a blank qualified id or one
   * with a control character.
   */
  static parseToolCallRequester(raw: unknown): ToolCallRequester | undefined {
    if (raw === null || typeof raw !== "object" || Array.isArray(raw)) {
      return undefined;
    }
    const { principal, carried } = raw as Record<string, unknown>;
    if (principal === null || typeof principal !== "object" || Array.isArray(principal)) {
      return undefined;
    }
    const wirePrincipal = principal as Record<string, unknown>;
    const { kind, id } = wirePrincipal;
    if (
      typeof kind !== "string" ||
      !REQUESTER_PRINCIPAL_KINDS.has(kind) ||
      typeof id !== "string" ||
      id.trim() === ""
    ) {
      return undefined;
    }
    let trustDomainId: string | undefined;
    if (Object.prototype.hasOwnProperty.call(wirePrincipal, "qualification")) {
      const qualification = wirePrincipal.qualification;
      if (qualification === null || typeof qualification !== "object" || Array.isArray(qualification)) {
        return undefined;
      }
      const fields = qualification as Record<string, unknown>;
      const keys = Object.keys(fields).sort().join(",");
      if (fields.kind === "qualified") {
        const domain = fields.trust_domain_id;
        if (
          keys !== "kind,trust_domain_id" ||
          !isRequesterIdentity(domain) ||
          !isRequesterIdentity(id)
        ) {
          return undefined;
        }
        trustDomainId = domain;
      } else if (fields.kind !== "unqualified" || keys !== "kind") {
        return undefined;
      }
    }
    if (carried !== undefined && typeof carried !== "boolean") {
      return undefined;
    }
    return {
      principal:
        trustDomainId === undefined ? { kind, id } : { kind, id, trust_domain_id: trustDomainId },
      carried: carried === true,
    };
  }

  /**
   * Type-narrow an inbound live-adapter observation against
   * {@link WireLiveAdapterObservation}.
   *
   * Observations stream over the WS transport returned by `live/open` as
   * JSON objects internally tagged on `observation` (`ready`,
   * `assistant_audio_chunk`, `command_rejected`, …). The Meerkat SDK
   * does not own the WS transport (browsers/Node clients connect the URL
   * from `LiveOpenResult.transport` directly); this helper is a typed
   * cast / runtime guard so callers can pattern-match each variant
   * without re-typing the discriminator.
   *
   * Example:
   * ```ts
   * const obs = MeerkatClient.parseLiveObservation(JSON.parse(frame));
   * switch (obs.observation) {
   *   case "assistant_audio_chunk":
   *     // Typed: obs.item_id, obs.response_id, obs.content_index — R5-4.
   *     truncateAt(obs.item_id, obs.content_index);
   *     break;
   *   case "command_rejected":
   *     // R5-9: typed channel-survives error.
   *     handleRejection(obs.code, obs.message);
   *     break;
   * }
   * ```
   *
   * FIX-SDK-OBS: closes the verifier gap that left
   * `WireLiveAdapterObservation` invisible at the SDK boundary.
   */
  static parseLiveObservation(raw: unknown): WireLiveAdapterObservation {
    if (raw === null || typeof raw !== "object") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "live observation must be a JSON object",
      );
    }
    if (!("observation" in raw)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "live observation missing `observation` discriminator",
      );
    }
    return raw as WireLiveAdapterObservation;
  }

  // -- Auth + realm (Phase 4d) --------------------------------------------
  //
  // These wrappers cover the RPC catalog's auth/* and realm/* methods. The
  // server implements the write-side methods (auth/profile/create, delete,
  // login/start, login/complete, login/device_start, logout) itself; a
  // refusal arrives as a typed error whose `error.data.reason` is read with
  // `authErrorReason`. The wrappers surface whatever the server returns, so
  // they stay honest about its state.

  async realmList(): Promise<unknown> {
    return this.request("realm/list", {});
  }

  async realmGet(realmId: string): Promise<unknown> {
    return this.request("realm/get", { realm_id: realmId });
  }

  async authProfileList(realmId: string): Promise<unknown> {
    return this.request("auth/profile/list", { realm_id: realmId });
  }

  async authProfileGet(
    realmId: string,
    bindingId: string,
    profileId?: string,
  ): Promise<unknown> {
    const params: RpcBindingIdParams = {
      realm_id: realmId,
      binding_id: bindingId,
    };
    if (profileId) params.profile_id = profileId;
    return this.request("auth/profile/get", params);
  }

  async authProfileCreate(params: RpcCreateProfileParams): Promise<RpcWireAuthProfileCreated> {
    return this.request("auth/profile/create", params);
  }

  async authProfileDelete(
    realmId: string,
    bindingId: string,
    profileId?: string,
  ): Promise<unknown> {
    const params: RpcBindingIdParams = {
      realm_id: realmId,
      binding_id: bindingId,
    };
    if (profileId) params.profile_id = profileId;
    return this.request("auth/profile/delete", params);
  }

  /**
   * Begin an OAuth login for a provider binding, an MCP server
   * (`{ mcp: { server_name, server_url, oauth_account? }, redirect_uri }`,
   * where `redirect_uri` is an http loopback URL or the host's registered
   * https callback base; `disposition` is `joined` when an attempt was
   * already pending). On the base, the result's `redirect_uri` is the
   * server's exact redirect under it, `host_attempt_handle` is a secret the
   * host keeps server-side (never in the browser, a URL, a model or a log)
   * and `attempt_ref` is the public reference, which authorizes nothing; a
   * joined start carries no handle. Or a connector (`{ connector: {
   * slot, issuer, client, resource, scopes, strategy_id, account_selection },
   * redirect_uri }`). A connector `discover` login binds the provider-verified
   * account to the slot and publishes only into an empty slot.
   * The authorize URL and state are host-channel data: open the URL in the
   * user's own browser (not one an agent tool drives), and never pass these
   * values to an agent, tool result, transcript or log.
   */
  async authLoginStart(params: RpcLoginStartParams): Promise<RpcWireLoginStart> {
    return this.request("auth/login/start", params);
  }

  /**
   * Finish an OAuth login. For an MCP target (`{ mcp, code, state,
   * redirect_uri }`) issuer, client and resource come from the admitted
   * attempt named by `state`. An MCP attempt started on the host's
   * registered https callback completes only with `host_attempt_handle`
   * (and the callback's `iss`, when sent), after the host's callback
   * endpoint authenticated the user's session; without it the refusal's
   * `authErrorDetail` is `remote_custody_required` and the attempt stays
   * pending.
   */
  async authLoginComplete(params: RpcLoginCompleteParams): Promise<RpcWireLoginReady> {
    return this.request("auth/login/complete", params);
  }

  /**
   * Retire a pending MCP (`{ mcp, state }`) or connector
   * (`{ connector: slot, state }`) OAuth attempt by its `state`, or an MCP
   * attempt by the non-secret `attempt.ref` that `authMcpStatus` reports
   * (`{ mcp, attempt_ref }`).
   */
  async authLoginCancel(params: RpcLoginCancelParams): Promise<RpcWireLoginCancelled> {
    return this.request("auth/login/cancel", params);
  }

  /**
   * Authorization status of an MCP server target via `auth/status/get`. A
   * pending login attempt is reported as `attempt` (a non-secret reference
   * and its expiry, never the authorize URL or state).
   */
  async authMcpStatus(
    mcp: RpcWireMcpAuthTarget,
  ): Promise<RpcWireAuthStatusResultMcpAuthStatus> {
    const result = await this.request("auth/status/get", { mcp });
    if (!("phase" in result) || !("mcp" in result)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "auth/status/get returned a binding status for an MCP target",
      );
    }
    return result as RpcWireAuthStatusResultMcpAuthStatus;
  }

  /**
   * Status of a connector credential slot via `auth/status/get`. The slot
   * and the provider-verified account are separate fields.
   */
  async authConnectorStatus(
    connector: RpcWireConnectorSlot,
  ): Promise<RpcWireAuthStatusResultConnectorAuthStatus> {
    const result = await this.request("auth/status/get", { connector });
    if (!("phase" in result) || !("connector" in result)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "auth/status/get returned a different status for a connector slot",
      );
    }
    return result as RpcWireAuthStatusResultConnectorAuthStatus;
  }

  async authLoginDeviceStart(
    params: RpcDeviceStartParams,
  ): Promise<RpcWireDeviceStart> {
    return this.request("auth/login/device_start", params);
  }

  async authLoginDeviceComplete(
    params: RpcDeviceCompleteParams,
  ): Promise<RpcWireDeviceCompleteResult> {
    return this.request("auth/login/device_complete", params);
  }

  async authLoginProvisionApiKey(
    params: RpcProvisionApiKeyParams,
  ): Promise<RpcWireProvisionApiKeyResult> {
    return this.request("auth/login/provision_api_key", params);
  }

  async authStatusGet(
    realmId: string,
    bindingId: string,
    profileId?: string,
  ): Promise<unknown> {
    const params: RpcBindingIdParams = {
      realm_id: realmId,
      binding_id: bindingId,
    };
    if (profileId !== undefined) params.profile_id = profileId;
    return this.request("auth/status/get", params);
  }

  /**
   * Disconnect an MCP server target via `auth/logout`. The target must name
   * a server configured for this host. Logout retires the login attempt
   * pending for the server, removes its stored credential, and stops
   * offering the server to this runtime's sessions until a later login.
   * Nothing is revoked at the provider; `cleared` is true even when no
   * credential was stored.
   */
  async authMcpLogout(
    mcp: RpcWireMcpAuthTarget,
  ): Promise<RpcWireAuthLogoutResultMcpLoggedOut> {
    const result = await this.request("auth/logout", { mcp });
    if (!("mcp" in result) || !("cleared" in result)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "auth/logout returned a binding result for an MCP target",
      );
    }
    return result as RpcWireAuthLogoutResultMcpLoggedOut;
  }

  async authLogout(
    realmId: string,
    bindingId: string,
    profileId?: string,
  ): Promise<unknown> {
    const params: RpcBindingIdParams = {
      realm_id: realmId,
      binding_id: bindingId,
    };
    if (profileId !== undefined) params.profile_id = profileId;
    return this.request("auth/logout", params);
  }

  // -- Transport ----------------------------------------------------------

  private handleLine(line: string, child = this.process): void {
    if (this.process !== child) return;
    let data: Record<string, unknown>;
    try {
      data = JSON.parse(line);
    } catch {
      // A corrupted (non-JSON) frame means the JSONL stream framing can no
      // longer be trusted. Surface a typed protocol fault to every pending
      // caller and stream consumer rather than silently dropping the line,
      // which would launder a corrupted stream into a hang / missing response.
      this.failTransport(
        new MeerkatError(
          "PROTOCOL_ERROR",
          "Corrupted JSON-RPC frame: stream framing is no longer trustworthy",
        ),
      );
      return;
    }

    // Server→client callback request (has both id and method).
    if ("id" in data && "method" in data) {
      this.handleCallbackRequest(data, child);
      return;
    }

    if ("id" in data && typeof data.id === "number") {
      const pending = this.pendingRequests.get(data.id);
      if (pending) {
        this.pendingRequests.delete(data.id);
        const error = data.error as Record<string, unknown> | null | undefined;
        if (error) {
          const normalized = MeerkatClient.parseRpcErrorPayload(error);
          const errorData =
            typeof error.data === "object" &&
            error.data !== null &&
            !Array.isArray(error.data)
              ? (error.data as Record<string, unknown>)
              : undefined;
          const semanticCode =
            typeof errorData?.code === "string" && errorData.code.length > 0
              ? errorData.code
              : undefined;
          const rpcCode =
            typeof error.code === "number" || typeof error.code === "string"
              ? error.code
              : "UNKNOWN";
          pending.reject(
            meerkatErrorFromJsonRpcCode(
              rpcCode,
              semanticCode,
              normalized.message,
              normalized.details,
            ),
          );
        } else {
          pending.resolve((data.result ?? {}) as Record<string, unknown>);
        }
      }
    } else if ("method" in data) {
      const method = String(data.method ?? "");
      const params = (data.params ?? {}) as Record<string, unknown>;
      if (method.startsWith("live/")) {
        // Channel-scoped live notifications carry no session_id: they go to
        // onLiveNotification listeners, never into a session event queue.
        this.dispatchLiveNotification(method, params);
        return;
      }
      if (method === CONSENT_NOTICE_NOTIFICATION) {
        // Consent notices carry no session_id either: they go to
        // onConsentNotice listeners only.
        this.dispatchConsentNotice(params);
        return;
      }
      if (method === DECISION_NOTICE_NOTIFICATION) {
        // A decision notice names no session and this client has no
        // listener for it: it is dropped, never buffered as a session event.
        return;
      }
      if (method === "session/stream_event" || method === "mob/stream_event") {
        const streamId = String(params.stream_id ?? "");
        const queue = this.streamQueues.get(streamId);
        const rawEvent = (params.event ?? params) as Record<string, unknown>;
        // Preserve scope fields when present (delegated-branch / mob-member scoped events).
        const scopeId = params.scope_id as string | undefined;
        const scopePath = params.scope_path as unknown[] | undefined;
        const event: Record<string, unknown> =
          scopeId != null || scopePath != null
            ? { event: rawEvent, scope_id: scopeId, scope_path: scopePath }
            : rawEvent;
        const sequence = params.sequence;
        const epoch = params.epoch;
        const delivery: SubscriptionEvent = {
          event,
          rpcSequence: typeof sequence === "number" && Number.isSafeInteger(sequence) && sequence >= 0
            ? sequence : undefined,
          epoch: typeof epoch === "string" && epoch !== "" ? epoch : undefined,
        };
        if (queue && event) {
          queue.put(delivery);
        } else if (streamId && event) {
          const buffered = this.unmatchedStandaloneStreamBuffer.get(streamId) ?? [];
          buffered.push(delivery);
          this.unmatchedStandaloneStreamBuffer.set(streamId, buffered);
        }
        return;
      }
      if (method === "session/stream_end" || method === "mob/stream_end") {
        const streamId = String(params.stream_id ?? "");
        if (streamId) {
          this.streamTerminalOutcomes.set(streamId, params);
        }
        const queue = this.streamQueues.get(streamId);
        if (queue) {
          queue.put({ terminalOutcome: params });
        } else if (streamId) {
          this.unmatchedStandaloneStreamEnd.set(streamId, params);
        }
        return;
      }
      const sessionId = String(params.session_id ?? "");
      const rawEvent = params.event;
      const event: Record<string, unknown> =
        typeof rawEvent === "object" && rawEvent !== null && !Array.isArray(rawEvent)
          ? (rawEvent as Record<string, unknown>)
          : { invalid_event_envelope: rawEvent };
      const queue = this.eventQueues.get(sessionId);
      if (queue) {
        queue.put(event);
      } else if (this.pendingStreamQueues.size > 0) {
        // A stream is pending but its session_id is not yet bound. Buffer by
        // session_id; the create response that binds this session_id drains
        // exactly this buffer into the matching request's queue.
        const buffered = this.unmatchedStreamBuffer.get(sessionId) ?? [];
        buffered.push(event);
        this.unmatchedStreamBuffer.set(sessionId, buffered);
      }
    }
  }

  private static parseRpcErrorPayload(error: Record<string, unknown>): {
    code: string;
    message: string;
    details?: unknown;
  } {
    const rawData = error.data;
    if (typeof rawData === "object" && rawData !== null) {
      const parsed = rawData as Record<string, unknown>;
      return {
        code: String(parsed.code ?? error.code ?? "UNKNOWN"),
        message: String(parsed.message ?? error.message ?? "Unknown error"),
        // Bare mob/lifecycle structured payloads (no nested "code"/"details"
        // envelope) are never narrowed to a single "reason" string — that
        // silently dropped sibling fields like `retryable`/`required_action`/
        // `kind` for any payload that happened to also carry "reason" (e.g.
        // `mob_member_reload_required`). The whole object survives as
        // `details` unless the server explicitly nests one under "details".
        // A typed `comms/send` failure is such a bare payload: its own
        // optional `details` field (a transport error's text) is part of it,
        // not an envelope.
        details: isCommsSendErrorCode(parsed.code) ? rawData : (parsed.details ?? rawData),
      };
    }
    // The server's typed error projection is `error.data` ({code, message,
    // details}). `error.message` is presentation text only — it is never
    // parsed as JSON to recover typed fields, so SDK error semantics cannot
    // depend on message-string folklore.
    return {
      code: String(error.code ?? "UNKNOWN"),
      message: String(error.message ?? "Unknown error"),
      details: error.data,
    };
  }

  private request<M extends RpcMethodName>(
    method: M,
    params: RpcMethodContracts[M]["params"],
  ): Promise<RpcMethodContracts[M]["result"]> {
    if (this.transportFault) {
      throw this.transportFault;
    }
    if (!this.process?.stdin) {
      throw new MeerkatError("NOT_CONNECTED", "Client not connected");
    }

    this.requestId++;
    const id = this.requestId;
    const rpcRequest = { jsonrpc: "2.0", id, method, params };
    const promise = this.registerRequest<RpcMethodContracts[M]["result"]>(id);
    this.process.stdin!.write(JSON.stringify(rpcRequest) + "\n");
    return promise;
  }

  private registerRequest<T = Record<string, unknown>>(id: number): Promise<T> {
    return new Promise((resolve, reject) => {
      this.pendingRequests.set(id, {
        resolve: (value) => resolve(value as T),
        reject,
      });
    });
  }

  // -- Static helpers -----------------------------------------------------

  private static requireRecord(
    raw: unknown,
    field: string,
    context: string,
  ): Record<string, unknown> {
    if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: missing ${field}`);
    }
    return raw as Record<string, unknown>;
  }

  /**
   * Validate an optional `realtime_origin` without changing its generated
   * wire shape. Absent or `null` yields `undefined`.
   */
  private static parseRealtimeMessageOrigin(
    raw: unknown,
    context: string,
  ): RealtimeMessageOrigin | undefined {
    if (raw === undefined || raw === null) {
      return undefined;
    }
    const origin = MeerkatClient.requireRecord(raw, "realtime_origin", context);
    MeerkatClient.requireNonNegativeIntegerField(origin, "canonical_row_sequence", context);
    MeerkatClient.requireStringField(origin, "channel_id", context);
    MeerkatClient.requireStringField(origin, "session_id", context);
    if (Object.prototype.hasOwnProperty.call(origin, "provider_item_ids")) {
      const items = origin.provider_item_ids;
      if (!Array.isArray(items) || items.some((item) => typeof item !== "string")) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: provider_item_ids must be an array of strings`,
        );
      }
    }
    if (origin.context_observation_id !== undefined && origin.context_observation_id !== null) {
      const observation = MeerkatClient.requireRecord(
        origin.context_observation_id,
        "context_observation_id",
        context,
      );
      for (const field of ["channel_id", "namespace", "nonce"]) {
        MeerkatClient.requireStringField(observation, field, `${context}: context_observation_id`);
      }
    }
    return origin as unknown as RealtimeMessageOrigin;
  }

  private static optionalRecord(raw: unknown): Record<string, unknown> | undefined {
    if (raw === undefined || raw === null) {
      return undefined;
    }
    if (typeof raw !== "object" || Array.isArray(raw)) {
      return undefined;
    }
    return raw as Record<string, unknown>;
  }

  private static requireStringField(
    raw: Record<string, unknown>,
    field: string,
    context: string,
  ): string {
    const value = raw[field];
    if (typeof value !== "string" || value.length === 0) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: missing ${field}`);
    }
    return value;
  }

  private static requirePresentStringField(
    raw: Record<string, unknown>,
    field: string,
    context: string,
  ): string {
    const value = raw[field];
    if (typeof value !== "string") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: missing ${field}`);
    }
    return value;
  }

  private static requireOwnField(
    raw: Record<string, unknown>,
    field: string,
    context: string,
  ): unknown {
    if (!Object.prototype.hasOwnProperty.call(raw, field)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: missing ${field}`);
    }
    return raw[field];
  }

  private static requireClosedStringField(
    raw: Record<string, unknown>,
    field: string,
    allowed: readonly string[],
    context: string,
  ): string {
    const value = MeerkatClient.requirePresentStringField(raw, field, context);
    if (!allowed.includes(value)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: unsupported ${field} ${JSON.stringify(value)}`,
      );
    }
    return value;
  }

  private static validateOptionalStringField(
    raw: Record<string, unknown>,
    field: string,
    context: string,
  ): void {
    if (
      Object.prototype.hasOwnProperty.call(raw, field) &&
      typeof raw[field] !== "string"
    ) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: ${field} must be string`,
      );
    }
  }

  private static validateOptionalBooleanField(
    raw: Record<string, unknown>,
    field: string,
    context: string,
  ): void {
    if (
      Object.prototype.hasOwnProperty.call(raw, field) &&
      typeof raw[field] !== "boolean"
    ) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: ${field} must be boolean`,
      );
    }
  }

  private static requireNumberField(
    raw: Record<string, unknown>,
    field: string,
    context: string,
    displayField = field,
  ): number {
    if (!(field in raw)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: missing ${displayField}`);
    }
    const value = raw[field];
    if (typeof value !== "number" || !Number.isFinite(value)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: ${displayField} must be number`);
    }
    return value;
  }

  /**
   * Require a wire count/total field (Rust `usize`/`u64`). A present value
   * that is fractional, negative, or outside JavaScript's lossless integer
   * range can never be represented faithfully, so it is a contract violation
   * and fails closed instead of being accepted as an any-finite-number.
   * Mirrors the web SDK `requireNonNegativeIntegerField` and Python
   * `_require_non_negative_integer_field`.
   */
  private static requireNonNegativeIntegerField(
    raw: Record<string, unknown>,
    field: string,
    context: string,
    displayField = field,
  ): number {
    const value = MeerkatClient.requireNumberField(raw, field, context, displayField);
    if (!Number.isSafeInteger(value) || value < 0) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: ${displayField} must be a non-negative integer`,
      );
    }
    return value;
  }

  /**
   * Return an optional wire string, failing closed on malformed shapes.
   * An absent or `null` field yields `undefined`; a field that is
   * present-but-non-string is a contract violation and throws
   * `INVALID_RESPONSE` rather than being coerced with `String(...)`. Mirrors
   * the web SDK `optionalStringField` and Python `_optional_string_field`.
   */
  private static optionalStringField(
    raw: Record<string, unknown>,
    field: string,
    context: string,
    displayField = field,
  ): string | undefined {
    const value = raw[field];
    if (value == null) {
      return undefined;
    }
    if (typeof value !== "string") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: ${displayField} must be string`,
      );
    }
    return value;
  }

  private static validateGeneratedContentBlock(
    raw: Record<string, unknown>,
    context: string,
    systemNoticeContent: boolean,
  ): void {
    const allowed = systemNoticeContent
      ? ["text", "image", "video", "structured", "skill_context"]
      : ["text", "image", "video", "structured", "unknown"];
    const type = MeerkatClient.requireClosedStringField(
      raw,
      "type",
      allowed,
      context,
    );
    if (type === "text") {
      MeerkatClient.requirePresentStringField(raw, "text", context);
    } else if (type === "image") {
      MeerkatClient.requirePresentStringField(raw, "media_type", context);
      if (systemNoticeContent) {
        // Notice content carries Core content blocks unchanged: its media
        // names its source and carries that source's payload.
        const source = MeerkatClient.requireClosedStringField(
          raw,
          "source",
          ["inline", "blob"],
          context,
        );
        if (source === "inline") {
          MeerkatClient.requirePresentStringField(raw, "data", context);
        } else {
          MeerkatClient.requireStringField(raw, "blob_id", context);
        }
      }
    } else if (type === "video") {
      MeerkatClient.requirePresentStringField(raw, "media_type", context);
      MeerkatClient.requireNonNegativeIntegerField(raw, "duration_ms", context);
      if (systemNoticeContent) {
        const source = MeerkatClient.requireClosedStringField(
          raw,
          "source",
          ["inline", "uri"],
          context,
        );
        if (source === "inline") {
          MeerkatClient.requirePresentStringField(raw, "data", context);
        } else {
          MeerkatClient.requireStringField(raw, "uri", context);
        }
      }
    } else if (type === "structured") {
      MeerkatClient.requireOwnField(raw, "data", context);
    } else if (type === "skill_context") {
      const skillKey = MeerkatClient.requireRecord(raw.skill_key, "skill_key", context);
      MeerkatClient.requireStringField(skillKey, "source_uuid", `${context}: skill_key`);
      MeerkatClient.requireStringField(skillKey, "skill_name", `${context}: skill_key`);
      MeerkatClient.requirePresentStringField(raw, "text", context);
    }
  }

  private static validateOptionalMetaRecord(
    raw: Record<string, unknown>,
    context: string,
  ): void {
    if (Object.prototype.hasOwnProperty.call(raw, "meta")) {
      MeerkatClient.requireRecord(raw.meta, "meta", context);
    }
  }

  private static validateOptionalConfinementRefusal(
    raw: Record<string, unknown>,
    context: string,
  ): void {
    if (raw.confinement_refusal == null) return;
    MeerkatClient.requireClosedStringField(
      raw,
      "confinement_refusal",
      ["invalid_requirement", "invalid_launch", "unsupported_requirement",
        "backend_unavailable", "preparation_failed", "untrusted_configuration_source"],
      context,
    );
  }

  private static validateToolConfigStatus(
    raw: unknown,
    context: string,
  ): void {
    const status = MeerkatClient.requireRecord(raw, "status_info", context);
    const kind = MeerkatClient.requireClosedStringField(
      status,
      "kind",
      [
        "boundary_applied",
        "deferred_catalog_delta",
        "warning_failed_closed",
        "external_tool_delta",
      ],
      context,
    );
    if (kind === "boundary_applied") {
      MeerkatClient.requireBooleanField(status, "base_changed", context);
      MeerkatClient.requireNonNegativeIntegerField(status, "revision", context);
      MeerkatClient.requireBooleanField(status, "visible_changed", context);
    } else if (kind === "deferred_catalog_delta") {
      MeerkatClient.requireNonNegativeIntegerField(status, "added_hidden_count", context);
      MeerkatClient.requireNonNegativeIntegerField(status, "pending_source_count", context);
      MeerkatClient.requireNonNegativeIntegerField(status, "removed_hidden_count", context);
    } else if (kind === "warning_failed_closed") {
      MeerkatClient.requirePresentStringField(status, "error", context);
    } else {
      MeerkatClient.requireClosedStringField(
        status,
        "phase",
        ["pending", "applied", "draining", "forced", "failed"],
        context,
      );
      MeerkatClient.validateOptionalStringField(status, "detail", context);
      MeerkatClient.validateOptionalConfinementRefusal(status, context);
    }
  }

  private static validateToolConfigPayload(
    raw: unknown,
    context: string,
  ): void {
    const payload = MeerkatClient.requireRecord(raw, "payload", context);
    MeerkatClient.requireClosedStringField(
      payload,
      "operation",
      ["add", "remove", "reload"],
      context,
    );
    // rkat-rpc 0.9.3 and earlier wrote the lifecycle bit as `persisted`.
    MeerkatClient.requireBooleanField(
      payload,
      Object.prototype.hasOwnProperty.call(payload, "settled") ? "settled" : "persisted",
      context,
    );
    MeerkatClient.requirePresentStringField(payload, "target", context);
    MeerkatClient.validateToolConfigStatus(payload.status_info, `${context}: status_info`);
    if (Object.prototype.hasOwnProperty.call(payload, "applied_at_turn")) {
      MeerkatClient.requireNonNegativeIntegerField(payload, "applied_at_turn", context);
    }
    if (Object.prototype.hasOwnProperty.call(payload, "domain")) {
      MeerkatClient.requireClosedStringField(
        payload,
        "domain",
        ["tool_scope", "deferred_catalog"],
        context,
      );
    }
    if (Object.prototype.hasOwnProperty.call(payload, "deferred_catalog_delta")) {
      const delta = MeerkatClient.requireRecord(
        payload.deferred_catalog_delta,
        "deferred_catalog_delta",
        context,
      );
      for (const field of [
        "added_hidden_names",
        "pending_sources",
        "removed_hidden_names",
      ] as const) {
        if (Object.prototype.hasOwnProperty.call(delta, field)) {
          MeerkatClient.requireStringArray(delta[field], `${context}: ${field}`);
        }
      }
    }
  }

  private static validateSystemNoticeBlockRefusal(
    raw: Record<string, unknown>,
    context: string,
  ): void {
    if (raw.type === "mcp") {
      MeerkatClient.validateOptionalConfinementRefusal(raw, context);
      return;
    }
    if (raw.type !== "tool_config") return;
    const payload = raw.payload;
    if (payload === null || typeof payload !== "object" || Array.isArray(payload)) return;
    const status = (payload as Record<string, unknown>).status_info;
    if (status === null || typeof status !== "object" || Array.isArray(status)) return;
    const statusRecord = status as Record<string, unknown>;
    if (statusRecord.kind !== "external_tool_delta") return;
    MeerkatClient.validateOptionalConfinementRefusal(
      statusRecord,
      `${context}: payload: status_info`,
    );
  }

  private static validateSystemNoticeBlock(
    raw: Record<string, unknown>,
    context: string,
  ): void {
    const type = MeerkatClient.requireClosedStringField(
      raw,
      "type",
      Object.keys(SYSTEM_NOTICE_BLOCK_TYPES),
      context,
    );
    const validateContent = (): void => {
      if (!Object.prototype.hasOwnProperty.call(raw, "content")) return;
      MeerkatClient.requireRecordArray(raw.content, `${context}: content`).forEach(
        (block, index) =>
          MeerkatClient.validateGeneratedContentBlock(
            block,
            `${context}: content[${index}]`,
            true,
          ),
      );
    };

    if (type === "comms") {
      MeerkatClient.requireClosedStringField(
        raw,
        "direction",
        Object.keys(SYSTEM_NOTICE_DIRECTIONS),
        context,
      );
      MeerkatClient.requirePresentStringField(raw, "kind", context);
      for (const field of ["intent", "request_id", "status", "summary"] as const) {
        MeerkatClient.validateOptionalStringField(raw, field, context);
      }
      if (Object.prototype.hasOwnProperty.call(raw, "peer")) {
        const peer = MeerkatClient.requireRecord(raw.peer, "peer", context);
        MeerkatClient.requireStringField(peer, "id", `${context}: peer`);
        MeerkatClient.validateOptionalStringField(peer, "display_name", `${context}: peer`);
      }
      if (Object.prototype.hasOwnProperty.call(raw, "sender_taint")) {
        MeerkatClient.requireClosedStringField(
          raw,
          "sender_taint",
          ["clean", "tainted"],
          context,
        );
      }
      validateContent();
    } else if (type === "external_event") {
      MeerkatClient.requirePresentStringField(raw, "event_type", context);
      MeerkatClient.requirePresentStringField(raw, "source", context);
      MeerkatClient.validateOptionalStringField(raw, "body", context);
      MeerkatClient.validateOptionalStringField(raw, "summary", context);
      validateContent();
    } else if (type === "tool_config") {
      MeerkatClient.validateToolConfigPayload(raw.payload, `${context}: payload`);
    } else if (type === "mcp") {
      MeerkatClient.validateOptionalConfinementRefusal(raw, context);
      for (const field of ["detail", "server_id"] as const) {
        MeerkatClient.validateOptionalStringField(raw, field, context);
      }
      if (Object.prototype.hasOwnProperty.call(raw, "operation")) {
        MeerkatClient.requireClosedStringField(
          raw,
          "operation",
          ["add", "remove", "reload"],
          context,
        );
      }
      if (Object.prototype.hasOwnProperty.call(raw, "pending_sources")) {
        MeerkatClient.requireStringArray(raw.pending_sources, `${context}: pending_sources`);
      }
      // rkat-rpc 0.9.3 and earlier wrote the lifecycle bit as `persisted`.
      for (const field of ["settled", "persisted"] as const) {
        MeerkatClient.validateOptionalBooleanField(raw, field, context);
      }
      if (Object.prototype.hasOwnProperty.call(raw, "phase")) {
        MeerkatClient.requireClosedStringField(
          raw,
          "phase",
          ["pending", "applied", "draining", "forced", "failed"],
          context,
        );
      }
    } else if (type === "background_job") {
      MeerkatClient.requireStringField(raw, "job_id", context);
      MeerkatClient.requireClosedStringField(
        raw,
        "status",
        ["completed", "failed", "aborted", "cancelled", "retired", "terminated"],
        context,
      );
      MeerkatClient.validateOptionalStringField(raw, "detail", context);
      MeerkatClient.validateOptionalStringField(raw, "display_name", context);
    } else if (type === "auth") {
      MeerkatClient.requirePresentStringField(raw, "state", context);
      MeerkatClient.validateOptionalStringField(raw, "binding", context);
      MeerkatClient.validateOptionalStringField(raw, "detail", context);
    } else if (type === "runtime_notice") {
      MeerkatClient.requirePresentStringField(raw, "category", context);
      MeerkatClient.validateOptionalStringField(raw, "detail", context);
      validateContent();
    } else if (type === "tool_process_interrupted") {
      MeerkatClient.requireStringField(raw, "run_id", context);
      if (raw.tool_call_id !== null) {
        MeerkatClient.validateOptionalStringField(raw, "tool_call_id", context);
      }
      // Core decodes a variant it does not know as unknown, so only the tag
      // is required here: a newer kind is not a malformed row.
      for (const field of ["spawner", "cessation", "disposition"] as const) {
        const tagged = MeerkatClient.requireRecord(raw[field], field, context);
        MeerkatClient.requireStringField(tagged, "kind", `${context}: ${field}`);
      }
    } else if (type === "fork_boundary") {
      for (const field of ["child_session_id", "summary"] as const) {
        MeerkatClient.requirePresentStringField(raw, field, context);
      }
      for (const field of ["fork", "source_system_prompt"] as const) {
        MeerkatClient.requireStringField(raw, field, context);
      }
      MeerkatClient.requireRecord(raw.source, "source", context);
      const tools = MeerkatClient.requireRecord(raw.tools, "tools", context);
      MeerkatClient.requireStringField(tools, "comparison", `${context}: tools`);
    } else {
      MeerkatClient.validateOptionalStringField(raw, "summary", context);
    }
  }

  private static validateWireAssistantBlock(
    raw: Record<string, unknown>,
    context: string,
  ): void {
    const blockType = MeerkatClient.requireClosedStringField(
      raw,
      "block_type",
      [
        "text",
        "transcript",
        "reasoning",
        "tool_use",
        "server_tool_content",
        "image",
        "unknown",
      ],
      context,
    );
    if (blockType === "unknown") return;

    const data = MeerkatClient.requireRecord(raw.data, "data", context);
    MeerkatClient.validateOptionalMetaRecord(data, `${context}: data`);
    if (blockType === "text") {
      MeerkatClient.requirePresentStringField(data, "text", `${context}: data`);
    } else if (blockType === "transcript") {
      MeerkatClient.requirePresentStringField(data, "text", `${context}: data`);
      const source = MeerkatClient.requireRecord(data.source, "source", `${context}: data`);
      const sourceKind = MeerkatClient.requireClosedStringField(
        source,
        "kind",
        Object.keys(TRANSCRIPT_SOURCE_KINDS),
        `${context}: data.source`,
      );
      if (sourceKind === "unknown") {
        MeerkatClient.requirePresentStringField(
          source,
          "debug",
          `${context}: data.source`,
        );
      }
    } else if (blockType === "reasoning") {
      MeerkatClient.validateOptionalStringField(data, "text", `${context}: data`);
    } else if (blockType === "tool_use") {
      MeerkatClient.requireOwnField(data, "args", `${context}: data`);
      MeerkatClient.requireStringField(data, "id", `${context}: data`);
      MeerkatClient.requireStringField(data, "name", `${context}: data`);
    } else if (blockType === "server_tool_content") {
      MeerkatClient.requireOwnField(data, "content", `${context}: data`);
      MeerkatClient.requireRecord(data.kind, "kind", `${context}: data`);
      MeerkatClient.validateOptionalStringField(data, "id", `${context}: data`);
    } else {
      MeerkatClient.requireRecord(data.blob_ref, "blob_ref", `${context}: data`);
      MeerkatClient.requireNonNegativeIntegerField(data, "height", `${context}: data`);
      MeerkatClient.requireStringField(data, "image_id", `${context}: data`);
      MeerkatClient.requirePresentStringField(data, "media_type", `${context}: data`);
      MeerkatClient.requireRecord(data.meta, "meta", `${context}: data`);
      MeerkatClient.requireRecord(
        data.revised_prompt,
        "revised_prompt",
        `${context}: data`,
      );
      MeerkatClient.requireNonNegativeIntegerField(data, "width", `${context}: data`);
    }
  }

  private static validateWireToolResult(
    raw: Record<string, unknown>,
    context: string,
  ): void {
    MeerkatClient.requireStringField(raw, "tool_use_id", context);
    const content = MeerkatClient.requireOwnField(raw, "content", context);
    if (typeof content !== "string" && !Array.isArray(content)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: invalid content`);
    }
    if (Array.isArray(content)) {
      MeerkatClient.requireRecordArray(content, `${context}: content`).forEach(
        (block, index) =>
          MeerkatClient.validateGeneratedContentBlock(
            block,
            `${context}: content[${index}]`,
            false,
          ),
      );
    }
    MeerkatClient.validateOptionalBooleanField(raw, "is_error", context);
    MeerkatClient.parseToolDispatchSettlementFailures(raw, context);
  }

  private static parseToolDispatchSettlementFailures(
    result: Record<string, unknown>,
    context: string,
  ): ToolDispatchSettlementFailure[] {
    if (!Object.prototype.hasOwnProperty.call(result, "settlement_failures")) {
      return [];
    }
    return MeerkatClient.requireRecordArray(
      result.settlement_failures,
      `${context}: settlement_failures`,
    ).map((record, index): ToolDispatchSettlementFailure => {
      const itemContext = `${context}: settlement_failures[${index}]`;
      if (
        Object.keys(record).some(
          (key) => !Object.prototype.hasOwnProperty.call(SETTLEMENT_FIELD_DOMAINS, key),
        )
      ) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${itemContext}: unknown settlement field`,
        );
      }
      return {
        admission_source: MeerkatClient.requireClosedStringField(
          record,
          "admission_source",
          SETTLEMENT_FIELD_DOMAINS.admission_source,
          itemContext,
        ) as ToolDispatchAdmissionSource,
        effect_kind: MeerkatClient.requireClosedStringField(
          record,
          "effect_kind",
          SETTLEMENT_FIELD_DOMAINS.effect_kind,
          itemContext,
        ) as LiveBridgeEffectKind,
        physical_outcome: MeerkatClient.requireClosedStringField(
          record,
          "physical_outcome",
          SETTLEMENT_FIELD_DOMAINS.physical_outcome,
          itemContext,
        ) as LiveBridgeEffectOutcome,
        failure_kind: MeerkatClient.requireClosedStringField(
          record,
          "failure_kind",
          SETTLEMENT_FIELD_DOMAINS.failure_kind,
          itemContext,
        ) as ToolDispatchTerminalErrorKind,
      };
    });
  }

  private static validateWireHistoryRow(
    raw: Record<string, unknown>,
    context: string,
  ): void {
    const role = MeerkatClient.requireStringField(raw, "role", context);
    MeerkatClient.requireStringField(raw, "created_at", context);
    for (const field of ["interaction_id", "run_id"] as const) {
      if (
        Object.prototype.hasOwnProperty.call(raw, field) &&
        (typeof raw[field] !== "string" || raw[field].length === 0)
      ) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: ${field} must be non-empty string`,
        );
      }
    }
    if (role === "system") {
      MeerkatClient.requirePresentStringField(raw, "content", context);
      return;
    }
    if (role === "system_notice") {
      const kind = MeerkatClient.requireStringField(raw, "kind", context);
      if (!Object.prototype.hasOwnProperty.call(SYSTEM_NOTICE_KINDS, kind)) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: unsupported kind ${JSON.stringify(kind)}`,
        );
      }
      MeerkatClient.validateOptionalStringField(raw, "body", context);
      if (Object.prototype.hasOwnProperty.call(raw, "blocks")) {
        MeerkatClient.requireRecordArray(raw.blocks, `${context}: blocks`).forEach(
          (block, index) =>
            MeerkatClient.validateSystemNoticeBlock(
              block,
              `${context}: blocks[${index}]`,
            ),
        );
      }
      return;
    }
    if (role === "user") {
      if (raw.content == null || (!Array.isArray(raw.content) && typeof raw.content !== "string")) {
        throw new MeerkatError("INVALID_RESPONSE", `${context}: missing content`);
      }
      if (Array.isArray(raw.content)) {
        MeerkatClient.requireRecordArray(raw.content, `${context}: content`).forEach(
          (block, index) =>
            MeerkatClient.validateGeneratedContentBlock(
              block,
              `${context}: content[${index}]`,
              false,
            ),
        );
      }
      if (Object.prototype.hasOwnProperty.call(raw, "transcript_role")) {
        MeerkatClient.requireClosedStringField(
          raw,
          "transcript_role",
          Object.keys(TRANSCRIPT_USER_ROLES),
          context,
        );
      }
      return;
    }
    if (role === "block_assistant") {
      MeerkatClient.validateOptionalStringField(raw, "assistant_message_id", context);
      MeerkatClient.parseRealtimeMessageOrigin(raw.realtime_origin, `${context}: realtime_origin`);
      MeerkatClient.requireRecordArray(raw.blocks, `${context}: blocks`).forEach(
        (block, index) =>
          MeerkatClient.validateWireAssistantBlock(
            block,
            `${context}: blocks[${index}]`,
          ),
      );
      // A nonterminal snapshot (a voice turn still speaking) carries no stop
      // reason; the wire type has it optional.
      if (raw.stop_reason == null) return;
      const stopReason = MeerkatClient.requireStringField(raw, "stop_reason", context);
      if (!Object.prototype.hasOwnProperty.call(WIRE_STOP_REASONS, stopReason)) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: unsupported stop_reason ${JSON.stringify(stopReason)}`,
        );
      }
      return;
    }
    if (role === "tool_results") {
      MeerkatClient.requireRecordArray(raw.results, `${context}: results`).forEach(
        (result, index) =>
          MeerkatClient.validateWireToolResult(
            result,
            `${context}: results[${index}]`,
          ),
      );
      return;
    }
    throw new MeerkatError(
      "INVALID_RESPONSE",
      `${context}: unsupported role ${JSON.stringify(role)}`,
    );
  }

  private static parseMobHostCapabilities(
    raw: unknown,
    context: string,
  ): RpcWireHostCapabilityFlags {
    const capabilities = MeerkatClient.requireRecord(raw, "capabilities", context);
    for (const field of [
      "approval_forwarding",
      "autonomous_members",
      "durable_sessions",
      "hard_cancel_member",
      "mcp",
      "memory_store",
    ] as const) {
      MeerkatClient.requireBooleanField(capabilities, field, context);
    }
    const trackedInputCancel = Object.prototype.hasOwnProperty.call(
      capabilities,
      "tracked_input_cancel",
    )
      ? MeerkatClient.requireBooleanField(capabilities, "tracked_input_cancel", context)
      : false;
    // A host that declared nothing leaves the member out, and it stays out
    // of the reading; a stated one must be a boolean.
    if (Object.prototype.hasOwnProperty.call(capabilities, "member_work_orders")) {
      MeerkatClient.requireBooleanField(capabilities, "member_work_orders", context);
    }
    MeerkatClient.requireStringField(capabilities, "engine_version", context);
    const protocolMin = MeerkatClient.requireNonNegativeIntegerField(
      capabilities,
      "protocol_min",
      context,
    );
    const protocolMax = MeerkatClient.requireNonNegativeIntegerField(
      capabilities,
      "protocol_max",
      context,
    );
    if (protocolMin > protocolMax) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: protocol_min exceeds protocol_max`,
      );
    }
    const liveEndpoint = MeerkatClient.optionalStringField(
      capabilities,
      "live_endpoint",
      context,
    );
    if (liveEndpoint === "") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: live_endpoint must be non-empty`,
      );
    }
    const resolvableProviders = Object.prototype.hasOwnProperty.call(
      capabilities,
      "resolvable_providers",
    )
      ? MeerkatClient.requireStringArray(
          capabilities.resolvable_providers,
          `${context}: resolvable_providers`,
        )
      : undefined;
    return {
      ...capabilities,
      tracked_input_cancel: trackedInputCancel,
      ...(resolvableProviders !== undefined
        ? { resolvable_providers: resolvableProviders }
        : {}),
    } as unknown as RpcWireHostCapabilityFlags;
  }

  private static parseMobHostStatus(raw: unknown, context: string): RpcMobHostStatus {
    const host = MeerkatClient.requireRecord(raw, "host", context);
    const bindPhase = MeerkatClient.requireStringField(host, "bind_phase", context);
    if (bindPhase !== "requested" && bindPhase !== "bound") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: unsupported bind_phase ${JSON.stringify(bindPhase)}`,
      );
    }
    MeerkatClient.requireStringField(host, "host_id", context);
    MeerkatClient.requireNonNegativeIntegerField(
      host,
      "materialized_member_count",
      context,
    );
    const authorityEpoch =
      host.authority_epoch == null
        ? undefined
        : MeerkatClient.requireNonNegativeIntegerField(host, "authority_epoch", context);
    const endpoint = MeerkatClient.optionalStringField(host, "endpoint", context);
    const capabilities =
      host.capabilities == null
        ? undefined
        : MeerkatClient.parseMobHostCapabilities(
            host.capabilities,
            `${context}: capabilities`,
          );
    if (
      bindPhase === "bound" &&
      (authorityEpoch === undefined || !endpoint || capabilities === undefined)
    ) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: bound host missing committed authority facts`,
      );
    }
    if (
      bindPhase === "requested" &&
      (authorityEpoch !== undefined || endpoint !== undefined || capabilities !== undefined)
    ) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: requested host must not claim committed authority facts`,
      );
    }
    if (
      host.control_reachability != null &&
      !["reachable", "stale", "unreachable", "unknown"].includes(
        String(host.control_reachability),
      )
    ) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: unsupported control_reachability`,
      );
    }
    if (host.last_seen_ms != null) {
      MeerkatClient.requireNonNegativeIntegerField(host, "last_seen_ms", context);
    }
    MeerkatClient.optionalStringField(host, "freshness_reason", context);
    return (capabilities === undefined
      ? host
      : { ...host, capabilities }) as unknown as RpcMobHostStatus;
  }

  private static parseRouteInstallObligation(
    raw: unknown,
    context: string,
  ): RpcWireRouteInstallObligation {
    const obligation = MeerkatClient.requireRecord(raw, "obligation", context);
    MeerkatClient.requireStringField(obligation, "edge_a", context);
    MeerkatClient.requireStringField(obligation, "edge_b", context);
    MeerkatClient.requireStringField(obligation, "host", context);
    return obligation as unknown as RpcWireRouteInstallObligation;
  }

  private static parseExternalRouteInstallObligation(
    raw: unknown,
    context: string,
  ): RpcWireExternalRouteInstallObligation {
    const obligation = MeerkatClient.requireRecord(raw, "obligation", context);
    MeerkatClient.requireStringField(obligation, "local", context);
    MeerkatClient.requireStringField(obligation, "peer_id", context);
    MeerkatClient.requireStringField(obligation, "peer_name", context);
    MeerkatClient.requireStringField(obligation, "host", context);
    return obligation as unknown as RpcWireExternalRouteInstallObligation;
  }

  private static requireBooleanField(
    raw: Record<string, unknown>,
    field: string,
    context: string,
  ): boolean {
    const value = raw[field];
    if (typeof value !== "boolean") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: ${field} must be boolean`);
    }
    return value;
  }

  private static requireStringArrayField(
    raw: Record<string, unknown>,
    field: string,
    context: string,
  ): string[] {
    const value = raw[field];
    if (!Array.isArray(value)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: ${field} must be array`);
    }
    return value.map((item, index) => {
      if (typeof item !== "string" || item.length === 0) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: ${field}[${index}] must be string`,
        );
      }
      return item;
    });
  }

  private static parseWireMobMemberStatus(
    raw: unknown,
    message: string,
  ): WireMobMemberStatus {
    if (
      typeof raw === "string" &&
      (["active", "retiring", "broken", "completed", "unknown"] as const).includes(
        raw as WireMobMemberStatus,
      )
    ) {
      return raw as WireMobMemberStatus;
    }
    throw new MeerkatError("INVALID_RESPONSE", message);
  }

  private static parseWireReachability(
    raw: unknown,
    field: string,
  ): WireReachability | undefined {
    if (raw == null) {
      return undefined;
    }
    const values: readonly WireReachability[] = [
      "reachable",
      "stale",
      "unreachable",
      "unknown",
    ];
    if (typeof raw === "string" && values.includes(raw as WireReachability)) {
      return raw as WireReachability;
    }
    throw new MeerkatError(
      "INVALID_RESPONSE",
      `Invalid mob/member_status response: ${field} must be a valid reachability`,
    );
  }

  /**
   * Parse the typed reason a member-status read carries no observed preview.
   * Absent (or `null`) means `output_preview`/`tokens_used` are observations.
   * The field is advisory and its vocabulary may grow: a reason this SDK
   * does not know reads as `{ unknown: <value> }`, so a newer server never
   * fails the read. A value that is not a string is malformed and fails
   * closed.
   */
  private static parseWireMemberPreviewUnavailable(
    raw: unknown,
    context: string,
  ): WireMemberPreviewUnavailable | MobMemberPreviewUnavailableUnknown | undefined {
    if (raw == null) {
      return undefined;
    }
    if (typeof raw !== "string") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: preview_unavailable must be a string`,
      );
    }
    const values: readonly WireMemberPreviewUnavailable[] = [
      "observation_deadline",
      "read_failed",
      "session_absent",
      "not_observed_while_retiring",
      "store_refused",
    ];
    return values.includes(raw as WireMemberPreviewUnavailable)
      ? (raw as WireMemberPreviewUnavailable)
      : { unknown: raw };
  }

  /**
   * Parse the registration hook call that refused a restored member's
   * registration. Absent (or `null`) means no host refused the member; a
   * value outside the closed vocabulary fails closed.
   */
  private static parseWireMemberRegistrationRefusal(
    raw: unknown,
    context: string,
  ): WireMemberRegistrationHookCall | undefined {
    if (raw == null) {
      return undefined;
    }
    const values: readonly WireMemberRegistrationHookCall[] = [
      "select_destination",
      "select_agent_mandate",
      "prepare_member_surface",
      "verify_member_surface",
    ];
    if (typeof raw === "string" && values.includes(raw as WireMemberRegistrationHookCall)) {
      return raw as WireMemberRegistrationHookCall;
    }
    throw new MeerkatError(
      "INVALID_RESPONSE",
      `${context}: registration_refusal must be a valid registration hook call`,
    );
  }

  /**
   * Parse the member's custody restore a mob start deferred: which restore,
   * and the cause its last attempt met. Absent (or `null`) means no restore
   * is deferred. The field is advisory and its vocabularies may grow: a
   * restore or cause this SDK does not know reads as `{ unknown: <value> }`,
   * and a field it does not know is ignored, so a newer server never fails
   * the read. A value that is not an object, or a restore or cause that is
   * not a string, is malformed and fails closed.
   */
  private static parseWireMemberCustodyDeferral(
    raw: unknown,
    context: string,
  ): MobMemberCustodyDeferral | undefined {
    if (raw == null) {
      return undefined;
    }
    if (typeof raw !== "object" || Array.isArray(raw)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: custody_deferred must be an object`,
      );
    }
    const record = raw as Record<string, unknown>;
    const restores: readonly WireMemberCustodyRestore[] = [
      "startup_binding",
      "cleanup_delivery",
    ];
    const causes: readonly WireMemberCustodyDeferralCause[] = [
      "served_elsewhere",
      "hosting_unavailable",
      "durable_tail_unprovable",
      "store_unavailable",
      "store_unreadable",
    ];
    const restore = record.restore;
    if (typeof restore !== "string") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: custody_deferred.restore must be a string`,
      );
    }
    const cause = record.cause;
    if (typeof cause !== "string") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: custody_deferred.cause must be a string`,
      );
    }
    return {
      restore: restores.includes(restore as WireMemberCustodyRestore)
        ? (restore as WireMemberCustodyRestore)
        : { unknown: restore },
      cause: causes.includes(cause as WireMemberCustodyDeferralCause)
        ? (cause as WireMemberCustodyDeferralCause)
        : { unknown: cause },
    };
  }

  private static parseMobPeerConnectivitySnapshot(
    raw: unknown,
    context: string,
  ): MobPeerConnectivitySnapshot {
    const record = MeerkatClient.requireRecord(
      raw,
      "peer_connectivity.snapshot",
      context,
    );
    const unreachableRaw = record.unreachable_peers;
    let unreachablePeers: MobUnreachablePeer[] = [];
    if (unreachableRaw !== undefined) {
      if (!Array.isArray(unreachableRaw)) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: peer_connectivity.snapshot.unreachable_peers must be array`,
        );
      }
      unreachablePeers = unreachableRaw.map((peer) => {
        const peerRecord = MeerkatClient.requireRecord(
          peer,
          "peer_connectivity.snapshot.unreachable_peers entry",
          context,
        );
        const peerId = MeerkatClient.requireStringField(peerRecord, "peer", context);
        const reason = MeerkatClient.optionalStringField(
          peerRecord,
          "reason",
          context,
          "peer_connectivity.snapshot.unreachable_peers entry reason",
        );
        return reason === undefined ? { peer: peerId } : { peer: peerId, reason };
      });
    }
    return {
      reachablePeerCount: MeerkatClient.requireNonNegativeIntegerField(
        record,
        "reachable_peer_count",
        context,
        "peer_connectivity.snapshot.reachable_peer_count",
      ),
      unknownPeerCount: MeerkatClient.requireNonNegativeIntegerField(
        record,
        "unknown_peer_count",
        context,
        "peer_connectivity.snapshot.unknown_peer_count",
      ),
      unreachablePeers,
    };
  }

  /**
   * Fail-closed parser for the tri-state `peer_connectivity` projection.
   * Switches on the variant `status` tag and THROWS on any unknown tag rather
   * than coalescing it into a permissive default. Absent connectivity (the
   * field was omitted) returns `undefined`. Mirrors the web SDK
   * `parseMobPeerConnectivity` and Python `_parse_mob_peer_connectivity`.
   */
  private static parseMobPeerConnectivity(
    raw: unknown,
    context: string,
  ): MobPeerConnectivity | undefined {
    if (raw == null) {
      return undefined;
    }
    const record = MeerkatClient.requireRecord(raw, "peer_connectivity", context);
    const status = record.status;
    switch (status) {
      case "not_applicable":
        return { status: "not_applicable" };
      case "probe_timed_out":
        return { status: "probe_timed_out" };
      case "known":
        return {
          status: "known",
          snapshot: MeerkatClient.parseMobPeerConnectivitySnapshot(
            record.snapshot,
            context,
          ),
        };
      default:
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: unknown peer_connectivity status ${JSON.stringify(status)}`,
        );
    }
  }

  /**
   * Parse a runtime-emitted handling mode against the closed WireHandlingMode
   * union. Fails closed on an absent or unrecognized variant — the SDK never
   * substitutes the client-requested mode for the runtime receipt. Mirrors the
   * web SDK `parseWireHandlingMode` and Python `_parse_wire_handling_mode`.
   */
  private static parseWireHandlingMode(
    raw: unknown,
    message: string,
  ): MobHandlingMode {
    if (raw === "queue" || raw === "steer") {
      return raw;
    }
    throw new MeerkatError("INVALID_RESPONSE", message);
  }

  /**
   * Parse a capability status against the externally-tagged Rust
   * `CapabilityStatus` enum: either the bare string variant (e.g. "Available")
   * or a single-key object like `{ DisabledByPolicy: {...} }`. The capability
   * vocabulary evolves, so we do not whitelist variants, but we fail closed on
   * an absent or otherwise unparseable status rather than fabricating a
   * permissive default. Mirrors Python `_parse_wire_capability_status`.
   */
  private static parseWireCapabilityStatus(raw: unknown, context: string): string {
    if (typeof raw === "string" && raw.length > 0) {
      return raw;
    }
    if (typeof raw === "object" && raw !== null && !Array.isArray(raw)) {
      const firstKey = Object.keys(raw as Record<string, unknown>)[0];
      if (typeof firstKey === "string" && firstKey.length > 0) {
        return firstKey;
      }
    }
    throw new MeerkatError(
      "INVALID_RESPONSE",
      `${context}: missing or invalid capability status`,
    );
  }

  /**
   * Parse a single capabilities/get entry, failing closed on absent/malformed
   * required fields rather than coercing to empty strings or a permissive
   * status default. Mirrors the Python capability parser.
   */
  private static parseWireCapabilityEntry(raw: unknown): Capability {
    const context = "Invalid capabilities/get response";
    const record = MeerkatClient.requireRecord(raw, "capability", context);
    return {
      id: MeerkatClient.requireStringField(record, "id", context),
      description: MeerkatClient.requireStringField(record, "description", context),
      status: MeerkatClient.parseWireCapabilityStatus(record.status, context),
    };
  }

  /**
   * Validate the generated `LiveOpenResult` contract without projecting or
   * normalizing its transport bootstrap. In particular, single-use tokens are
   * returned byte-for-byte as received and are never logged.
   */
  private static parseLiveOpenResult(
    raw: unknown,
    context: string,
  ): LiveOpenResult {
    const result = MeerkatClient.requireRecord(raw, "result", context);
    MeerkatClient.requireStringField(result, "channel_id", context);

    const capabilities = MeerkatClient.requireRecord(
      result.capabilities,
      "capabilities",
      context,
    );
    for (const field of [
      "audio_in",
      "audio_out",
      "barge_in_supported",
      "image_in",
      "provider_native_resume",
      "text_in",
      "text_out",
      "transcript_supported",
      "video_in",
    ] as const) {
      MeerkatClient.requireBooleanField(capabilities, field, `${context}: capabilities`);
    }

    const continuity = MeerkatClient.requireRecord(
      result.continuity,
      "continuity",
      context,
    );
    const continuityMode = MeerkatClient.requireClosedStringField(
      continuity,
      "mode",
      [
        "fresh",
        "transcript_only",
        "degraded",
        "provider_native_resume",
        "unknown",
      ],
      `${context}: continuity`,
    );
    if (continuityMode === "provider_native_resume") {
      MeerkatClient.requireStringField(
        continuity,
        "provider_session_id",
        `${context}: continuity`,
      );
    } else if (continuityMode === "unknown") {
      MeerkatClient.requirePresentStringField(
        continuity,
        "debug",
        `${context}: continuity`,
      );
    }

    const transport = MeerkatClient.requireRecord(
      result.transport,
      "transport",
      context,
    );
    const transportKind = MeerkatClient.requireClosedStringField(
      transport,
      "transport",
      ["websocket", "webrtc", "unknown"],
      `${context}: transport`,
    );
    if (transportKind === "websocket") {
      MeerkatClient.requireStringField(transport, "url", `${context}: transport`);
      MeerkatClient.requireStringField(transport, "token", `${context}: transport`);
    } else if (transportKind === "webrtc") {
      MeerkatClient.requireStringField(
        transport,
        "answer_method",
        `${context}: transport`,
      );
      MeerkatClient.requireStringField(transport, "token", `${context}: transport`);
      MeerkatClient.validateOptionalStringField(
        transport,
        "http_url",
        `${context}: transport`,
      );
    } else {
      MeerkatClient.requirePresentStringField(
        transport,
        "debug",
        `${context}: transport`,
      );
    }

    // What the open went ahead without. The server omits the field when
    // there is nothing to report. The vocabulary may grow: an advisory this
    // SDK does not know is kept as the string the server sent, so a newer
    // server never fails the open; a field that is not an array of non-empty
    // strings is malformed and fails closed.
    if (result.advisories !== undefined) {
      result.advisories = MeerkatClient.requireStringArray(
        result.advisories,
        `${context}: advisories`,
      );
    }

    return result as unknown as LiveOpenResult;
  }

  /** Validate the generated `LiveStatusResult` closed status vocabulary. */
  private static parseLiveStatusResult(
    raw: unknown,
    context: string,
  ): LiveStatusResult {
    const result = MeerkatClient.requireRecord(raw, "result", context);
    MeerkatClient.requireStringField(result, "channel_id", context);
    const status = MeerkatClient.requireRecord(result.status, "status", context);
    const statusKind = MeerkatClient.requireClosedStringField(
      status,
      "status",
      ["idle", "opening", "ready", "degraded", "closing", "closed", "unknown"],
      `${context}: status`,
    );
    if (statusKind === "degraded") {
      const reason = MeerkatClient.requireRecord(
        status.reason,
        "reason",
        `${context}: status`,
      );
      const reasonKind = MeerkatClient.requireClosedStringField(
        reason,
        "kind",
        [
          "rate_limited",
          "provider_throttled",
          "network_unstable",
          "other",
          "unknown",
        ],
        `${context}: status.reason`,
      );
      if (reasonKind === "other") {
        MeerkatClient.requirePresentStringField(
          reason,
          "detail",
          `${context}: status.reason`,
        );
      } else if (reasonKind === "unknown") {
        MeerkatClient.requirePresentStringField(
          reason,
          "debug",
          `${context}: status.reason`,
        );
      }
    } else if (statusKind === "unknown") {
      MeerkatClient.requirePresentStringField(status, "debug", `${context}: status`);
    }
    return result as unknown as LiveStatusResult;
  }

  private static parseLiveRefreshResult(raw: unknown): LiveRefreshResult {
    const context = "Invalid live/refresh response";
    const record = MeerkatClient.requireRecord(raw, "result", context);
    const status = MeerkatClient.requireStringField(record, "status", context);
    if (status !== "queued") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: unsupported status ${JSON.stringify(status)}`,
      );
    }
    return {
      status,
    };
  }

  private static parseLiveCloseResult(raw: unknown): LiveCloseResult {
    const context = "Invalid live/close response";
    const record = MeerkatClient.requireRecord(raw, "result", context);
    const status = MeerkatClient.requireStringField(record, "status", context);
    if (status !== "closed") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: unsupported status ${JSON.stringify(status)}`,
      );
    }
    return {
      status,
    };
  }

  private static parseLivePlaybackCompleteResult(
    raw: unknown,
  ): LivePlaybackCompleteResult {
    const context = "Invalid live/playback_complete response";
    const record = MeerkatClient.requireRecord(raw, "result", context);
    const status = MeerkatClient.requireStringField(record, "status", context);
    if (status !== "completed") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: unsupported status ${JSON.stringify(status)}`,
      );
    }
    return {
      status,
    };
  }

  private static parseSkillDiagnostics(raw: unknown): SkillRuntimeDiagnostics | undefined {
    if (raw == null) return undefined;
    const context = "Invalid run result";
    const data = MeerkatClient.requireRecord(raw, "skill_diagnostics", context);
    const sourceHealthRaw = MeerkatClient.requireRecord(
      data.source_health,
      "skill_diagnostics.source_health",
      context,
    );
    if (!Array.isArray(data.quarantined)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: missing skill_diagnostics.quarantined`,
      );
    }

    const quarantined = data.quarantined.map((item, index) => {
      const record = MeerkatClient.requireRecord(
        item,
        `skill_diagnostics.quarantined[${index}]`,
        context,
      );
      const identity = MeerkatClient.requireRecord(
        record.identity,
        `skill_diagnostics.quarantined[${index}].identity`,
        context,
      );
      return {
        sourceUuid: MeerkatClient.requireStringField(identity, "source_uuid", context),
        skillId: MeerkatClient.requirePresentStringField(identity, "raw_id", context),
        location: MeerkatClient.requirePresentStringField(record, "location", context),
        errorCode: MeerkatClient.requirePresentStringField(record, "error_code", context),
        errorClass: MeerkatClient.requirePresentStringField(record, "error_class", context),
        message: MeerkatClient.requirePresentStringField(record, "message", context),
        firstSeenUnixSecs: MeerkatClient.requireNonNegativeIntegerField(
          record,
          "first_seen_unix_secs",
          context,
          "skill_diagnostics.quarantined.first_seen_unix_secs",
        ),
        lastSeenUnixSecs: MeerkatClient.requireNonNegativeIntegerField(
          record,
          "last_seen_unix_secs",
          context,
          "skill_diagnostics.quarantined.last_seen_unix_secs",
        ),
      };
    });

    return {
      sourceHealth: {
        state: MeerkatClient.requireStringField(sourceHealthRaw, "state", context),
        invalidRatio: MeerkatClient.requireNumberField(
          sourceHealthRaw,
          "invalid_ratio",
          context,
          "skill_diagnostics.source_health.invalid_ratio",
        ),
        invalidCount: MeerkatClient.requireNonNegativeIntegerField(
          sourceHealthRaw,
          "invalid_count",
          context,
          "skill_diagnostics.source_health.invalid_count",
        ),
        totalCount: MeerkatClient.requireNonNegativeIntegerField(
          sourceHealthRaw,
          "total_count",
          context,
          "skill_diagnostics.source_health.total_count",
        ),
        failureStreak: MeerkatClient.requireNonNegativeIntegerField(
          sourceHealthRaw,
          "failure_streak",
          context,
          "skill_diagnostics.source_health.failure_streak",
        ),
        handshakeFailed: MeerkatClient.requireBooleanField(
          sourceHealthRaw,
          "handshake_failed",
          context,
        ),
      },
      quarantined,
      // Omit the key entirely when absent: emitting `collectionFault:
      // undefined` makes strict deep-equality (and honest JSON round-trips)
      // diverge from the wire shape.
      ...(data.collection_fault !== undefined && data.collection_fault !== null
        ? { collectionFault: data.collection_fault }
        : {}),
    };
  }

  private static checkVersionCompatible(server: string, client: string): boolean {
    // Drive contract-version compatibility off the generated helper
    // (mirrors `ContractVersion::is_compatible_with`) instead of a hand-rolled
    // copy of the rule (dogma row #193).
    return isCompatibleWith(server, client);
  }

  static parseRunResult(data: Record<string, unknown>): RunResult {
    const context = "Invalid run result";
    const parseUsageField = (raw: unknown, field: string): Usage => {
      try {
        return parseUsage(raw);
      } catch (error) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: ${field}.${(error as Error).message}`,
        );
      }
    };
    const usage = parseUsageField(data.usage, "usage");
    const runUsage = data.run_usage == null ? undefined : parseUsageField(data.run_usage, "run_usage");
    const reasoningEffort = parseReasoningEffortReport(data.reasoning_effort);
    const requestUsage = data.request_usage == null
      ? undefined
      : MeerkatClient.requireRecordArray(data.request_usage, context).map((row, index) =>
          parseUsageField(row, `request_usage[${index}]`),
        );

    const rawWarnings = data.schema_warnings;
    const schemaWarnings: SchemaWarning[] | undefined = rawWarnings == null
      ? undefined
      : MeerkatClient.requireRecordArray(rawWarnings, context).map(
          (w): SchemaWarning => ({
            provider: MeerkatClient.requirePresentStringField(w, "provider", context),
            path: MeerkatClient.requirePresentStringField(w, "path", context),
            message: MeerkatClient.requirePresentStringField(w, "message", context),
          }),
        );
    const rawExtractionError = data.extraction_error;
    const extractionError = rawExtractionError == null
      ? undefined
      : (() => {
          const extraction = MeerkatClient.requireRecord(
            rawExtractionError,
            "extraction_error",
            context,
          );
          return {
            lastOutput: MeerkatClient.requirePresentStringField(
              extraction,
              "last_output",
              context,
            ),
            attempts: MeerkatClient.requireNumberField(
              extraction,
              "attempts",
              context,
              "extraction_error.attempts",
            ),
            reason: MeerkatClient.requirePresentStringField(
              extraction,
              "reason",
              context,
            ),
          };
        })();
    // The skills the session's build left out. The answer names them beside
    // the run result on a call that did not take the turn's events; an
    // answer with no such member reported nothing.
    const skillResolutionFailures = data.skill_resolution_failures == null
      ? []
      : MeerkatClient.requireRecordArray(data.skill_resolution_failures, context).map((row) =>
          parseSkillResolutionFailure(row),
        );

    return {
      sessionId: MeerkatClient.requireStringField(data, "session_id", context),
      sessionRef: MeerkatClient.optionalStringField(data, "session_ref", context),
      text: MeerkatClient.requirePresentStringField(data, "text", context),
      turns: MeerkatClient.requireNumberField(data, "turns", context),
      toolCalls: MeerkatClient.requireNumberField(data, "tool_calls", context),
      usage,
      ...(runUsage !== undefined ? { runUsage } : {}),
      ...(requestUsage !== undefined ? { requestUsage } : {}),
      ...(reasoningEffort !== undefined ? { reasoningEffort } : {}),
      terminalCauseKind:
        typeof data.terminal_cause_kind === "string"
          ? (data.terminal_cause_kind as RunResult["terminalCauseKind"])
          : undefined,
      structuredOutput: data.structured_output,
      extractionError,
      schemaWarnings,
      skillDiagnostics: MeerkatClient.parseSkillDiagnostics(data.skill_diagnostics),
      ...(skillResolutionFailures.length > 0 ? { skillResolutionFailures } : {}),
    };
  }

  private static parseSessionLabels(
    raw: unknown,
    context: string,
  ): Readonly<Record<string, string>> {
    if (raw == null) {
      return {};
    }
    if (typeof raw !== "object" || Array.isArray(raw)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: labels must be object`);
    }
    return Object.fromEntries(
      Object.entries(raw as Record<string, unknown>).map(([key, value]) => [
        key,
        String(value),
      ]),
    );
  }

  static parseSessionSummary(data: Record<string, unknown>): SessionInfo {
    const context = "Invalid session/list response entry";
    return {
      sessionId: MeerkatClient.requireStringField(data, "session_id", context),
      sessionRef: MeerkatClient.optionalStringField(data, "session_ref", context),
      createdAt: MeerkatClient.requireNonNegativeIntegerField(data, "created_at", context),
      updatedAt: MeerkatClient.requireNonNegativeIntegerField(data, "updated_at", context),
      messageCount: MeerkatClient.requireNonNegativeIntegerField(data, "message_count", context),
      isActive: MeerkatClient.requireBooleanField(data, "is_active", context),
      totalTokens: MeerkatClient.requireNonNegativeIntegerField(data, "total_tokens", context),
      labels: MeerkatClient.parseSessionLabels(data.labels, context),
    };
  }

  static parseSessionInfo(data: Record<string, unknown>): SessionInfo {
    const context = "Invalid session/read response";
    return {
      sessionId: MeerkatClient.requireStringField(data, "session_id", context),
      sessionRef: MeerkatClient.optionalStringField(data, "session_ref", context),
      createdAt: MeerkatClient.requireNonNegativeIntegerField(data, "created_at", context),
      updatedAt: MeerkatClient.requireNonNegativeIntegerField(data, "updated_at", context),
      messageCount: MeerkatClient.requireNonNegativeIntegerField(data, "message_count", context),
      isActive: MeerkatClient.requireBooleanField(data, "is_active", context),
      totalTokens: data.total_tokens != null
        ? MeerkatClient.requireNonNegativeIntegerField(data, "total_tokens", context)
        : undefined,
      model: MeerkatClient.requireStringField(data, "model", context),
      provider: MeerkatClient.requireStringField(data, "provider", context),
      lastAssistantText: MeerkatClient.optionalStringField(
        data,
        "last_assistant_text",
        context,
      ),
      resolvedCapabilities: MeerkatClient.parseResolvedModelCapabilities(
        data.resolved_capabilities,
      ),
      labels: MeerkatClient.parseSessionLabels(data.labels, context),
    };
  }

  static parseResolvedModelCapabilities(data: unknown): ResolvedModelCapabilities | undefined {
    if (!data || typeof data !== "object") {
      return undefined;
    }
    const raw = data as Record<string, unknown>;
    const vision = raw.vision;
    const imageInput = raw.image_input;
    const imageToolResults = raw.image_tool_results;
    const inlineVideo = raw.inline_video;
    const realtime = raw.realtime;
    const webSearch = raw.web_search;
    const imageGeneration = raw.image_generation;
    if (
      typeof vision !== "boolean" ||
      typeof imageInput !== "boolean" ||
      typeof imageToolResults !== "boolean" ||
      typeof inlineVideo !== "boolean" ||
      typeof realtime !== "boolean" ||
      typeof webSearch !== "boolean" ||
      typeof imageGeneration !== "boolean"
    ) {
      return undefined;
    }
    return {
      vision,
      imageInput,
      imageToolResults,
      inlineVideo,
      realtime,
      webSearch,
      imageGeneration,
    };
  }


  static parseCommsSendReceipt(data: Record<string, unknown>): CommsSendResult {
    const context = "Invalid comms/send response";
    MeerkatClient.requireRecord(data, "result", context);
    const kind = MeerkatClient.requireStringField(data, "kind", context);
    let allowed: ReadonlySet<string>;
    switch (kind) {
      case "input_accepted":
        allowed = new Set(["kind", "interaction_id", "stream_reserved"]);
        MeerkatClient.requireStringField(data, "interaction_id", context);
        MeerkatClient.requireBooleanField(data, "stream_reserved", context);
        break;
      case "peer_message_sent":
      case "peer_lifecycle_sent":
        allowed = new Set(["kind", "envelope_id", "delivery"]);
        MeerkatClient.requireStringField(data, "envelope_id", context);
        MeerkatClient.requirePeerDeliveryOutcome(data, context);
        break;
      case "peer_request_sent":
        allowed = new Set([
          "kind",
          "envelope_id",
          "interaction_id",
          "request_id",
          "stream_reserved",
          "delivery",
        ]);
        MeerkatClient.requireStringField(data, "envelope_id", context);
        MeerkatClient.requireStringField(data, "interaction_id", context);
        MeerkatClient.requireStringField(data, "request_id", context);
        MeerkatClient.requireBooleanField(data, "stream_reserved", context);
        MeerkatClient.requirePeerDeliveryOutcome(data, context);
        break;
      case "peer_response_sent":
        allowed = new Set(["kind", "envelope_id", "in_reply_to", "delivery"]);
        MeerkatClient.requireStringField(data, "envelope_id", context);
        MeerkatClient.requireStringField(data, "in_reply_to", context);
        MeerkatClient.requirePeerDeliveryOutcome(data, context);
        break;
      default:
        throw new MeerkatError("INVALID_RESPONSE", `${context}: invalid kind`);
    }
    const unknown = Object.keys(data).find((field) => !allowed.has(field));
    if (unknown !== undefined) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: unknown field ${unknown}`);
    }
    return data as unknown as CommsSendResult;
  }

  /**
   * Validate `delivery` on a peer `comms/send` receipt: exactly one
   * `PeerDeliveryOutcome` form, a unit variant name or
   * `{"durably_resolved": {"outcome": <terminal outcome>}}`. Mirrors the
   * Python SDK `_require_peer_delivery_outcome`.
   */
  private static requirePeerDeliveryOutcome(
    data: Record<string, unknown>,
    context: string,
  ): void {
    if (!Object.prototype.hasOwnProperty.call(data, "delivery")) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: missing delivery`);
    }
    const delivery = data.delivery;
    if (typeof delivery === "string") {
      if (!Object.prototype.hasOwnProperty.call(PEER_DELIVERY_UNIT_OUTCOMES, delivery)) {
        throw new MeerkatError("INVALID_RESPONSE", `${context}: invalid delivery`);
      }
      return;
    }
    if (typeof delivery !== "object" || delivery === null || Array.isArray(delivery)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: invalid delivery`);
    }
    const variants = Object.keys(delivery);
    if (variants.length !== 1 || variants[0] !== "durably_resolved") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: invalid delivery`);
    }
    const resolved = (delivery as Record<string, unknown>).durably_resolved;
    if (typeof resolved !== "object" || resolved === null || Array.isArray(resolved)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: invalid delivery.durably_resolved`,
      );
    }
    const unknown = Object.keys(resolved).find((field) => field !== "outcome");
    if (unknown !== undefined) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: unknown field delivery.durably_resolved.${unknown}`,
      );
    }
    const outcome = (resolved as Record<string, unknown>).outcome;
    if (
      typeof outcome !== "string" ||
      !Object.prototype.hasOwnProperty.call(PEER_INGRESS_TERMINAL_OUTCOMES, outcome)
    ) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: invalid delivery.durably_resolved.outcome`,
      );
    }
  }

  private static parseMemberProgressSnapshot(
    raw: unknown,
    context: string,
  ): WireMemberProgressSnapshot {
    const progress = MeerkatClient.requireRecord(raw, "progress", context);
    const runState = MeerkatClient.requireStringField(progress, "run_state", context);
    if (runState !== "idle" && runState !== "run_open" && runState !== "unknown") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: invalid progress.run_state`);
    }
    const lastProgressEvent = MeerkatClient.requireStringField(
      progress,
      "last_progress_event",
      context,
    );
    if (
      lastProgressEvent !== "execution_advanced" &&
      lastProgressEvent !== "became_idle" &&
      lastProgressEvent !== "unchanged"
    ) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: invalid progress.last_progress_event`,
      );
    }
    const health = MeerkatClient.requireStringField(progress, "health", context);
    if (health !== "healthy" && health !== "degraded" && health !== "wedged" && health !== "unknown") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: invalid progress.health`);
    }
    MeerkatClient.requireNonNegativeIntegerField(
      progress,
      "in_flight_work",
      context,
      "progress.in_flight_work",
    );
    MeerkatClient.requireNonNegativeIntegerField(
      progress,
      "last_progress_at_ms",
      context,
      "progress.last_progress_at_ms",
    );
    const allowed = new Set([
      "run_state",
      "in_flight_work",
      "last_progress_at_ms",
      "last_progress_event",
      "health",
    ]);
    const unknown = Object.keys(progress).find((field) => !allowed.has(field));
    if (unknown !== undefined) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: unknown progress field ${unknown}`,
      );
    }
    return progress as unknown as WireMemberProgressSnapshot;
  }

  private static parseMemberLifecycleCapabilities(
    raw: unknown,
  ): WireMemberLifecycleCapabilities | undefined {
    if (raw == null) {
      return undefined;
    }
    const context = "Invalid mob/member_status response";
    const record = MeerkatClient.requireRecord(raw, "lifecycle_capabilities", context);
    return {
      transcript_edits: MeerkatClient.requireBooleanField(
        record,
        "transcript_edits",
        context,
      ),
      revisions: MeerkatClient.requireBooleanField(record, "revisions", context),
      resume_after_restart: MeerkatClient.requireBooleanField(
        record,
        "resume_after_restart",
        context,
      ),
    };
  }

  private static parseNonPortableDisabled(
    raw: unknown,
  ): WireNonPortableResourceKind[] | undefined {
    if (raw == null) {
      return undefined;
    }
    const values: readonly WireNonPortableResourceKind[] = [
      "rust_bundles",
      "per_spawn_external_tools",
      "mob_default_external_tools",
      "default_llm_client_override",
      "host_surface_mcp_allowlist",
      "workgraph_tools",
    ];
    if (
      !Array.isArray(raw) ||
      raw.some(
        (entry) =>
          typeof entry !== "string" ||
          !values.includes(entry as WireNonPortableResourceKind),
      )
    ) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mob/member_status response: non_portable_disabled must contain valid resource kinds",
      );
    }
    return raw as WireNonPortableResourceKind[];
  }

  static parseModelsCatalog(data: Record<string, unknown>): ModelsCatalog {
    const context = "Invalid models/catalog response";
    const contractVersion = MeerkatClient.parseContractVersion(
      data.contract_version,
      context,
    );

    const optionalNonNegativeIntegerField = (
      raw: Record<string, unknown>,
      field: string,
      fieldContext: string,
    ): number | undefined => {
      if (!(field in raw) || raw[field] == null) {
        return undefined;
      }
      return MeerkatClient.requireNonNegativeIntegerField(raw, field, fieldContext);
    };

    const defaultedBooleanField = (
      raw: Record<string, unknown>,
      field: string,
      fieldContext: string,
    ): boolean => {
      if (!(field in raw)) {
        return false;
      }
      return MeerkatClient.requireBooleanField(raw, field, fieldContext);
    };

    const parseProfile = (
      raw: unknown,
      profileContext: string,
    ): ModelProfile | undefined => {
      if (raw == null) {
        return undefined;
      }
      const profile = MeerkatClient.requireRecord(raw, "profile", profileContext);
      if (!("params_schema" in profile) || profile.params_schema === undefined) {
        throw new MeerkatError("INVALID_RESPONSE", `${profileContext}: missing params_schema`);
      }
      return {
        // Present-but-empty is wire-legal: self-hosted models declared
        // without `family` serialize model_family as "" (serde default).
        modelFamily: MeerkatClient.requirePresentStringField(
          profile,
          "model_family",
          profileContext,
        ),
        supportsTemperature: MeerkatClient.requireBooleanField(
          profile,
          "supports_temperature",
          profileContext,
        ),
        supportsThinking: MeerkatClient.requireBooleanField(
          profile,
          "supports_thinking",
          profileContext,
        ),
        supportsReasoning: MeerkatClient.requireBooleanField(
          profile,
          "supports_reasoning",
          profileContext,
        ),
        vision: defaultedBooleanField(profile, "vision", profileContext),
        imageInput: defaultedBooleanField(profile, "image_input", profileContext),
        imageToolResults: defaultedBooleanField(
          profile,
          "image_tool_results",
          profileContext,
        ),
        inlineVideo: defaultedBooleanField(profile, "inline_video", profileContext),
        realtime: defaultedBooleanField(profile, "realtime", profileContext),
        webSearch: defaultedBooleanField(profile, "supports_web_search", profileContext),
        imageGeneration: defaultedBooleanField(
          profile,
          "image_generation",
          profileContext,
        ),
        paramsSchema: profile.params_schema,
        // Advisory: the levels of the model's direct provider route; absent
        // when no source states them.
        ...(Array.isArray(profile.reasoning_effort_levels)
          ? {
            reasoningEffortLevels: profile.reasoning_effort_levels.filter(
              (level): level is string => typeof level === "string",
            ),
          }
          : {}),
      };
    };

    const providersRaw = MeerkatClient.requireRecordArray(
      data.providers,
      `${context}: providers`,
    );

    return {
      contractVersion,
      providers: providersRaw.map((provider, providerIndex) => {
        const providerContext = `${context}: providers[${providerIndex}]`;
        const modelsRaw = MeerkatClient.requireRecordArray(
          provider.models,
          `${providerContext}.models`,
        );
        return {
          provider: MeerkatClient.requireStringField(
            provider,
            "provider",
            providerContext,
          ),
          defaultModelId: MeerkatClient.requireStringField(
            provider,
            "default_model_id",
            providerContext,
          ),
          models: modelsRaw.map((model, modelIndex) => {
            const modelContext = `${providerContext}.models[${modelIndex}]`;
            const tier = MeerkatClient.requireStringField(model, "tier", modelContext);
            if (tier !== "recommended" && tier !== "supported") {
              throw new MeerkatError(
                "INVALID_RESPONSE",
                `${modelContext}: tier must be recommended or supported`,
              );
            }
            return {
              id: MeerkatClient.requireStringField(model, "id", modelContext),
              // Present-but-empty is wire-legal: self-hosted models declared
              // without `display_name` serialize it as "" (serde default).
              displayName: MeerkatClient.requirePresentStringField(
                model,
                "display_name",
                modelContext,
              ),
              tier,
              contextWindow: optionalNonNegativeIntegerField(
                model,
                "context_window",
                modelContext,
              ),
              maxOutputTokens: optionalNonNegativeIntegerField(
                model,
                "max_output_tokens",
                modelContext,
              ),
              serverId: MeerkatClient.optionalStringField(
                model,
                "server_id",
                modelContext,
              ),
              profile: parseProfile(model.profile, `${modelContext}.profile`),
            };
          }),
        };
      }),
    };
  }

  private static parseContractVersion(raw: unknown, context: string): {
    major: number;
    minor: number;
    patch: number;
  } {
    const parseComponent = (value: unknown, field: string): number => {
      const parsed =
        typeof value === "number"
          ? value
          : typeof value === "string" && /^\d+$/.test(value)
            ? Number(value)
            : undefined;
      if (typeof parsed === "number" && Number.isSafeInteger(parsed) && parsed >= 0) {
        return parsed;
      }
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: contract_version.${field} must be non-negative integer`,
      );
    };

    if (raw && typeof raw === "object" && !Array.isArray(raw)) {
      const record = raw as Record<string, unknown>;
      return {
        major: parseComponent(record.major, "major"),
        minor: parseComponent(record.minor, "minor"),
        patch: parseComponent(record.patch, "patch"),
      };
    }
    if (typeof raw === "string") {
      const match = /^(\d+)\.(\d+)\.(\d+)$/.exec(raw);
      if (match) {
        return {
          major: parseComponent(match[1], "major"),
          minor: parseComponent(match[2], "minor"),
          patch: parseComponent(match[3], "patch"),
        };
      }
    }
    throw new MeerkatError("INVALID_RESPONSE", `${context}: missing contract_version`);
  }

  private static requireScheduleLiteral(
    data: Record<string, unknown>,
    field: string,
    allowed: readonly string[],
    context: string,
  ): string {
    const value = MeerkatClient.requireStringField(data, field, context);
    if (!allowed.includes(value)) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: invalid ${field} ${JSON.stringify(value)}`,
      );
    }
    return value;
  }

  private static parseScheduleMisfirePolicy(
    raw: unknown,
    context: string,
  ): Record<string, unknown> {
    const policy = MeerkatClient.requireRecord(raw, "misfire_policy", context);
    const kind = MeerkatClient.requireScheduleLiteral(
      policy,
      "type",
      ["skip", "catch_up_within"],
      context,
    );
    if (kind === "catch_up_within") {
      MeerkatClient.requireNonNegativeIntegerField(policy, "window_seconds", context);
    }
    return policy;
  }

  private static parseScheduleLabels(
    data: Record<string, unknown>,
    context: string,
  ): Readonly<Record<string, string>> {
    if (!Object.prototype.hasOwnProperty.call(data, "labels")) {
      return {};
    }
    const labels = MeerkatClient.requireRecord(data.labels, "labels", context);
    return Object.fromEntries(
      Object.entries(labels).map(([key, value]) => {
        if (typeof value !== "string") {
          throw new MeerkatError(
            "INVALID_RESPONSE",
            `${context}: labels.${key} must be string`,
          );
        }
        return [key, value];
      }),
    );
  }

  private static optionalScheduleRecordField(
    data: Record<string, unknown>,
    field: string,
    context: string,
  ): Record<string, unknown> | undefined {
    if (data[field] == null) {
      return undefined;
    }
    return MeerkatClient.requireRecord(data[field], field, context);
  }

  private static optionalScheduleIntegerField(
    data: Record<string, unknown>,
    field: string,
    context: string,
  ): number | undefined {
    if (data[field] == null) {
      return undefined;
    }
    return MeerkatClient.requireNonNegativeIntegerField(data, field, context);
  }

  static parseSchedule(raw: unknown): Schedule {
    const context = "Invalid schedule response";
    const data = MeerkatClient.requireRecord(raw, "response", context);
    return {
      scheduleId: MeerkatClient.requireStringField(data, "schedule_id", context),
      phase: MeerkatClient.requireScheduleLiteral(
        data,
        "phase",
        ["active", "paused", "deleted"],
        context,
      ) as Schedule["phase"],
      revision: MeerkatClient.requireNonNegativeIntegerField(data, "revision", context),
      name: MeerkatClient.optionalStringField(data, "name", context),
      description: MeerkatClient.optionalStringField(data, "description", context),
      trigger: MeerkatClient.requireRecord(data.trigger, "trigger", context),
      target: MeerkatClient.requireRecord(data.target, "target", context),
      misfirePolicy: MeerkatClient.parseScheduleMisfirePolicy(
        data.misfire_policy,
        context,
      ),
      overlapPolicy: MeerkatClient.requireScheduleLiteral(
        data,
        "overlap_policy",
        ["allow_concurrent", "skip_if_running"],
        context,
      ) as Schedule["overlapPolicy"],
      missingTargetPolicy: MeerkatClient.requireScheduleLiteral(
        data,
        "missing_target_policy",
        ["skip", "mark_misfired"],
        context,
      ) as Schedule["missingTargetPolicy"],
      planningHorizonDays: MeerkatClient.requireNonNegativeIntegerField(
        data,
        "planning_horizon_days",
        context,
      ),
      planningHorizonOccurrences: MeerkatClient.requireNonNegativeIntegerField(
        data,
        "planning_horizon_occurrences",
        context,
      ),
      nextOccurrenceOrdinal: MeerkatClient.requireNonNegativeIntegerField(
        data,
        "next_occurrence_ordinal",
        context,
      ),
      planningCursorUtc: MeerkatClient.optionalStringField(
        data,
        "planning_cursor_utc",
        context,
      ),
      createdAtUtc: MeerkatClient.requireStringField(data, "created_at_utc", context),
      updatedAtUtc: MeerkatClient.requireStringField(data, "updated_at_utc", context),
      deletedAtUtc: MeerkatClient.optionalStringField(data, "deleted_at_utc", context),
      labels: MeerkatClient.parseScheduleLabels(data, context),
      supersededAckIds: MeerkatClient.parseStringArray(
        data.superseded_ack_ids,
        `${context}: superseded_ack_ids`,
      ),
      expiresAtUtc: MeerkatClient.optionalStringField(data, "expires_at_utc", context),
      ended: MeerkatClient.parseScheduleEnded(data, context),
      overdue: MeerkatClient.parseScheduleOverdue(data, context),
      readAtWake: MeerkatClient.parseScheduleWakeReferences(data, context),
      condition: MeerkatClient.optionalStringField(data, "condition", context),
      successor: MeerkatClient.optionalStringField(data, "successor", context),
    };
  }

  /**
   * Open on a read: each reference is an object with a string kind, and a
   * kind a later release added is kept as it came.
   */
  private static parseScheduleWakeReferences(
    data: Record<string, unknown>,
    context: string,
  ): Schedule["readAtWake"] {
    const references = data.read_at_wake;
    if (references === undefined || references === null) {
      return undefined;
    }
    if (!Array.isArray(references)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: read_at_wake must be an array`);
    }
    for (const reference of references) {
      if (
        typeof reference !== "object" ||
        reference === null ||
        Array.isArray(reference) ||
        typeof (reference as Record<string, unknown>).kind !== "string"
      ) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: a read_at_wake reference must be an object with a string kind`,
        );
      }
    }
    return references as NonNullable<Schedule["readAtWake"]>;
  }

  /** Closed on a write: a reference of a kind this SDK does not know is never sent. */
  private static scheduleWakeReferencesToSend(
    references: unknown,
    method: string,
  ): Record<string, string>[] | null | undefined {
    if (references === undefined || references === null) {
      return references;
    }
    const refusal = new MeerkatError(
      "INVALID_ARGS",
      `${method}: readAtWake is a list of { kind: "work_item", id } or { kind: "file", path }`,
    );
    if (!Array.isArray(references)) {
      throw refusal;
    }
    return references.map((reference) => {
      if (typeof reference !== "object" || reference === null || Array.isArray(reference)) {
        throw refusal;
      }
      const record = reference as Record<string, unknown>;
      const member = record.kind === "work_item" ? "id" : record.kind === "file" ? "path" : undefined;
      if (
        member === undefined ||
        typeof record[member] !== "string" ||
        Object.keys(record).length !== 2
      ) {
        throw refusal;
      }
      return { kind: record.kind as string, [member]: record[member] as string };
    });
  }

  /** A string sets the member, null removes it on an update, left out keeps it. */
  private static scheduleNameToSend(
    value: unknown,
    member: string,
    method: string,
  ): string | null | undefined {
    if (value === undefined || value === null || typeof value === "string") {
      return value;
    }
    throw new MeerkatError("INVALID_ARGS", `${method}: ${member} must be a string`);
  }

  /** The end of a schedule, where the answer carries one. The reason is an open vocabulary. */
  private static parseScheduleEnded(
    data: Record<string, unknown>,
    context: string,
  ): Schedule["ended"] {
    const ended = data.ended;
    if (ended === undefined || ended === null) {
      return undefined;
    }
    if (typeof ended !== "object" || Array.isArray(ended)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: ended must be an object`);
    }
    const record = ended as Record<string, unknown>;
    return {
      reason: MeerkatClient.requireStringField(record, "reason", context),
      atUtc: MeerkatClient.requireStringField(record, "at_utc", context),
      successor: MeerkatClient.optionalStringField(record, "successor", context),
    };
  }

  /**
   * Open on a read: a choice a later release added is kept as it came, and
   * the rest of the schedule reads.
   */
  private static parseScheduleOverdue(
    data: Record<string, unknown>,
    context: string,
  ): string | undefined {
    const overdue = data.overdue;
    if (overdue === undefined || overdue === null) {
      return undefined;
    }
    if (typeof overdue !== "string") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: overdue must be a string`);
    }
    return overdue;
  }

  /** Closed on a write: a choice this SDK does not know is never sent. */
  private static scheduleOverdueToSend(
    overdue: unknown,
    method: string,
  ): "each" | "latest_only" | undefined {
    if (overdue === undefined || overdue === null) {
      return undefined;
    }
    if (overdue !== "each" && overdue !== "latest_only") {
      throw new MeerkatError(
        "INVALID_ARGS",
        `${method}: overdue must be "each" or "latest_only"`,
      );
    }
    return overdue;
  }

  static parseScheduleOccurrence(raw: unknown): ScheduleOccurrencesResult["occurrences"][number] {
    const context = "Invalid schedule occurrence response";
    const data = MeerkatClient.requireRecord(raw, "response", context);
    return {
      occurrenceId: MeerkatClient.requireStringField(data, "occurrence_id", context),
      scheduleId: MeerkatClient.requireStringField(data, "schedule_id", context),
      scheduleRevision: MeerkatClient.requireNonNegativeIntegerField(
        data,
        "schedule_revision",
        context,
      ),
      occurrenceOrdinal: MeerkatClient.requireNonNegativeIntegerField(
        data,
        "occurrence_ordinal",
        context,
      ),
      phase: MeerkatClient.requireScheduleLiteral(
        data,
        "phase",
        [
          "pending",
          "claimed",
          "dispatching",
          "awaiting_completion",
          "completed",
          "skipped",
          "misfired",
          "superseded",
          "delivery_failed",
        ],
        context,
      ) as ScheduleOccurrencesResult["occurrences"][number]["phase"],
      dueAtUtc: MeerkatClient.requireStringField(data, "due_at_utc", context),
      triggerSnapshot: MeerkatClient.requireRecord(
        data.trigger_snapshot,
        "trigger_snapshot",
        context,
      ),
      targetSnapshot: MeerkatClient.requireRecord(
        data.target_snapshot,
        "target_snapshot",
        context,
      ),
      misfirePolicy: MeerkatClient.parseScheduleMisfirePolicy(
        data.misfire_policy,
        context,
      ),
      overlapPolicy: MeerkatClient.requireScheduleLiteral(
        data,
        "overlap_policy",
        ["allow_concurrent", "skip_if_running"],
        context,
      ) as ScheduleOccurrencesResult["occurrences"][number]["overlapPolicy"],
      missingTargetPolicy: MeerkatClient.requireScheduleLiteral(
        data,
        "missing_target_policy",
        ["skip", "mark_misfired"],
        context,
      ) as ScheduleOccurrencesResult["occurrences"][number]["missingTargetPolicy"],
      claimedBy: MeerkatClient.optionalStringField(data, "claimed_by", context),
      leaseExpiresAtUtc: MeerkatClient.optionalStringField(
        data,
        "lease_expires_at_utc",
        context,
      ),
      deliveryCorrelationId: MeerkatClient.optionalStringField(
        data,
        "delivery_correlation_id",
        context,
      ),
      lastReceipt: MeerkatClient.optionalScheduleRecordField(
        data,
        "last_receipt",
        context,
      ),
      failureClass: MeerkatClient.optionalStringField(data, "failure_class", context),
      runtimeOutcome: MeerkatClient.optionalScheduleRecordField(
        data,
        "runtime_outcome",
        context,
      ),
      failureDetail: MeerkatClient.optionalStringField(data, "failure_detail", context),
      attemptCount: MeerkatClient.requireNonNegativeIntegerField(
        data,
        "attempt_count",
        context,
      ),
      createdAtUtc: MeerkatClient.requireStringField(data, "created_at_utc", context),
      claimedAtUtc: MeerkatClient.optionalStringField(data, "claimed_at_utc", context),
      dispatchedAtUtc: MeerkatClient.optionalStringField(
        data,
        "dispatched_at_utc",
        context,
      ),
      completedAtUtc: MeerkatClient.optionalStringField(
        data,
        "completed_at_utc",
        context,
      ),
      supersededByRevision: MeerkatClient.optionalScheduleIntegerField(
        data,
        "superseded_by_revision",
        context,
      ),
      supersededByOccurrence: MeerkatClient.optionalStringField(
        data,
        "superseded_by_occurrence",
        context,
      ),
      missedDueTimes: MeerkatClient.optionalScheduleIntegerField(
        data,
        "missed_due_times",
        context,
      ),
      conditionNotMet: MeerkatClient.parseOccurrenceConditionNotMet(data, context),
    };
  }

  /** Present, and true, for an occurrence its schedule's condition skipped. */
  private static parseOccurrenceConditionNotMet(
    data: Record<string, unknown>,
    context: string,
  ): boolean | undefined {
    const conditionNotMet = data.condition_not_met;
    if (conditionNotMet === undefined || conditionNotMet === null) {
      return undefined;
    }
    if (typeof conditionNotMet !== "boolean") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: condition_not_met must be a boolean`,
      );
    }
    return conditionNotMet;
  }

  private static parseStringArray(value: unknown, context: string): string[] {
    // The Rust wire field is omitted when its canonical set is empty. Only
    // absence defaults to []; an explicit null is not a valid JSON array and
    // must fail closed like every other malformed present field.
    if (value === undefined) {
      return [];
    }
    return MeerkatClient.requireStringArray(value, context);
  }

  private static requireStringArray(value: unknown, context: string): string[] {
    if (!Array.isArray(value)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: expected array`);
    }
    return value.map((item, index) => {
      if (typeof item !== "string" || item.length === 0) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: entry ${index} must be string`,
        );
      }
      return item;
    });
  }

  private static parseRecordArray(
    value: unknown,
    context: string,
  ): Array<Record<string, unknown>> {
    if (value == null) {
      return [];
    }
    return MeerkatClient.requireRecordArray(value, context);
  }

  private static requireRecordArray(
    value: unknown,
    context: string,
  ): Array<Record<string, unknown>> {
    if (!Array.isArray(value)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: expected array`);
    }
    return value.map((item, index) =>
      MeerkatClient.requireRecord(item, `entry ${index}`, context),
    );
  }

  private static parseMobWireMembersBatchEdge(
    raw: unknown,
    context: string,
  ): WireMobWireMembersBatchEdge {
    const data = MeerkatClient.requireRecord(raw, "edge", context);
    return {
      a: MeerkatClient.requireStringField(data, "a", context),
      b: MeerkatClient.requireStringField(data, "b", context),
    };
  }

  private static parseMobWireMembersBatchEdges(
    raw: unknown,
    context: string,
  ): WireMobWireMembersBatchEdge[] {
    return MeerkatClient.requireRecordArray(raw, context).map((edge, index) =>
      MeerkatClient.parseMobWireMembersBatchEdge(edge, `${context} edge ${index}`),
    );
  }

  private static parseMobWireMembersBatchReport(
    data: Record<string, unknown>,
  ): MobWireMembersBatchResult {
    const context = "Invalid mob/wire_members_batch response";
    return {
      requested: MeerkatClient.requireNumberField(data, "requested", context),
      wired: MeerkatClient.parseMobWireMembersBatchEdges(data.wired, `${context} wired`),
      alreadyWired: MeerkatClient.parseMobWireMembersBatchEdges(
        data.already_wired,
        `${context} already_wired`,
      ),
    };
  }

  static parseMobProfileLookup(data: Record<string, unknown>): MobProfileLookupResult {
    const context = "Invalid mob/profile response";
    const name = MeerkatClient.requireStringField(data, "name", context);
    if (Boolean(data.not_found)) {
      return {
        notFound: true,
        name,
      };
    }
    return {
      notFound: false,
      name,
      profile:
        data.profile && typeof data.profile === "object"
          ? (data.profile as MobProfile)
          : undefined,
      revision: data.revision != null ? Number(data.revision) : undefined,
      createdAt: data.created_at != null ? String(data.created_at) : undefined,
      updatedAt: data.updated_at != null ? String(data.updated_at) : undefined,
    };
  }

  private static toWireCreateScheduleRequest(
    request: CreateScheduleRequest,
  ): RpcCreateScheduleRequest {
    return {
      name: request.name,
      description: request.description,
      trigger: request.trigger,
      target: request.target,
      misfire_policy: request.misfirePolicy,
      overlap_policy: request.overlapPolicy,
      missing_target_policy: request.missingTargetPolicy,
      labels: request.labels,
      planning_horizon_days: request.planningHorizonDays,
      planning_horizon_occurrences: request.planningHorizonOccurrences,
      expires_at_utc: request.expiresAtUtc,
      overdue: MeerkatClient.scheduleOverdueToSend(request.overdue, "schedule/create"),
      read_at_wake:
        MeerkatClient.scheduleWakeReferencesToSend(request.readAtWake, "schedule/create") ??
        undefined,
      condition:
        MeerkatClient.scheduleNameToSend(request.condition, "condition", "schedule/create") ??
        undefined,
      successor:
        MeerkatClient.scheduleNameToSend(request.successor, "successor", "schedule/create") ??
        undefined,
    };
  }

  private static toWireUpdateSchedulePatch(
    update: UpdateScheduleRequest["update"],
  ): Record<string, unknown> {
    return {
      expected_revision: update.expectedRevision,
      name: update.name,
      description: update.description,
      trigger: update.trigger,
      target: update.target,
      misfire_policy: update.misfirePolicy,
      overlap_policy: update.overlapPolicy,
      missing_target_policy: update.missingTargetPolicy,
      planning_horizon_days: update.planningHorizonDays,
      planning_horizon_occurrences: update.planningHorizonOccurrences,
      labels: update.labels,
      expires_at_utc: update.expiresAtUtc,
      overdue: MeerkatClient.scheduleOverdueToSend(update.overdue, "schedule/update"),
      read_at_wake: MeerkatClient.scheduleWakeReferencesToSend(
        update.readAtWake,
        "schedule/update",
      ),
      condition: MeerkatClient.scheduleNameToSend(update.condition, "condition", "schedule/update"),
      successor: MeerkatClient.scheduleNameToSend(update.successor, "successor", "schedule/update"),
    };
  }

  static parseSessionHistory(data: Record<string, unknown>): SessionHistory {
    const context = "Invalid session history response";
    const rawMessages = MeerkatClient.requireRecordArray(
      data.messages,
      `${context}: messages`,
    );
    rawMessages.forEach((message, index) =>
      MeerkatClient.validateWireHistoryRow(
        message,
        `${context}: messages[${index}]`,
      ),
    );
    return {
      sessionId: MeerkatClient.requireStringField(data, "session_id", context),
      sessionRef: data.session_ref != null ? String(data.session_ref) : undefined,
      messageCount: MeerkatClient.requireNumberField(data, "message_count", context),
      offset: MeerkatClient.requireNumberField(data, "offset", context),
      limit: data.limit != null ? Number(data.limit) : undefined,
      hasMore: MeerkatClient.requireBooleanField(data, "has_more", context),
      messages: rawMessages.map((message) => MeerkatClient.parseSessionMessage(message)),
    };
  }

  static parseSessionTranscriptRevision(
    data: Record<string, unknown>,
  ): SessionTranscriptRevision {
    const context = "Invalid session transcript revision response";
    const rawMessages = MeerkatClient.requireRecordArray(
      data.messages,
      `${context}: messages`,
    );
    rawMessages.forEach((message, index) =>
      MeerkatClient.validateWireHistoryRow(
        message,
        `${context}: messages[${index}]`,
      ),
    );
    return {
      sessionId: MeerkatClient.requireStringField(data, "session_id", context),
      sessionRef: data.session_ref != null ? String(data.session_ref) : undefined,
      revision: MeerkatClient.requireStringField(data, "revision", context),
      headRevision: MeerkatClient.requireStringField(data, "head_revision", context),
      messageCount: MeerkatClient.requireNumberField(data, "message_count", context),
      offset: MeerkatClient.requireNumberField(data, "offset", context),
      limit: data.limit != null ? Number(data.limit) : undefined,
      hasMore: MeerkatClient.requireBooleanField(data, "has_more", context),
      messages: rawMessages.map((message) => MeerkatClient.parseSessionMessage(message)),
    };
  }

  static parseSessionTranscriptRevisionList(
    data: Record<string, unknown>,
  ): SessionTranscriptRevisionList {
    const context = "Invalid session transcript revision list response";
    if (!Array.isArray(data.entries)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: entries must be a list`);
    }
    const rawEntries = data.entries as Array<Record<string, unknown>>;
    const entries: SessionTranscriptRevisionEntry[] = rawEntries.map((entry) => ({
      revision: MeerkatClient.requireStringField(entry, "revision", context),
      parentRevision: MeerkatClient.requireStringField(entry, "parent_revision", context),
      actor: entry.actor != null ? String(entry.actor) : undefined,
      reason: MeerkatClient.requireStringField(entry, "reason", context),
      committedAt: MeerkatClient.requireNumberField(entry, "committed_at", context),
    }));
    return {
      headRevision: MeerkatClient.requireStringField(data, "head_revision", context),
      entries,
    };
  }

  private static parseForkCacheLoweredRequestProvenance(
    raw: unknown,
    context: string,
  ): ForkCacheLoweredRequestProvenance {
    const data = MeerkatClient.requireRecord(raw, "lowered_request_provenance", context);
    const provider = MeerkatClient.requireClosedStringField(
      data,
      "provider",
      ["anthropic", "openai", "gemini", "self_hosted", "other"],
      context,
    ) as ForkCacheProvider;
    const encoding = MeerkatClient.requireClosedStringField(
      data,
      "encoding",
      [
        "anthropic_messages_json",
        "open_ai_responses_json",
        "open_ai_chat_completions_json",
        "gemini_generate_content_json",
      ],
      context,
    ) as ForkCacheLoweredRequestEncoding;
    const rawBodySha256 = MeerkatClient.requireOwnField(data, "body_sha256", context);
    if (
      !Array.isArray(rawBodySha256) ||
      rawBodySha256.length !== 32 ||
      rawBodySha256.some(
        (byte) => !Number.isInteger(byte) || Number(byte) < 0 || Number(byte) > 255,
      )
    ) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: body_sha256 must contain exactly 32 bytes`,
      );
    }
    return {
      provider,
      encoding,
      bodySha256: rawBodySha256 as number[],
    };
  }

  private static parseForkAuthoredCacheBreakpoint(
    raw: unknown,
    context: string,
  ): ForkAuthoredCacheBreakpoint {
    const data = MeerkatClient.requireRecord(raw, "authored_cache_breakpoint", context);
    const boundaryData = MeerkatClient.requireRecord(data.boundary, "boundary", context);
    const boundary: ForkCacheBreakpointBoundary = {
      kind: MeerkatClient.requireClosedStringField(
        boundaryData,
        "kind",
        ["system_profile_prefix", "transcript_after"],
        context,
      ) as ForkCacheBreakpointBoundary["kind"],
      messageCount: MeerkatClient.requireNonNegativeIntegerField(
        boundaryData,
        "message_count",
        context,
      ),
    };
    return {
      provider: MeerkatClient.requireClosedStringField(
        data,
        "provider",
        ["anthropic", "openai", "gemini", "self_hosted", "other"],
        context,
      ) as ForkCacheProvider,
      model: MeerkatClient.requireStringField(data, "model", context),
      boundary,
      canonicalPrefixSha256: MeerkatClient.requireStringField(
        data,
        "canonical_prefix_sha256",
        context,
      ),
      canonicalPrefixBytes: MeerkatClient.requireNonNegativeIntegerField(
        data,
        "canonical_prefix_bytes",
        context,
      ),
      renderedPrefixSha256: MeerkatClient.requireStringField(
        data,
        "rendered_prefix_sha256",
        context,
      ),
      renderedPrefixBytes: MeerkatClient.requireNonNegativeIntegerField(
        data,
        "rendered_prefix_bytes",
        context,
      ),
      loweredRequestProvenance: MeerkatClient.parseForkCacheLoweredRequestProvenance(
        data.lowered_request_provenance,
        context,
      ),
      ttl: MeerkatClient.parseForkCacheTtl(data, context),
    };
  }

  /**
   * Parse the cache lifetime recorded on authored breakpoint evidence. The
   * field is advisory and its vocabulary grows with provider cache
   * lifetimes: a lifetime this SDK does not know reads as
   * `{ unknown: <value> }`, so a newer server never fails the read. A
   * missing, empty or non-string `ttl` is malformed and fails closed.
   */
  private static parseForkCacheTtl(
    data: Record<string, unknown>,
    context: string,
  ): ForkCacheTtl | ForkCacheTtlUnknown {
    const ttls: readonly ForkCacheTtl[] = [
      "five_minutes",
      "one_hour",
      "thirty_minutes",
      "twenty_four_hours",
      "provider_default",
      "twelve_hours",
    ];
    const ttl = MeerkatClient.requireStringField(data, "ttl", context);
    return ttls.includes(ttl as ForkCacheTtl) ? (ttl as ForkCacheTtl) : { unknown: ttl };
  }

  private static parseForkPoint(raw: unknown, context: string): ForkPoint {
    const data = MeerkatClient.requireRecord(raw, "fork_point", context);
    return {
      messageCount: MeerkatClient.requireNonNegativeIntegerField(
        data,
        "message_count",
        context,
      ),
      authoredCacheBreakpoint: MeerkatClient.parseForkAuthoredCacheBreakpoint(
        data.authored_cache_breakpoint,
        context,
      ),
    };
  }

  private static parseForkCacheInheritance(
    raw: unknown,
    context: string,
  ): ForkCacheInheritance {
    const data = MeerkatClient.requireRecord(raw, "cache_inheritance", context);
    const status = MeerkatClient.requireClosedStringField(
      data,
      "status",
      ["available", "unavailable"],
      context,
    );
    if (status === "available") {
      return {
        status,
        forkPoint: MeerkatClient.parseForkPoint(data.fork_point, context),
      };
    }
    return {
      status: "unavailable",
      messageCount: MeerkatClient.requireNonNegativeIntegerField(
        data,
        "message_count",
        context,
      ),
      reason: MeerkatClient.requireClosedStringField(
        data,
        "reason",
        [
          "no_authored_breakpoint_at_boundary",
          "provider_model_mismatch",
          "target_identity_unresolved",
          "target_lowering_unavailable",
          "rendered_prefix_projection_unavailable",
          "authored_evidence_invalid",
        ],
        context,
      ) as ForkCacheInheritanceUnavailableReason,
    };
  }

  static parseSessionForkResult(data: RpcSessionForkResult): SessionForkResult {
    const context = "Invalid session fork response";
    const wire = data as unknown as Record<string, unknown>;
    return {
      sourceSessionId: MeerkatClient.requireStringField(wire, "source_session_id", context),
      sessionId: MeerkatClient.requireStringField(wire, "session_id", context),
      sessionRef: wire.session_ref != null ? String(wire.session_ref) : undefined,
      messageCount: MeerkatClient.requireNonNegativeIntegerField(
        wire,
        "message_count",
        context,
      ),
      cacheInheritance: MeerkatClient.parseForkCacheInheritance(
        wire.cache_inheritance,
        context,
      ),
      reactivatedInstructionCount:
        wire.reactivated_instruction_count == null
          ? 0
          : MeerkatClient.requireNonNegativeIntegerField(
              wire,
              "reactivated_instruction_count",
              context,
            ),
    };
  }

  static parseSessionTranscriptRewriteResult(
    data: Record<string, unknown>,
  ): SessionTranscriptRewriteResult {
    const context = "Invalid session transcript rewrite response";
    const commit = data.commit;
    if (typeof commit !== "object" || commit === null || Array.isArray(commit)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: commit must be an object`);
    }
    return {
      sessionId: MeerkatClient.requireStringField(data, "session_id", context),
      parentRevision: MeerkatClient.requireStringField(data, "parent_revision", context),
      revision: MeerkatClient.requireStringField(data, "revision", context),
      messageCount: MeerkatClient.requireNumberField(data, "message_count", context),
      commit: commit as Record<string, unknown>,
    };
  }

  static parseSystemPromptUpdateResult(
    data: RpcSystemPromptUpdateResult,
  ): SystemPromptUpdateResult {
    const context = "Invalid system prompt update response";
    const wire = data as unknown as Record<string, unknown>;
    const version = MeerkatClient.requireNumberField(wire, "version", context);
    if (!Number.isInteger(version) || version <= 0) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: version must be a positive integer`);
    }
    const messageIndex = MeerkatClient.requireNumberField(wire, "message_index", context);
    if (!Number.isInteger(messageIndex) || messageIndex < 0) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: message_index must be a non-negative integer`,
      );
    }
    const status = MeerkatClient.requireStringField(wire, "status", context);
    if (status !== "applied" && status !== "duplicate") {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: unsupported status ${status}`);
    }
    const rawCommit = wire.commit;
    if (status === "applied" && rawCommit === undefined) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: applied result must carry a commit`);
    }
    if (status === "duplicate" && rawCommit !== undefined) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: duplicate result must not carry a commit`,
      );
    }
    if (
      rawCommit !== undefined &&
      (typeof rawCommit !== "object" || rawCommit === null || Array.isArray(rawCommit))
    ) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: commit must be an object`);
    }
    return {
      sessionId: MeerkatClient.requireStringField(wire, "session_id", context),
      key: MeerkatClient.requireStringField(wire, "key", context),
      version,
      messageIndex,
      status,
      transcriptRevision: MeerkatClient.requireStringField(
        wire,
        "transcript_revision",
        context,
      ),
      commit: rawCommit as Record<string, unknown> | undefined,
    };
  }

  static serializeInstructionActivationRequest(
    request: InstructionActivationRequest,
  ): Record<string, unknown> {
    return {
      revision: {
        namespace: request.revision.namespace,
        key: request.revision.key,
        revision_id: request.revision.revisionId,
        content_sha256: request.revision.contentSha256,
      },
      activation_id: request.activationId,
      expectation:
        request.expectation.kind === "absent"
          ? { kind: "absent" }
          : {
              kind: "effective",
              activation_id: request.expectation.activationId,
            },
      ...(request.supersedes !== undefined ? { supersedes: request.supersedes } : {}),
      body: request.body,
    };
  }

  private static parseInstructionRevisionRef(
    raw: unknown,
    context: string,
  ): InstructionRevisionRef {
    const data = MeerkatClient.requireRecord(raw, "revision", context);
    return {
      namespace: MeerkatClient.requireStringField(data, "namespace", context),
      key: MeerkatClient.requireStringField(data, "key", context),
      revisionId: MeerkatClient.requireStringField(data, "revision_id", context),
      contentSha256: MeerkatClient.requireStringField(data, "content_sha256", context),
    };
  }

  private static parseInstructionActivationIdentity(
    raw: unknown,
    context: string,
  ): InstructionActivationIdentity {
    const data = MeerkatClient.requireRecord(raw, "identity", context);
    const renderVersion = MeerkatClient.requireNumberField(data, "render_version", context);
    if (!Number.isInteger(renderVersion) || renderVersion < 0) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: render_version must be a non-negative integer`,
      );
    }
    const supersedes = data.supersedes;
    if (supersedes != null && typeof supersedes !== "string") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: supersedes must be a string or null`,
      );
    }
    return {
      activationId: MeerkatClient.requireStringField(data, "activation_id", context),
      revision: MeerkatClient.parseInstructionRevisionRef(data.revision, `${context}: revision`),
      originSessionId: MeerkatClient.requireStringField(data, "origin_session_id", context),
      renderVersion,
      supersedes: supersedes ?? undefined,
    };
  }

  private static parseInstructionActivationRecord(
    raw: unknown,
    context: string,
  ): InstructionActivationRecord {
    const data = MeerkatClient.requireRecord(raw, "record", context);
    const activationOrdinal = MeerkatClient.requireNumberField(
      data,
      "activation_ordinal",
      context,
    );
    if (!Number.isInteger(activationOrdinal) || activationOrdinal < 0) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: activation_ordinal must be a non-negative integer`,
      );
    }
    const projection = MeerkatClient.requireRecord(
      data.projection_witness,
      "projection_witness",
      context,
    );
    const messageIndex = MeerkatClient.requireNumberField(projection, "message_index", context);
    if (!Number.isInteger(messageIndex) || messageIndex < 0) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: message_index must be a non-negative integer`,
      );
    }
    return {
      sessionId: MeerkatClient.requireStringField(data, "session_id", context),
      identity: MeerkatClient.parseInstructionActivationIdentity(
        data.identity,
        `${context}: identity`,
      ),
      activationOrdinal,
      projectionWitness: {
        messageIndex,
        transcriptRevision: MeerkatClient.requireStringField(
          projection,
          "transcript_revision",
          context,
        ),
      },
    };
  }

  private static parseInstructionActivationExpectation(
    raw: unknown,
    context: string,
  ): import("./types.js").InstructionActivationExpectation {
    const data = MeerkatClient.requireRecord(raw, "expectation", context);
    const kind = MeerkatClient.requireStringField(data, "kind", context);
    if (kind === "absent") {
      return { kind: "absent" };
    }
    if (kind === "effective") {
      return {
        kind: "effective",
        activationId: MeerkatClient.requireStringField(data, "activation_id", context),
      };
    }
    throw new MeerkatError(
      "INVALID_RESPONSE",
      `${context}: unsupported expectation kind ${kind}`,
    );
  }

  private static parseInstructionActivationKeyState(
    raw: unknown,
    context: string,
  ): InstructionActivationKeyState {
    const data = MeerkatClient.requireRecord(raw, "key_state", context);
    const expectation = MeerkatClient.parseInstructionActivationExpectation(
      data.next_expectation,
      `${context}: next_expectation`,
    );
    const nextSupersedes = data.next_supersedes;
    if (nextSupersedes != null && typeof nextSupersedes !== "string") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: next_supersedes must be a string or null`,
      );
    }
    return {
      sessionId: MeerkatClient.requireStringField(data, "session_id", context),
      namespace: MeerkatClient.requireStringField(data, "namespace", context),
      key: MeerkatClient.requireStringField(data, "key", context),
      effectiveOriginLocal: data.effective_origin_local == null
        ? undefined
        : MeerkatClient.parseInstructionActivationRecord(
            data.effective_origin_local,
            `${context}: effective_origin_local`,
          ),
      chronologicalHead: data.chronological_head == null
        ? undefined
        : MeerkatClient.parseInstructionActivationRecord(
            data.chronological_head,
            `${context}: chronological_head`,
          ),
      requiresExplicitChildActivation: MeerkatClient.requireBooleanField(
        data,
        "requires_explicit_child_activation",
        context,
      ),
      nextExpectation: expectation,
      nextSupersedes: nextSupersedes ?? undefined,
    };
  }

  static parseInstructionActivationReceipt(raw: unknown): InstructionActivationReceipt {
    const context = "Invalid instruction activation receipt";
    const data = MeerkatClient.requireRecord(raw, "result", context);
    const disposition = MeerkatClient.requireStringField(data, "disposition", context);
    if (
      disposition !== "applied" &&
      disposition !== "duplicate"
    ) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        `${context}: unsupported disposition ${disposition}`,
      );
    }
    return {
      record: MeerkatClient.parseInstructionActivationRecord(data.record, `${context}: record`),
      disposition,
    };
  }

  static parseInstructionActivationReadPage(raw: unknown): InstructionActivationReadPage {
    const context = "Invalid instruction activation read page";
    const data = MeerkatClient.requireRecord(raw, "result", context);
    if (!Array.isArray(data.records)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: records must be an array`);
    }
    let nextOffset: number | undefined;
    if (data.next_offset != null) {
      nextOffset = MeerkatClient.requireNumberField(data, "next_offset", context);
      if (!Number.isInteger(nextOffset) || nextOffset < 0) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: next_offset must be a non-negative integer`,
        );
      }
    }
    return {
      sessionId: MeerkatClient.requireStringField(data, "session_id", context),
      records: data.records.map((record, index) =>
        MeerkatClient.parseInstructionActivationRecord(
          record,
          `${context}: records[${index}]`,
        ),
      ),
      keyState: data.key_state == null
        ? undefined
        : MeerkatClient.parseInstructionActivationKeyState(
            data.key_state,
            `${context}: key_state`,
          ),
      nextOffset,
    };
  }

  static serializeTranscriptReplacement(
    replacement: TranscriptReplacement,
  ): RpcWireTranscriptReplacement {
    switch (replacement.type) {
      case "message":
        return {
          type: "message",
          message: MeerkatClient.serializeTranscriptRewriteMessage(replacement.message),
        };
      case "user_content_block":
        return {
          type: "user_content_block",
          block_index: replacement.blockIndex,
          block: toWireContentBlock(replacement.block),
        };
      case "assistant_block":
        return {
          type: "assistant_block",
          block_index: replacement.blockIndex,
          block: replacement.block,
        };
      case "tool_result_content_block":
        return {
          type: "tool_result_content_block",
          result_index: replacement.resultIndex,
          block_index: replacement.blockIndex,
          block: toWireContentBlock(replacement.block),
        };
    }
    throw new Error(
      `Unsupported transcript replacement type: ${(replacement as { type: string }).type}`,
    );
  }

  static parseSessionMessage(data: Record<string, unknown>): SessionMessage {
    // Transcript truth fails closed: a message without its identity facts
    // (role, created_at) or with malformed collections is a wire-contract
    // violation, never coerced to ""/[] placeholder truth.
    const context = "Invalid session message";
    const role = MeerkatClient.requireStringField(data, "role", context);
    const createdAt = MeerkatClient.requireStringField(data, "created_at", context);
    const contentValue =
      role === "system_notice" && data.content == null && data.body != null
        ? String(data.body)
        : data.content;
    if (data.blocks != null && !Array.isArray(data.blocks)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: blocks must be a list`);
    }
    if (data.results != null && !Array.isArray(data.results)) {
      throw new MeerkatError("INVALID_RESPONSE", `${context}: results must be a list`);
    }
    const rawBlocks = (data.blocks as Array<Record<string, unknown>> | undefined) ?? [];
    const rawResults = (data.results as Array<Record<string, unknown>> | undefined) ?? [];
    if (role === "system_notice" && data.blocks != null) {
      // A system-notice block's typed confinement refusal fails closed before
      // any projection: an unknown or non-string refusal on an mcp block or on
      // a tool_config external-tool delta is a wire-contract violation. Only
      // that typed field is checked here; every other canonical block shape
      // and nullable field parses as before.
      MeerkatClient.requireRecordArray(data.blocks, `${context}: blocks`).forEach(
        (block, index) =>
          MeerkatClient.validateSystemNoticeBlockRefusal(
            block,
            `${context}: blocks[${index}]`,
          ),
      );
    }
    let promptVersion: SystemPromptVersionIdentity | undefined;
    if (data.prompt_version !== undefined && data.prompt_version !== null) {
      if (
        typeof data.prompt_version !== "object" ||
        Array.isArray(data.prompt_version)
      ) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: prompt_version must be an object`,
        );
      }
      const rawPromptVersion = data.prompt_version as Record<string, unknown>;
      const version = MeerkatClient.requireNumberField(
        rawPromptVersion,
        "version",
        `${context}: prompt_version`,
      );
      if (!Number.isInteger(version) || version <= 0) {
        throw new MeerkatError(
          "INVALID_RESPONSE",
          `${context}: prompt_version.version must be a positive integer`,
        );
      }
      promptVersion = {
        key: MeerkatClient.requireStringField(
          rawPromptVersion,
          "key",
          `${context}: prompt_version`,
        ),
        version,
      };
    }
    let instructionActivation: InstructionActivationIdentity | undefined;
    if (data.instruction_activation !== undefined && data.instruction_activation !== null) {
      instructionActivation = MeerkatClient.parseInstructionActivationIdentity(
        data.instruction_activation,
        `${context}: instruction_activation`,
      );
    }
    return {
      role,
      createdAt,
      kind: data.kind != null ? String(data.kind) : undefined,
      body: data.body != null ? String(data.body) : undefined,
      content:
        contentValue != null ? MeerkatClient.parseContentInput(contentValue) : undefined,
      stopReason: data.stop_reason != null ? String(data.stop_reason) : undefined,
      interactionId: data.interaction_id != null ? String(data.interaction_id) : undefined,
      runId: data.run_id != null ? String(data.run_id) : undefined,
      assistantMessageId:
        role === "block_assistant" && data.assistant_message_id != null
          ? String(data.assistant_message_id)
          : undefined,
      realtimeOrigin:
        role === "block_assistant"
          ? MeerkatClient.parseRealtimeMessageOrigin(
              data.realtime_origin,
              `${context}: realtime_origin`,
            )
          : undefined,
      promptVersion,
      instructionActivation,
      // System-notice blocks have their own generated union and remain
      // available in `raw`; only block-assistant rows project through the
      // public assistant-block view.
      blocks:
        role === "block_assistant"
          ? rawBlocks.map((block) => MeerkatClient.parseSessionAssistantBlock(block))
          : [],
      results: rawResults.map((result): SessionToolResult => {
        if (typeof result !== "object" || result === null) {
          throw new MeerkatError(
            "INVALID_RESPONSE",
            `${context}: tool result must be an object`,
          );
        }
        const isError = result.is_error ?? false;
        if (typeof isError !== "boolean") {
          throw new MeerkatError(
            "INVALID_RESPONSE",
            `${context}: is_error must be a boolean`,
          );
        }
        // `WireToolResult.content` is mandatory on the wire; a frame without
        // it is malformed and must not be coalesced into an empty transcript.
        if (result.content === undefined || result.content === null) {
          throw new MeerkatError(
            "INVALID_RESPONSE",
            `${context}: tool result missing content`,
          );
        }
        return {
          toolUseId: MeerkatClient.requireStringField(result, "tool_use_id", context),
          content: MeerkatClient.parseContentInput(result.content),
          isError,
          settlementFailures: MeerkatClient.parseToolDispatchSettlementFailures(
            result,
            context,
          ),
        };
      }),
      raw: { ...data },
    };
  }

  static serializeTranscriptRewriteMessage(
    message: TranscriptRewriteInputMessage,
  ): RpcTranscriptRewriteMessage {
    const camel = message as SessionMessage;
    if (camel.createdAt !== undefined) {
      const payload: Record<string, unknown> = {
        ...(camel.raw ?? {}),
        role: camel.role,
        created_at: camel.createdAt,
      };
      if (camel.kind !== undefined) {
        payload.kind = camel.kind;
      }
      if (camel.role === "system_notice") {
        delete payload.body;
        delete payload.content;
        if (camel.body !== undefined) {
          payload.body = camel.body;
        } else if (camel.content !== undefined) {
          payload.content = camel.content;
        }
      } else {
        if (camel.body !== undefined) {
          payload.body = camel.body;
        }
        if (camel.content !== undefined) {
          payload.content = camel.content;
        }
      }
      if (camel.stopReason !== undefined) {
        payload.stop_reason = camel.stopReason;
      }
      if (camel.blocks?.length > 0) {
        payload.blocks = camel.blocks.map((block) =>
          MeerkatClient.serializeSessionAssistantBlock(block),
        );
      }
      if (camel.results?.length > 0) {
        payload.results = camel.results.map((result) => ({
          tool_use_id: result.toolUseId,
          content: result.content,
          is_error: result.isError,
          ...(result.settlementFailures?.length
            ? {
                settlement_failures: result.settlementFailures.map((failure) => ({
                  admission_source: failure.admission_source,
                  effect_kind: failure.effect_kind,
                  physical_outcome: failure.physical_outcome,
                  failure_kind: failure.failure_kind,
                })),
              }
            : {}),
        }));
      }
      // SessionMessage.raw was accepted by the fail-closed transcript parser
      // above; this branch only restores the exact snake_case wire spelling.
      return payload as unknown as RpcTranscriptRewriteMessage;
    }
    return { ...(message as TranscriptRewriteMessage) };
  }

  static serializeSessionAssistantBlock(block: SessionAssistantBlock): Record<string, unknown> {
    const data: Record<string, unknown> = {
      ...((block.raw?.data as Record<string, unknown> | undefined) ?? {}),
    };
    setIfDefined(data, "text", block.text);
    setIfDefined(data, "id", block.id);
    setIfDefined(data, "name", block.name);
    setIfDefined(data, "args", block.args);
    setIfDefined(data, "image_id", block.imageId);
    if (block.blobId !== undefined) {
      data.blob_ref = { blob_id: block.blobId };
    }
    setIfDefined(data, "media_type", block.mediaType);
    setIfDefined(data, "width", block.width);
    setIfDefined(data, "height", block.height);
    setIfDefined(data, "revised_prompt", block.revisedPrompt);
    setIfDefined(data, "meta", block.meta);
    setIfDefined(data, "source", block.source);
    return {
      ...(block.raw ?? {}),
      block_type: block.blockType,
      data,
    };
  }

  static parseContentInput(value: unknown): SessionContentInput {
    if (Array.isArray(value)) {
      return value.map((item, index) =>
        MeerkatClient.parseContentBlock(
          MeerkatClient.requireRecord(
            item,
            `content[${index}]`,
            "Invalid session content",
          ),
        ),
      );
    }
    if (typeof value === "string") return value;
    throw new MeerkatError(
      "INVALID_RESPONSE",
      "Invalid session content: expected string or content-block array",
    );
  }

  static parseContentBlock(data: Record<string, unknown>): SessionContentBlock {
    MeerkatClient.validateGeneratedContentBlock(
      data,
      "Invalid session content block",
      false,
    );
    // Preserve the validated wire object exactly. In particular, do not
    // invent inline bytes for history-only image/video projections or collapse
    // structured/unknown variants into empty text.
    return { ...data } as unknown as SessionContentBlock;
  }

  static parseSessionAssistantBlock(data: Record<string, unknown>): SessionAssistantBlock {
    const context = "Invalid session assistant block";
    MeerkatClient.validateWireAssistantBlock(data, context);
    const blockData = (data.data as Record<string, unknown> | undefined) ?? {};
    const blobRef = blockData.blob_ref as Record<string, unknown> | undefined;
    const revisedPrompt =
      blockData.revised_prompt != null && typeof blockData.revised_prompt === "object"
        ? (blockData.revised_prompt as Record<string, unknown>)
        : undefined;
    return {
      blockType: MeerkatClient.requireStringField(data, "block_type", context),
      text: blockData.text != null ? String(blockData.text) : undefined,
      id: blockData.id != null ? String(blockData.id) : undefined,
      name: blockData.name != null ? String(blockData.name) : undefined,
      args: blockData.args,
      imageId: blockData.image_id != null ? String(blockData.image_id) : undefined,
      blobId: blobRef?.blob_id != null ? String(blobRef.blob_id) : undefined,
      mediaType: blockData.media_type != null ? String(blockData.media_type) : undefined,
      width: blockData.width != null ? Number(blockData.width) : undefined,
      height: blockData.height != null ? Number(blockData.height) : undefined,
      revisedPrompt,
      meta: blockData.meta as Record<string, unknown> | undefined,
      source:
        data.block_type === "transcript"
          ? ({ ...(blockData.source as Record<string, unknown>) } as unknown as
              SessionAssistantBlock["source"])
          : undefined,
      raw: { ...data },
    };
  }

  private static parseMcpLiveOpResponse(
    raw: Record<string, unknown>,
  ): McpLiveOpResponse {
    const sessionId = raw.session_id;
    const operation = raw.operation;
    const status = raw.status;
    const persisted = raw.persisted;
    if (typeof sessionId !== "string" || sessionId.length === 0) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mcp response: missing session_id",
      );
    }
    if (operation !== "add" && operation !== "remove" && operation !== "reload") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mcp response: invalid operation",
      );
    }
    if (typeof status !== "string" || status.length === 0) {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mcp response: missing status",
      );
    }
    if (typeof persisted !== "boolean") {
      throw new MeerkatError(
        "INVALID_RESPONSE",
        "Invalid mcp response: persisted must be boolean",
      );
    }
    return raw as unknown as McpLiveOpResponse;
  }

  private handleCallbackRequest(data: Record<string, unknown>, child: ChildProcess | null): void {
    const requestId = data.id;
    const method = String(data.method ?? "");
    const params = (data.params ?? {}) as Record<string, unknown>;

    if (method === "tool/execute") {
      const toolName = String(params.name ?? "");
      const handler = this.toolHandlers.get(toolName);

      if (handler) {
        const args = (params.arguments ?? {}) as Record<string, unknown>;
        const dedupeKey = MeerkatClient.parseToolCallDedupeKey(params.dedupe_key);
        // The runtime names the run's requester here, never in the
        // arguments; absent or malformed is no requester.
        const requester = MeerkatClient.parseToolCallRequester(params.requester);
        handler
          .handler(args, dedupeKey, requester)
          .then((content) => {
            this.writeCallbackResponse(child, requestId, { content, is_error: false });
          })
          .catch((err: unknown) => {
            this.writeCallbackResponse(child, requestId, {
              content: `Tool error: ${err}`,
              is_error: true,
            });
          });
      } else {
        this.writeCallbackResponse(child, requestId, {
          content: `Unknown tool: ${toolName}`,
          is_error: true,
        });
      }
    } else {
      // Unknown callback method.
      const response = {
        jsonrpc: "2.0",
        id: requestId,
        error: { code: -32601, message: `Method not supported: ${method}` },
      };
      if (this.process === child) child?.stdin?.write(JSON.stringify(response) + "\n");
    }
  }

  private writeCallbackResponse(
    child: ChildProcess | null,
    requestId: unknown,
    result: { content: string | ContentBlock[]; is_error: boolean },
  ): void {
    const response = { jsonrpc: "2.0", id: requestId, result };
    // Callback ids are scoped to the originating process. A late completion
    // must never answer a replacement process that reuses the same id.
    if (this.process === child) child?.stdin?.write(JSON.stringify(response) + "\n");
  }

  private static buildCreateParams(
    prompt: string | ContentBlock[],
    options?: SessionOptions,
  ): CreateSessionParams {
    const params: CreateSessionParams = { prompt: toWireContentInput(prompt) };
    if (!options) return params;

    if (options.injectedContext != null) params.injected_context = options.injectedContext.map(toWireContentInput);
    if (options.transientTurnContext != null) {
      params.transient_turn_context = options.transientTurnContext;
    }
    if (options.model) params.model = options.model;
    if (options.provider) params.provider = options.provider;
    if (options.systemPrompt !== undefined) params.system_prompt = options.systemPrompt;
    if (options.maxTokens) params.max_tokens = options.maxTokens;
    if (options.outputSchema != null) params.output_schema = options.outputSchema;
    if (options.structuredOutputRetries != null) {
      params.structured_output_retries = options.structuredOutputRetries;
    }
    if (options.hooksOverride != null) params.hooks_override = options.hooksOverride;
    if (options.enableBuiltins != null) params.enable_builtins = options.enableBuiltins;
    if (options.enableShell != null) params.enable_shell = options.enableShell;
    if (options.enableMemory != null) params.enable_memory = options.enableMemory;
    if (options.enableSchedule != null) params.enable_schedule = options.enableSchedule;
    if (options.enableWorkGraph != null) params.enable_workgraph = options.enableWorkGraph;
    if (options.enableMob != null) params.enable_mob = options.enableMob;
    if (options.enableWebSearch != null) params.enable_web_search = options.enableWebSearch;
    if (options.toolFilter != null) params.tool_filter = options.toolFilter;
    if (options.grantGatedTools != null) params.grant_gated_tools = toMutableWire(options.grantGatedTools);
    if (options.keepAlive != null) params.keep_alive = options.keepAlive;
    if (options.commsName) params.comms_name = options.commsName;
    if (options.peerMeta != null) params.peer_meta = options.peerMeta;
    if (options.budgetLimits != null) params.budget_limits = options.budgetLimits;
    if (options.providerParams != null) params.provider_params = options.providerParams;
    if (options.reasoningEffort != null) params.reasoning_effort = options.reasoningEffort;
    if (options.authBinding != null) params.auth_binding = options.authBinding;
    if (options.preloadSkills != null) {
      params.preload_skills = skillKeysToWire(options.preloadSkills);
    }
    const wireRefs = skillRefsToWire(options.skillRefs);
    if (wireRefs) params.skill_refs = wireRefs;
    if (options.labels != null) params.labels = options.labels;
    if (options.additionalInstructions != null) {
      params.additional_instructions = [...options.additionalInstructions];
    }
    if (options.appContext !== undefined) params.app_context = options.appContext;
    if (options.shellEnv != null) params.shell_env = options.shellEnv;
    if (options.externalTools != null) params.external_tools = [...options.externalTools];
    return params;
  }

  // -- Binary resolution --------------------------------------------------

  private static commandPath(command: string): string | null {
    if (path.isAbsolute(command)) {
      return existsSync(command) ? command : null;
    }
    const pathEnv = process.env.PATH ?? "";
    if (!pathEnv) return null;
    const exts =
      process.platform === "win32"
        ? (process.env.PATHEXT ?? ".EXE;.CMD;.BAT;.COM")
            .split(";")
            .filter((ext: string) => ext.length > 0)
        : [""];
    for (const dir of pathEnv.split(path.delimiter)) {
      if (!dir) continue;
      for (const ext of exts) {
        const candidate =
          process.platform === "win32" &&
          ext &&
          !command.toLowerCase().endsWith(ext.toLowerCase())
            ? `${command}${ext}`
            : command;
        const fullPath = path.join(dir, candidate);
        if (process.platform === "win32") {
          if (existsSync(fullPath)) return fullPath;
          continue;
        }
        try {
          // Directories can pass X_OK too. Follow symlinks to the target file.
          if (!statSync(fullPath, { throwIfNoEntry: false })?.isFile()) continue;
          accessSync(fullPath, constants.X_OK);
          return fullPath;
        } catch {
          // An inaccessible entry must not hide a later executable on PATH.
        }
      }
    }
    return null;
  }

  private static resolveCandidatePath(commandOrPath: string): string | null {
    if (commandOrPath.includes(path.sep) || commandOrPath.includes("/")) {
      const candidate = path.resolve(commandOrPath);
      return existsSync(candidate) ? candidate : null;
    }
    return MeerkatClient.commandPath(commandOrPath);
  }

  private static platformTarget(
    platform: NodeJS.Platform = process.platform,
    architecture: string = os.arch(),
  ): PlatformTarget {
    if (platform === "darwin") {
      if (architecture === "arm64") {
        return { target: "aarch64-apple-darwin", archiveExt: "tar.gz", binaryName: "rkat-rpc" };
      }
      if (architecture === "x64") {
        return { target: "x86_64-apple-darwin", archiveExt: "tar.gz", binaryName: "rkat-rpc" };
      }
      throw new MeerkatError("UNSUPPORTED_PLATFORM", `Unsupported macOS architecture '${architecture}'.`);
    }
    if (platform === "linux") {
      if (architecture === "x64") return { target: "x86_64-unknown-linux-gnu", archiveExt: "tar.gz", binaryName: "rkat-rpc" };
      if (architecture === "arm64") return { target: "aarch64-unknown-linux-gnu", archiveExt: "tar.gz", binaryName: "rkat-rpc" };
      throw new MeerkatError("UNSUPPORTED_PLATFORM", `Unsupported Linux architecture '${architecture}'.`);
    }
    if (platform === "win32") {
      if (architecture === "x64") return { target: "x86_64-pc-windows-msvc", archiveExt: "zip", binaryName: "rkat-rpc.exe" };
      throw new MeerkatError("UNSUPPORTED_PLATFORM", `Unsupported Windows architecture '${architecture}'.`);
    }
    throw new MeerkatError("UNSUPPORTED_PLATFORM", `Unsupported platform '${platform}'.`);
  }

  /**
   * The release asset name and download URL for one target. Release assets
   * are `rkat-rpc-<version>-<target>.<ext>` (no `v`) under the `v<version>`
   * tag.
   */
  private static releaseAsset(
    version: string,
    target: string,
    archiveExt: PlatformTarget["archiveExt"],
  ): { asset: string; url: string } {
    const asset = `${MEERKAT_RELEASE_BINARY}-${version}-${target}.${archiveExt}`;
    return { asset, url: MeerkatClient.releaseUrl(version, asset) };
  }

  private static releaseUrl(version: string, asset: string): string {
    return `https://github.com/${MEERKAT_REPO}/releases/download/v${version}/${asset}`;
  }

  /**
   * The C library of this Linux host: glibc with its version, musl, or
   * unknown when it cannot be told. A static seam so tests can set the host.
   */
  private static hostLibc(): HostLibc {
    let runtime: unknown;
    const reporter = process.report as
      | (NodeJS.ProcessReport & { excludeNetwork?: boolean })
      | undefined;
    if (reporter) {
      // A report names the peers of the process's open sockets by reverse
      // DNS unless told not to; the C library's version needs none of that.
      const excluded = reporter.excludeNetwork;
      try {
        reporter.excludeNetwork = true;
        const report = reporter.getReport() as { header?: { glibcVersionRuntime?: unknown } };
        runtime = report.header?.glibcVersionRuntime;
      } catch {
        // No report: the host stays unknown unless it is musl.
      } finally {
        reporter.excludeNetwork = excluded;
      }
    }
    if (typeof runtime === "string") {
      const [major, minor] = runtime.split(".").map((part) => Number.parseInt(part, 10));
      const known = Number.isInteger(major) && Number.isInteger(minor);
      return { family: "glibc", version: known ? [major!, minor!] : null };
    }
    try {
      if (readdirSync("/lib").some((entry) => entry.startsWith("ld-musl-"))) {
        return { family: "musl" };
      }
    } catch {
      // No /lib to look in: the host stays unknown.
    }
    return { family: "unknown" };
  }

  /**
   * Refuse a Linux host the release binary cannot run on, before any
   * download: musl, or a glibc older than the release is built against. A
   * host whose C library cannot be told is not refused.
   */
  private static requireSupportedLibc(target: string): void {
    if (!target.endsWith("-unknown-linux-gnu")) return;
    const libc = MeerkatClient.hostLibc();
    const [floorMajor, floorMinor] = RELEASE_GLIBC_FLOOR;
    let found: string;
    if (libc.family === "musl") {
      found = "musl, not glibc";
    } else if (
      libc.family === "glibc" &&
      libc.version !== null &&
      (libc.version[0] < floorMajor || (libc.version[0] === floorMajor && libc.version[1] < floorMinor))
    ) {
      found = `glibc ${libc.version[0]}.${libc.version[1]}`;
    } else {
      return;
    }
    const floor = `${floorMajor}.${floorMinor}`;
    throw new MeerkatError(
      "UNSUPPORTED_PLATFORM",
      `The ${MEERKAT_RELEASE_BINARY} release binary for Linux needs glibc ${floor} or newer, and this ` +
        `host has ${found}, so it was not downloaded. Build ${MEERKAT_RELEASE_BINARY} on this host ` +
        `(cargo install meerkat-rpc --version ${CONTRACT_VERSION}) or use an image with glibc ${floor} ` +
        `or newer (for example debian:bookworm-slim), then put ${MEERKAT_RELEASE_BINARY} on PATH, ` +
        "pass its path to new MeerkatClient(path) or set MEERKAT_BIN_PATH to it.",
    );
  }

  /** Read the one binary out of a staged archive; a static seam for tests. */
  private static extractReleaseBinary(
    archivePath: string,
    archiveExt: PlatformTarget["archiveExt"],
    binaryName: string,
    destination: string,
    maxBytes: number,
  ): Promise<string> {
    return extractReleaseBinary(archivePath, archiveExt, binaryName, destination, maxBytes);
  }

  /**
   * Remove a staging directory; a static seam for tests. On Windows another
   * program (a scanner, an indexer) can hold a file that was just written for
   * a moment; the removal is tried again then.
   */
  private static removeStaging(staging: string): void {
    rmSync(staging, { recursive: true, force: true, maxRetries: 3, retryDelay: 100 });
  }

  /** The download cache root; a static seam so tests can redirect it. */
  private static binaryCacheRoot(): string {
    return MEERKAT_BINARY_CACHE_ROOT;
  }

  /** The release digests this package pins (stamped at release time). */
  private static pinnedDigests(): RkatRpcDigests {
    return RKAT_RPC_DIGESTS;
  }

  /**
   * The pinned archive and binary sha256 of one release asset. Only a package
   * built by the release workflow pins them (see `rkat-rpc-digests.ts`);
   * without them the SDK refuses to download anything.
   */
  private static pinnedArchive(
    version: string,
    target: string,
    asset: string,
  ): { archiveSha256: string; binarySha256: string } {
    const digests = MeerkatClient.pinnedDigests();
    const entry =
      digests.version === version && Object.prototype.hasOwnProperty.call(digests.archives, target)
        ? digests.archives[target]
        : undefined;
    if (
      !entry ||
      entry.asset !== asset ||
      !SHA256_HEX.test(entry.archive_sha256) ||
      !SHA256_HEX.test(entry.binary_sha256)
    ) {
      throw new MeerkatError(
        "BINARY_DIGEST_UNAVAILABLE",
        `This @rkat/sdk package pins no release digest for ${asset}, so it will not download ` +
          `${MEERKAT_RELEASE_BINARY}: only packages built by the release workflow pin one, and ` +
          `source or git installs do not. Install ${MEERKAT_RELEASE_BINARY} ${version} yourself (the ` +
          `release archive is ${MeerkatClient.releaseUrl(version, asset)}) and put it on PATH, or pass ` +
          "its path to new MeerkatClient(path) or set MEERKAT_BIN_PATH to a binary you trust.",
      );
    }
    return { archiveSha256: entry.archive_sha256, binarySha256: entry.binary_sha256 };
  }

  /**
   * Download one release archive to `destination` over HTTPS only, redirects
   * included; resolve to the sha256 of what was written.
   */
  private static async fetchReleaseArchive(url: string, destination: string): Promise<string> {
    let current = url;
    for (let hop = 0; hop <= RELEASE_DOWNLOAD_MAX_REDIRECTS; hop += 1) {
      if (new URL(current).protocol !== "https:") {
        throw new MeerkatError(
          "BINARY_DOWNLOAD_FAILED",
          `Refusing to download ${MEERKAT_RELEASE_BINARY} over a non-HTTPS URL: ${current}`,
        );
      }
      let response: Response;
      try {
        response = await fetch(current, { redirect: "manual" });
      } catch (error) {
        throw new MeerkatError(
          "BINARY_DOWNLOAD_FAILED",
          `Failed to download ${MEERKAT_RELEASE_BINARY} from ${current}: ${String(error)}`,
        );
      }
      const location = response.headers.get("location");
      if (response.status >= 300 && response.status < 400 && location) {
        await response.body?.cancel();
        current = new URL(location, current).toString();
        continue;
      }
      if (!response.ok) {
        throw new MeerkatError(
          "BINARY_DOWNLOAD_FAILED",
          `Failed to download binary from ${current} (HTTP ${response.status})`,
        );
      }
      try {
        return await MeerkatClient.readReleaseArchive(response, current, destination);
      } catch (error) {
        // A transport fault while reading the body is a download failure;
        // it never reaches the digest check as tamper.
        if (error instanceof MeerkatError) throw error;
        throw new MeerkatError(
          "BINARY_DOWNLOAD_FAILED",
          `Failed to download ${MEERKAT_RELEASE_BINARY} from ${current}: ${String(error)}`,
        );
      }
    }
    throw new MeerkatError(
      "BINARY_DOWNLOAD_FAILED",
      `Too many redirects while downloading ${MEERKAT_RELEASE_BINARY} from ${url}`,
    );
  }

  /** The largest release archive the SDK downloads; a seam for tests. */
  private static releaseArchiveMaxBytes(): number {
    return RELEASE_ARCHIVE_MAX_BYTES;
  }

  /** The largest binary the SDK reads out of a release archive; a seam for tests. */
  private static releaseBinaryMaxBytes(): number {
    return RELEASE_BINARY_MAX_BYTES;
  }

  /**
   * Write a release archive body to `destination` as it arrives, taking its
   * sha256 on the way, so the body is never held whole in memory. A body over
   * the size cap is refused: by its declared length before anything is read,
   * else once the stream passes it. A staging file that cannot be written (a
   * full disk) is reported as that, with its place, and not as a failed
   * connection.
   */
  private static async readReleaseArchive(
    response: Response,
    url: string,
    destination: string,
  ): Promise<string> {
    const limit = MeerkatClient.releaseArchiveMaxBytes();
    const tooLarge = () =>
      new MeerkatError(
        "BINARY_DOWNLOAD_TOO_LARGE",
        `Refusing to download ${url}: it is larger than ${RELEASE_ARCHIVE_MAX_BYTES / (1024 * 1024)} MiB, ` +
          `far above any ${MEERKAT_RELEASE_BINARY} release archive.`,
      );
    const notWritten = (error: unknown) =>
      new MeerkatError(
        "BINARY_DOWNLOAD_FAILED",
        `The download of ${url} could not be written to ${destination}: ` +
          `${error instanceof Error ? error.message : String(error)}. Nothing was installed.`,
      );
    const declared = Number(response.headers.get("content-length") ?? Number.NaN);
    if (Number.isFinite(declared) && declared > limit) {
      await response.body?.cancel();
      throw tooLarge();
    }
    const hash = createHash("sha256");
    let total = 0;
    let out: number | undefined;
    try {
      out = openSync(destination, "w");
    } catch (error) {
      await response.body?.cancel();
      throw notWritten(error);
    }
    try {
      const reader = response.body?.getReader();
      while (reader) {
        const { done, value } = await reader.read();
        if (done) break;
        total += value.byteLength;
        if (total > limit) {
          await reader.cancel();
          throw tooLarge();
        }
        hash.update(value);
        try {
          for (let offset = 0; offset < value.byteLength; ) {
            offset += writeSync(out, value, offset, value.byteLength - offset);
          }
        } catch (error) {
          await reader.cancel();
          throw notWritten(error);
        }
      }
      const written = out;
      out = undefined;
      try {
        closeSync(written);
      } catch (error) {
        throw notWritten(error);
      }
    } finally {
      if (out !== undefined) {
        try {
          closeSync(out);
        } catch {
          // What ended the download says more than a failed close.
        }
      }
    }
    if (Number.isFinite(declared) && total !== declared) {
      throw new MeerkatError(
        "BINARY_DOWNLOAD_FAILED",
        `Failed to download ${MEERKAT_RELEASE_BINARY} from ${url}: the connection closed after ` +
          `${total} of ${declared} bytes`,
      );
    }
    return hash.digest("hex");
  }

  /** Re-verify a cached binary; delete and refuse one that does not match. */
  private static async verifyCachedBinary(
    cached: string,
    asset: string,
    binarySha256: string,
  ): Promise<void> {
    const actual = await sha256File(cached);
    if (actual === binarySha256) return;
    let outcome: string;
    try {
      unlinkSync(cached);
      outcome = "it was removed, and the next connect downloads a verified copy";
    } catch (error) {
      outcome = `it could not be removed (${String(error)}); delete it before retrying`;
    }
    throw new BinaryIntegrityError(
      `The cached ${cached} does not match the sha256 this SDK pins for the ` +
        `${path.basename(cached)} in ${asset}; ${outcome}.`,
      { asset, path: cached, expectedSha256: binarySha256, actualSha256: actual },
    );
  }

  /**
   * This SDK version's release `rkat-rpc`, verified before it can run. The
   * download is staged beside the cache entry and must match its pinned
   * sha256 before it is opened. It is then read once, by this program alone,
   * for the one binary it may hold (see `release-archive.ts`), and that binary
   * must match its own pin before it is installed. A cached binary is
   * re-verified on every reuse.
   */
  private static async ensureDownloadedBinary(): Promise<string> {
    const { target, archiveExt, binaryName } = MeerkatClient.platformTarget();
    MeerkatClient.requireSupportedLibc(target);
    const version = CONTRACT_VERSION;
    const { asset, url } = MeerkatClient.releaseAsset(version, target, archiveExt);
    const pinned = MeerkatClient.pinnedArchive(version, target, asset);
    const baseDir = path.join(MeerkatClient.binaryCacheRoot(), `v${version}`, target);
    const cached = path.join(baseDir, binaryName);
    if (existsSync(cached)) {
      await MeerkatClient.verifyCachedBinary(cached, asset, pinned.binarySha256);
      return cached;
    }

    // Stage beside the cache entry: the download, then the one binary read
    // out of it. Each is checked against its own pin, and only then is the
    // binary moved into place in one rename. The staging directory is removed
    // whatever happens.
    mkdirSync(baseDir, { recursive: true });
    const staging = mkdtempSync(path.join(baseDir, ".download-"));
    try {
      const archivePath = path.join(staging, asset);
      const archiveSha256 = await MeerkatClient.fetchReleaseArchive(url, archivePath);
      if (archiveSha256 !== pinned.archiveSha256) {
        throw new BinaryIntegrityError(
          `The downloaded ${asset} does not match the sha256 this SDK pins for it; ` +
            "it was discarded without being extracted.",
          { asset, path: null, expectedSha256: pinned.archiveSha256, actualSha256: archiveSha256 },
        );
      }
      const extracted = path.join(staging, "extracted");
      mkdirSync(extracted);
      const staged = path.join(extracted, binaryName);
      let binarySha256: string;
      try {
        binarySha256 = await MeerkatClient.extractReleaseBinary(
          archivePath,
          archiveExt,
          binaryName,
          staged,
          MeerkatClient.releaseBinaryMaxBytes(),
        );
      } catch (error) {
        if (error instanceof ReleaseBinaryWriteError) {
          // The archive is not at fault: say what could not be written, and where.
          throw new MeerkatError(
            "BINARY_DOWNLOAD_EXTRACT_FAILED",
            `The '${binaryName}' in ${asset} could not be written to ${error.destination}: ` +
              `${error.reason}. Nothing was installed.`,
          );
        }
        if (!(error instanceof ReleaseArchiveError)) throw error;
        throw new MeerkatError(
          "BINARY_DOWNLOAD_EXTRACT_FAILED",
          `${asset} is not an archive this SDK installs '${binaryName}' from: ${error.message}. ` +
            "Nothing was installed.",
        );
      }
      if (binarySha256 !== pinned.binarySha256) {
        throw new BinaryIntegrityError(
          `The ${binaryName} in ${asset} does not match the sha256 this SDK pins for it; ` +
            "it was not installed.",
          { asset, path: null, expectedSha256: pinned.binarySha256, actualSha256: binarySha256 },
        );
      }
      if (process.platform !== "win32") chmodSync(staged, 0o755);
      renameSync(staged, cached);
    } finally {
      // A staging directory that cannot be removed fails nothing: a verified
      // install stays installed and a refusal stays the refusal it was. The
      // directory holds only the downloaded archive (and, before the rename,
      // the binary read out of it), so it is named and left.
      try {
        MeerkatClient.removeStaging(staging);
      } catch (error) {
        const why = error instanceof Error ? error.message : String(error);
        process.emitWarning(
          `Could not remove the staging directory ${staging} (${why}). It holds a downloaded ` +
            `${MEERKAT_RELEASE_BINARY} release archive and can be deleted.`,
          { code: "MEERKAT_STAGING_NOT_REMOVED" },
        );
      }
    }
    return cached;
  }

  // MEERKAT_BIN_PATH, an explicit rkatPath and rkat-rpc on PATH are the
  // caller's own binaries and run as given. Only the auto-downloaded release
  // binary is verified, against the digests this package pins.
  private static async resolveBinaryPath(requestedPath: string): Promise<ResolvedBinary> {
    const overridden = process.env.MEERKAT_BIN_PATH?.trim();
    if (overridden) {
      const candidate = MeerkatClient.resolveCandidatePath(overridden);
      if (!candidate) {
        throw new MeerkatError("BINARY_NOT_FOUND", `Binary not found at MEERKAT_BIN_PATH='${overridden}'.`);
      }
      return { command: candidate, useLegacySubcommand: path.basename(candidate) === "rkat" };
    }

    if (requestedPath !== "rkat-rpc") {
      const candidate = MeerkatClient.resolveCandidatePath(requestedPath);
      if (!candidate) {
        throw new MeerkatError("BINARY_NOT_FOUND", `Binary not found at '${requestedPath}'.`);
      }
      return { command: candidate, useLegacySubcommand: path.basename(candidate) === "rkat" };
    }

    const defaultBinary = MeerkatClient.commandPath("rkat-rpc");
    if (defaultBinary) return { command: defaultBinary, useLegacySubcommand: false };

    // Only an explicit choice can opt into legacy `rkat rpc`. Current rkat
    // treats "rpc" as a prompt, so surface the installation error instead.
    const downloaded = await MeerkatClient.ensureDownloadedBinary();
    return { command: downloaded, useLegacySubcommand: false };
  }

  private static buildArgs(legacy: boolean, options?: ConnectOptions): string[] {
    if (legacy) return ["rpc"];
    const args: string[] = [];
    if (!options) return args;
    if (options.liveWs) args.push("--live-ws", "127.0.0.1:0");
    if (options.liveWebrtc) args.push("--live-webrtc");
    if (options.liveToolTimeoutMs != null) {
      args.push("--live-tool-timeout-ms", String(options.liveToolTimeoutMs));
    }
    if (options.isolated) args.push("--isolated");
    if (options.realmId) args.push("--realm", options.realmId);
    if (options.instanceId) args.push("--instance", options.instanceId);
    if (options.realmBackend) args.push("--realm-backend", options.realmBackend);
    if (options.stateRoot) args.push("--state-root", options.stateRoot);
    if (options.contextRoot) args.push("--context-root", options.contextRoot);
    if (options.userConfigRoot) args.push("--user-config-root", options.userConfigRoot);
    return args;
  }
}
