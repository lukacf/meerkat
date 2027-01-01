// Generated RPC method contracts for @rkat/sdk.
// Source: artifacts/schemas/rpc-methods.json
import type {
  ActivateInstructionParams,
  ApprovalDecideParams,
  ApprovalGetParams,
  ApprovalListParams,
  ApprovalListResult,
  ApprovalRecord,
  ApprovalRequestParams,
  ArchiveSessionParams,
  ArtifactDownloadParams,
  ArtifactDownloadResult,
  ArtifactIdParams,
  ArtifactListParams,
  ArtifactListResult,
  ArtifactRecord,
  AttentionListRequest,
  AttentionListResult,
  AuthLogoutParams,
  AuthStatusParams,
  BindingIdParams,
  BlobGetParams,
  BlobPayload,
  BridgeLiveControlOutcome,
  CapabilitiesResponse,
  CommsPeersParams,
  CommsPeersResult,
  CommsSendParams,
  CommsSendResult,
  CompactSessionParams,
  CompactSessionResult,
  ConfigEnvelope,
  ConfigPatchParams,
  ConfigSetParams,
  ConfigWriteResult,
  CreateProfileParams,
  CreateScheduleRequest,
  CreateSessionParams,
  DecisionGetParams,
  DecisionListParams,
  DecisionListResult,
  DecisionPresentParams,
  DecisionRenderingParams,
  DecisionRenderingResult,
  DecisionResult,
  DecisionWithdrawParams,
  DeferredCreateResult,
  DeviceCompleteParams,
  DeviceStartParams,
  EventsLatestCursorParams,
  EventsLatestCursorResult,
  EventsListSinceParams,
  EventsListSinceResult,
  EventsSnapshotParams,
  EventsSnapshotResult,
  ExportAtifParams,
  ForkSessionAtParams,
  ForkSessionReplaceParams,
  GoalStatusRequest,
  GoalStatusResult,
  GrantToolParams,
  GrantToolResult,
  HelpRequest,
  HelpResponse,
  InjectSystemContextParams,
  InjectSystemContextResult,
  InstructionActivationReadPage,
  InstructionActivationReceipt,
  InterruptParams,
  InterruptResult,
  JobsArtifactsParams,
  JobsArtifactsResult,
  JobsCancelParams,
  JobsCancelResult,
  JobsGetParams,
  JobsGetResult,
  JobsHealthResult,
  JobsListParams,
  JobsListResult,
  JobsProgressParams,
  JobsProgressResult,
  JobsResultParams,
  JobsResultResult,
  JobsRetryParams,
  JobsRetryResult,
  JobsSubscribeParams,
  JobsSubscribeResult,
  JobsUnsubscribeParams,
  JobsUnsubscribeResult,
  ListSchedulesParams,
  ListSessionTranscriptRevisionsParams,
  ListSessionsParams,
  ListSessionsResult,
  ListToolGrantsParams,
  ListToolGrantsResult,
  LiveChannelParams,
  LiveCloseResult,
  LiveCommitInputParams,
  LiveCommitInputResult,
  LiveInterruptResult,
  LiveMediaHealthParams,
  LiveMediaHealthResult,
  LiveOpenParams,
  LiveOpenResult,
  LivePlaybackCompleteParams,
  LivePlaybackCompleteResult,
  LiveRefreshResult,
  LiveSendInputParams,
  LiveSendInputResult,
  LiveStatusResult,
  LiveTruncateParams,
  LiveTruncateResult,
  LiveWebrtcAnswerParams,
  LiveWebrtcAnswerResult,
  LoginCancelParams,
  LoginCompleteParams,
  LoginStartParams,
  McpAddParams,
  McpLiveOpResponse,
  McpReloadParams,
  McpRemoveParams,
  MetaJobCancelAckParams,
  MetaJobCheckpointParams,
  MetaJobCompleteParams,
  MetaJobFailParams,
  MetaJobHeartbeatParams,
  MetaJobMutationResult,
  MetaJobProgressParams,
  MobAdoptMemberIdentityDeclarationParams,
  MobAdoptMemberIdentityDeclarationResult,
  MobAppendSystemContextParams,
  MobAppendSystemContextResult,
  MobApplyMemberToolDeclarationParams,
  MobApplyMemberToolDeclarationResult,
  MobBindHostParams,
  MobBindHostResult,
  MobCancelAllWorkParams,
  MobCancelAllWorkResult,
  MobCancelWorkParams,
  MobCancelWorkResult,
  MobClaimCallbackRouteParams,
  MobClaimCallbackRouteResult,
  MobCompactMemberParams,
  MobCompactMemberResult,
  MobConcludeObjectiveParams,
  MobConcludeObjectiveResult,
  MobCreateParams,
  MobCreateResult,
  MobDestroyResult,
  MobEnsureMemberParams,
  MobEnsureMemberResult,
  MobEventsParams,
  MobEventsResult,
  MobFlowCancelParams,
  MobFlowCancelResult,
  MobFlowRunParams,
  MobFlowRunResult,
  MobFlowStatusParams,
  MobFlowStatusResult,
  MobFlowsResult,
  MobForceCancelResult,
  MobForkHelperParams,
  MobForkMemberParams,
  MobForkMemberResult,
  MobGrantScopesParams,
  MobGrantScopesResult,
  MobGrantsResult,
  MobHardCancelParams,
  MobHardCancelResult,
  MobHelperResult,
  MobHostsResult,
  MobIdParams,
  MobIngressInteractionParams,
  MobIngressInteractionResult,
  MobInstructionStatusParams,
  MobInstructionStatusResult,
  MobInstructionWriteResult,
  MobLifecycleParams,
  MobLifecycleResult,
  MobListMembersMatchingParams,
  MobListMembersMatchingResult,
  MobListResult,
  MobMemberHistoryParams,
  MobMemberHistoryResult,
  MobMemberInboxParams,
  MobMemberInboxResult,
  MobMemberJobParams,
  MobMemberJobResult,
  MobMemberLiveChannelParams,
  MobMemberLiveControlParams,
  MobMemberLiveOpenParams,
  MobMemberLiveStatusParams,
  MobMemberParams,
  MobMemberSendParams,
  MobMemberSendResult,
  MobMemberStatusResult,
  MobMemberToolDeclarationParams,
  MobMemberToolDeclarationResult,
  MobMembersResult,
  MobProfileCreateParams,
  MobProfileDeleteParams,
  MobProfileDeleteResult,
  MobProfileListResult,
  MobProfileLookupResult,
  MobProfileNameParams,
  MobProfileUpdateParams,
  MobReconcileParams,
  MobReconcileResult,
  MobReleaseMemberParams,
  MobReleaseMemberResult,
  MobResolveIdentityConvergenceBlockParams,
  MobResolveIdentityConvergenceBlockResult,
  MobRespawnParams,
  MobRespawnResult,
  MobRestoreRetryResult,
  MobRetireResult,
  MobRevokeHostParams,
  MobRevokeHostResult,
  MobRevokeInstructionParams,
  MobRevokeScopesParams,
  MobRevokeScopesResult,
  MobRotateSupervisorResult,
  MobRouteInstallsResult,
  MobRunParams,
  MobRunResult,
  MobRunResultParams,
  MobSetInstructionParams,
  MobSnapshotResult,
  MobSpawnHelperParams,
  MobSpawnManyParams,
  MobSpawnManyResult,
  MobSpawnParams,
  MobSpawnResult,
  MobStandingResult,
  MobStatusResult,
  MobStopMemberRunParams,
  MobStopMemberRunResult,
  MobStreamCloseParams,
  MobStreamCloseResult,
  MobStreamOpenParams,
  MobStreamOpenResult,
  MobSubmitWorkParams,
  MobSubmitWorkResult,
  MobTurnStartParams,
  MobUnwireParams,
  MobUnwireResult,
  MobWaitMembersResult,
  MobWaitParams,
  MobWireMembersBatchParams,
  MobWireMembersBatchResult,
  MobWireParams,
  MobWireResult,
  ModelsCatalogResponse,
  MonitorsStartParams,
  MonitorsStartResult,
  ProvisionApiKeyParams,
  ReadInstructionActivationsParams,
  ReadSessionHistoryParams,
  ReadSessionParams,
  ReadSessionTranscriptRevisionParams,
  ReadyWorkFilter,
  RealmIdParams,
  RecallInputParams,
  RecallInputResult,
  RequestToolGrantParams,
  RequestToolGrantResult,
  RestoreSessionTranscriptRevisionParams,
  RevokeSessionInstructionParams,
  RevokeToolGrantParams,
  RevokeToolGrantResult,
  RewriteSessionTranscriptParams,
  RuntimeAcceptResult,
  RuntimeHostCapabilities,
  RuntimeHostHealth,
  RuntimeHostInfo,
  Schedule,
  ScheduleIdParams,
  ScheduleListResult,
  ScheduleOccurrencesParams,
  ScheduleOccurrencesResult,
  ScheduleToolCallParams,
  ScheduleToolsResult,
  ServerCapabilities,
  SessionExternalEventParams,
  SessionForkResult,
  SessionGuidanceStatusParams,
  SessionGuidanceStatusResult,
  SessionInputStateParams,
  SessionInputStateResult,
  SessionInstructionStatusParams,
  SessionInstructionStatusResult,
  SessionInstructionWriteResult,
  SessionNoActionRecordParams,
  SessionNoActionRecordResult,
  SessionPeerResponseTerminalParams,
  SessionStreamCloseParams,
  SessionStreamCloseResult,
  SessionStreamOpenParams,
  SessionStreamOpenResult,
  SessionTranscriptRewriteResult,
  SetSessionInstructionParams,
  SkillListResponse,
  StartTurnParams,
  StopRunParams,
  StopRunResult,
  SystemPromptUpdateResult,
  ToolGrantAuditParams,
  ToolGrantAuditResult,
  ToolsRegisterParams,
  ToolsRegisterResult,
  UpdateScheduleParams,
  UpdateSystemPromptParams,
  WireAuthLogoutResult,
  WireAuthProfileCleared,
  WireAuthProfileCreated,
  WireAuthProfileDetail,
  WireAuthProfilesList,
  WireAuthStatusResult,
  WireDeviceCompleteResult,
  WireDeviceStart,
  WireLoginCancelled,
  WireLoginReady,
  WireLoginStart,
  WireProvisionApiKeyResult,
  WireRealmConnectionSet,
  WireRealmList,
  WireRunAnswer,
  WireRunResult,
  WireSessionHistory,
  WireSessionInfo,
  WireSessionTranscriptRevision,
  WireSessionTranscriptRevisionList,
  WorkEventsResult,
  WorkGraphEventFilter,
  WorkGraphIdParams,
  WorkGraphSnapshot,
  WorkGraphSnapshotFilter,
  WorkItem,
  WorkItemFilter,
  WorkItemsResult,
  WorkOrderFilter,
  WorkOrderIdParams,
  WorkOrderRead,
  WorkOrdersResult,
  WorkRegisterCitation,
  WorkRegisterCiteParams,
  WorkRegisterInputParams,
  WorkRegisterOutcome,
  WorkRegisterReadParams,
  WorkRegisterReadback,
  WorkWaitStatusPage,
  WorkWaitStatusRequest,
} from "./types.js";

