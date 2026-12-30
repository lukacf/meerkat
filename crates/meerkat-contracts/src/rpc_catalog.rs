use serde::Serialize;

use crate::RpcRequestLifecycleRule;

#[derive(Debug, Clone, Copy)]
pub struct RpcMethodCatalogOptions {
    pub runtime_available: bool,
    pub live_enabled: bool,
    pub mob_enabled: bool,
    pub mcp_enabled: bool,
    pub comms_enabled: bool,
    pub blob_enabled: bool,
    pub session_events_enabled: bool,
    pub session_streams_enabled: bool,
    pub schedule_enabled: bool,
    pub workgraph_enabled: bool,
    pub skills_enabled: bool,
    /// `live/webrtc/answer` is served only by builds with the non-default
    /// `live-webrtc` feature; the catalog carries the same condition so
    /// advertise == dispatch in every build lane.
    pub live_webrtc_enabled: bool,
    /// `approval/consent_notice` is delivered only by a connection that
    /// serves R3 human consent (the stock governed stdio pipe); the plain
    /// router never emits it.
    pub consent_enabled: bool,
    /// `decision/notice` is delivered only by an `rkat-rpc` stdio connection
    /// whose operator decides durable decisions (Unix builds with local
    /// authorization); the plain router never emits it.
    pub decision_notices_enabled: bool,
}

impl RpcMethodCatalogOptions {
    pub const fn documented_surface() -> Self {
        Self {
            runtime_available: true,
            live_enabled: true,
            mob_enabled: true,
            mcp_enabled: true,
            comms_enabled: true,
            blob_enabled: true,
            session_events_enabled: true,
            session_streams_enabled: true,
            schedule_enabled: true,
            workgraph_enabled: true,
            skills_enabled: true,
            live_webrtc_enabled: true,
            consent_enabled: true,
            decision_notices_enabled: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RpcMethodDescriptor {
    pub name: &'static str,
    pub description: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params_type: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_type: Option<&'static str>,
    #[serde(skip_serializing)]
    pub request_lifecycle: RpcRequestLifecycleRule,
}

impl RpcMethodDescriptor {
    const fn typed(
        name: &'static str,
        description: &'static str,
        params_type: &'static str,
        result_type: &'static str,
    ) -> Self {
        Self {
            name,
            description,
            params_type: Some(params_type),
            result_type: Some(result_type),
            request_lifecycle: RpcRequestLifecycleRule::INLINE_OBSERVATION,
        }
    }

    const fn with_request_lifecycle(mut self, request_lifecycle: RpcRequestLifecycleRule) -> Self {
        self.request_lifecycle = request_lifecycle;
        self
    }

    const fn result_only(
        name: &'static str,
        description: &'static str,
        result_type: &'static str,
    ) -> Self {
        Self {
            name,
            description,
            params_type: None,
            result_type: Some(result_type),
            request_lifecycle: RpcRequestLifecycleRule::INLINE_OBSERVATION,
        }
    }
}

pub fn rpc_method_catalog(options: RpcMethodCatalogOptions) -> Vec<RpcMethodDescriptor> {
    let mut methods = vec![
        RpcMethodDescriptor::result_only(
            "initialize",
            "Handshake, returns server capabilities",
            "ServerCapabilities",
        ),
        RpcMethodDescriptor::typed(
            "tools/register",
            "Register callback tool definitions for server-to-client tool execution",
            "ToolsRegisterParams",
            "ToolsRegisterResult",
        ),
        RpcMethodDescriptor::typed(
            "jobs/get",
            "Get a safe detached-job projection",
            "JobsGetParams",
            "JobsGetResult",
        ),
        RpcMethodDescriptor::typed(
            "jobs/list",
            "List detached jobs for an origin session",
            "JobsListParams",
            "JobsListResult",
        ),
        RpcMethodDescriptor::typed(
            "jobs/cancel",
            "Request machine-authorized detached-job cancellation",
            "JobsCancelParams",
            "JobsCancelResult",
        ),
        RpcMethodDescriptor::typed(
            "jobs/progress",
            "Read a safe detached-job progress projection",
            "JobsProgressParams",
            "JobsProgressResult",
        ),
        RpcMethodDescriptor::typed(
            "jobs/result",
            "Read a safe detached-job terminal result projection",
            "JobsResultParams",
            "JobsResultResult",
        ),
        RpcMethodDescriptor::typed(
            "jobs/artifacts",
            "List safe artifact references produced by a detached job",
            "JobsArtifactsParams",
            "JobsArtifactsResult",
        ),
        RpcMethodDescriptor::typed(
            "jobs/retry",
            "Schedule a machine-authorized retry after observed worker loss",
            "JobsRetryParams",
            "JobsRetryResult",
        ),
        RpcMethodDescriptor::result_only(
            "jobs/health",
            "Read detached-job operational health",
            "JobsHealthResult",
        ),
        RpcMethodDescriptor::typed(
            "monitors/start",
            "Start a durable script monitor",
            "MonitorsStartParams",
            "MonitorsStartResult",
        ),
        RpcMethodDescriptor::typed(
            "jobs/subscribe",
            "Add a durable detached-job delivery subscription",
            "JobsSubscribeParams",
            "JobsSubscribeResult",
        ),
        RpcMethodDescriptor::typed(
            "jobs/unsubscribe",
            "Remove a durable detached-job delivery subscription",
            "JobsUnsubscribeParams",
            "JobsUnsubscribeResult",
        ),
        RpcMethodDescriptor::typed(
            "meta/jobs/heartbeat",
            "Renew a detached callback attempt lease under its current fence",
            "MetaJobHeartbeatParams",
            "MetaJobMutationResult",
        ),
        RpcMethodDescriptor::typed(
            "meta/jobs/progress",
            "Commit detached callback progress under its current fence",
            "MetaJobProgressParams",
            "MetaJobMutationResult",
        ),
        RpcMethodDescriptor::typed(
            "meta/jobs/checkpoint",
            "Commit a detached callback checkpoint under its current fence",
            "MetaJobCheckpointParams",
            "MetaJobMutationResult",
        ),
        RpcMethodDescriptor::typed(
            "meta/jobs/complete",
            "Complete a detached callback attempt under its current fence",
            "MetaJobCompleteParams",
            "MetaJobMutationResult",
        ),
        RpcMethodDescriptor::typed(
            "meta/jobs/fail",
            "Fail a detached callback attempt under its current fence",
            "MetaJobFailParams",
            "MetaJobMutationResult",
        ),
        RpcMethodDescriptor::typed(
            "meta/jobs/cancel_ack",
            "Acknowledge detached callback cancellation under its current fence",
            "MetaJobCancelAckParams",
            "MetaJobMutationResult",
        ),
        RpcMethodDescriptor::typed(
            "session/create",
            "Create session + run first turn",
            "CreateSessionParams",
            "WireRunAnswer | DeferredCreateResult",
        )
        .with_request_lifecycle(RpcRequestLifecycleRule::SessionCreateInitialTurn),
        RpcMethodDescriptor::typed(
            "session/list",
            "List active sessions",
            "ListSessionsParams",
            "ListSessionsResult",
        ),
        RpcMethodDescriptor::typed(
            "session/read",
            "Get session state",
            "ReadSessionParams",
            "WireSessionInfo",
        ),
        RpcMethodDescriptor::typed(
            "session/history",
            "Get full session history",
            "ReadSessionHistoryParams",
            "WireSessionHistory",
        ),
        RpcMethodDescriptor::typed(
            "session/export_atif",
            "Export currently projected session replay evidence as an ATIF trajectory",
            "ExportAtifParams",
            "Value",
        ),
        RpcMethodDescriptor::typed(
            "session/fork_at",
            "Fork an idle session at a transcript message index",
            "ForkSessionAtParams",
            "SessionForkResult",
        ),
        RpcMethodDescriptor::typed(
            "session/fork_replace",
            "Fork an idle session and apply a typed transcript replacement",
            "ForkSessionReplaceParams",
            "SessionForkResult",
        ),
        RpcMethodDescriptor::typed(
            "session/rewrite_transcript",
            "Commit a typed same-session transcript rewrite",
            "RewriteSessionTranscriptParams",
            "SessionTranscriptRewriteResult",
        ),
        RpcMethodDescriptor::typed(
            "session/update_system_prompt",
            "Explicitly replace one durable versioned system-prompt key",
            "UpdateSystemPromptParams",
            "SystemPromptUpdateResult",
        ),
        RpcMethodDescriptor::typed(
            "session/activate_instruction",
            "Activate one immutable instruction revision at a safe materialized-session boundary",
            "ActivateInstructionParams",
            "InstructionActivationReceipt",
        ),
        RpcMethodDescriptor::typed(
            "session/instruction_activations",
            "Read authoritative durable instruction activation records",
            "ReadInstructionActivationsParams",
            "InstructionActivationReadPage",
        ),
        RpcMethodDescriptor::typed(
            "session/set_instruction",
            "Record one session-owned operator instruction, applied at the session's next fresh run start",
            "SetSessionInstructionParams",
            "SessionInstructionWriteResult",
        ),
        RpcMethodDescriptor::typed(
            "session/revoke_instruction",
            "Revoke one session-owned operator instruction at a higher revision",
            "RevokeSessionInstructionParams",
            "SessionInstructionWriteResult",
        ),
        RpcMethodDescriptor::typed(
            "session/instruction_status",
            "Read a session's committed operator-instruction state without materializing it",
            "SessionInstructionStatusParams",
            "SessionInstructionStatusResult",
        ),
        RpcMethodDescriptor::typed(
            "session/transcript_revision",
            "Read a retained immutable transcript revision body",
            "ReadSessionTranscriptRevisionParams",
            "WireSessionTranscriptRevision",
        ),
        RpcMethodDescriptor::typed(
            "session/transcript_revisions",
            "List retained transcript revision commits with the current head",
            "ListSessionTranscriptRevisionsParams",
            "WireSessionTranscriptRevisionList",
        ),
        RpcMethodDescriptor::typed(
            "session/restore_transcript_revision",
            "Commit a typed rewrite that restores a retained transcript revision",
            "RestoreSessionTranscriptRevisionParams",
            "SessionTranscriptRewriteResult",
        ),
        RpcMethodDescriptor::typed(
            "session/archive",
            "Remove session",
            "ArchiveSessionParams",
            "Value",
        ),
        RpcMethodDescriptor::typed(
            "turn/start",
            "Start a new turn on existing session",
            "StartTurnParams",
            "WireRunAnswer",
        )
        .with_request_lifecycle(RpcRequestLifecycleRule::LONG_RUNNING_PUBLISH_ON_SUCCESS),
        RpcMethodDescriptor::typed(
            "turn/interrupt",
            "Cancel in-flight turn",
            "InterruptParams",
            "InterruptResult",
        ),
        RpcMethodDescriptor::typed(
            "turn/stop_run",
            "Stop one exact run and terminalize every contributor bound to it",
            "StopRunParams",
            "StopRunResult",
        ),
        RpcMethodDescriptor::typed(
            "session/compact",
            "Ask a live session's next compaction check to compact, without a rebuild",
            "CompactSessionParams",
            "CompactSessionResult",
        ),
        RpcMethodDescriptor::result_only("config/get", "Read config", "ConfigEnvelope"),
        RpcMethodDescriptor::typed(
            "config/set",
            "Replace config",
            "ConfigSetParams",
            "ConfigWriteResult",
        ),
        RpcMethodDescriptor::typed(
            "config/patch",
            "Merge-patch config",
            "ConfigPatchParams",
            "ConfigWriteResult",
        ),
        RpcMethodDescriptor::result_only(
            "capabilities/get",
            "Get runtime capabilities",
            "CapabilitiesResponse",
        ),
        RpcMethodDescriptor::result_only(
            "runtime/host_info",
            "Get read-only runtime host information",
            "RuntimeHostInfo",
        ),
        RpcMethodDescriptor::result_only(
            "runtime/capabilities",
            "Get runtime host capability flags",
            "RuntimeHostCapabilities",
        ),
        RpcMethodDescriptor::result_only(
            "runtime/health",
            "Get runtime host health",
            "RuntimeHostHealth",
        ),
        RpcMethodDescriptor::typed(
            "approval/request",
            "Create an approval audit record; persistence depends on the host store",
            "ApprovalRequestParams",
            "ApprovalRecord",
        ),
        RpcMethodDescriptor::typed(
            "approval/list",
            "List approval audit records",
            "ApprovalListParams",
            "ApprovalListResult",
        ),
        RpcMethodDescriptor::typed(
            "approval/get",
            "Get one approval audit record",
            "ApprovalGetParams",
            "ApprovalRecord",
        ),
        RpcMethodDescriptor::typed(
            "approval/decide",
            "Record an approval audit decision",
            "ApprovalDecideParams",
            "ApprovalRecord",
        ),
        RpcMethodDescriptor::result_only(
            "models/catalog",
            "Get the effective model catalog (built-in plus config-backed entries)",
            "ModelsCatalogResponse",
        ),
        // Auth-profile management (Phase 4c — always available).
        RpcMethodDescriptor::typed(
            "auth/profile/list",
            "List configured auth profiles",
            "RealmIdParams",
            "WireAuthProfilesList",
        ),
        RpcMethodDescriptor::typed(
            "auth/profile/get",
            "Resolve one binding's auth profile with an optional profile override",
            "BindingIdParams",
            "WireAuthProfileDetail",
        ),
        RpcMethodDescriptor::typed(
            "auth/profile/create",
            "Store direct credentials for a configured auth binding",
            "CreateProfileParams",
            "WireAuthProfileCreated",
        ),
        RpcMethodDescriptor::typed(
            "auth/profile/delete",
            "Clear credentials for a configured auth binding",
            "BindingIdParams",
            "WireAuthProfileCleared",
        ),
        RpcMethodDescriptor::typed(
            "auth/login/start",
            "Begin an OAuth login for a provider binding, an MCP server or a connector slot; returns authorize_url, state, redirect_uri and the target echo (PKCE verifier stays server-side). Host-channel data: never pass it to an agent",
            "LoginStartParams",
            "WireLoginStart",
        ),
        RpcMethodDescriptor::typed(
            "auth/login/complete",
            "Finish an OAuth login by exchanging an authorization code",
            "LoginCompleteParams",
            "WireLoginReady",
        ),
        RpcMethodDescriptor::typed(
            "auth/login/cancel",
            "Retire a pending MCP or connector OAuth attempt by its state, or an MCP attempt by its attempt_ref",
            "LoginCancelParams",
            "WireLoginCancelled",
        ),
        RpcMethodDescriptor::typed(
            "auth/login/device_start",
            "Begin a device-code OAuth login; returns user-code + verification URL",
            "DeviceStartParams",
            "WireDeviceStart",
        ),
        RpcMethodDescriptor::typed(
            "auth/login/device_complete",
            "Single-poll completion for a device-code OAuth login; returns pending / slow_down / access_denied / expired / ready",
            "DeviceCompleteParams",
            "WireDeviceCompleteResult",
        ),
        RpcMethodDescriptor::typed(
            "auth/login/provision_api_key",
            "Console-OAuth → API key provisioning (Anthropic oauth_to_api_key): POST access_token to create_api_key endpoint, persist returned api_key",
            "ProvisionApiKeyParams",
            "WireProvisionApiKeyResult",
        ),
        RpcMethodDescriptor::typed(
            "auth/status/get",
            "Get binding-resolved auth status with an optional profile override, or the authorization status of an MCP server target or a connector slot",
            "AuthStatusParams",
            "WireAuthStatusResult",
        ),
        RpcMethodDescriptor::typed(
            "auth/logout",
            "Revoke + remove persisted credentials of a provider binding, or remove the stored credential of an MCP server target",
            "AuthLogoutParams",
            "WireAuthLogoutResult",
        ),
        RpcMethodDescriptor::result_only(
            "realm/list",
            "List realms with binding summaries",
            "WireRealmList",
        ),
        RpcMethodDescriptor::typed(
            "realm/get",
            "Get one realm's full connection set",
            "RealmIdParams",
            "WireRealmConnectionSet",
        ),
    ];

    if options.runtime_available {
        methods.push(
            RpcMethodDescriptor::typed(
                "help/ask",
                "Ask Meerkat usage help with the embedded platform skill",
                "HelpRequest",
                "HelpResponse",
            )
            .with_request_lifecycle(RpcRequestLifecycleRule::LONG_RUNNING_PUBLISH_ON_SUCCESS),
        );
    }

    // Scoped tool grants: served by the runtime's grant service, over grant
    // rows only (a method never loads, registers or wakes a session).
    if options.runtime_available {
        methods.extend([
            RpcMethodDescriptor::typed(
                "tool_grants/grant",
                "Grant a session's or a mob member identity's grant-gated tool name, built-in tool family or MCP server for a bounded window",
                "GrantToolParams",
                "GrantToolResult",
            ),
            RpcMethodDescriptor::typed(
                "tool_grants/request",
                "Ask for a grant of a session's or a mob member identity's grant-gated tool name, built-in tool family or MCP server, which a person approves through a durable decision",
                "RequestToolGrantParams",
                "RequestToolGrantResult",
            ),
            RpcMethodDescriptor::typed(
                "tool_grants/revoke",
                "Revoke a scoped tool grant; idempotent, the result says whether this revoke ended it",
                "RevokeToolGrantParams",
                "RevokeToolGrantResult",
            ),
            RpcMethodDescriptor::typed(
                "tool_grants/list",
                "List a session's or a mob member identity's scoped tool grants, each due grant settled as expired first",
                "ListToolGrantsParams",
                "ListToolGrantsResult",
            ),
            RpcMethodDescriptor::typed(
                "tool_grants/audit",
                "Read a page of the audit log of a session's or a mob member identity's scoped tool grants",
                "ToolGrantAuditParams",
                "ToolGrantAuditResult",
            ),
        ]);
    }

    // Durable decisions: served by the persistence's decision owner, one
    // row or one index page per call. A runtime without a decision store
    // (an ephemeral persistence) answers them capability unavailable.
    // `decision/decide` has no plain route: a host adapter decides through
    // its authenticated event.
    if options.runtime_available {
        methods.extend([
            RpcMethodDescriptor::typed(
                "decision/list",
                "List a page of durable decisions, filtered by kind, phase, approver id or requester",
                "DecisionListParams",
                "DecisionListResult",
            ),
            RpcMethodDescriptor::typed(
                "decision/get",
                "Get one durable decision, its expiry recorded when its deadline passed",
                "DecisionGetParams",
                "DecisionResult",
            ),
            RpcMethodDescriptor::typed(
                "decision/rendering",
                "Get a durable decision's rendering and its canonical parts for a part size",
                "DecisionRenderingParams",
                "DecisionRenderingResult",
            ),
            RpcMethodDescriptor::typed(
                "decision/present",
                "Record a host presenter's presentation of a durable decision's rendering",
                "DecisionPresentParams",
                "DecisionResult",
            ),
            RpcMethodDescriptor::typed(
                "decision/withdraw",
                "Withdraw an open durable decision as the host",
                "DecisionWithdrawParams",
                "DecisionResult",
            ),
        ]);
    }

    if options.blob_enabled {
        methods.extend([
            RpcMethodDescriptor::typed(
                "blob/get",
                "Fetch raw blob payload metadata and bytes by blob id",
                "BlobGetParams",
                "BlobPayload",
            ),
            RpcMethodDescriptor::typed(
                "artifact/list",
                "List stable artifact records",
                "ArtifactListParams",
                "ArtifactListResult",
            ),
            RpcMethodDescriptor::typed(
                "artifact/get",
                "Get one stable artifact record",
                "ArtifactIdParams",
                "ArtifactRecord",
            ),
            RpcMethodDescriptor::typed(
                "artifact/download",
                "Download blob-backed artifact payload bytes",
                "ArtifactDownloadParams",
                "ArtifactDownloadResult",
            ),
        ]);
    }

    if options.session_events_enabled {
        methods.extend([
            RpcMethodDescriptor::typed(
                "session/external_event",
                "Queue a runtime-backed external event",
                "SessionExternalEventParams",
                "RuntimeAcceptResult",
            ),
            RpcMethodDescriptor::typed(
                "session/peer_response_terminal",
                "Admit a correlated terminal peer response through the typed runtime ingress",
                "SessionPeerResponseTerminalParams",
                "RuntimeAcceptResult",
            ),
            RpcMethodDescriptor::typed(
                "session/inject_context",
                "Append one ordinary durable ordered System message at the admitted transcript boundary",
                "InjectSystemContextParams",
                "InjectSystemContextResult",
            ),
            RpcMethodDescriptor::typed(
                "session/input_status",
                "Read an input's stored runtime state (terminal outcome, run association) by input id or idempotency key",
                "SessionInputStateParams",
                "SessionInputStateResult",
            ),
            RpcMethodDescriptor::typed(
                "session/recall_input",
                "Withdraw one input only while it is still queued; a run that has taken it is never interrupted",
                "RecallInputParams",
                "RecallInputResult",
            ),
            RpcMethodDescriptor::typed(
                "events/latest_cursor",
                "Read the latest replay cursor for an event source",
                "EventsLatestCursorParams",
                "EventsLatestCursorResult",
            ),
            RpcMethodDescriptor::typed(
                "events/list_since",
                "List replayable events after a cursor",
                "EventsListSinceParams",
                "EventsListSinceResult",
            ),
            RpcMethodDescriptor::typed(
                "events/snapshot",
                "Read a point-in-time snapshot anchor for an event source",
                "EventsSnapshotParams",
                "EventsSnapshotResult",
            ),
        ]);
    }

    if options.session_streams_enabled {
        methods.extend([
            RpcMethodDescriptor::typed(
                "session/stream_open",
                "Open a session event stream",
                "SessionStreamOpenParams",
                "SessionStreamOpenResult",
            ),
            RpcMethodDescriptor::typed(
                "session/stream_close",
                "Close a session event stream",
                "SessionStreamCloseParams",
                "SessionStreamCloseResult",
            ),
        ]);
    }

    if options.schedule_enabled {
        methods.extend([
            RpcMethodDescriptor::typed(
                "schedule/create",
                "Create a schedule",
                "CreateScheduleRequest",
                "Schedule",
            ),
            RpcMethodDescriptor::typed(
                "schedule/get",
                "Get one schedule",
                "ScheduleIdParams",
                "Schedule",
            ),
            RpcMethodDescriptor::typed(
                "schedule/list",
                "List schedules",
                "ListSchedulesParams",
                "ScheduleListResult",
            ),
            RpcMethodDescriptor::typed(
                "schedule/update",
                "Update a schedule",
                "UpdateScheduleParams",
                "Schedule",
            ),
            RpcMethodDescriptor::typed(
                "schedule/pause",
                "Pause a schedule",
                "ScheduleIdParams",
                "Schedule",
            ),
            RpcMethodDescriptor::typed(
                "schedule/resume",
                "Resume a schedule",
                "ScheduleIdParams",
                "Schedule",
            ),
            RpcMethodDescriptor::typed(
                "schedule/delete",
                "Delete a schedule",
                "ScheduleIdParams",
                "Schedule",
            ),
            RpcMethodDescriptor::typed(
                "schedule/occurrences",
                "List schedule occurrences",
                "ScheduleOccurrencesParams",
                "ScheduleOccurrencesResult",
            ),
            RpcMethodDescriptor::result_only(
                "schedule/tools",
                "List schedule transport tools",
                "ScheduleToolsResult",
            ),
            RpcMethodDescriptor::typed(
                "schedule/call",
                "Call a schedule transport tool",
                "ScheduleToolCallParams",
                "Value",
            ),
        ]);
    }

    if options.workgraph_enabled {
        methods.extend([
            RpcMethodDescriptor::typed(
                "workgraph/get",
                "Get one WorkGraph item",
                "WorkGraphIdParams",
                "WorkItem",
            ),
            RpcMethodDescriptor::typed(
                "workgraph/list",
                "List WorkGraph items",
                "WorkItemFilter",
                "WorkItemsResult",
            ),
            RpcMethodDescriptor::typed(
                "workgraph/ready",
                "List ready WorkGraph items",
                "ReadyWorkFilter",
                "WorkItemsResult",
            ),
            RpcMethodDescriptor::typed(
                "workgraph/snapshot",
                "Read a WorkGraph snapshot",
                "WorkGraphSnapshotFilter",
                "WorkGraphSnapshot",
            ),
            RpcMethodDescriptor::typed(
                "workgraph/events",
                "List WorkGraph events",
                "WorkGraphEventFilter",
                "WorkEventsResult",
            ),
            RpcMethodDescriptor::typed(
                "workgraph/goal/status",
                "Read WorkGraph goal item and attention status",
                "GoalStatusRequest",
                "GoalStatusResult",
            ),
            RpcMethodDescriptor::typed(
                "workgraph/attention/list",
                "List WorkGraph attention bindings",
                "AttentionListRequest",
                "AttentionListResult",
            ),
        ]);
    }

    if options.skills_enabled {
        methods.extend([RpcMethodDescriptor::result_only(
            "skills/list",
            "List available skills",
            "SkillListResponse",
        )]);
    }

    if options.runtime_available && options.live_enabled {
        methods.extend([
            RpcMethodDescriptor::typed(
                "live/open",
                "Open a live channel for audio, text, and model-gated image input",
                "LiveOpenParams",
                "LiveOpenResult",
            ),
            RpcMethodDescriptor::typed(
                "live/status",
                "Get the status of a live channel",
                "LiveChannelParams",
                "LiveStatusResult",
            ),
            RpcMethodDescriptor::typed(
                "live/close",
                "Close a live channel",
                "LiveChannelParams",
                "LiveCloseResult",
            ),
            RpcMethodDescriptor::typed(
                "live/send_input",
                "Send an audio, text, or model-supported image chunk to a live channel",
                "LiveSendInputParams",
                "LiveSendInputResult",
            ),
            RpcMethodDescriptor::typed(
                "live/commit_input",
                "Commit any buffered input on a live channel",
                "LiveCommitInputParams",
                "LiveCommitInputResult",
            ),
            RpcMethodDescriptor::typed(
                "live/interrupt",
                "Interrupt the in-progress assistant turn on a live channel",
                "LiveChannelParams",
                "LiveInterruptResult",
            ),
            RpcMethodDescriptor::typed(
                "live/truncate",
                "Truncate the assistant output on a live channel at the client-tracked playback cursor",
                "LiveTruncateParams",
                "LiveTruncateResult",
            ),
            RpcMethodDescriptor::typed(
                "live/playback_complete",
                "Report that client playback completed for one assistant output",
                "LivePlaybackCompleteParams",
                "LivePlaybackCompleteResult",
            ),
            RpcMethodDescriptor::typed(
                "live/refresh",
                "Apply mutable session config (instructions/tools/audio) to an open live channel via a single session.update; does NOT replay history. Identity swaps (model/provider) require close + reopen.",
                "LiveChannelParams",
                "LiveRefreshResult",
            ),
        ]);
    }

    if options.runtime_available && options.live_enabled && options.live_webrtc_enabled {
        methods.extend([
            RpcMethodDescriptor::typed(
                "live/webrtc/answer",
                "Answer a browser WebRTC offer for an already-open live channel",
                "LiveWebrtcAnswerParams",
                "LiveWebrtcAnswerResult",
            ),
            RpcMethodDescriptor::typed(
                "live/media_health",
                "Report decoded-audio counters for the output a live/media_health_requested notification named",
                "LiveMediaHealthParams",
                "LiveMediaHealthResult",
            ),
        ]);
    }

    if options.mob_enabled {
        methods.extend([
            RpcMethodDescriptor::typed(
                "mob/create",
                "Create a mob from a definition",
                "MobCreateParams",
                "MobCreateResult",
            ),
            RpcMethodDescriptor::result_only(
                "mob/list",
                "List active mobs and the quarantined persisted mobs",
                "MobListResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/status",
                "Get mob lifecycle status",
                "MobIdParams",
                "MobStatusResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/lifecycle",
                "Apply a mob lifecycle action",
                "MobLifecycleParams",
                "MobLifecycleResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/spawn",
                "Spawn a new mob member",
                "MobSpawnParams",
                "MobSpawnResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/spawn_many",
                "Spawn multiple new mob members",
                "MobSpawnManyParams",
                "MobSpawnManyResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/ensure_member",
                "Declarative: spawn if absent, otherwise return the existing roster entry",
                "MobEnsureMemberParams",
                "MobEnsureMemberResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/reconcile",
                "Declarative: drive the roster toward a desired set of specs",
                "MobReconcileParams",
                "MobReconcileResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/list_members_matching",
                "List roster members that match a filter",
                "MobListMembersMatchingParams",
                "MobListMembersMatchingResult",
            ),
            // The result names the released type, as the last release's
            // catalog did, so the generated SDK contracts of this method
            // stay what they were. The answer carries one more member,
            // which `MobRetireMemberResult` types.
            RpcMethodDescriptor::typed(
                "mob/retire",
                "Retire a mob member. The typed result is the released `MobRetireResult` (`retired`); the answer also carries `reporting_members`, the members that reported their work to it, which `MobRetireMemberResult` types and the SDKs' `with_result` retire methods answer",
                "MobMemberParams",
                "MobRetireResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/respawn",
                "Respawn a mob member with topology restore",
                "MobRespawnParams",
                "MobRespawnResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/wire",
                "Wire a local mob member to a local or external peer",
                "MobWireParams",
                "MobWireResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/wire_members_batch",
                "Wire multiple local mob member edges",
                "MobWireMembersBatchParams",
                "MobWireMembersBatchResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/unwire",
                "Unwire a local mob member from a local or external peer",
                "MobUnwireParams",
                "MobUnwireResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/members",
                "List members in a mob roster",
                "MobIdParams",
                "MobMembersResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/member_tool_declaration",
                "Read the desired tool declaration and live convergence for one member",
                "MobMemberToolDeclarationParams",
                "MobMemberToolDeclarationResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/apply_member_tool_declaration",
                "Atomically update one member's desired tool declaration",
                "MobApplyMemberToolDeclarationParams",
                "MobApplyMemberToolDeclarationResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/adopt_member_identity_declaration",
                "Adopt an existing member into durable identity intent under an expected-absent precondition",
                "MobAdoptMemberIdentityDeclarationParams",
                "MobAdoptMemberIdentityDeclarationResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/resolve_identity_convergence_block",
                "Resume a blocked identity replacement under exact revision fences",
                "MobResolveIdentityConvergenceBlockParams",
                "MobResolveIdentityConvergenceBlockResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/events",
                "Read mob event history",
                "MobEventsParams",
                "MobEventsResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/member_send",
                "Deliver ordinary content to a specific mob member via the host control plane",
                "MobMemberSendParams",
                "MobMemberSendResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/ingress_interaction",
                "Ensure an ingress member, then deliver user input with a replay cursor receipt",
                "MobIngressInteractionParams",
                "MobIngressInteractionResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/append_system_context",
                "Append system context for a mob member",
                "MobAppendSystemContextParams",
                "MobAppendSystemContextResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/set_instruction",
                "Write one operator instruction for the members a target selects",
                "MobSetInstructionParams",
                "MobInstructionWriteResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/revoke_instruction",
                "Revoke one operator instruction of a mob at a higher revision",
                "MobRevokeInstructionParams",
                "MobInstructionWriteResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/instruction_status",
                "Read a mob's operator-instruction records and each member's delivery and slot state",
                "MobInstructionStatusParams",
                "MobInstructionStatusResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/flows",
                "List flows defined for a mob",
                "MobIdParams",
                "MobFlowsResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/flow_run",
                "Start a mob flow run",
                "MobFlowRunParams",
                "MobFlowRunResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/run",
                "Invoke a mob as a typed callable run",
                "MobRunParams",
                "MobFlowRunResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/flow_status",
                "Get status for a mob flow run",
                "MobFlowStatusParams",
                "MobFlowStatusResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/run_result",
                "Get the typed output envelope for a mob run",
                "MobRunResultParams",
                "MobRunResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/flow_cancel",
                "Cancel a mob flow run",
                "MobFlowCancelParams",
                "MobFlowCancelResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/spawn_helper",
                "Spawn a helper member and wait for completion",
                "MobSpawnHelperParams",
                "MobHelperResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/fork_helper",
                "Fork a helper member and wait for completion",
                "MobForkHelperParams",
                "MobHelperResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/fork_member",
                "Fork a member's session at a message boundary into a new member",
                "MobForkMemberParams",
                "MobForkMemberResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/force_cancel",
                "Force-cancel a mob member",
                "MobMemberParams",
                "MobForceCancelResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/turn_start",
                "Start a turn on a mob member by identity",
                "MobTurnStartParams",
                "WireRunResult",
            )
            .with_request_lifecycle(RpcRequestLifecycleRule::LONG_RUNNING_PUBLISH_ON_SUCCESS),
            RpcMethodDescriptor::typed(
                "mob/member_status",
                "Get live status for a mob member",
                "MobMemberParams",
                "MobMemberStatusResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/snapshot",
                "Point-in-time aggregate of mob status plus member list",
                "MobIdParams",
                "MobSnapshotResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/destroy",
                "Destroy a mob and surface the structured MobDestroyReport",
                "MobIdParams",
                "MobDestroyResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/rotate_supervisor",
                "Rotate the supervisor bridge for all members of a mob",
                "MobIdParams",
                "MobRotateSupervisorResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/restore_retry",
                "Re-attempt the restore of a quarantined persisted mob, for example after a repair",
                "MobIdParams",
                "MobRestoreRetryResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/claim_callback_route",
                "Bind a mob's member callback route to this connection with the mob's claim token",
                "MobClaimCallbackRouteParams",
                "MobClaimCallbackRouteResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/submit_work",
                "Submit a unit of work to a mob member through the work lane",
                "MobSubmitWorkParams",
                "MobSubmitWorkResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/conclude_objective",
                "Explicitly conclude a machine-owned kickoff objective",
                "MobConcludeObjectiveParams",
                "MobConcludeObjectiveResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/cancel_work",
                "Always refused: per-unit cancellation is unsupported and nothing is cancelled",
                "MobCancelWorkParams",
                "MobCancelWorkResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/cancel_all_work",
                "Cancel all in-flight work for a mob member",
                "MobCancelAllWorkParams",
                "MobCancelAllWorkResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/wait_kickoff",
                "Wait for kickoff completion for a member",
                "MobWaitParams",
                "MobWaitMembersResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/wait_ready",
                "Wait for mob startup readiness (members bound but kickoff not required)",
                "MobWaitParams",
                "MobWaitMembersResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/profile/create",
                "Create a realm-scoped mob profile",
                "MobProfileCreateParams",
                "MobProfileLookupResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/profile/get",
                "Read a realm-scoped mob profile",
                "MobProfileNameParams",
                "MobProfileLookupResult",
            ),
            RpcMethodDescriptor::result_only(
                "mob/profile/list",
                "List realm-scoped mob profiles",
                "MobProfileListResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/profile/update",
                "Update a realm-scoped mob profile",
                "MobProfileUpdateParams",
                "MobProfileLookupResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/profile/delete",
                "Delete a realm-scoped mob profile",
                "MobProfileDeleteParams",
                "MobProfileDeleteResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/stream_open",
                "Open a mob event stream",
                "MobStreamOpenParams",
                "MobStreamOpenResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/stream_close",
                "Close a mob event stream",
                "MobStreamCloseParams",
                "MobStreamCloseResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/grant_scopes",
                "Record (full-replace) a principal's control-scope grant",
                "MobGrantScopesParams",
                "MobGrantScopesResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/revoke_scopes",
                "Revoke control scopes from a principal's grant (omit scopes to revoke the entire grant)",
                "MobRevokeScopesParams",
                "MobRevokeScopesResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/grants",
                "List raw control-scope grant records (expired rows appear verbatim)",
                "MobIdParams",
                "MobGrantsResult",
            ),
            // Phase 7 (§17 SD-3, DEC-P7A-1): the multi-host console verbs.
            // All ride `mob_enabled` — multi-host is not a build feature;
            // runtime unavailability answers typed, never as a catalog hole.
            RpcMethodDescriptor::typed(
                "mob/member_history",
                "Read a mob member transcript page by identity (one shape local and remote)",
                "MobMemberHistoryParams",
                "MobMemberHistoryResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/hosts",
                "List tracked member hosts with bind phase and declared capabilities",
                "MobIdParams",
                "MobHostsResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/route_installs",
                "Outstanding cross-host route-install obligations",
                "MobIdParams",
                "MobRouteInstallsResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/bind_host",
                "Bind a member-host daemon to a mob from its binding descriptor",
                "MobBindHostParams",
                "MobBindHostResult",
            )
            .with_request_lifecycle(RpcRequestLifecycleRule::LONG_RUNNING_PUBLISH_ON_SUCCESS),
            RpcMethodDescriptor::typed(
                "mob/revoke_host",
                "Revoke a bound (or bind-requested) member host",
                "MobRevokeHostParams",
                "MobRevokeHostResult",
            )
            .with_request_lifecycle(RpcRequestLifecycleRule::LONG_RUNNING_PUBLISH_ON_SUCCESS),
            RpcMethodDescriptor::typed(
                "mob/hard_cancel_member",
                "Hard-cancel a mob member (immediate user-interrupt authority)",
                "MobHardCancelParams",
                "MobHardCancelResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/stop_member_run",
                "Stop one exact run of a mob member and terminalize its contributors",
                "MobStopMemberRunParams",
                "MobStopMemberRunResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/compact_member",
                "Ask a live mob member's next compaction check to compact, without a respawn",
                "MobCompactMemberParams",
                "MobCompactMemberResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/member_live_open",
                "Open a live realtime channel on a mob member by identity",
                "MobMemberLiveOpenParams",
                "LiveOpenResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/member_live_close",
                "Close one named live channel on a mob member",
                "MobMemberLiveChannelParams",
                "LiveCloseResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/member_live_status",
                "Read live channel status for a mob member (omit channel_id to discover)",
                "MobMemberLiveStatusParams",
                "LiveStatusResult",
            ),
            RpcMethodDescriptor::typed(
                "mob/member_live_control",
                "Drive one turn-level live control verb on a member channel",
                "MobMemberLiveControlParams",
                "BridgeLiveControlOutcome",
            ),
        ]);
    }

    if options.mcp_enabled {
        methods.extend([
            RpcMethodDescriptor::typed(
                "mcp/add",
                "Stage live MCP server add for a session",
                "McpAddParams",
                "McpLiveOpResponse",
            ),
            RpcMethodDescriptor::typed(
                "mcp/remove",
                "Stage live MCP server remove for a session",
                "McpRemoveParams",
                "McpLiveOpResponse",
            ),
            RpcMethodDescriptor::typed(
                "mcp/reload",
                "Optional skeleton for live MCP reload",
                "McpReloadParams",
                "McpLiveOpResponse",
            ),
        ]);
    }

    if options.comms_enabled {
        methods.extend([
            RpcMethodDescriptor::typed(
                "comms/send",
                "Send a comms command from a session",
                "CommsSendParams",
                "CommsSendResult",
            ),
            RpcMethodDescriptor::typed(
                "comms/peers",
                "List peers visible to a session",
                "CommsPeersParams",
                "CommsPeersResult",
            ),
        ]);
    }

    // The member inbox read is a mob method. It is appended after the last
    // method the catalog held at the last release (`comms/peers`).
    if options.mob_enabled {
        methods.push(RpcMethodDescriptor::typed(
            "mob/member_inbox",
            "Read what a mob member was sent: queued, waiting, running, handed off and ended, without content; each part is observed, not observed with its cause, or hidden",
            "MobMemberInboxParams",
            "MobMemberInboxResult",
        ));
    }

    // The no-action record read is a session method and needs no optional
    // surface. It is appended after the last method the catalog held at the
    // last release (`comms/peers`) and after the member inbox read, so no
    // released method moves.
    methods.push(RpcMethodDescriptor::typed(
        "session/no_action_record",
        "Read the session's no-action record: the id and the reason of a run that ended by declaring no action. `record` is null when nothing is on record; with `run_id`, only that run's record is answered.",
        "SessionNoActionRecordParams",
        "SessionNoActionRecordResult",
    ));

    // The other methods added since the last release follow, appended in the
    // order `released_methods_are_a_prefix_and_new_methods_are_appended_in_order`
    // pins. A new method goes after the last of them.
    if options.mob_enabled {
        methods.push(RpcMethodDescriptor::typed(
            "mob/standing",
            "Where a mob stands: busy, idle, finished, closed, stopped or unknown with its causes, or why it is not served; for a mob whose members own mobs on the same host the answer can be composed over those mobs and then carries `composed`; reads without loading a mob",
            "MobIdParams",
            "MobStandingResult",
        ));
    }
    if options.mob_enabled {
        methods.push(RpcMethodDescriptor::typed(
            "mob/member_job",
            "Read one durable job of a mob member by member (the job as jobs/get answers it, and why its cancel was requested)",
            "MobMemberJobParams",
            "MobMemberJobResult",
        ));
    }

    // The read of how waits stand is a WorkGraph method. It is appended
    // after the last method the catalog held before it (`mob/member_job`),
    // which itself stands after the methods of the last release.
    if options.workgraph_enabled {
        methods.push(RpcMethodDescriptor::typed(
            "workgraph/waits",
            "Read how WorkGraph waits and their wakes stand",
            "WorkWaitStatusRequest",
            "WorkWaitStatusPage",
        ));
    }

    // The host's release of a mob member is a mob method. It stands after
    // every method of the last release and after the methods added since
    // (`workgraph/waits` is the one before it), so no released method
    // moves.
    if options.mob_enabled {
        methods.push(RpcMethodDescriptor::typed(
            "mob/release_member",
            "Release an idle mob member's live session in this process; its next delivery wakes it on the same session. With `expected_session_id` the member is released only while it is on that session, and otherwise the call releases nobody and does nothing else (`release: stale`). The answer's `release` says what the call did to the member (`released`, `nothing_to_release`, `stale`); `reporting_members` names the members that reported their work to it; `mob_kept` is true when the release recorded that the member's mob stands although the session of the member that created it is archived, and `keep_not_recorded` says why when the call went on to the keep and did not record it",
            "MobReleaseMemberParams",
            "MobReleaseMemberResult",
        ));
    }

    // The work order reads and the register's readback are WorkGraph
    // methods. They follow the methods above, next to each other, and stay
    // behind the WorkGraph option.
    if options.workgraph_enabled {
        methods.extend([
            // Work orders: reads only, made for the party the host bound
            // on the server's WorkGraph service. An order input (offer,
            // accept, decline, withdraw, close) is not advertised here:
            // those go through the agent tools and a host's own
            // authenticated door.
            RpcMethodDescriptor::typed(
                "workgraph/orders/get",
                "Get one work order of the bound party",
                "WorkOrderIdParams",
                "WorkOrderRead",
            ),
            RpcMethodDescriptor::typed(
                "workgraph/orders/list",
                "List the bound party's work orders",
                "WorkOrderFilter",
                "WorkOrdersResult",
            ),
            // The responsibility register: history, made for the party the
            // host bound on the server's register service.
            RpcMethodDescriptor::typed(
                "workgraph/register/read",
                "Read one responsibility as the bound party",
                "WorkRegisterReadParams",
                "WorkRegisterReadback",
            ),
        ]);
    }
    // The guidance status read is a session method: every server has it,
    // with or without the mob surface and WorkGraph. It follows the methods
    // above.
    methods.push(RpcMethodDescriptor::typed(
        "session/guidance_status",
        "Read where a session stands with each guidance the product gives it, without materializing it",
        "SessionGuidanceStatusParams",
        "SessionGuidanceStatusResult",
    ));
    if options.workgraph_enabled {
        methods.push(RpcMethodDescriptor::typed(
            "workgraph/register/cite",
            "Recheck approved operator words against their source, work and topic",
            "WorkRegisterCiteParams",
            "WorkRegisterCitation",
        ));
        methods.push(RpcMethodDescriptor::typed(
            "workgraph/register/input",
            "Submit one keyed input as the participant the host authorized on this connection",
            "WorkRegisterInputParams",
            "WorkRegisterOutcome",
        ));
    }

    methods
}

pub fn rpc_method_names(options: RpcMethodCatalogOptions) -> Vec<String> {
    rpc_method_catalog(options)
        .into_iter()
        .map(|method| method.name.to_string())
        .collect()
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RpcNotificationDescriptor {
    pub name: &'static str,
    pub description: &'static str,
}

impl RpcNotificationDescriptor {
    const fn basic(name: &'static str, description: &'static str) -> Self {
        Self { name, description }
    }
}

pub fn rpc_notification_catalog(
    options: RpcMethodCatalogOptions,
) -> Vec<RpcNotificationDescriptor> {
    let mut notifications = vec![
        RpcNotificationDescriptor::basic(
            "initialized",
            "Client notification acknowledged silently (no response)",
        ),
        RpcNotificationDescriptor::basic(
            "cancel",
            "Cancel an in-flight JSON-RPC request by request id",
        ),
        RpcNotificationDescriptor::basic("session/event", "AgentEvent payload during turns"),
    ];

    if options.session_streams_enabled {
        notifications.extend([
            RpcNotificationDescriptor::basic(
                "session/stream_event",
                "Standalone session stream event notification",
            ),
            RpcNotificationDescriptor::basic(
                "session/stream_end",
                "Standalone session stream terminal notification",
            ),
        ]);
    }

    if options.mob_enabled {
        notifications.extend([
            RpcNotificationDescriptor::basic("mob/stream_event", "Mob stream event notification"),
            RpcNotificationDescriptor::basic("mob/stream_end", "Mob stream terminal notification"),
        ]);
    }

    if options.consent_enabled {
        notifications.push(RpcNotificationDescriptor::basic(
            crate::wire::CONSENT_NOTICE_NOTIFICATION,
            "One recorded R3 human consent transition (requested, approved, denied, used, withdrawn) of an approval this connection's approver decides",
        ));
    }

    if options.decision_notices_enabled {
        notifications.push(RpcNotificationDescriptor::basic(
            crate::wire::DECISION_NOTICE_NOTIFICATION,
            "One durable decision this stdio connection presented to its operator, with the whole rendering: when the decision opened while the connection was open, or before the decision/list answer that caused it",
        ));
    }

    if options.runtime_available && options.live_enabled && options.live_webrtc_enabled {
        notifications.extend([
            RpcNotificationDescriptor::basic(
                "live/assistant_output_available",
                "Opaque playback handle for one admitted assistant output (measured playback)",
            ),
            RpcNotificationDescriptor::basic(
                "live/media_health_requested",
                "Request for the client's decoded-audio counters for a channel's first assistant output",
            ),
            RpcNotificationDescriptor::basic(
                "live/assistant_playback_hint",
                "Barge-in playback hint: duck assistant audio while it overlaps the user's speech, then restore",
            ),
        ]);
    }

    notifications
}

pub fn rpc_notification_names(options: RpcMethodCatalogOptions) -> Vec<String> {
    rpc_notification_catalog(options)
        .into_iter()
        .map(|notification| notification.name.to_string())
        .collect()
}

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;
    use crate::{RequestLifecycle, rpc_request_lifecycle};

    #[test]
    fn documented_surface_keeps_live_runtime_and_mob_methods() {
        let methods = rpc_method_names(RpcMethodCatalogOptions::documented_surface());
        assert!(methods.iter().any(|m| m == "help/ask"));
        assert!(methods.iter().any(|m| m == "session/inject_context"));
        assert!(methods.iter().any(|m| m == "runtime/host_info"));
        assert!(methods.iter().any(|m| m == "runtime/capabilities"));
        assert!(methods.iter().any(|m| m == "runtime/health"));
        assert!(methods.iter().any(|m| m == "jobs/progress"));
        assert!(methods.iter().any(|m| m == "jobs/result"));
        assert!(methods.iter().any(|m| m == "jobs/artifacts"));
        assert!(methods.iter().any(|m| m == "jobs/retry"));
        assert!(methods.iter().any(|m| m == "jobs/health"));
        assert!(methods.iter().any(|m| m == "monitors/start"));
        assert!(methods.iter().any(|m| m == "events/latest_cursor"));
        assert!(methods.iter().any(|m| m == "events/list_since"));
        assert!(methods.iter().any(|m| m == "events/snapshot"));
        assert!(methods.iter().any(|m| m == "approval/request"));
        assert!(methods.iter().any(|m| m == "approval/list"));
        assert!(methods.iter().any(|m| m == "approval/get"));
        assert!(methods.iter().any(|m| m == "approval/decide"));
        assert!(
            methods
                .iter()
                .any(|m| m == "session/peer_response_terminal")
        );
        assert!(methods.iter().any(|m| m == "mob/events"));
        assert!(methods.iter().any(|m| m == "mob/member_send"));
        assert!(methods.iter().any(|m| m == "mob/wait_kickoff"));
        assert!(methods.iter().any(|m| m == "mob/profile/create"));
        assert!(methods.iter().any(|m| m == "schedule/list"));
        assert!(methods.iter().any(|m| m == "schedule/occurrences"));
        assert!(methods.iter().any(|m| m == "schedule/call"));
    }

    #[test]
    fn documented_surface_keeps_live_stream_notifications() {
        let notifications = rpc_notification_names(RpcMethodCatalogOptions::documented_surface());
        assert!(notifications.iter().any(|n| n == "cancel"));
        assert!(notifications.iter().any(|n| n == "session/stream_event"));
        assert!(notifications.iter().any(|n| n == "session/stream_end"));
        assert!(notifications.iter().any(|n| n == "mob/stream_event"));
        assert!(notifications.iter().any(|n| n == "mob/stream_end"));
    }

    /// The decision notice is documented, and a surface whose connections
    /// have no operator does not advertise it.
    #[test]
    fn the_decision_notice_is_documented_and_follows_its_option() {
        let notice = crate::wire::DECISION_NOTICE_NOTIFICATION;
        let documented = rpc_notification_names(RpcMethodCatalogOptions::documented_surface());
        assert!(documented.iter().any(|n| n == notice), "{documented:?}");
        let without_operator = rpc_notification_names(RpcMethodCatalogOptions {
            decision_notices_enabled: false,
            ..RpcMethodCatalogOptions::documented_surface()
        });
        assert!(
            !without_operator.iter().any(|n| n == notice),
            "{without_operator:?}"
        );
    }

    #[test]
    fn rpc_catalog_owns_request_lifecycle_rules() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        let descriptor = |name: &str| {
            methods
                .iter()
                .find(|method| method.name == name)
                .unwrap_or_else(|| panic!("missing descriptor for {name}"))
        };

        assert_eq!(
            descriptor("help/ask").request_lifecycle.resolve(None),
            RequestLifecycle::LongRunningPublishOnSuccess
        );
        assert_eq!(
            descriptor("turn/start").request_lifecycle.resolve(None),
            RequestLifecycle::LongRunningPublishOnSuccess
        );
        assert_eq!(
            descriptor("mob/turn_start").request_lifecycle.resolve(None),
            RequestLifecycle::LongRunningPublishOnSuccess
        );
        // DEC-P7A-3: host bind/revoke are remote ceremony over the bridge;
        // the live family (and every other phase-7 verb) is an internally
        // deadline-bounded point call (DEC-P7A-4).
        assert_eq!(
            descriptor("mob/bind_host").request_lifecycle.resolve(None),
            RequestLifecycle::LongRunningPublishOnSuccess
        );
        assert_eq!(
            descriptor("mob/revoke_host")
                .request_lifecycle
                .resolve(None),
            RequestLifecycle::LongRunningPublishOnSuccess
        );
        assert_eq!(
            descriptor("mob/member_live_open")
                .request_lifecycle
                .resolve(None),
            RequestLifecycle::InlineObservation
        );
        assert_eq!(
            descriptor("session/create")
                .request_lifecycle
                .resolve(Some(r#"{"initial_turn":"deferred"}"#)),
            RequestLifecycle::InlineObservation
        );
        assert_eq!(
            rpc_request_lifecycle(
                "session/create",
                Some(r#"{"initial_turn":"run_immediately"}"#),
            ),
            RequestLifecycle::LongRunningPublishOnSuccess
        );
        assert_eq!(
            rpc_request_lifecycle("session/list", None),
            RequestLifecycle::InlineObservation
        );
    }

    #[test]
    fn documented_surface_excludes_retired_auth_probe() {
        let methods = rpc_method_names(RpcMethodCatalogOptions::documented_surface());
        assert!(
            !methods.iter().any(|m| m == "auth/profile/test"),
            "retired auth/profile/test must not be advertised by public catalogs"
        );
    }

    #[test]
    fn documented_surface_excludes_runtime_session_control_nouns_and_keeps_canonical_ingress() {
        let methods = rpc_method_names(RpcMethodCatalogOptions::documented_surface());
        for supported in [
            "session/external_event",
            "session/peer_response_terminal",
            "session/inject_context",
        ] {
            assert!(
                methods.iter().any(|m| m == supported),
                "canonical runtime-backed session control noun must remain advertised: {supported}"
            );
        }
        for retired in [
            "runtime/session_status",
            "runtime/session_submit",
            "runtime/session_retire",
            "runtime/session_reset",
            "runtime/session_submission",
            "runtime/session_submissions",
        ] {
            assert!(
                !methods.iter().any(|m| m == retired),
                "runtime/session control noun must not be advertised by public catalogs: {retired}"
            );
        }
    }

    #[test]
    fn workgraph_rpc_surface_exposes_observability_and_narrow_goal_control() {
        let methods = rpc_method_names(RpcMethodCatalogOptions::documented_surface());
        for supported in [
            "workgraph/get",
            "workgraph/list",
            "workgraph/ready",
            "workgraph/snapshot",
            "workgraph/events",
            "workgraph/goal/status",
            "workgraph/attention/list",
            "workgraph/waits",
            "workgraph/orders/get",
            "workgraph/orders/list",
            "workgraph/register/read",
            "workgraph/register/cite",
            "workgraph/register/input",
        ] {
            assert!(
                methods.iter().any(|m| m == supported),
                "WorkGraph RPC method must be advertised: {supported}"
            );
        }
        for retired in [
            "workgraph/create",
            "workgraph/claim",
            "workgraph/release",
            "workgraph/update",
            "workgraph/close",
            "workgraph/link",
            "workgraph/add_evidence",
            "workgraph/goal/create",
            "workgraph/goal/confirm",
            "workgraph/goal/request_close",
            "workgraph/attention/pause",
            "workgraph/attention/resume",
            "workgraph/attention/continue",
            "workgraph/orders/offer",
            "workgraph/orders/accept",
            "workgraph/orders/decline",
            "workgraph/orders/withdraw",
            "workgraph/orders/close",
            "workgraph/register/open",
            "workgraph/register/delegate",
            "workgraph/register/name",
            "workgraph/register/bind_decider",
            "workgraph/register/propose",
            "workgraph/register/answer",
            "workgraph/register/rule",
            "workgraph/register/take_over",
            "workgraph/register/succession",
            "workgraph/register/list",
        ] {
            assert!(
                !methods.iter().any(|m| m == retired),
                "mutating WorkGraph RPC method must not be advertised: {retired}"
            );
        }
        // An order input is not served on the public RPC: whatever its
        // name, no order method beside the two reads is advertised.
        let order_methods = methods
            .iter()
            .filter(|method| method.starts_with("workgraph/orders/"))
            .map(String::as_str)
            .collect::<Vec<_>>();
        assert_eq!(
            order_methods,
            ["workgraph/orders/get", "workgraph/orders/list"],
            "the public RPC advertises the work order reads and nothing else of orders"
        );
        // A single keyed input. No host grant or succession management.
        let register_methods = methods
            .iter()
            .filter(|method| method.starts_with("workgraph/register/"))
            .map(String::as_str)
            .collect::<Vec<_>>();
        assert_eq!(
            register_methods,
            [
                "workgraph/register/read",
                "workgraph/register/cite",
                "workgraph/register/input"
            ],
            "two register reads and one participant input"
        );
    }

    /// Register methods name their contracts and require WorkGraph.
    #[test]
    fn the_register_methods_are_typed_and_follow_the_workgraph_switch() {
        let catalog = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        for (name, params, result) in [
            (
                "workgraph/register/read",
                "WorkRegisterReadParams",
                "WorkRegisterReadback",
            ),
            (
                "workgraph/register/cite",
                "WorkRegisterCiteParams",
                "WorkRegisterCitation",
            ),
            (
                "workgraph/register/input",
                "WorkRegisterInputParams",
                "WorkRegisterOutcome",
            ),
        ] {
            let Some(method) = catalog.iter().find(|method| method.name == name) else {
                panic!("{name} must be advertised");
            };
            assert_eq!(
                (method.params_type, method.result_type),
                (Some(params), Some(result))
            );
        }

        let without = rpc_method_names(RpcMethodCatalogOptions {
            workgraph_enabled: false,
            ..RpcMethodCatalogOptions::documented_surface()
        });
        assert!(
            !without
                .iter()
                .any(|method| method.starts_with("workgraph/register/")),
            "a build without WorkGraph advertises no register read"
        );
    }

    /// The two work order reads name their wire contracts, and are off with
    /// the rest of WorkGraph on a build without it.
    #[test]
    fn work_order_reads_are_typed_and_follow_the_workgraph_switch() {
        let catalog = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        let contract = |name: &str| {
            let Some(method) = catalog.iter().find(|method| method.name == name) else {
                panic!("{name} must be advertised");
            };
            (method.params_type, method.result_type)
        };
        assert_eq!(
            contract("workgraph/orders/get"),
            (Some("WorkOrderIdParams"), Some("WorkOrderRead"))
        );
        assert_eq!(
            contract("workgraph/orders/list"),
            (Some("WorkOrderFilter"), Some("WorkOrdersResult"))
        );

        let without = rpc_method_names(RpcMethodCatalogOptions {
            workgraph_enabled: false,
            ..RpcMethodCatalogOptions::documented_surface()
        });
        assert!(
            !without
                .iter()
                .any(|method| method.starts_with("workgraph/")),
            "a build without WorkGraph advertises no order read"
        );
    }

    /// The read of how waits stand: one WorkGraph method with its typed
    /// request and result, answered inline, appended after the methods of
    /// the released catalog (the last is `comms/peers`) and after the method
    /// the catalog held before it (`mob/member_job`), and absent without
    /// the WorkGraph surface. It does not have to be the last: another
    /// appended method may follow.
    #[test]
    fn waits_method_follows_the_released_methods_and_the_workgraph_surface() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        let descriptors: Vec<_> = methods
            .iter()
            .filter(|method| method.name == "workgraph/waits")
            .collect();
        assert_eq!(
            descriptors.len(),
            1,
            "missing or duplicated descriptor for workgraph/waits"
        );
        assert_eq!(descriptors[0].params_type, Some("WorkWaitStatusRequest"));
        assert_eq!(descriptors[0].result_type, Some("WorkWaitStatusPage"));
        assert_eq!(
            descriptors[0].request_lifecycle.resolve(None),
            RequestLifecycle::InlineObservation,
            "workgraph/waits answers inline"
        );
        let position = |name: &str| {
            methods
                .iter()
                .position(|method| method.name == name)
                .unwrap_or_else(|| panic!("{name} is in the catalog"))
        };
        assert!(
            position("workgraph/waits") > position("comms/peers"),
            "the read of waits is appended after the released methods"
        );
        assert!(
            position("workgraph/waits") > position("mob/member_job"),
            "the read of waits is appended after the method the catalog held before it"
        );
        let without_workgraph = rpc_method_names(RpcMethodCatalogOptions {
            workgraph_enabled: false,
            ..RpcMethodCatalogOptions::documented_surface()
        });
        assert!(
            !without_workgraph
                .iter()
                .any(|name| name == "workgraph/waits"),
            "the read of waits needs the WorkGraph surface"
        );
    }

    /// Catalog totality (Generated-Artifact Theater closure): every public
    /// RPC method advertises a typed result contract. The schema-less
    /// `basic` constructor was deleted — a new method cannot be added
    /// without declaring its wire contract, so this test locks the
    /// invariant against a constructor being reintroduced.
    #[test]
    fn every_method_advertises_a_typed_result_contract() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        let schema_light: Vec<&str> = methods
            .iter()
            .filter(|method| method.result_type.is_none())
            .map(|method| method.name)
            .collect();
        assert!(
            schema_light.is_empty(),
            "RPC methods without a typed result contract: {schema_light:?}"
        );
    }

    /// The operator-instruction verbs: three mob verbs on the mob surface and
    /// three session verbs, each with its typed request and result contract.
    #[test]
    fn operator_instruction_methods_advertise_typed_contracts() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        for (name, params_type, result_type) in [
            (
                "mob/set_instruction",
                "MobSetInstructionParams",
                "MobInstructionWriteResult",
            ),
            (
                "mob/revoke_instruction",
                "MobRevokeInstructionParams",
                "MobInstructionWriteResult",
            ),
            (
                "mob/instruction_status",
                "MobInstructionStatusParams",
                "MobInstructionStatusResult",
            ),
            (
                "session/set_instruction",
                "SetSessionInstructionParams",
                "SessionInstructionWriteResult",
            ),
            (
                "session/revoke_instruction",
                "RevokeSessionInstructionParams",
                "SessionInstructionWriteResult",
            ),
            (
                "session/instruction_status",
                "SessionInstructionStatusParams",
                "SessionInstructionStatusResult",
            ),
        ] {
            let descriptors: Vec<_> = methods
                .iter()
                .filter(|method| method.name == name)
                .collect();
            assert_eq!(
                descriptors.len(),
                1,
                "missing or duplicated descriptor for {name}"
            );
            assert_eq!(
                descriptors[0].params_type,
                Some(params_type),
                "{name} params"
            );
            assert_eq!(
                descriptors[0].result_type,
                Some(result_type),
                "{name} result"
            );
            assert_eq!(
                descriptors[0].request_lifecycle.resolve(None),
                RequestLifecycle::InlineObservation,
                "{name} answers inline"
            );
        }
        let without_mob = rpc_method_names(RpcMethodCatalogOptions {
            mob_enabled: false,
            ..RpcMethodCatalogOptions::documented_surface()
        });
        for name in [
            "mob/set_instruction",
            "mob/revoke_instruction",
            "mob/instruction_status",
        ] {
            assert!(
                !without_mob.iter().any(|method| method == name),
                "{name} rides the mob surface"
            );
        }
        assert!(
            without_mob
                .iter()
                .any(|name| name == "session/set_instruction"),
            "the session instruction verbs do not need the mob surface"
        );
    }

    /// The no-action record read: one session method with its typed request
    /// and result contract, answered inline and present without the mob
    /// surface.
    #[test]
    fn no_action_record_method_advertises_typed_contracts() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        let descriptors: Vec<_> = methods
            .iter()
            .filter(|method| method.name == "session/no_action_record")
            .collect();
        assert_eq!(
            descriptors.len(),
            1,
            "missing or duplicated descriptor for session/no_action_record"
        );
        assert_eq!(
            descriptors[0].params_type,
            Some("SessionNoActionRecordParams")
        );
        assert_eq!(
            descriptors[0].result_type,
            Some("SessionNoActionRecordResult")
        );
        assert_eq!(
            descriptors[0].request_lifecycle.resolve(None),
            RequestLifecycle::InlineObservation,
            "session/no_action_record answers inline"
        );
        let without_mob = rpc_method_names(RpcMethodCatalogOptions {
            mob_enabled: false,
            ..RpcMethodCatalogOptions::documented_surface()
        });
        assert!(
            without_mob
                .iter()
                .any(|name| name == "session/no_action_record"),
            "the no-action record read does not need the mob surface"
        );
    }

    /// The no-action record read is appended after the last method of the
    /// released catalog (`comms/peers`) and after the member inbox read,
    /// with and without the mob surface. It does not have to be the last:
    /// another appended method may follow.
    #[test]
    fn no_action_record_method_follows_the_released_methods_and_the_member_inbox_read() {
        let methods = rpc_method_names(RpcMethodCatalogOptions::documented_surface());
        let position = |name: &str| {
            methods
                .iter()
                .position(|method| method == name)
                .unwrap_or_else(|| panic!("{name} is in the catalog"))
        };
        assert!(
            position("session/no_action_record") > position("comms/peers"),
            "the no-action record read is appended after the released methods"
        );
        assert!(
            position("session/no_action_record") > position("mob/member_inbox"),
            "the no-action record read follows the member inbox read"
        );
        let without_mob = rpc_method_names(RpcMethodCatalogOptions {
            mob_enabled: false,
            ..RpcMethodCatalogOptions::documented_surface()
        });
        let position_without_mob = |name: &str| {
            without_mob
                .iter()
                .position(|method| method == name)
                .unwrap_or_else(|| panic!("{name} is in the catalog without the mob surface"))
        };
        assert!(
            position_without_mob("session/no_action_record") > position_without_mob("comms/peers"),
            "without the mob surface the read still follows the released methods"
        );
    }

    #[test]
    fn the_guidance_status_read_advertises_its_typed_contract() {
        for options in [
            RpcMethodCatalogOptions::documented_surface(),
            RpcMethodCatalogOptions {
                mob_enabled: false,
                ..RpcMethodCatalogOptions::documented_surface()
            },
        ] {
            let methods = rpc_method_catalog(options);
            let descriptors: Vec<_> = methods
                .iter()
                .filter(|method| method.name == "session/guidance_status")
                .collect();
            assert_eq!(descriptors.len(), 1, "one descriptor, with or without mobs");
            assert_eq!(
                descriptors[0].params_type,
                Some("SessionGuidanceStatusParams")
            );
            assert_eq!(
                descriptors[0].result_type,
                Some("SessionGuidanceStatusResult")
            );
            assert_eq!(
                descriptors[0].request_lifecycle.resolve(None),
                RequestLifecycle::InlineObservation,
                "the read answers inline"
            );
        }
    }

    #[test]
    fn external_event_catalog_owns_the_complete_request_payload() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        assert!(
            methods.iter().any(|method| {
                method.name == "session/external_event"
                    && method.params_type == Some("SessionExternalEventParams")
            }),
            "session/external_event must advertise the complete params contract"
        );
    }