export interface RpcMethodContracts {
  "initialize": {
    params: Record<string, never>;
    result: (ServerCapabilities) & Record<string, unknown>;
  };
  "tools/register": {
    params: ToolsRegisterParams;
    result: (ToolsRegisterResult) & Record<string, unknown>;
  };
  "jobs/get": {
    params: JobsGetParams;
    result: (JobsGetResult) & Record<string, unknown>;
  };
  "jobs/list": {
    params: JobsListParams;
    result: (JobsListResult) & Record<string, unknown>;
  };
  "jobs/cancel": {
    params: JobsCancelParams;
    result: (JobsCancelResult) & Record<string, unknown>;
  };
  "jobs/progress": {
    params: JobsProgressParams;
    result: (JobsProgressResult) & Record<string, unknown>;
  };
  "jobs/result": {
    params: JobsResultParams;
    result: (JobsResultResult) & Record<string, unknown>;
  };
  "jobs/artifacts": {
    params: JobsArtifactsParams;
    result: (JobsArtifactsResult) & Record<string, unknown>;
  };
  "jobs/retry": {
    params: JobsRetryParams;
    result: (JobsRetryResult) & Record<string, unknown>;
  };
  "jobs/health": {
    params: Record<string, never>;
    result: (JobsHealthResult) & Record<string, unknown>;
  };
  "monitors/start": {
    params: MonitorsStartParams;
    result: (MonitorsStartResult) & Record<string, unknown>;
  };
  "jobs/subscribe": {
    params: JobsSubscribeParams;
    result: (JobsSubscribeResult) & Record<string, unknown>;
  };
  "jobs/unsubscribe": {
    params: JobsUnsubscribeParams;
    result: (JobsUnsubscribeResult) & Record<string, unknown>;
  };
  "meta/jobs/heartbeat": {
    params: MetaJobHeartbeatParams;
    result: (MetaJobMutationResult) & Record<string, unknown>;
  };
  "meta/jobs/progress": {
    params: MetaJobProgressParams;
    result: (MetaJobMutationResult) & Record<string, unknown>;
  };
  "meta/jobs/checkpoint": {
    params: MetaJobCheckpointParams;
    result: (MetaJobMutationResult) & Record<string, unknown>;
  };
  "meta/jobs/complete": {
    params: MetaJobCompleteParams;
    result: (MetaJobMutationResult) & Record<string, unknown>;
  };
  "meta/jobs/fail": {
    params: MetaJobFailParams;
    result: (MetaJobMutationResult) & Record<string, unknown>;
  };
  "meta/jobs/cancel_ack": {
    params: MetaJobCancelAckParams;
    result: (MetaJobMutationResult) & Record<string, unknown>;
  };
  "session/create": {
    params: CreateSessionParams;
    result: (WireRunAnswer | DeferredCreateResult) & Record<string, unknown>;
  };
  "session/list": {
    params: ListSessionsParams;
    result: (ListSessionsResult) & Record<string, unknown>;
  };
  "session/read": {
    params: ReadSessionParams;
    result: (WireSessionInfo) & Record<string, unknown>;
  };
  "session/history": {
    params: ReadSessionHistoryParams;
    result: (WireSessionHistory) & Record<string, unknown>;
  };
  "session/export_atif": {
    params: ExportAtifParams;
    result: unknown;
  };
  "session/fork_at": {
    params: ForkSessionAtParams;
    result: (SessionForkResult) & Record<string, unknown>;
  };
  "session/fork_replace": {
    params: ForkSessionReplaceParams;
    result: (SessionForkResult) & Record<string, unknown>;
  };
  "session/rewrite_transcript": {
    params: RewriteSessionTranscriptParams;
    result: (SessionTranscriptRewriteResult) & Record<string, unknown>;
  };
  "session/update_system_prompt": {
    params: UpdateSystemPromptParams;
    result: (SystemPromptUpdateResult) & Record<string, unknown>;
  };
  "session/activate_instruction": {
    params: ActivateInstructionParams;
    result: (InstructionActivationReceipt) & Record<string, unknown>;
  };
  "session/instruction_activations": {
    params: ReadInstructionActivationsParams;
    result: (InstructionActivationReadPage) & Record<string, unknown>;
  };
  "session/set_instruction": {
    params: SetSessionInstructionParams;
    result: (SessionInstructionWriteResult) & Record<string, unknown>;
  };
  "session/revoke_instruction": {
    params: RevokeSessionInstructionParams;
    result: (SessionInstructionWriteResult) & Record<string, unknown>;
  };
  "session/instruction_status": {
    params: SessionInstructionStatusParams;
    result: (SessionInstructionStatusResult) & Record<string, unknown>;
  };
  "session/transcript_revision": {
    params: ReadSessionTranscriptRevisionParams;
    result: (WireSessionTranscriptRevision) & Record<string, unknown>;
  };
  "session/transcript_revisions": {
    params: ListSessionTranscriptRevisionsParams;
    result: (WireSessionTranscriptRevisionList) & Record<string, unknown>;
  };
  "session/restore_transcript_revision": {
    params: RestoreSessionTranscriptRevisionParams;
    result: (SessionTranscriptRewriteResult) & Record<string, unknown>;
  };
  "session/archive": {
    params: ArchiveSessionParams;
    result: unknown;
  };
  "turn/start": {
    params: StartTurnParams;
    result: (WireRunAnswer) & Record<string, unknown>;
  };
  "turn/interrupt": {
    params: InterruptParams;
    result: (InterruptResult) & Record<string, unknown>;
  };
  "turn/stop_run": {
    params: StopRunParams;
    result: (StopRunResult) & Record<string, unknown>;
  };
  "session/compact": {
    params: CompactSessionParams;
    result: (CompactSessionResult) & Record<string, unknown>;
  };
  "config/get": {
    params: Record<string, never>;
    result: (ConfigEnvelope) & Record<string, unknown>;
  };
  "config/set": {
    params: ConfigSetParams;
    result: (ConfigWriteResult) & Record<string, unknown>;
  };
  "config/patch": {
    params: ConfigPatchParams;
    result: (ConfigWriteResult) & Record<string, unknown>;
  };
  "capabilities/get": {
    params: Record<string, never>;
    result: (CapabilitiesResponse) & Record<string, unknown>;
  };
  "runtime/host_info": {
    params: Record<string, never>;
    result: (RuntimeHostInfo) & Record<string, unknown>;
  };
  "runtime/capabilities": {
    params: Record<string, never>;
    result: (RuntimeHostCapabilities) & Record<string, unknown>;
  };
  "runtime/health": {
    params: Record<string, never>;
    result: (RuntimeHostHealth) & Record<string, unknown>;
  };
  "approval/request": {
    params: ApprovalRequestParams;
    result: (ApprovalRecord) & Record<string, unknown>;
  };
  "approval/list": {
    params: ApprovalListParams;
    result: (ApprovalListResult) & Record<string, unknown>;
  };
  "approval/get": {
    params: ApprovalGetParams;
    result: (ApprovalRecord) & Record<string, unknown>;
  };
  "approval/decide": {
    params: ApprovalDecideParams;
    result: (ApprovalRecord) & Record<string, unknown>;
  };
  "models/catalog": {
    params: Record<string, never>;
    result: (ModelsCatalogResponse) & Record<string, unknown>;
  };
  "auth/profile/list": {
    params: RealmIdParams;
    result: (WireAuthProfilesList) & Record<string, unknown>;
  };
  "auth/profile/get": {
    params: BindingIdParams;
    result: (WireAuthProfileDetail) & Record<string, unknown>;
  };
  "auth/profile/create": {
    params: CreateProfileParams;
    result: (WireAuthProfileCreated) & Record<string, unknown>;
  };
  "auth/profile/delete": {
    params: BindingIdParams;
    result: (WireAuthProfileCleared) & Record<string, unknown>;
  };
  "auth/login/start": {
    params: LoginStartParams;
    result: (WireLoginStart) & Record<string, unknown>;
  };
  "auth/login/complete": {
    params: LoginCompleteParams;
    result: (WireLoginReady) & Record<string, unknown>;
  };
  "auth/login/cancel": {
    params: LoginCancelParams;
    result: (WireLoginCancelled) & Record<string, unknown>;
  };
  "auth/login/device_start": {
    params: DeviceStartParams;
    result: (WireDeviceStart) & Record<string, unknown>;
  };
  "auth/login/device_complete": {
    params: DeviceCompleteParams;
    result: (WireDeviceCompleteResult) & Record<string, unknown>;
  };
  "auth/login/provision_api_key": {
    params: ProvisionApiKeyParams;
    result: (WireProvisionApiKeyResult) & Record<string, unknown>;
  };
  "auth/status/get": {
    params: AuthStatusParams;
    result: (WireAuthStatusResult) & Record<string, unknown>;
  };
  "auth/logout": {
    params: AuthLogoutParams;
    result: (WireAuthLogoutResult) & Record<string, unknown>;
  };
  "realm/list": {
    params: Record<string, never>;
    result: (WireRealmList) & Record<string, unknown>;
  };
  "realm/get": {
    params: RealmIdParams;
    result: (WireRealmConnectionSet) & Record<string, unknown>;
  };
  "help/ask": {
    params: HelpRequest;
    result: (HelpResponse) & Record<string, unknown>;
  };
  "tool_grants/grant": {
    params: GrantToolParams;
    result: (GrantToolResult) & Record<string, unknown>;
  };
  "tool_grants/request": {
    params: RequestToolGrantParams;
    result: (RequestToolGrantResult) & Record<string, unknown>;
  };
  "tool_grants/revoke": {
    params: RevokeToolGrantParams;
    result: (RevokeToolGrantResult) & Record<string, unknown>;
  };
  "tool_grants/list": {
    params: ListToolGrantsParams;
    result: (ListToolGrantsResult) & Record<string, unknown>;
  };
  "tool_grants/audit": {
    params: ToolGrantAuditParams;
    result: (ToolGrantAuditResult) & Record<string, unknown>;
  };
  "decision/list": {
    params: DecisionListParams;
    result: (DecisionListResult) & Record<string, unknown>;
  };
  "decision/get": {
    params: DecisionGetParams;
    result: (DecisionResult) & Record<string, unknown>;
  };
  "decision/rendering": {
    params: DecisionRenderingParams;
    result: (DecisionRenderingResult) & Record<string, unknown>;
  };
  "decision/present": {
    params: DecisionPresentParams;
    result: (DecisionResult) & Record<string, unknown>;
  };
  "decision/withdraw": {
    params: DecisionWithdrawParams;
    result: (DecisionResult) & Record<string, unknown>;
  };
  "blob/get": {
    params: BlobGetParams;
    result: (BlobPayload) & Record<string, unknown>;
  };
  "artifact/list": {
    params: ArtifactListParams;
    result: (ArtifactListResult) & Record<string, unknown>;
  };
  "artifact/get": {
    params: ArtifactIdParams;
    result: (ArtifactRecord) & Record<string, unknown>;
  };
  "artifact/download": {
    params: ArtifactDownloadParams;
    result: (ArtifactDownloadResult) & Record<string, unknown>;
  };
  "session/external_event": {
    params: SessionExternalEventParams;
    result: (RuntimeAcceptResult) & Record<string, unknown>;
  };
  "session/peer_response_terminal": {
    params: SessionPeerResponseTerminalParams;
    result: (RuntimeAcceptResult) & Record<string, unknown>;
  };
  "session/inject_context": {
    params: InjectSystemContextParams;
    result: (InjectSystemContextResult) & Record<string, unknown>;
  };
  "session/input_status": {
    params: SessionInputStateParams;
    result: (SessionInputStateResult) & Record<string, unknown>;
  };
  "session/recall_input": {
    params: RecallInputParams;
    result: (RecallInputResult) & Record<string, unknown>;
  };
  "events/latest_cursor": {
    params: EventsLatestCursorParams;
    result: (EventsLatestCursorResult) & Record<string, unknown>;
  };
  "events/list_since": {
    params: EventsListSinceParams;
    result: (EventsListSinceResult) & Record<string, unknown>;
  };
  "events/snapshot": {
    params: EventsSnapshotParams;
    result: (EventsSnapshotResult) & Record<string, unknown>;
  };
  "session/stream_open": {
    params: SessionStreamOpenParams;
    result: (SessionStreamOpenResult) & Record<string, unknown>;
  };
  "session/stream_close": {
    params: SessionStreamCloseParams;
    result: (SessionStreamCloseResult) & Record<string, unknown>;
  };
  "schedule/create": {
    params: CreateScheduleRequest;
    result: (Schedule) & Record<string, unknown>;
  };
  "schedule/get": {
    params: ScheduleIdParams;
    result: (Schedule) & Record<string, unknown>;
  };
  "schedule/list": {
    params: ListSchedulesParams;
    result: (ScheduleListResult) & Record<string, unknown>;
  };
  "schedule/update": {
    params: UpdateScheduleParams;
    result: (Schedule) & Record<string, unknown>;
  };
  "schedule/pause": {
    params: ScheduleIdParams;
    result: (Schedule) & Record<string, unknown>;
  };
  "schedule/resume": {
    params: ScheduleIdParams;
    result: (Schedule) & Record<string, unknown>;
  };
  "schedule/delete": {
    params: ScheduleIdParams;
    result: (Schedule) & Record<string, unknown>;
  };
  "schedule/occurrences": {
    params: ScheduleOccurrencesParams;
    result: (ScheduleOccurrencesResult) & Record<string, unknown>;
  };
  "schedule/tools": {
    params: Record<string, never>;
    result: (ScheduleToolsResult) & Record<string, unknown>;
  };
  "schedule/call": {
    params: ScheduleToolCallParams;
    result: unknown;
  };
  "workgraph/get": {
    params: WorkGraphIdParams;
    result: (WorkItem) & Record<string, unknown>;
  };
  "workgraph/list": {
    params: WorkItemFilter;
    result: (WorkItemsResult) & Record<string, unknown>;
  };
  "workgraph/ready": {
    params: ReadyWorkFilter;
    result: (WorkItemsResult) & Record<string, unknown>;
  };
  "workgraph/snapshot": {
    params: WorkGraphSnapshotFilter;
    result: (WorkGraphSnapshot) & Record<string, unknown>;
  };
  "workgraph/events": {
    params: WorkGraphEventFilter;
    result: (WorkEventsResult) & Record<string, unknown>;
  };
  "workgraph/goal/status": {
    params: GoalStatusRequest;
    result: (GoalStatusResult) & Record<string, unknown>;
  };
  "workgraph/attention/list": {
    params: AttentionListRequest;
    result: (AttentionListResult) & Record<string, unknown>;
  };
  "skills/list": {
    params: Record<string, never>;
    result: (SkillListResponse) & Record<string, unknown>;
  };
  "live/open": {
    params: LiveOpenParams;
    result: (LiveOpenResult) & Record<string, unknown>;
  };
  "live/status": {
    params: LiveChannelParams;
    result: (LiveStatusResult) & Record<string, unknown>;
  };
  "live/close": {
    params: LiveChannelParams;
    result: (LiveCloseResult) & Record<string, unknown>;
  };
  "live/send_input": {
    params: LiveSendInputParams;
    result: (LiveSendInputResult) & Record<string, unknown>;
  };
  "live/commit_input": {
    params: LiveCommitInputParams;
    result: (LiveCommitInputResult) & Record<string, unknown>;
  };
  "live/interrupt": {
    params: LiveChannelParams;
    result: (LiveInterruptResult) & Record<string, unknown>;
  };
  "live/truncate": {
    params: LiveTruncateParams;
    result: (LiveTruncateResult) & Record<string, unknown>;
  };
  "live/playback_complete": {
    params: LivePlaybackCompleteParams;
    result: (LivePlaybackCompleteResult) & Record<string, unknown>;
  };
  "live/refresh": {
    params: LiveChannelParams;
    result: (LiveRefreshResult) & Record<string, unknown>;
  };
  "live/webrtc/answer": {
    params: LiveWebrtcAnswerParams;
    result: (LiveWebrtcAnswerResult) & Record<string, unknown>;
  };
  "live/media_health": {
    params: LiveMediaHealthParams;
    result: (LiveMediaHealthResult) & Record<string, unknown>;
  };
  "mob/create": {
    params: MobCreateParams;
    result: (MobCreateResult) & Record<string, unknown>;
  };
  "mob/list": {
    params: Record<string, never>;
    result: (MobListResult) & Record<string, unknown>;
  };
  "mob/status": {
    params: MobIdParams;
    result: (MobStatusResult) & Record<string, unknown>;
  };
  "mob/lifecycle": {
    params: MobLifecycleParams;
    result: (MobLifecycleResult) & Record<string, unknown>;
  };
  "mob/spawn": {
    params: MobSpawnParams;
    result: (MobSpawnResult) & Record<string, unknown>;
  };
  "mob/spawn_many": {
    params: MobSpawnManyParams;
    result: (MobSpawnManyResult) & Record<string, unknown>;
  };
  "mob/ensure_member": {
    params: MobEnsureMemberParams;
    result: (MobEnsureMemberResult) & Record<string, unknown>;
  };
  "mob/reconcile": {
    params: MobReconcileParams;
    result: (MobReconcileResult) & Record<string, unknown>;
  };
  "mob/list_members_matching": {
    params: MobListMembersMatchingParams;
    result: (MobListMembersMatchingResult) & Record<string, unknown>;
  };
  "mob/retire": {
    params: MobMemberParams;
    result: (MobRetireResult) & Record<string, unknown>;
  };
  "mob/respawn": {
    params: MobRespawnParams;
    result: (MobRespawnResult) & Record<string, unknown>;
  };
  "mob/wire": {
    params: MobWireParams;
    result: (MobWireResult) & Record<string, unknown>;
  };
  "mob/wire_members_batch": {
    params: MobWireMembersBatchParams;
    result: (MobWireMembersBatchResult) & Record<string, unknown>;
  };
  "mob/unwire": {
    params: MobUnwireParams;
    result: (MobUnwireResult) & Record<string, unknown>;
  };
  "mob/members": {
    params: MobIdParams;
    result: (MobMembersResult) & Record<string, unknown>;
  };
  "mob/member_tool_declaration": {
    params: MobMemberToolDeclarationParams;
    result: (MobMemberToolDeclarationResult) & Record<string, unknown>;
  };
  "mob/apply_member_tool_declaration": {
    params: MobApplyMemberToolDeclarationParams;
    result: (MobApplyMemberToolDeclarationResult) & Record<string, unknown>;
  };
  "mob/adopt_member_identity_declaration": {
    params: MobAdoptMemberIdentityDeclarationParams;
    result: (MobAdoptMemberIdentityDeclarationResult) & Record<string, unknown>;
  };
  "mob/resolve_identity_convergence_block": {
    params: MobResolveIdentityConvergenceBlockParams;
    result: (MobResolveIdentityConvergenceBlockResult) & Record<string, unknown>;
  };
  "mob/events": {
    params: MobEventsParams;
    result: (MobEventsResult) & Record<string, unknown>;
  };
  "mob/member_send": {
    params: MobMemberSendParams;
    result: (MobMemberSendResult) & Record<string, unknown>;
  };
  "mob/ingress_interaction": {
    params: MobIngressInteractionParams;
    result: (MobIngressInteractionResult) & Record<string, unknown>;
  };
  "mob/append_system_context": {
    params: MobAppendSystemContextParams;
    result: (MobAppendSystemContextResult) & Record<string, unknown>;
  };
  "mob/set_instruction": {
    params: MobSetInstructionParams;
    result: (MobInstructionWriteResult) & Record<string, unknown>;
  };
  "mob/revoke_instruction": {
    params: MobRevokeInstructionParams;
    result: (MobInstructionWriteResult) & Record<string, unknown>;
  };
  "mob/instruction_status": {
    params: MobInstructionStatusParams;
    result: (MobInstructionStatusResult) & Record<string, unknown>;
  };
  "mob/flows": {
    params: MobIdParams;
    result: (MobFlowsResult) & Record<string, unknown>;
  };
  "mob/flow_run": {
    params: MobFlowRunParams;
    result: (MobFlowRunResult) & Record<string, unknown>;
  };
  "mob/run": {
    params: MobRunParams;
    result: (MobFlowRunResult) & Record<string, unknown>;
  };
  "mob/flow_status": {
    params: MobFlowStatusParams;
    result: (MobFlowStatusResult) & Record<string, unknown>;
  };
  "mob/run_result": {
    params: MobRunResultParams;
    result: (MobRunResult) & Record<string, unknown>;
  };
  "mob/flow_cancel": {
    params: MobFlowCancelParams;
    result: (MobFlowCancelResult) & Record<string, unknown>;
  };
  "mob/spawn_helper": {
    params: MobSpawnHelperParams;
    result: (MobHelperResult) & Record<string, unknown>;
  };
  "mob/fork_helper": {
    params: MobForkHelperParams;
    result: (MobHelperResult) & Record<string, unknown>;
  };
  "mob/fork_member": {
    params: MobForkMemberParams;
    result: (MobForkMemberResult) & Record<string, unknown>;
  };
  "mob/force_cancel": {
    params: MobMemberParams;
    result: (MobForceCancelResult) & Record<string, unknown>;
  };
  "mob/turn_start": {
    params: MobTurnStartParams;
    result: (WireRunResult) & Record<string, unknown>;
  };
  "mob/member_status": {
    params: MobMemberParams;
    result: (MobMemberStatusResult) & Record<string, unknown>;
  };
  "mob/snapshot": {
    params: MobIdParams;
    result: (MobSnapshotResult) & Record<string, unknown>;
  };
  "mob/destroy": {
    params: MobIdParams;
    result: (MobDestroyResult) & Record<string, unknown>;
  };
  "mob/rotate_supervisor": {
    params: MobIdParams;
    result: (MobRotateSupervisorResult) & Record<string, unknown>;
  };
  "mob/restore_retry": {
    params: MobIdParams;
    result: (MobRestoreRetryResult) & Record<string, unknown>;
  };
  "mob/claim_callback_route": {
    params: MobClaimCallbackRouteParams;
    result: (MobClaimCallbackRouteResult) & Record<string, unknown>;
  };
  "mob/submit_work": {
    params: MobSubmitWorkParams;
    result: (MobSubmitWorkResult) & Record<string, unknown>;
  };
  "mob/conclude_objective": {
    params: MobConcludeObjectiveParams;
    result: (MobConcludeObjectiveResult) & Record<string, unknown>;
  };
  "mob/cancel_work": {
    params: MobCancelWorkParams;
    result: (MobCancelWorkResult) & Record<string, unknown>;
  };
  "mob/cancel_all_work": {
    params: MobCancelAllWorkParams;
    result: (MobCancelAllWorkResult) & Record<string, unknown>;
  };
  "mob/wait_kickoff": {
    params: MobWaitParams;
    result: (MobWaitMembersResult) & Record<string, unknown>;
  };
  "mob/wait_ready": {
    params: MobWaitParams;
    result: (MobWaitMembersResult) & Record<string, unknown>;
  };
  "mob/profile/create": {
    params: MobProfileCreateParams;
    result: (MobProfileLookupResult) & Record<string, unknown>;
  };
  "mob/profile/get": {
    params: MobProfileNameParams;
    result: (MobProfileLookupResult) & Record<string, unknown>;
  };
  "mob/profile/list": {
    params: Record<string, never>;
    result: (MobProfileListResult) & Record<string, unknown>;
  };
  "mob/profile/update": {
    params: MobProfileUpdateParams;
    result: (MobProfileLookupResult) & Record<string, unknown>;
  };
  "mob/profile/delete": {
    params: MobProfileDeleteParams;
    result: (MobProfileDeleteResult) & Record<string, unknown>;
  };
  "mob/stream_open": {
    params: MobStreamOpenParams;
    result: (MobStreamOpenResult) & Record<string, unknown>;
  };
  "mob/stream_close": {
    params: MobStreamCloseParams;
    result: (MobStreamCloseResult) & Record<string, unknown>;
  };
  "mob/grant_scopes": {
    params: MobGrantScopesParams;
    result: (MobGrantScopesResult) & Record<string, unknown>;
  };
  "mob/revoke_scopes": {
    params: MobRevokeScopesParams;
    result: (MobRevokeScopesResult) & Record<string, unknown>;
  };
  "mob/grants": {
    params: MobIdParams;
    result: (MobGrantsResult) & Record<string, unknown>;
  };
  "mob/member_history": {
    params: MobMemberHistoryParams;
    result: (MobMemberHistoryResult) & Record<string, unknown>;
  };
  "mob/hosts": {
    params: MobIdParams;
    result: (MobHostsResult) & Record<string, unknown>;
  };
  "mob/route_installs": {
    params: MobIdParams;
    result: (MobRouteInstallsResult) & Record<string, unknown>;
  };
  "mob/bind_host": {
    params: MobBindHostParams;
    result: (MobBindHostResult) & Record<string, unknown>;
  };
  "mob/revoke_host": {
    params: MobRevokeHostParams;
    result: (MobRevokeHostResult) & Record<string, unknown>;
  };
  "mob/hard_cancel_member": {
    params: MobHardCancelParams;
    result: (MobHardCancelResult) & Record<string, unknown>;
  };
  "mob/stop_member_run": {
    params: MobStopMemberRunParams;
    result: (MobStopMemberRunResult) & Record<string, unknown>;
  };
  "mob/compact_member": {
    params: MobCompactMemberParams;
    result: (MobCompactMemberResult) & Record<string, unknown>;
  };
  "mob/member_live_open": {
    params: MobMemberLiveOpenParams;
    result: (LiveOpenResult) & Record<string, unknown>;
  };
  "mob/member_live_close": {
    params: MobMemberLiveChannelParams;
    result: (LiveCloseResult) & Record<string, unknown>;
  };
  "mob/member_live_status": {
    params: MobMemberLiveStatusParams;
    result: (LiveStatusResult) & Record<string, unknown>;
  };
  "mob/member_live_control": {
    params: MobMemberLiveControlParams;
    result: (BridgeLiveControlOutcome) & Record<string, unknown>;
  };
  "mcp/add": {
    params: McpAddParams;
    result: (McpLiveOpResponse) & Record<string, unknown>;
  };
  "mcp/remove": {
    params: McpRemoveParams;
    result: (McpLiveOpResponse) & Record<string, unknown>;
  };
  "mcp/reload": {
    params: McpReloadParams;
    result: (McpLiveOpResponse) & Record<string, unknown>;
  };
  "comms/send": {
    params: CommsSendParams;
    result: (CommsSendResult) & Record<string, unknown>;
  };
  "comms/peers": {
    params: CommsPeersParams;
    result: (CommsPeersResult) & Record<string, unknown>;
  };
  "mob/member_inbox": {
    params: MobMemberInboxParams;
    result: (MobMemberInboxResult) & Record<string, unknown>;
  };
  "session/no_action_record": {
    params: SessionNoActionRecordParams;
    result: (SessionNoActionRecordResult) & Record<string, unknown>;
  };
  "mob/standing": {
    params: MobIdParams;
    result: (MobStandingResult) & Record<string, unknown>;
  };
  "mob/member_job": {
    params: MobMemberJobParams;
    result: (MobMemberJobResult) & Record<string, unknown>;
  };
  "workgraph/waits": {
    params: WorkWaitStatusRequest;
    result: (WorkWaitStatusPage) & Record<string, unknown>;
  };
  "mob/release_member": {
    params: MobReleaseMemberParams;
    result: (MobReleaseMemberResult) & Record<string, unknown>;
  };
  "workgraph/orders/get": {
    params: WorkOrderIdParams;
    result: (WorkOrderRead) & Record<string, unknown>;
  };
  "workgraph/orders/list": {
    params: WorkOrderFilter;
    result: (WorkOrdersResult) & Record<string, unknown>;
  };
  "workgraph/register/read": {
    params: WorkRegisterReadParams;
    result: (WorkRegisterReadback) & Record<string, unknown>;
  };
  "session/guidance_status": {
    params: SessionGuidanceStatusParams;
    result: (SessionGuidanceStatusResult) & Record<string, unknown>;
  };
  "workgraph/register/cite": {
    params: WorkRegisterCiteParams;
    result: (WorkRegisterCitation) & Record<string, unknown>;
  };
  "workgraph/register/input": {
    params: WorkRegisterInputParams;
    result: (WorkRegisterOutcome) & Record<string, unknown>;
  };
}

export type RpcMethodName = keyof RpcMethodContracts;
export type RpcMethodParams<M extends RpcMethodName> =
  RpcMethodContracts[M]["params"];
export type RpcMethodResult<M extends RpcMethodName> =
  RpcMethodContracts[M]["result"];