    #[test]
    fn config_capability_and_skills_methods_advertise_typed_contracts() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        for (name, expected_params, expected_result) in [
            ("initialize", None, Some("ServerCapabilities")),
            ("config/get", None, Some("ConfigEnvelope")),
            (
                "config/set",
                Some("ConfigSetParams"),
                Some("ConfigWriteResult"),
            ),
            (
                "config/patch",
                Some("ConfigPatchParams"),
                Some("ConfigWriteResult"),
            ),
            ("capabilities/get", None, Some("CapabilitiesResponse")),
            ("skills/list", None, Some("SkillListResponse")),
        ] {
            let descriptor = methods
                .iter()
                .find(|method| method.name == name)
                .unwrap_or_else(|| panic!("missing descriptor for {name}"));
            assert_eq!(descriptor.params_type, expected_params, "{name} params");
            assert_eq!(descriptor.result_type, expected_result, "{name} result");
        }
    }

    #[test]
    fn basic_turn_and_session_methods_advertise_required_params() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        for name in [
            "session/create",
            "session/read",
            "session/history",
            "session/archive",
            "turn/start",
            "turn/interrupt",
            "turn/stop_run",
            "session/compact",
        ] {
            let descriptors: Vec<_> = methods
                .iter()
                .filter(|method| method.name == name)
                .collect();
            assert_eq!(
                descriptors.len(),
                1,
                "missing or duplicated descriptor for {name}"
            );
            for descriptor in descriptors {
                assert!(
                    descriptor.params_type.is_some(),
                    "{name} must advertise its required params type"
                );
            }
        }
    }

    #[test]
    fn auth_response_methods_advertise_concrete_result_types() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        for (name, expected_result_type) in [
            ("auth/profile/list", "WireAuthProfilesList"),
            ("auth/profile/get", "WireAuthProfileDetail"),
            ("auth/profile/create", "WireAuthProfileCreated"),
            ("auth/profile/delete", "WireAuthProfileCleared"),
            ("auth/login/start", "WireLoginStart"),
            ("auth/login/complete", "WireLoginReady"),
            ("auth/login/cancel", "WireLoginCancelled"),
            ("auth/login/device_start", "WireDeviceStart"),
            ("auth/status/get", "WireAuthStatusResult"),
            ("auth/logout", "WireAuthLogoutResult"),
            ("realm/list", "WireRealmList"),
            ("realm/get", "WireRealmConnectionSet"),
        ] {
            let descriptor = methods
                .iter()
                .find(|method| method.name == name)
                .unwrap_or_else(|| panic!("missing descriptor for {name}"));
            assert_eq!(
                descriptor.result_type,
                Some(expected_result_type),
                "{name} must advertise its concrete result type"
            );
        }
    }

    #[test]
    fn auth_methods_advertise_concrete_request_and_response_contracts() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        for (name, expected_params_type, expected_result_type) in [
            (
                "auth/profile/list",
                Some("RealmIdParams"),
                Some("WireAuthProfilesList"),
            ),
            (
                "auth/profile/get",
                Some("BindingIdParams"),
                Some("WireAuthProfileDetail"),
            ),
            (
                "auth/profile/create",
                Some("CreateProfileParams"),
                Some("WireAuthProfileCreated"),
            ),
            (
                "auth/profile/delete",
                Some("BindingIdParams"),
                Some("WireAuthProfileCleared"),
            ),
            (
                "auth/login/start",
                Some("LoginStartParams"),
                Some("WireLoginStart"),
            ),
            (
                "auth/login/complete",
                Some("LoginCompleteParams"),
                Some("WireLoginReady"),
            ),
            (
                "auth/login/cancel",
                Some("LoginCancelParams"),
                Some("WireLoginCancelled"),
            ),
            (
                "auth/login/device_start",
                Some("DeviceStartParams"),
                Some("WireDeviceStart"),
            ),
            (
                "auth/login/device_complete",
                Some("DeviceCompleteParams"),
                Some("WireDeviceCompleteResult"),
            ),
            (
                "auth/login/provision_api_key",
                Some("ProvisionApiKeyParams"),
                Some("WireProvisionApiKeyResult"),
            ),
            (
                "auth/status/get",
                Some("AuthStatusParams"),
                Some("WireAuthStatusResult"),
            ),
            (
                "auth/logout",
                Some("AuthLogoutParams"),
                Some("WireAuthLogoutResult"),
            ),
            ("realm/list", None, Some("WireRealmList")),
            (
                "realm/get",
                Some("RealmIdParams"),
                Some("WireRealmConnectionSet"),
            ),
        ] {
            let descriptor = methods
                .iter()
                .find(|method| method.name == name)
                .unwrap_or_else(|| panic!("missing descriptor for {name}"));
            assert_eq!(
                descriptor.params_type, expected_params_type,
                "{name} must advertise its concrete params type"
            );
            assert_eq!(
                descriptor.result_type, expected_result_type,
                "{name} must advertise its concrete result type"
            );
        }
    }

    #[test]
    fn tool_grant_methods_advertise_concrete_contracts() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        for (name, expected_params_type, expected_result_type) in [
            ("tool_grants/grant", "GrantToolParams", "GrantToolResult"),
            (
                "tool_grants/request",
                "RequestToolGrantParams",
                "RequestToolGrantResult",
            ),
            (
                "tool_grants/revoke",
                "RevokeToolGrantParams",
                "RevokeToolGrantResult",
            ),
            (
                "tool_grants/list",
                "ListToolGrantsParams",
                "ListToolGrantsResult",
            ),
            (
                "tool_grants/audit",
                "ToolGrantAuditParams",
                "ToolGrantAuditResult",
            ),
        ] {
            let descriptor = methods
                .iter()
                .find(|method| method.name == name)
                .unwrap_or_else(|| panic!("missing descriptor for {name}"));
            assert_eq!(
                descriptor.params_type,
                Some(expected_params_type),
                "{name} must advertise its concrete params type"
            );
            assert_eq!(
                descriptor.result_type,
                Some(expected_result_type),
                "{name} must advertise its concrete result type"
            );
            assert_eq!(
                descriptor.request_lifecycle.resolve(None),
                RequestLifecycle::InlineObservation,
                "{name} is an inline call"
            );
        }

        // The grant service is the runtime's: a surface without a runtime
        // advertises none of them.
        let without_runtime = rpc_method_names(RpcMethodCatalogOptions {
            runtime_available: false,
            ..RpcMethodCatalogOptions::documented_surface()
        });
        assert!(
            !without_runtime
                .iter()
                .any(|method| method.starts_with("tool_grants/")),
            "{without_runtime:?}"
        );
    }

    #[test]
    fn decision_methods_advertise_concrete_contracts() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        for (name, expected_params_type, expected_result_type) in [
            ("decision/list", "DecisionListParams", "DecisionListResult"),
            ("decision/get", "DecisionGetParams", "DecisionResult"),
            (
                "decision/rendering",
                "DecisionRenderingParams",
                "DecisionRenderingResult",
            ),
            (
                "decision/present",
                "DecisionPresentParams",
                "DecisionResult",
            ),
            (
                "decision/withdraw",
                "DecisionWithdrawParams",
                "DecisionResult",
            ),
        ] {
            let descriptor = methods
                .iter()
                .find(|method| method.name == name)
                .unwrap_or_else(|| panic!("missing descriptor for {name}"));
            assert_eq!(
                descriptor.params_type,
                Some(expected_params_type),
                "{name} must advertise its concrete params type"
            );
            assert_eq!(
                descriptor.result_type,
                Some(expected_result_type),
                "{name} must advertise its concrete result type"
            );
            assert_eq!(
                descriptor.request_lifecycle.resolve(None),
                RequestLifecycle::InlineObservation,
                "{name} is an inline call"
            );
        }

        // A host adapter decides through its authenticated event only: the
        // plain catalog never lists decide.
        assert!(
            !methods
                .iter()
                .any(|method| method.name == "decision/decide"),
            "decision/decide has no plain route"
        );

        // The decision owner is the runtime's: a surface without a runtime
        // advertises none of the methods.
        let without_runtime = rpc_method_names(RpcMethodCatalogOptions {
            runtime_available: false,
            ..RpcMethodCatalogOptions::documented_surface()
        });
        assert!(
            !without_runtime
                .iter()
                .any(|method| method.starts_with("decision/")),
            "{without_runtime:?}"
        );
    }

    #[test]
    fn comms_and_session_stream_methods_advertise_concrete_contracts() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        for (name, expected_params_type, expected_result_type) in [
            (
                "session/stream_open",
                "SessionStreamOpenParams",
                "SessionStreamOpenResult",
            ),
            (
                "session/stream_close",
                "SessionStreamCloseParams",
                "SessionStreamCloseResult",
            ),
            ("comms/send", "CommsSendParams", "CommsSendResult"),
            ("comms/peers", "CommsPeersParams", "CommsPeersResult"),
        ] {
            let descriptor = methods
                .iter()
                .find(|method| method.name == name)
                .unwrap_or_else(|| panic!("missing descriptor for {name}"));
            assert_eq!(
                descriptor.params_type,
                Some(expected_params_type),
                "{name} must advertise its concrete params type"
            );
            assert_eq!(
                descriptor.result_type,
                Some(expected_result_type),
                "{name} must advertise its concrete result type"
            );
        }
    }

    #[test]
    fn mob_methods_advertise_only_real_exported_contracts() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        for (name, expected_params_type, expected_result_type) in [
            (
                "mob/create",
                Some("MobCreateParams"),
                Some("MobCreateResult"),
            ),
            ("mob/list", None, Some("MobListResult")),
            ("mob/status", Some("MobIdParams"), Some("MobStatusResult")),
            (
                "mob/lifecycle",
                Some("MobLifecycleParams"),
                Some("MobLifecycleResult"),
            ),
            ("mob/spawn", Some("MobSpawnParams"), Some("MobSpawnResult")),
            (
                "mob/spawn_many",
                Some("MobSpawnManyParams"),
                Some("MobSpawnManyResult"),
            ),
            (
                "mob/ensure_member",
                Some("MobEnsureMemberParams"),
                Some("MobEnsureMemberResult"),
            ),
            (
                "mob/reconcile",
                Some("MobReconcileParams"),
                Some("MobReconcileResult"),
            ),
            (
                "mob/list_members_matching",
                Some("MobListMembersMatchingParams"),
                Some("MobListMembersMatchingResult"),
            ),
            (
                "mob/retire",
                Some("MobMemberParams"),
                Some("MobRetireResult"),
            ),
            (
                "mob/release_member",
                Some("MobReleaseMemberParams"),
                Some("MobReleaseMemberResult"),
            ),
            (
                "mob/respawn",
                Some("MobRespawnParams"),
                Some("MobRespawnResult"),
            ),
            ("mob/wire", Some("MobWireParams"), Some("MobWireResult")),
            (
                "mob/wire_members_batch",
                Some("MobWireMembersBatchParams"),
                Some("MobWireMembersBatchResult"),
            ),
            (
                "mob/unwire",
                Some("MobUnwireParams"),
                Some("MobUnwireResult"),
            ),
            ("mob/members", Some("MobIdParams"), Some("MobMembersResult")),
            (
                "mob/events",
                Some("MobEventsParams"),
                Some("MobEventsResult"),
            ),
            (
                "mob/member_send",
                Some("MobMemberSendParams"),
                Some("MobMemberSendResult"),
            ),
            (
                "mob/ingress_interaction",
                Some("MobIngressInteractionParams"),
                Some("MobIngressInteractionResult"),
            ),
            (
                "mob/append_system_context",
                Some("MobAppendSystemContextParams"),
                Some("MobAppendSystemContextResult"),
            ),
            ("mob/flows", Some("MobIdParams"), Some("MobFlowsResult")),
            (
                "mob/flow_run",
                Some("MobFlowRunParams"),
                Some("MobFlowRunResult"),
            ),
            ("mob/run", Some("MobRunParams"), Some("MobFlowRunResult")),
            (
                "mob/flow_status",
                Some("MobFlowStatusParams"),
                Some("MobFlowStatusResult"),
            ),
            (
                "mob/run_result",
                Some("MobRunResultParams"),
                Some("MobRunResult"),
            ),
            (
                "mob/flow_cancel",
                Some("MobFlowCancelParams"),
                Some("MobFlowCancelResult"),
            ),
            (
                "mob/spawn_helper",
                Some("MobSpawnHelperParams"),
                Some("MobHelperResult"),
            ),
            (
                "mob/fork_helper",
                Some("MobForkHelperParams"),
                Some("MobHelperResult"),
            ),
            (
                "mob/fork_member",
                Some("MobForkMemberParams"),
                Some("MobForkMemberResult"),
            ),
            (
                "mob/force_cancel",
                Some("MobMemberParams"),
                Some("MobForceCancelResult"),
            ),
            (
                "mob/turn_start",
                Some("MobTurnStartParams"),
                Some("WireRunResult"),
            ),
            (
                "mob/member_status",
                Some("MobMemberParams"),
                Some("MobMemberStatusResult"),
            ),
            (
                "mob/snapshot",
                Some("MobIdParams"),
                Some("MobSnapshotResult"),
            ),
            ("mob/destroy", Some("MobIdParams"), Some("MobDestroyResult")),
            (
                "mob/rotate_supervisor",
                Some("MobIdParams"),
                Some("MobRotateSupervisorResult"),
            ),
            (
                "mob/restore_retry",
                Some("MobIdParams"),
                Some("MobRestoreRetryResult"),
            ),
            (
                "mob/standing",
                Some("MobIdParams"),
                Some("MobStandingResult"),
            ),
            (
                "mob/claim_callback_route",
                Some("MobClaimCallbackRouteParams"),
                Some("MobClaimCallbackRouteResult"),
            ),
            (
                "mob/wait_kickoff",
                Some("MobWaitParams"),
                Some("MobWaitMembersResult"),
            ),
            (
                "mob/wait_ready",
                Some("MobWaitParams"),
                Some("MobWaitMembersResult"),
            ),
            (
                "mob/submit_work",
                Some("MobSubmitWorkParams"),
                Some("MobSubmitWorkResult"),
            ),
            (
                "mob/cancel_work",
                Some("MobCancelWorkParams"),
                Some("MobCancelWorkResult"),
            ),
            (
                "mob/cancel_all_work",
                Some("MobCancelAllWorkParams"),
                Some("MobCancelAllWorkResult"),
            ),
            (
                "mob/profile/create",
                Some("MobProfileCreateParams"),
                Some("MobProfileLookupResult"),
            ),
            (
                "mob/profile/get",
                Some("MobProfileNameParams"),
                Some("MobProfileLookupResult"),
            ),
            ("mob/profile/list", None, Some("MobProfileListResult")),
            (
                "mob/profile/update",
                Some("MobProfileUpdateParams"),
                Some("MobProfileLookupResult"),
            ),
            (
                "mob/profile/delete",
                Some("MobProfileDeleteParams"),
                Some("MobProfileDeleteResult"),
            ),
            (
                "mob/stream_open",
                Some("MobStreamOpenParams"),
                Some("MobStreamOpenResult"),
            ),
            (
                "mob/stream_close",
                Some("MobStreamCloseParams"),
                Some("MobStreamCloseResult"),
            ),
            (
                "mob/grant_scopes",
                Some("MobGrantScopesParams"),
                Some("MobGrantScopesResult"),
            ),
            (
                "mob/revoke_scopes",
                Some("MobRevokeScopesParams"),
                Some("MobRevokeScopesResult"),
            ),
            ("mob/grants", Some("MobIdParams"), Some("MobGrantsResult")),
            (
                "mob/member_history",
                Some("MobMemberHistoryParams"),
                Some("MobMemberHistoryResult"),
            ),
            ("mob/hosts", Some("MobIdParams"), Some("MobHostsResult")),
            (
                "mob/route_installs",
                Some("MobIdParams"),
                Some("MobRouteInstallsResult"),
            ),
            (
                "mob/bind_host",
                Some("MobBindHostParams"),
                Some("MobBindHostResult"),
            ),
            (
                "mob/revoke_host",
                Some("MobRevokeHostParams"),
                Some("MobRevokeHostResult"),
            ),
            (
                "mob/hard_cancel_member",
                Some("MobHardCancelParams"),
                Some("MobHardCancelResult"),
            ),
            (
                "mob/stop_member_run",
                Some("MobStopMemberRunParams"),
                Some("MobStopMemberRunResult"),
            ),
            (
                "mob/compact_member",
                Some("MobCompactMemberParams"),
                Some("MobCompactMemberResult"),
            ),
            (
                "mob/member_live_open",
                Some("MobMemberLiveOpenParams"),
                Some("LiveOpenResult"),
            ),
            (
                "mob/member_live_close",
                Some("MobMemberLiveChannelParams"),
                Some("LiveCloseResult"),
            ),
            (
                "mob/member_live_status",
                Some("MobMemberLiveStatusParams"),
                Some("LiveStatusResult"),
            ),
            (
                "mob/member_live_control",
                Some("MobMemberLiveControlParams"),
                Some("BridgeLiveControlOutcome"),
            ),
            (
                "mob/member_inbox",
                Some("MobMemberInboxParams"),
                Some("MobMemberInboxResult"),
            ),
            (
                "mob/member_job",
                Some("MobMemberJobParams"),
                Some("MobMemberJobResult"),
            ),
        ] {
            let descriptor = methods
                .iter()
                .find(|method| method.name == name)
                .unwrap_or_else(|| panic!("missing descriptor for {name}"));
            assert_eq!(
                descriptor.params_type, expected_params_type,
                "{name} must advertise its concrete params type"
            );
            assert_eq!(
                descriptor.result_type, expected_result_type,
                "{name} must advertise its concrete result type"
            );
        }
    }

    /// The member inbox read: one mob method with its typed request and
    /// result, answered inline, appended after the last method of the
    /// released catalog (`comms/peers`) and absent without the mob surface.
    /// It does not have to be the last: another appended method may follow.
    #[test]
    fn member_inbox_method_follows_the_released_methods_and_the_mob_surface() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        let descriptors: Vec<_> = methods
            .iter()
            .filter(|method| method.name == "mob/member_inbox")
            .collect();
        assert_eq!(
            descriptors.len(),
            1,
            "missing or duplicated descriptor for mob/member_inbox"
        );
        assert_eq!(descriptors[0].params_type, Some("MobMemberInboxParams"));
        assert_eq!(descriptors[0].result_type, Some("MobMemberInboxResult"));
        assert_eq!(
            descriptors[0].request_lifecycle.resolve(None),
            RequestLifecycle::InlineObservation,
            "mob/member_inbox answers inline"
        );
        let position = |name: &str| {
            methods
                .iter()
                .position(|method| method.name == name)
                .unwrap_or_else(|| panic!("{name} is in the catalog"))
        };
        assert!(
            position("mob/member_inbox") > position("comms/peers"),
            "the member inbox read is appended after the released methods"
        );
        let without_mob = rpc_method_names(RpcMethodCatalogOptions {
            mob_enabled: false,
            ..RpcMethodCatalogOptions::documented_surface()
        });
        assert!(
            !without_mob.iter().any(|name| name == "mob/member_inbox"),
            "the member inbox read needs the mob surface"
        );
    }

    /// In 0.9.20 the host's release of a mob member followed `workgraph/waits`.
    /// Its typed request and result, neighbor and mob-only visibility are held;
    /// new methods may follow it.
    #[test]
    fn release_member_method_follows_the_released_methods_and_the_methods_added_before_it() {
        let methods = rpc_method_catalog(RpcMethodCatalogOptions::documented_surface());
        let descriptors: Vec<_> = methods
            .iter()
            .filter(|method| method.name == "mob/release_member")
            .collect();
        assert_eq!(
            descriptors.len(),
            1,
            "missing or duplicated descriptor for mob/release_member"
        );
        assert_eq!(descriptors[0].params_type, Some("MobReleaseMemberParams"));
        assert_eq!(descriptors[0].result_type, Some("MobReleaseMemberResult"));
        let position = |name: &str| {
            methods
                .iter()
                .position(|method| method.name == name)
                .unwrap_or_else(|| panic!("{name} is in the catalog"))
        };
        assert!(
            position("mob/release_member") > position("comms/peers"),
            "the release stands after the released methods"
        );
        assert_eq!(
            position("mob/release_member"),
            position("workgraph/waits") + 1,
            "the two methods keep their adjacent positions from 0.9.20"
        );
        let without_mob = rpc_method_names(RpcMethodCatalogOptions {
            mob_enabled: false,
            ..RpcMethodCatalogOptions::documented_surface()
        });
        assert!(
            !without_mob.iter().any(|name| name == "mob/release_member"),
            "the release needs the mob surface"
        );
    }

    /// The method names in the documented catalog shipped with 0.9.20, in order.
    const RELEASED_0_9_20: &[&str] = &[
        "initialize",
        "tools/register",
        "jobs/get",
        "jobs/list",
        "jobs/cancel",
        "jobs/progress",
        "jobs/result",
        "jobs/artifacts",
        "jobs/retry",
        "jobs/health",
        "monitors/start",
        "jobs/subscribe",
        "jobs/unsubscribe",
        "meta/jobs/heartbeat",
        "meta/jobs/progress",
        "meta/jobs/checkpoint",
        "meta/jobs/complete",
        "meta/jobs/fail",
        "meta/jobs/cancel_ack",
        "session/create",
        "session/list",
        "session/read",
        "session/history",
        "session/export_atif",
        "session/fork_at",
        "session/fork_replace",
        "session/rewrite_transcript",
        "session/update_system_prompt",
        "session/activate_instruction",
        "session/instruction_activations",
        "session/set_instruction",
        "session/revoke_instruction",
        "session/instruction_status",
        "session/transcript_revision",
        "session/transcript_revisions",
        "session/restore_transcript_revision",
        "session/archive",
        "turn/start",
        "turn/interrupt",
        "turn/stop_run",
        "session/compact",
        "config/get",
        "config/set",
        "config/patch",
        "capabilities/get",
        "runtime/host_info",
        "runtime/capabilities",
        "runtime/health",
        "approval/request",
        "approval/list",
        "approval/get",
        "approval/decide",
        "models/catalog",
        "auth/profile/list",
        "auth/profile/get",
        "auth/profile/create",
        "auth/profile/delete",
        "auth/login/start",
        "auth/login/complete",
        "auth/login/cancel",
        "auth/login/device_start",
        "auth/login/device_complete",
        "auth/login/provision_api_key",
        "auth/status/get",
        "auth/logout",
        "realm/list",
        "realm/get",
        "help/ask",
        "tool_grants/grant",
        "tool_grants/request",
        "tool_grants/revoke",
        "tool_grants/list",
        "tool_grants/audit",
        "decision/list",
        "decision/get",
        "decision/rendering",
        "decision/present",
        "decision/withdraw",
        "blob/get",
        "artifact/list",
        "artifact/get",
        "artifact/download",
        "session/external_event",
        "session/peer_response_terminal",
        "session/inject_context",
        "session/input_status",
        "session/recall_input",
        "events/latest_cursor",
        "events/list_since",
        "events/snapshot",
        "session/stream_open",
        "session/stream_close",
        "schedule/create",
        "schedule/get",
        "schedule/list",
        "schedule/update",
        "schedule/pause",
        "schedule/resume",
        "schedule/delete",
        "schedule/occurrences",
        "schedule/tools",
        "schedule/call",
        "workgraph/get",
        "workgraph/list",
        "workgraph/ready",
        "workgraph/snapshot",
        "workgraph/events",
        "workgraph/goal/status",
        "workgraph/attention/list",
        "skills/list",
        "live/open",
        "live/status",
        "live/close",
        "live/send_input",
        "live/commit_input",
        "live/interrupt",
        "live/truncate",
        "live/playback_complete",
        "live/refresh",
        "live/webrtc/answer",
        "live/media_health",
        "mob/create",
        "mob/list",
        "mob/status",
        "mob/lifecycle",
        "mob/spawn",
        "mob/spawn_many",
        "mob/ensure_member",
        "mob/reconcile",
        "mob/list_members_matching",
        "mob/retire",
        "mob/respawn",
        "mob/wire",
        "mob/wire_members_batch",
        "mob/unwire",
        "mob/members",
        "mob/member_tool_declaration",
        "mob/apply_member_tool_declaration",
        "mob/adopt_member_identity_declaration",
        "mob/resolve_identity_convergence_block",
        "mob/events",
        "mob/member_send",
        "mob/ingress_interaction",
        "mob/append_system_context",
        "mob/set_instruction",
        "mob/revoke_instruction",
        "mob/instruction_status",
        "mob/flows",
        "mob/flow_run",
        "mob/run",
        "mob/flow_status",
        "mob/run_result",
        "mob/flow_cancel",
        "mob/spawn_helper",
        "mob/fork_helper",
        "mob/fork_member",
        "mob/force_cancel",
        "mob/turn_start",
        "mob/member_status",
        "mob/snapshot",
        "mob/destroy",
        "mob/rotate_supervisor",
        "mob/restore_retry",
        "mob/claim_callback_route",
        "mob/submit_work",
        "mob/conclude_objective",
        "mob/cancel_work",
        "mob/cancel_all_work",
        "mob/wait_kickoff",
        "mob/wait_ready",
        "mob/profile/create",
        "mob/profile/get",
        "mob/profile/list",
        "mob/profile/update",
        "mob/profile/delete",
        "mob/stream_open",
        "mob/stream_close",
        "mob/grant_scopes",
        "mob/revoke_scopes",
        "mob/grants",
        "mob/member_history",
        "mob/hosts",
        "mob/route_installs",
        "mob/bind_host",
        "mob/revoke_host",
        "mob/hard_cancel_member",
        "mob/stop_member_run",
        "mob/compact_member",
        "mob/member_live_open",
        "mob/member_live_close",
        "mob/member_live_status",
        "mob/member_live_control",
        "mcp/add",
        "mcp/remove",
        "mcp/reload",
        "comms/send",
        "comms/peers",
        "mob/member_inbox",
        "session/no_action_record",
        "mob/standing",
        "mob/member_job",
        "workgraph/waits",
        "mob/release_member",
    ];

    /// The methods added since that release, in the order they were appended.
    /// Another appended method may follow them.
    const APPENDED_SINCE_RELEASE: &[&str] = &[
        "workgraph/orders/get",
        "workgraph/orders/list",
        "workgraph/register/read",
        "session/guidance_status",
        "workgraph/register/cite",
        "workgraph/register/input",
    ];

    /// The catalog's order is held. The methods of the last release are an
    /// exact prefix of the catalog, in their released order, and every method
    /// added since is appended after them: no released method moves in the
    /// catalog, in `rpc-methods.json` or in the generated contract files.
    /// Both released and new mob and WorkGraph methods require their surface.
    #[test]
    fn released_methods_are_a_prefix_and_new_methods_are_appended_in_order() {
        let names = rpc_method_names(RpcMethodCatalogOptions::documented_surface());
        let released: Vec<&str> = names
            .iter()
            .take(RELEASED_0_9_20.len())
            .map(String::as_str)
            .collect();
        assert_eq!(
            released,
            RELEASED_0_9_20.to_vec(),
            "a released method moved or left, or a new method stands inside the released list"
        );
        let appended: Vec<&str> = names
            .iter()
            .skip(RELEASED_0_9_20.len())
            .take(APPENDED_SINCE_RELEASE.len())
            .map(String::as_str)
            .collect();
        assert_eq!(
            appended,
            APPENDED_SINCE_RELEASE.to_vec(),
            "the methods added since the release are appended in this order; another may follow"
        );
        let without_mob = rpc_method_names(RpcMethodCatalogOptions {
            mob_enabled: false,
            ..RpcMethodCatalogOptions::documented_surface()
        });
        for name in names.iter().filter(|name| name.starts_with("mob/")) {
            assert!(!without_mob.contains(name), "{name} needs the mob surface");
        }
        let without_workgraph = rpc_method_names(RpcMethodCatalogOptions {
            workgraph_enabled: false,
            ..RpcMethodCatalogOptions::documented_surface()
        });
        for name in names.iter().filter(|name| name.starts_with("workgraph/")) {
            assert!(!without_workgraph.contains(name), "{name} needs WorkGraph");
        }
    }
}
