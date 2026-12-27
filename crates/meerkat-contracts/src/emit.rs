//! Schema emission — generates JSON schema artifacts.
//!
//! Enabled via `--features schema`. The `emit-schemas` binary writes
//! schema files to `artifacts/schemas/`.

/// Use the same stable formatting for schemas registered by optional
/// features without linking those features into the contracts crate.
pub fn write_schema_artifact(
    path: std::path::PathBuf,
    value: &serde_json::Value,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut body = serde_json::to_string_pretty(value)?;
    body.push('\n');
    std::fs::write(path, body)?;
    Ok(())
}

#[cfg(feature = "schema")]
pub fn emit_all_schemas(output_dir: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    use self::write_schema_artifact as write_pretty_json;
    use schemars::schema_for;
    use serde_json::{Map, Value};
    use std::fs;

    fs::create_dir_all(output_dir)?;

    fn unique_contract_values(groups: &[&[&'static str]]) -> Vec<&'static str> {
        let mut values = Vec::new();
        for group in groups {
            for value in *group {
                if !values.contains(value) {
                    values.push(*value);
                }
            }
        }
        values
    }

    // Version
    let version_schema = serde_json::json!({
        "contract_version": crate::version::ContractVersion::CURRENT.to_string(),
    });
    write_pretty_json(output_dir.join("version.json"), &version_schema)?;

    // Standalone application-owned policy artifact for external compilers.
    // Keep it separate from the SDK wire bundles: hosts install this document,
    // but it is not itself an RPC request or result contract.
    let compiled_application_tool_policy =
        serde_json::to_value(schema_for!(meerkat_core::CompiledApplicationToolPolicy))?;
    write_pretty_json(
        output_dir.join("compiled-application-tool-policy.json"),
        &compiled_application_tool_policy,
    )?;

    // Wire types (contracts-owned types only — types embedding core types
    // without JsonSchema use serde for serialization but not for schema generation)
    let wire_types = serde_json::json!({
        "PrincipalId": schema_for!(crate::wire::PrincipalId),
        "TrustDomainId": schema_for!(crate::wire::TrustDomainId),
        "PrincipalKind": schema_for!(crate::wire::PrincipalKind),
        "PrincipalQualification": schema_for!(crate::wire::PrincipalQualification),
        "PrincipalRef": schema_for!(crate::wire::PrincipalRef),
        "ActingOnBehalfOf": schema_for!(crate::wire::ActingOnBehalfOf),
        "GrantScope": schema_for!(crate::wire::GrantScope),
        "GrantAction": schema_for!(crate::wire::GrantAction),
        "AuthGrant": schema_for!(crate::wire::AuthGrant),
        "VisibilityClass": schema_for!(crate::wire::VisibilityClass),
        "RuntimeProfileCapability": schema_for!(crate::capability::RuntimeProfileCapability),
        "RuntimeProfileId": schema_for!(crate::capability::RuntimeProfileId),
        "RuntimeProfileClearingAction": schema_for!(crate::capability::RuntimeProfileClearingAction),
        "RuntimeProfileRefusalCode": schema_for!(crate::capability::RuntimeProfileRefusalCode),
        "RuntimeProfileRefusalData": schema_for!(crate::capability::RuntimeProfileRefusalData),
        "RuntimeProfileRefusal": schema_for!(crate::capability::RuntimeProfileRefusal),
        "WireUsage": schema_for!(crate::wire::WireUsage),
        "ContractVersion": schema_for!(crate::version::ContractVersion),
        "WireRunResult": schema_for!(crate::wire::WireRunResult),
        "WireRunAnswer": schema_for!(crate::wire::WireRunAnswer),
        "WireSkillResolutionFailure": schema_for!(crate::wire::WireSkillResolutionFailure),
        "WireTurnInputOptions": schema_for!(crate::wire::runtime::WireTurnInputOptions),
        "WireCallbackPending": schema_for!(crate::wire::WireCallbackPending),
        "WirePendingToolCall": schema_for!(crate::wire::WirePendingToolCall),
        "WireCallbackPendingStatus": schema_for!(crate::wire::WireCallbackPendingStatus),
        "HelpExecutionMode": schema_for!(crate::wire::HelpExecutionMode),
        "HelpRequest": schema_for!(crate::wire::HelpRequest),
        "HelpResponse": schema_for!(crate::wire::HelpResponse),
        "JobSummary": schema_for!(crate::wire::JobSummary),
        "JobReceipt": schema_for!(crate::wire::JobReceipt),
        "JobsGetParams": schema_for!(crate::wire::JobsGetParams),
        "JobsGetResult": schema_for!(crate::wire::JobsGetResult),
        "JobsListParams": schema_for!(crate::wire::JobsListParams),
        "JobsListResult": schema_for!(crate::wire::JobsListResult),
        "JobsCancelParams": schema_for!(crate::wire::JobsCancelParams),
        "JobsCancelResult": schema_for!(crate::wire::JobsCancelResult),
        "JobsProgressParams": schema_for!(crate::wire::JobsProgressParams),
        "JobsProgressResult": schema_for!(crate::wire::JobsProgressResult),
        "JobsResultParams": schema_for!(crate::wire::JobsResultParams),
        "JobsResultResult": schema_for!(crate::wire::JobsResultResult),
        "JobsArtifactsParams": schema_for!(crate::wire::JobsArtifactsParams),
        "JobsArtifactsResult": schema_for!(crate::wire::JobsArtifactsResult),
        "JobsRetryParams": schema_for!(crate::wire::JobsRetryParams),
        "JobsRetryResult": schema_for!(crate::wire::JobsRetryResult),
        "JobsHealthParams": schema_for!(crate::wire::JobsHealthParams),
        "JobsHealthResult": schema_for!(crate::wire::JobsHealthResult),
        "MonitorsStartParams": schema_for!(crate::wire::MonitorsStartParams),
        "MonitorsStartResult": schema_for!(crate::wire::MonitorsStartResult),
        "JobsSubscribeParams": schema_for!(crate::wire::JobsSubscribeParams),
        "JobsSubscribeResult": schema_for!(crate::wire::JobsSubscribeResult),
        "JobsUnsubscribeParams": schema_for!(crate::wire::JobsUnsubscribeParams),
        "JobsUnsubscribeResult": schema_for!(crate::wire::JobsUnsubscribeResult),
        "CallbackJobStartParams": schema_for!(crate::wire::CallbackJobStartParams),
        "CallbackJobStartResult": schema_for!(crate::wire::CallbackJobStartResult),
        "CallbackJobReconcileParams": schema_for!(crate::wire::CallbackJobReconcileParams),
        "CallbackJobReconcileResult": schema_for!(crate::wire::CallbackJobReconcileResult),
        "CallbackJobCancelParams": schema_for!(crate::wire::CallbackJobCancelParams),
        "CallbackJobCancelResult": schema_for!(crate::wire::CallbackJobCancelResult),
        "MetaJobHeartbeatParams": schema_for!(crate::wire::MetaJobHeartbeatParams),
        "MetaJobProgressParams": schema_for!(crate::wire::MetaJobProgressParams),
        "MetaJobCheckpointParams": schema_for!(crate::wire::MetaJobCheckpointParams),
        "MetaJobCompleteParams": schema_for!(crate::wire::MetaJobCompleteParams),
        "MetaJobFailParams": schema_for!(crate::wire::MetaJobFailParams),
        "MetaJobCancelAckParams": schema_for!(crate::wire::MetaJobCancelAckParams),
        "MetaJobMutationResult": schema_for!(crate::wire::MetaJobMutationResult),
        "JobHealthCoverage": schema_for!(crate::wire::JobHealthCoverage),
        "JobHealthSummary": schema_for!(crate::wire::JobHealthSummary),
        "JobExecutionActivity": schema_for!(crate::wire::JobExecutionActivity),
        "DetachedJobsActivitySummary": schema_for!(crate::wire::DetachedJobsActivitySummary),
        "McpLiveOpStatus": schema_for!(crate::wire::McpLiveOpStatus),
        "McpLiveOperation": schema_for!(crate::wire::McpLiveOperation),
        "McpLiveOpResponse": schema_for!(crate::wire::McpLiveOpResponse),
        "StreamReadStatus": schema_for!(crate::wire::StreamReadStatus),
        "WireTrustedPeerSpec": schema_for!(crate::wire::WireTrustedPeerSpec),
        "MobPeerTarget": schema_for!(crate::wire::MobPeerTarget),
        "WireMobBackendKind": schema_for!(crate::wire::WireMobBackendKind),
        "WireMobRuntimeMode": schema_for!(crate::wire::WireMobRuntimeMode),
        "WireMobKickoffNotices": schema_for!(crate::wire::WireMobKickoffNotices),
        "WireRuntimeBinding": schema_for!(crate::wire::WireRuntimeBinding),
        "WireMemberLaunchMode": schema_for!(crate::wire::WireMemberLaunchMode),
        "WireForkContext": schema_for!(crate::wire::WireForkContext),
        "WireToolAccessPolicy": schema_for!(crate::wire::WireToolAccessPolicy),
        "WireMemberToolDeclaration": schema_for!(crate::wire::WireMemberToolDeclaration),
        "WireIdentityConvergenceMode": schema_for!(crate::wire::WireIdentityConvergenceMode),
        "WireIdentityConvergenceStatus": schema_for!(crate::wire::WireIdentityConvergenceStatus),
        "MobMemberToolDeclarationParams": schema_for!(crate::wire::MobMemberToolDeclarationParams),
        "MobMemberToolDeclarationResult": schema_for!(crate::wire::MobMemberToolDeclarationResult),
        "MobApplyMemberToolDeclarationParams": schema_for!(crate::wire::MobApplyMemberToolDeclarationParams),
        "MobApplyMemberToolDeclarationResult": schema_for!(crate::wire::MobApplyMemberToolDeclarationResult),
        "MobAdoptMemberIdentityDeclarationParams": schema_for!(crate::wire::MobAdoptMemberIdentityDeclarationParams),
        "MobAdoptMemberIdentityDeclarationResult": schema_for!(crate::wire::MobAdoptMemberIdentityDeclarationResult),
        "MobResolveIdentityConvergenceBlockParams": schema_for!(crate::wire::MobResolveIdentityConvergenceBlockParams),
        "MobResolveIdentityConvergenceBlockResult": schema_for!(crate::wire::MobResolveIdentityConvergenceBlockResult),
        "WireToolFilter": schema_for!(crate::wire::WireToolFilter),
        "WireMobToolConfig": schema_for!(crate::wire::WireMobToolConfig),
        "WireMobProfile": schema_for!(crate::wire::WireMobProfile),
        "MobDefinitionInput": schema_for!(crate::wire::MobDefinitionInput),
        "MobCreateResult": schema_for!(crate::wire::MobCreateResult),
        "MobListResult": schema_for!(crate::wire::MobListResult),
        "WireQuarantinedMob": schema_for!(crate::wire::WireQuarantinedMob),
        "WireMobQuarantineClass": schema_for!(crate::wire::WireMobQuarantineClass),
        "MobStatusResult": schema_for!(crate::wire::MobStatusResult),
        "MobLifecycleResult": schema_for!(crate::wire::MobLifecycleResult),
        "MobSpawnResult": schema_for!(crate::wire::MobSpawnResult),
        "MobSpawnManyResult": schema_for!(crate::wire::MobSpawnManyResult),
        "MobRetireResult": schema_for!(crate::wire::MobRetireResult),
        "MobRetireMemberResult": schema_for!(crate::wire::MobRetireMemberResult),
        "MobReleaseMemberResult": schema_for!(crate::wire::MobReleaseMemberResult),
        "MobReleaseOutcome": schema_for!(crate::wire::MobReleaseOutcome),
        "MobKeepNotRecorded": schema_for!(crate::wire::MobKeepNotRecorded),
        "MobKeepNotRecordedReason": schema_for!(crate::wire::MobKeepNotRecordedReason),
        "MobRespawnResult": schema_for!(crate::wire::MobRespawnResult),
        "MobMembersResult": schema_for!(crate::wire::MobMembersResult),
        "MobEventsResult": schema_for!(crate::wire::MobEventsResult),
        "MobMemberSendParams": schema_for!(crate::wire::MobMemberSendParams),
        "MobMemberSendResult": schema_for!(crate::wire::MobMemberSendResult),
        "WireContinuationReceipt": schema_for!(crate::wire::WireContinuationReceipt),
        "WireContinuationStatus": schema_for!(crate::wire::WireContinuationStatus),
        "WireMemberInputAdmission": schema_for!(crate::wire::WireMemberInputAdmission),
        "MobIngressInteractionParams": schema_for!(crate::wire::MobIngressInteractionParams),
        "MobIngressInteractionResult": schema_for!(crate::wire::MobIngressInteractionResult),
        "MobAppendSystemContextResult": schema_for!(crate::wire::MobAppendSystemContextResult),
        "MobFlowsResult": schema_for!(crate::wire::MobFlowsResult),
        "MobFlowRunResult": schema_for!(crate::wire::MobFlowRunResult),
        "MobFlowStatusResult": schema_for!(crate::wire::MobFlowStatusResult),
        "WireWorkExecutionLifecyclePhase": schema_for!(crate::wire::WireWorkExecutionLifecyclePhase),
        "WireWorkGraphFlowExecutionBinding": schema_for!(crate::wire::WireWorkGraphFlowExecutionBinding),
        "WireWorkGraphFlowWorkRef": schema_for!(crate::wire::WireWorkGraphFlowWorkRef),
        "MobRunResultParams": schema_for!(crate::wire::MobRunResultParams),
        "MobRunResult": schema_for!(crate::wire::MobRunResult),
        "WireMobRunResultEnvelope": schema_for!(crate::wire::WireMobRunResultEnvelope),
        "WireMobRunAccounting": schema_for!(crate::wire::WireMobRunAccounting),
        "WireMobRunMemberAccounting": schema_for!(crate::wire::WireMobRunMemberAccounting),
        "WireMobRunUsageAttribution": schema_for!(crate::wire::WireMobRunUsageAttribution),
        // #54/#159/#235/#313: typed mob run / member-connectivity / error wire types
        "WireMobRun": schema_for!(crate::wire::WireMobRun),
        "WireMobRunStatus": schema_for!(crate::wire::WireMobRunStatus),
        "WirePeerConnectivity": schema_for!(crate::wire::WirePeerConnectivity),
        "WirePeerConnectivitySnapshot": schema_for!(crate::wire::WirePeerConnectivitySnapshot),
        "WireUnreachablePeer": schema_for!(crate::wire::WireUnreachablePeer),
        "WireMobError": schema_for!(crate::wire::WireMobError),
        "WireMobLifecycleFailure": schema_for!(crate::wire::WireMobLifecycleFailure),
        "MobFlowCancelResult": schema_for!(crate::wire::MobFlowCancelResult),
        "MobBoundedHelperResult": schema_for!(crate::wire::MobBoundedHelperResult),
        "MobBoundedHelperResultStatus": schema_for!(crate::wire::MobBoundedHelperResultStatus),
        "MobHelperResult": schema_for!(crate::wire::MobHelperResult),
        "MobForkMemberResult": schema_for!(crate::wire::MobForkMemberResult),
        "MobForceCancelResult": schema_for!(crate::wire::MobForceCancelResult),
        "MobMemberStatusResult": schema_for!(crate::wire::MobMemberStatusResult),
        "WireMemberRunState": schema_for!(crate::wire::WireMemberRunState),
        "WireMemberHealthClass": schema_for!(crate::wire::WireMemberHealthClass),
        "WireMemberProgressEvent": schema_for!(crate::wire::WireMemberProgressEvent),
        "WireMemberProgressSnapshot": schema_for!(crate::wire::WireMemberProgressSnapshot),
        "WireMemberPreviewUnavailable": schema_for!(crate::wire::WireMemberPreviewUnavailable),
        "WireMemberRegistrationHookCall": schema_for!(crate::wire::WireMemberRegistrationHookCall),
        "WireMemberCustodyDeferral": schema_for!(crate::wire::WireMemberCustodyDeferral),
        "WireMemberCustodyRestore": schema_for!(crate::wire::WireMemberCustodyRestore),
        "WireMemberCustodyDeferralCause": schema_for!(crate::wire::WireMemberCustodyDeferralCause),
        "MobSnapshotResult": schema_for!(crate::wire::MobSnapshotResult),
        "WireMemberInboxCompleteness": schema_for!(crate::wire::WireMemberInboxCompleteness),
        "WireMemberInboxUnreadCause": schema_for!(crate::wire::WireMemberInboxUnreadCause),
        "WireMemberInboxItemKind": schema_for!(crate::wire::WireMemberInboxItemKind),
        "WireMemberInboxSender": schema_for!(crate::wire::WireMemberInboxSender),
        "WireMemberInboxQueuedRow": schema_for!(crate::wire::WireMemberInboxQueuedRow),
        "WireMemberInboxInputRow": schema_for!(crate::wire::WireMemberInboxInputRow),
        "WireMemberInboxDeliveredOutcome": schema_for!(crate::wire::WireMemberInboxDeliveredOutcome),
        "WireMemberInboxDeliveredRow": schema_for!(crate::wire::WireMemberInboxDeliveredRow),
        "WireMemberInboxQueuedPart": schema_for!(crate::wire::WireMemberInboxQueuedPart),
        "WireMemberInboxInputsPart": schema_for!(crate::wire::WireMemberInboxInputsPart),
        "WireMemberInboxDeliveredPart": schema_for!(crate::wire::WireMemberInboxDeliveredPart),
        "WireMemberInboxCountPart": schema_for!(crate::wire::WireMemberInboxCountPart),
        "WireMemberInboxSenderCounts": schema_for!(crate::wire::WireMemberInboxSenderCounts),
        "MobMemberInboxResult": schema_for!(crate::wire::MobMemberInboxResult),
        "MobDestroyResult": schema_for!(crate::wire::MobDestroyResult),
        "MobRestoreRetryResult": schema_for!(crate::wire::MobRestoreRetryResult),
        "WireMobRestoreRetryOutcome": schema_for!(crate::wire::WireMobRestoreRetryOutcome),
        "MobStandingResult": schema_for!(crate::wire::MobStandingResult),
        "WireMobStanding": schema_for!(crate::wire::WireMobStanding),
        "WireMobStandingReason": schema_for!(crate::wire::WireMobStandingReason),
        "WireMobUnknownCause": schema_for!(crate::wire::WireMobUnknownCause),
        "MobMemberJobResult": schema_for!(crate::wire::MobMemberJobResult),
        "WireJobCancelCause": schema_for!(crate::wire::WireJobCancelCause),
        "WireMobStandingCounts": schema_for!(crate::wire::WireMobStandingCounts),
        "WireMobStandingComposed": schema_for!(crate::wire::WireMobStandingComposed),
        "WireMobDestroyReport": schema_for!(crate::wire::WireMobDestroyReport),
        "WireMobDestroyMemberRefusal": schema_for!(crate::wire::WireMobDestroyMemberRefusal),
        "WireMemberReloadRefusal": schema_for!(crate::wire::WireMemberReloadRefusal),
        "WireMobDestroyIncompleteData": schema_for!(crate::wire::WireMobDestroyIncompleteData),
        "MobRotateSupervisorResult": schema_for!(crate::wire::MobRotateSupervisorResult),
        "MobClaimCallbackRouteParams": schema_for!(crate::wire::MobClaimCallbackRouteParams),
        "MobClaimCallbackRouteResult": schema_for!(crate::wire::MobClaimCallbackRouteResult),
        "SupervisorRotationReportWire": schema_for!(crate::wire::SupervisorRotationReportWire),
        "SupervisorRotationIncompleteDataWire": schema_for!(crate::wire::SupervisorRotationIncompleteDataWire),
        "MobWaitMembersResult": schema_for!(crate::wire::MobWaitMembersResult),
        "MobEnsureMemberResult": schema_for!(crate::wire::MobEnsureMemberResult),
        "MobReconcileResult": schema_for!(crate::wire::MobReconcileResult),
        "MobListMembersMatchingResult": schema_for!(crate::wire::MobListMembersMatchingResult),
        "MobSubmitWorkResult": schema_for!(crate::wire::MobSubmitWorkResult),
        "MobConcludeObjectiveResult": schema_for!(crate::wire::MobConcludeObjectiveResult),
        "MobCancelWorkResult": schema_for!(crate::wire::MobCancelWorkResult),
        "MobCancelAllWorkResult": schema_for!(crate::wire::MobCancelAllWorkResult),
        "MobProfileLookupResult": schema_for!(crate::wire::MobProfileLookupResult),
        "MobProfileListResult": schema_for!(crate::wire::MobProfileListResult),
        "MobProfileDeleteResult": schema_for!(crate::wire::MobProfileDeleteResult),
        "MobStreamOpenResult": schema_for!(crate::wire::MobStreamOpenResult),
        "MobStreamCloseResult": schema_for!(crate::wire::MobStreamCloseResult),
        "WireHandlingMode": schema_for!(crate::wire::WireHandlingMode),
        "WireRenderClass": schema_for!(crate::wire::WireRenderClass),
        "WireRenderSalience": schema_for!(crate::wire::WireRenderSalience),
        "WireRenderMetadata": schema_for!(crate::wire::WireRenderMetadata),
        "MobWireResult": schema_for!(crate::wire::MobWireResult),
        "MobWireMembersBatchEdge": schema_for!(crate::wire::MobWireMembersBatchEdge),
        "MobWireMembersBatchParams": schema_for!(crate::wire::MobWireMembersBatchParams),
        "MobWireMembersBatchResult": schema_for!(crate::wire::MobWireMembersBatchResult),
        "MobUnwireResult": schema_for!(crate::wire::MobUnwireResult),
        "WireRuntimeState": schema_for!(crate::wire::WireRuntimeState),
        "RuntimeStateResult": schema_for!(crate::wire::RuntimeStateResult),
        "PeerResponseTerminalStatusWire": schema_for!(crate::wire::PeerResponseTerminalStatusWire),
        "SessionExternalEventEnvelope": schema_for!(crate::wire::SessionExternalEventEnvelope),
        "SessionExternalEventParams": schema_for!(crate::wire::SessionExternalEventParams),
        "RealtimeTurningMode": schema_for!(crate::wire::RealtimeTurningMode),
        "RealtimeInputKind": schema_for!(crate::wire::RealtimeInputKind),
        "RealtimeOutputKind": schema_for!(crate::wire::RealtimeOutputKind),
        "RealtimeCapabilities": schema_for!(crate::wire::RealtimeCapabilities),
        "RealtimeTextChunk": schema_for!(crate::wire::RealtimeTextChunk),
        "RealtimeAudioChunk": schema_for!(crate::wire::RealtimeAudioChunk),
        "RealtimeVideoChunk": schema_for!(crate::wire::RealtimeVideoChunk),
        "RealtimeImageChunk": schema_for!(crate::wire::RealtimeImageChunk),
        "RealtimeInputChunk": schema_for!(crate::wire::RealtimeInputChunk),
        "LiveOpenParams": schema_for!(crate::wire::LiveOpenParams),
        "LiveOpenTransport": schema_for!(crate::wire::LiveOpenTransport),
        "LiveOpenResult": schema_for!(crate::wire::LiveOpenResult),
        "LiveWebrtcAnswerParams": schema_for!(crate::wire::LiveWebrtcAnswerParams),
        "LiveWebrtcAnswerResult": schema_for!(crate::wire::LiveWebrtcAnswerResult),
        "LiveChannelParams": schema_for!(crate::wire::LiveChannelParams),
        "LiveStatusResult": schema_for!(crate::wire::LiveStatusResult),
        "LiveAssistantOutputAvailableParams": schema_for!(crate::wire::LiveAssistantOutputAvailableParams),
        "ConsentNoticeParams": schema_for!(crate::wire::ConsentNoticeParams),
        "ConsentNoticeKind": schema_for!(crate::wire::ConsentNoticeKind),
        "ConsentPresentationParams": schema_for!(crate::wire::ConsentPresentationParams),
        "LiveAssistantPlaybackHint": schema_for!(crate::wire::LiveAssistantPlaybackHint),
        "LiveAssistantPlaybackHintParams": schema_for!(crate::wire::LiveAssistantPlaybackHintParams),
        "LiveMediaHealthRequestedParams": schema_for!(crate::wire::LiveMediaHealthRequestedParams),
        "LiveMediaHealthParams": schema_for!(crate::wire::LiveMediaHealthParams),
        "LiveMediaHealthResult": schema_for!(crate::wire::LiveMediaHealthResult),
        "LiveSendInputParams": schema_for!(crate::wire::LiveSendInputParams),
        "LiveInputChunkWire": schema_for!(crate::wire::LiveInputChunkWire),
        "LiveTruncateParams": schema_for!(crate::wire::LiveTruncateParams),
        "LivePlaybackCompleteParams": schema_for!(crate::wire::LivePlaybackCompleteParams),
        // G9 (P2): emit `LiveCommitInputParams` and `WireLiveResponseModality`
        // at the top level so SDK codegen produces typed shapes (param
        // struct + discriminated modality union) for `live/commit_input`
        // instead of falling back to the opaque `LiveChannelParams` shape.
        "LiveCommitInputParams": schema_for!(crate::wire::LiveCommitInputParams),
        "WireLiveResponseModality": schema_for!(crate::wire::WireLiveResponseModality),
        // R4-5 (P3): emit the typed `live/refresh` result so SDK codegen
        // produces a typed shape (TypedDict / interface) carrying the typed
        // `LiveRefreshStatus` discriminator, instead of falling back to
        // opaque `Value` / `Any` / `unknown`.
        "LiveRefreshResult": schema_for!(crate::wire::LiveRefreshResult),
        "LiveRefreshStatus": schema_for!(crate::wire::LiveRefreshStatus),
        "LiveCloseResult": schema_for!(crate::wire::LiveCloseResult),
        "LiveCloseStatus": schema_for!(crate::wire::LiveCloseStatus),
        // #234: typed live-command results (send_input/commit_input/interrupt/truncate)
        // replace the prior ad-hoc `Value` results from the RPC handler.
        "LiveSendInputResult": schema_for!(crate::wire::LiveSendInputResult),
        "LiveSendInputErrorData": schema_for!(crate::wire::LiveSendInputErrorData),
        "LiveSendInputStatus": schema_for!(crate::wire::LiveSendInputStatus),
        "LiveCommitInputResult": schema_for!(crate::wire::LiveCommitInputResult),
        "LiveCommitInputStatus": schema_for!(crate::wire::LiveCommitInputStatus),
        "LiveInterruptResult": schema_for!(crate::wire::LiveInterruptResult),
        "LiveInterruptStatus": schema_for!(crate::wire::LiveInterruptStatus),
        "LiveTruncateResult": schema_for!(crate::wire::LiveTruncateResult),
        "LiveTruncateStatus": schema_for!(crate::wire::LiveTruncateStatus),
        "LivePlaybackCompleteResult": schema_for!(crate::wire::LivePlaybackCompleteResult),
        "LivePlaybackCompleteStatus": schema_for!(crate::wire::LivePlaybackCompleteStatus),
        // CC5/CC6: emit the typed wire mirrors at the top level so SDK
        // codegen produces named typed shapes (TypedDict / interface /
        // discriminated union) instead of inlining them as anonymous `Any`
        // / `unknown` blobs inside `LiveOpenResult`.
        "WireLiveChannelCapabilities": schema_for!(crate::wire::WireLiveChannelCapabilities),
        "WireLiveProviderInputLatency": schema_for!(crate::wire::WireLiveProviderInputLatency),
        "WireLiveProviderInputLatencyReading": schema_for!(crate::wire::WireLiveProviderInputLatencyReading),
        "WireLiveContinuityMode": schema_for!(crate::wire::WireLiveContinuityMode),
        // The advisories on `LiveOpenResult`: a named, growing vocabulary.
        "WireLiveOpenAdvisory": schema_for!(crate::wire::WireLiveOpenAdvisory),
        // G8 (P2): emit `WireLiveTransportBootstrap` at the top level so
        // SDK codegen produces a typed discriminated union (TS) /
        // tagged-variant TypedDict (Python) for `LiveOpenResult.transport`
        // instead of `unknown` / `Any`.
        "WireLiveTransportBootstrap": schema_for!(crate::wire::WireLiveTransportBootstrap),
        // FIX-SDK-OBS: emit `WireLiveAdapterObservation` and its supporting
        // typed wire mirrors so SDK codegen sees the discriminated union of
        // adapter observations (R5-4 identity fields on
        // `assistant_audio_chunk`, R5-9 `command_rejected` typed channel
        // survives error) rather than treating them as opaque blobs.
        // The Rust owner is `WireRealtimeTranscriptEvent`; its schema keeps
        // the historical `RealtimeTranscriptEvent` name for SDK compatibility
        // while excluding the internal byte-bearing `UserContentFinal` event.
        "RealtimeTranscriptEvent": schema_for!(crate::wire::WireRealtimeTranscriptEvent),
        "WireLiveAdapterObservation": schema_for!(crate::wire::WireLiveAdapterObservation),
        "WireLiveAdapterStatus": schema_for!(crate::wire::WireLiveAdapterStatus),
        "WireLiveDegradationReason": schema_for!(crate::wire::WireLiveDegradationReason),
        "WireLiveAdapterErrorCode": schema_for!(crate::wire::WireLiveAdapterErrorCode),
        "RuntimeAcceptOutcomeType": schema_for!(crate::wire::RuntimeAcceptOutcomeType),
        "WireInputLifecycleState": schema_for!(crate::wire::WireInputLifecycleState),
        "WireInputStateHistoryEntry": schema_for!(crate::wire::WireInputStateHistoryEntry),
        "WireInputState": schema_for!(crate::wire::WireInputState),
        "RuntimeAcceptResult": schema_for!(crate::wire::RuntimeAcceptResult),
        "WireContentBlock": schema_for!(crate::wire::WireContentBlock),
        "WireContentInput": schema_for!(crate::wire::WireContentInput),
        "WireToolResultContent": schema_for!(crate::wire::WireToolResultContent),
        "WireAssistantBlock": schema_for!(crate::wire::WireAssistantBlock),
        "WireAssistantImageRef": schema_for!(crate::wire::WireAssistantImageRef),
        "WireGenerateImageRequest": schema_for!(crate::wire::WireGenerateImageRequest),
        "WireGenerateImageExecutionPlan": schema_for!(crate::wire::WireGenerateImageExecutionPlan),
        "WireImageGenerationToolResult": schema_for!(crate::wire::WireImageGenerationToolResult),
        "WireImageOperationPhase": schema_for!(crate::wire::WireImageOperationPhase),
        "WireSwitchTurnIntent": schema_for!(crate::wire::WireSwitchTurnIntent),
        "WireSwitchTurnControlResult": schema_for!(crate::wire::WireSwitchTurnControlResult),
        "WireSwitchTurnPhase": schema_for!(crate::wire::WireSwitchTurnPhase),
        "WireModelRoutingApprovalPhase": schema_for!(crate::wire::WireModelRoutingApprovalPhase),
        "WireScopedModelOverride": schema_for!(crate::wire::WireScopedModelOverride),
        "WireSessionModelRoutingStatus": schema_for!(crate::wire::WireSessionModelRoutingStatus),
        "WireProviderMeta": schema_for!(crate::wire::WireProviderMeta),
        "WireSessionHistory": schema_for!(crate::wire::WireSessionHistory),
        "SessionForkResult": schema_for!(meerkat_core::SessionForkResult),
        "SessionTranscriptRewriteResult": schema_for!(meerkat_core::SessionTranscriptRewriteResult),
        "TranscriptRewriteReason": schema_for!(meerkat_core::TranscriptRewriteReason),
        "TranscriptRewriteSelection": schema_for!(meerkat_core::TranscriptRewriteSelection),
        "TranscriptRewriteMessage": schema_for!(crate::wire::TranscriptRewriteMessage),
        "TranscriptEditRunningBehavior": schema_for!(meerkat_core::TranscriptEditRunningBehavior),
        "WireSessionInfo": schema_for!(crate::wire::WireSessionInfo),
        "WireSessionMessage": schema_for!(crate::wire::WireSessionMessage),
        "WireSessionTranscriptRevision": schema_for!(crate::wire::WireSessionTranscriptRevision),
        "WireSessionTranscriptRevisionList": schema_for!(crate::wire::WireSessionTranscriptRevisionList),
        "WireSessionSummary": schema_for!(crate::wire::WireSessionSummary),
        "WireStopReason": schema_for!(crate::wire::WireStopReason),
        "WireToolResult": schema_for!(crate::wire::WireToolResult),
        "ExecutionPlacement": schema_for!(meerkat_core::ExecutionPlacement),
        "ExecutionPlacementIdentity": schema_for!(meerkat_core::ExecutionPlacementIdentity),
        // The released contract names; the types that answer them hold the
        // released projections and the optional keys beside them.
        "ScheduleListResult": schema_for!(crate::wire::ScheduleListAnswer),
        "ScheduleOccurrencesResult": schema_for!(crate::wire::ScheduleOccurrencesAnswer),
        "AttentionBindingRequest": schema_for!(meerkat_workgraph::AttentionBindingRequest),
        "AttentionBindingResult": schema_for!(meerkat_workgraph::AttentionBindingResult),
        "AttentionDelegatedAuthority": schema_for!(meerkat_workgraph::AttentionDelegatedAuthority),
        "AttentionContinueOutcome": schema_for!(meerkat_workgraph::AttentionContinueOutcome),
        "AttentionContinueResult": schema_for!(meerkat_workgraph::AttentionContinueResult),
        "AttentionListRequest": schema_for!(meerkat_workgraph::AttentionListRequest),
        "AttentionListResult": schema_for!(meerkat_workgraph::AttentionListResult),
        "AttentionContinuityVerdict": schema_for!(meerkat_workgraph::AttentionContinuityVerdict),
        "AttentionContinuityView": schema_for!(meerkat_workgraph::AttentionContinuityView),
        "AttentionLedgerEvidence": schema_for!(meerkat_workgraph::AttentionLedgerEvidence),
        "AttentionWitnessView": schema_for!(meerkat_workgraph::AttentionWitnessView),
        "AttentionMarkedByView": schema_for!(meerkat_workgraph::AttentionMarkedByView),
        "AttentionReconciliationView": schema_for!(meerkat_workgraph::AttentionReconciliationView),
        "AttentionStartPass": schema_for!(meerkat_workgraph::AttentionStartPass),
        "AttentionStartPassDecision": schema_for!(meerkat_workgraph::AttentionStartPassDecision),
        "AttentionStartPassNotRunReason": schema_for!(meerkat_workgraph::AttentionStartPassNotRunReason),
        "AttentionTurnStarts": schema_for!(meerkat_workgraph::AttentionTurnStarts),
        "AttentionWeighingRecordValue": schema_for!(meerkat_workgraph::AttentionWeighingRecordValue),
        "AttentionWeighingVerdictValue": schema_for!(meerkat_workgraph::AttentionWeighingVerdictValue),
        "AttentionWeighingView": schema_for!(meerkat_workgraph::AttentionWeighingView),
        "AttentionPauseRequest": schema_for!(meerkat_workgraph::AttentionPauseRequest),
        "AttentionResumeRequest": schema_for!(meerkat_workgraph::AttentionResumeRequest),
        "AttentionContextProjection": schema_for!(meerkat_workgraph::AttentionContextProjection),
        "AttentionProjectionPolicy": schema_for!(meerkat_workgraph::AttentionProjectionPolicy),
        "AttentionProjectionRequest": schema_for!(meerkat_workgraph::AttentionProjectionRequest),
        "AttentionProjectionResult": schema_for!(meerkat_workgraph::AttentionProjectionResult),
        "AttentionProjectionText": schema_for!(meerkat_workgraph::AttentionProjectionText),
        "AttentionReassignRequest": schema_for!(meerkat_workgraph::AttentionReassignRequest),
        "AttentionReassignResult": schema_for!(meerkat_workgraph::AttentionReassignResult),
        "GoalAttentionTarget": schema_for!(meerkat_workgraph::GoalAttentionTarget),
        "GoalConfirmRequest": schema_for!(meerkat_workgraph::GoalConfirmRequest),
        "GoalConfirmResult": schema_for!(meerkat_workgraph::GoalConfirmResult),
        "GoalCreateRequest": schema_for!(meerkat_workgraph::GoalCreateRequest),
        "GoalCreateResult": schema_for!(meerkat_workgraph::GoalCreateResult),
        "GoalRequestCloseRequest": schema_for!(meerkat_workgraph::GoalRequestCloseRequest),
        "GoalRequestCloseResult": schema_for!(meerkat_workgraph::GoalRequestCloseResult),
        "GoalTerminalStatus": schema_for!(meerkat_workgraph::GoalTerminalStatus),
        "GoalStatusRequest": schema_for!(meerkat_workgraph::GoalStatusRequest),
        // The goal status answer on the wire: the released members and the
        // four optional attention members, under the released name.
        "GoalStatusResult": schema_for!(meerkat_workgraph::GoalAttentionStatus),
        "PolicyEscalateRequest": schema_for!(meerkat_workgraph::PolicyEscalateRequest),
        "PublicGoalCompletionPolicy": schema_for!(meerkat_workgraph::PublicGoalCompletionPolicy),
        "PublicGoalCreateRequest": schema_for!(meerkat_workgraph::PublicGoalCreateRequest),
        "PublicGoalRequestCloseRequest": schema_for!(meerkat_workgraph::PublicGoalRequestCloseRequest),
        "ProjectedAttentionAuthority": schema_for!(meerkat_workgraph::ProjectedAttentionAuthority),
        "WorkAttentionBinding": schema_for!(meerkat_workgraph::WorkAttentionBinding),
        "WorkAttentionBindingId": schema_for!(meerkat_workgraph::WorkAttentionBindingId),
        "WorkAttentionMode": schema_for!(meerkat_workgraph::WorkAttentionMode),
        "WorkAttentionStatus": schema_for!(meerkat_workgraph::WorkAttentionStatus),
        "WorkAttentionTarget": schema_for!(meerkat_workgraph::WorkAttentionTarget),
        "WorkCompletionPolicy": schema_for!(meerkat_workgraph::WorkCompletionPolicy),
        "WorkItem": schema_for!(meerkat_workgraph::WorkItem),
        "WorkItemRef": schema_for!(meerkat_workgraph::WorkItemRef),
        // The typed read of waits (`workgraph/waits`): its request, its
        // answer, one row of it, and the five words a row holds (what a
        // wait waits for and over what, how it stands, what ended it, and
        // how a wake stands).
        "WorkWaitCondition": schema_for!(meerkat_workgraph::WorkWaitCondition),
        "WorkWaitEndedBy": schema_for!(meerkat_workgraph::WorkWaitEndedBy),
        "WorkWaitOn": schema_for!(meerkat_workgraph::WorkWaitOn),
        "WorkWaitState": schema_for!(meerkat_workgraph::WorkWaitState),
        "WorkWaitStatusPage": schema_for!(meerkat_workgraph::WorkWaitStatusPage),
        "WorkWaitStatusRequest": schema_for!(meerkat_workgraph::WorkWaitStatusRequest),
        "WorkWaitStatusRow": schema_for!(meerkat_workgraph::WorkWaitStatusRow),
        "WorkWaitWakeState": schema_for!(meerkat_workgraph::WorkWaitWakeState),
        "WorkGraphSnapshot": schema_for!(meerkat_workgraph::WorkGraphSnapshot),
        "WorkGraphItemsResponse": schema_for!(meerkat_workgraph::WorkGraphItemsResponse),
        "WorkGraphEventsResponse": schema_for!(meerkat_workgraph::WorkGraphEventsResponse),
        // The event page answer with what the store recorded beside each
        // event: the answer `workgraph/events` sends. Its definitions hold
        // `WorkGraphEventRecord`, as the entry above holds `WorkGraphEvent`;
        // a reader of the entry above reads past the record's two members.
        "WorkGraphFeedPage": schema_for!(meerkat_workgraph::WorkGraphFeedPage),
        // A work item's targets, carried beside the released item and
        // request types: the released names above are unchanged, and the
        // objects that hold a target are these.
        "WorkItemTargets": schema_for!(meerkat_workgraph::WorkItemTargets),
        "WorkItemTargetsUpdate": schema_for!(meerkat_workgraph::WorkItemTargetsUpdate),
        "WorkFinishByUpdate": schema_for!(meerkat_workgraph::WorkFinishByUpdate),
        "WorkWaitNote": schema_for!(meerkat_workgraph::WorkWaitNote),
        "WorkWaitNoteUpdate": schema_for!(meerkat_workgraph::WorkWaitNoteUpdate),
        "WorkItemView": schema_for!(meerkat_workgraph::WorkItemView),
        "WorkGoalView": schema_for!(meerkat_workgraph::WorkGoalView),
        "WorkGraphItemViewsResponse": schema_for!(meerkat_workgraph::WorkGraphItemViewsResponse),
        "WorkGraphSnapshotView": schema_for!(meerkat_workgraph::WorkGraphSnapshotView),
        "CreateWorkItemWithTargets": schema_for!(meerkat_workgraph::CreateWorkItemWithTargets),
        "UpdateWorkItemWithTargets": schema_for!(meerkat_workgraph::UpdateWorkItemWithTargets),
        "GoalCreateWithTargets": schema_for!(meerkat_workgraph::GoalCreateWithTargets),
        "PublicGoalCreateWithTargets": schema_for!(meerkat_workgraph::PublicGoalCreateWithTargets),
        // Work orders: what a party reads of an order
        // (`workgraph/orders/get`), the page `workgraph/orders/list`
        // answers, the refusal a caller may see with the error data that
        // carries it, and the ledger entry's kind (the one order vocabulary
        // the SDKs read tolerantly). The stored order record and its ledger
        // entry have no schema here: neither has a wire form.
        "WorkOrderRead": schema_for!(meerkat_workgraph::WorkOrderRead),
        "WorkOrdersResult": schema_for!(crate::wire::WorkOrdersResult),
        "WireWorkOrderRefusal": schema_for!(crate::wire::WireWorkOrderRefusal),
        "WorkOrderErrorData": schema_for!(crate::wire::WorkOrderErrorData),
        "WorkOrderEventKind": schema_for!(meerkat_workgraph::WorkOrderEventKind),
        // The responsibility register: what a party reads of a
        // responsibility (`workgraph/register/read`, the document the tool
        // `workgraph_register_read` answers), and the refusal a caller may
        // see with the error data that carries it. Input returns a keyed
        // outcome. Internal ledger entries stay private.
        "WorkRegisterOutcome": schema_for!(meerkat_workgraph::WorkRegisterOutcome),
        "WorkRegisterCitation": schema_for!(crate::wire::WorkRegisterCitation),
        "WorkRegisterReadback": schema_for!(meerkat_workgraph::WorkRegisterReadback),
        "WireWorkRegisterRefusal": schema_for!(crate::wire::WireWorkRegisterRefusal),
        "WorkRegisterErrorData": schema_for!(crate::wire::WorkRegisterErrorData),
        // Phase 4c — auth-binding wire types.
        "WireAuthBindingRef": schema_for!(crate::wire::WireAuthBindingRef),
        "WireBackendProfile": schema_for!(crate::wire::WireBackendProfile),
        "WireAuthProfile": schema_for!(crate::wire::WireAuthProfile),
        "WireProviderBinding": schema_for!(crate::wire::WireProviderBinding),
        "WireRealmConnectionSet": schema_for!(crate::wire::WireRealmConnectionSet),
        "WireBindingIdentity": schema_for!(crate::wire::WireBindingIdentity),
        "WireAuthProfileCreated": schema_for!(crate::wire::WireAuthProfileCreated),
        "WireAuthProfileDetail": schema_for!(crate::wire::WireAuthProfileDetail),
        "WireAuthProfileCleared": schema_for!(crate::wire::WireAuthProfileCleared),
        "WireLoginStart": schema_for!(crate::wire::WireLoginStart),
        "WireLoginReady": schema_for!(crate::wire::WireLoginReady),
        "WireMcpAuthTarget": schema_for!(crate::wire::WireMcpAuthTarget),
        "WireMcpAccountSelection": schema_for!(crate::wire::WireMcpAccountSelection),
        "WireMcpAccountVerification": schema_for!(crate::wire::WireMcpAccountVerification),
        "WireLoginCancelled": schema_for!(crate::wire::WireLoginCancelled),
        "WireMcpAuthStatus": schema_for!(crate::wire::WireMcpAuthStatus),
        "WireMcpAuthAttempt": schema_for!(crate::wire::WireMcpAuthAttempt),
        "WireMcpLoggedOut": schema_for!(crate::wire::WireMcpLoggedOut),
        "WireAuthLogoutResult": schema_for!(crate::wire::WireAuthLogoutResult),
        "WireConnectorAuthTarget": schema_for!(crate::wire::WireConnectorAuthTarget),
        "WireConnectorSlot": schema_for!(crate::wire::WireConnectorSlot),
        "WireConnectorAccountSelection": schema_for!(crate::wire::WireConnectorAccountSelection),
        "WireConnectorVerifiedAccount": schema_for!(crate::wire::WireConnectorVerifiedAccount),
        "WireScopeEvidence": schema_for!(crate::wire::WireScopeEvidence),
        "WireAuthErrorReason": schema_for!(crate::wire::WireAuthErrorReason),
        "WireAuthErrorData": schema_for!(crate::wire::WireAuthErrorData),
        "WireAuthErrorDetail": schema_for!(crate::wire::WireAuthErrorDetail),
        "WireAuthErrorBody": schema_for!(crate::wire::WireAuthErrorBody),
        "WireConnectorAuthStatus": schema_for!(crate::wire::WireConnectorAuthStatus),
        "WireAuthStatusResult": schema_for!(crate::wire::WireAuthStatusResult),
        "WireDeviceStart": schema_for!(crate::wire::WireDeviceStart),
        "WireDeviceCompleteResult": schema_for!(crate::wire::WireDeviceCompleteResult),
        "WireProvisionApiKeyResult": schema_for!(crate::wire::WireProvisionApiKeyResult),
        "WireRealmSummary": schema_for!(crate::wire::WireRealmSummary),
        "WireRealmList": schema_for!(crate::wire::WireRealmList),
        "WireAuthProfilesList": schema_for!(crate::wire::WireAuthProfilesList),
        "WireAuthStatus": schema_for!(crate::wire::WireAuthStatus),
        "WireAuthStatusDetail": schema_for!(crate::wire::WireAuthStatusDetail),
        "WireAuthError": schema_for!(crate::wire::WireAuthError),
        "SkillEntry": schema_for!(crate::wire::SkillEntry),
        "SkillListResponse": schema_for!(crate::wire::SkillListResponse),
        "SkillInspectResponse": schema_for!(crate::wire::SkillInspectResponse),
        "BridgeAck": schema_for!(crate::wire::BridgeAck),
        "BridgeBindPayload": schema_for!(crate::wire::BridgeBindPayload),
        "BridgeBindResponse": schema_for!(crate::wire::BridgeBindResponse),
        "BridgeBootstrapToken": schema_for!(crate::wire::supervisor_bridge::BridgeBootstrapToken),
        "BridgeCapabilities": schema_for!(crate::wire::BridgeCapabilities),
        "BridgeCommand": schema_for!(crate::wire::BridgeCommand),
        "BridgeDeliveryOutcome": schema_for!(crate::wire::BridgeDeliveryOutcome),
        "BridgeDeliveryPayload": schema_for!(crate::wire::BridgeDeliveryPayload),
        "BridgeDeliveryRejectionCause": schema_for!(crate::wire::BridgeDeliveryRejectionCause),
        "BridgeDeliveryResponse": schema_for!(crate::wire::BridgeDeliveryResponse),
        "BridgeDestroyResponse": schema_for!(crate::wire::BridgeDestroyResponse),
        "BridgeDirectMemberFence": schema_for!(crate::wire::BridgeDirectMemberFence),
        "BridgeDirectMemberFenceEvidence": schema_for!(crate::wire::BridgeDirectMemberFenceEvidence),
        "BridgeDirectMemberIncarnation": schema_for!(crate::wire::BridgeDirectMemberIncarnation),
        "BridgeDirectRuntimeSessionToken": schema_for!(crate::wire::BridgeDirectRuntimeSessionToken),
        "BridgeHardCancelPayload": schema_for!(crate::wire::BridgeHardCancelPayload),
        "BridgeMemberRuntimeState": schema_for!(crate::wire::BridgeMemberRuntimeState),
        "BridgeMobPeerOverlayHandoff": schema_for!(crate::wire::BridgeMobPeerOverlayHandoff),
        "BridgeObservationResponse": schema_for!(crate::wire::BridgeObservationResponse),
        "BridgePeerConnectivity": schema_for!(crate::wire::BridgePeerConnectivity),
        "BridgePeerSpec": schema_for!(crate::wire::BridgePeerSpec),
        "BridgePeerWiringPayload": schema_for!(crate::wire::BridgePeerWiringPayload),
        "BridgeProtocolVersion": schema_for!(crate::wire::BridgeProtocolVersion),
        "BridgeRejectionCause": schema_for!(crate::wire::supervisor_bridge::BridgeRejectionCause),
        "BridgeReply": schema_for!(crate::wire::BridgeReply),
        "BridgeRetireOutcome": schema_for!(crate::wire::BridgeRetireOutcome),
        "BridgeRetirePayload": schema_for!(crate::wire::BridgeRetirePayload),
        "BridgeRetireResponse": schema_for!(crate::wire::BridgeRetireResponse),
        "BridgeSupervisorDelivery": schema_for!(crate::wire::BridgeSupervisorDelivery),
        "BridgeSupervisorPayload": schema_for!(crate::wire::BridgeSupervisorPayload),
        "BridgeEventCursor": schema_for!(crate::wire::BridgeEventCursor),
        "BridgeHostBindPayload": schema_for!(crate::wire::BridgeHostBindPayload),
        "BridgeHostBindResponse": schema_for!(crate::wire::BridgeHostBindResponse),
        "BridgeHostBootstrapProof": schema_for!(crate::wire::BridgeHostBootstrapProof),
        "BridgeHostMemberRecord": schema_for!(crate::wire::BridgeHostMemberRecord),
        "BridgeHostRebindPayload": schema_for!(crate::wire::BridgeHostRebindPayload),
        "BridgeHostReboundResponse": schema_for!(crate::wire::BridgeHostReboundResponse),
        "BridgeHostRuntimeIncarnation": schema_for!(crate::wire::BridgeHostRuntimeIncarnation),
        "BridgeHostStatusPayload": schema_for!(crate::wire::BridgeHostStatusPayload),
        "BridgeHostStatusResponse": schema_for!(crate::wire::BridgeHostStatusResponse),
        "BridgeLiveChannelPayload": schema_for!(crate::wire::BridgeLiveChannelPayload),
        "BridgeLiveControlOutcome": schema_for!(crate::wire::BridgeLiveControlOutcome),
        "BridgeLiveControlPayload": schema_for!(crate::wire::BridgeLiveControlPayload),
        "BridgeLiveControlVerb": schema_for!(crate::wire::BridgeLiveControlVerb),
        "BridgeLiveControlledResponse": schema_for!(crate::wire::BridgeLiveControlledResponse),
        "BridgeLiveOpenPayload": schema_for!(crate::wire::BridgeLiveOpenPayload),
        "BridgeLiveOpenedResponse": schema_for!(crate::wire::BridgeLiveOpenedResponse),
        "BridgeLiveStatusPayload": schema_for!(crate::wire::BridgeLiveStatusPayload),
        "BridgeMaterializePayload": schema_for!(crate::wire::BridgeMaterializePayload),
        "BridgeMaterializedResponse": schema_for!(crate::wire::BridgeMaterializedResponse),
        "BridgeMemberEventsPage": schema_for!(crate::wire::BridgeMemberEventsPage),
        "BridgeMemberHistoryPage": schema_for!(crate::wire::BridgeMemberHistoryPage),
        "BridgeMemberOperatorPayload": schema_for!(crate::wire::BridgeMemberOperatorPayload),
        "BridgeMemberReleasedResponse": schema_for!(crate::wire::BridgeMemberReleasedResponse),
        "BridgePeerTrustPayload": schema_for!(crate::wire::BridgePeerTrustPayload),
        "BridgePollEventsPayload": schema_for!(crate::wire::BridgePollEventsPayload),
        "BridgeReadHistoryPayload": schema_for!(crate::wire::BridgeReadHistoryPayload),
        "BridgeReleasePayload": schema_for!(crate::wire::BridgeReleasePayload),
        "BridgeTurnCorrelation": schema_for!(crate::wire::BridgeTurnCorrelation),
        "BridgeTurnDirective": schema_for!(crate::wire::BridgeTurnDirective),
        "BridgeTurnOutcomeRecord": schema_for!(crate::wire::BridgeTurnOutcomeRecord),
        "ConnectionTargetErrorKind": schema_for!(crate::wire::ConnectionTargetErrorKind),
        "ForkInstructionRefusal": schema_for!(meerkat_core::ForkInstructionRefusal),
        "ForkInstructionRefusalCause": schema_for!(meerkat_core::ForkInstructionRefusalCause),
        "MaterializeLaunchMode": schema_for!(crate::wire::MaterializeLaunchMode),
        "MaterializeLaunchOutcome": schema_for!(crate::wire::MaterializeLaunchOutcome),
        "MemberBuildRejection": schema_for!(crate::wire::MemberBuildRejection),
        "MemberEventCursor": schema_for!(crate::wire::MemberEventCursor),
        "MemberOperatorOp": schema_for!(crate::wire::MemberOperatorOp),
        "MemberOperatorOutcome": schema_for!(crate::wire::MemberOperatorOutcome),
        "MemberOperatorReply": schema_for!(crate::wire::MemberOperatorReply),
        "MemberOperatorSpawnSpec": schema_for!(crate::wire::MemberOperatorSpawnSpec),
        "MemberSessionDisposal": schema_for!(crate::wire::MemberSessionDisposal),
        "RuntimeReleaseCause": schema_for!(crate::wire::RuntimeReleaseCause),
        "WireFlowTurnOutcome": schema_for!(crate::wire::WireFlowTurnOutcome),
        "WireHostBindingDescriptor": schema_for!(crate::wire::WireHostBindingDescriptor),
        "WireHostBindingDescriptorKind": schema_for!(crate::wire::WireHostBindingDescriptorKind),
        "WireOpaqueJson": schema_for!(crate::wire::WireOpaqueJson),
        "WireEventRow": schema_for!(crate::wire::WireEventRow),
        "WireHistoryRow": schema_for!(crate::wire::WireHistoryRow),
        "PortableDefinitionExtract": schema_for!(crate::wire::PortableDefinitionExtract),
        "PortableMcpDecl": schema_for!(crate::wire::PortableMcpDecl),
        "PortableMemberSpec": schema_for!(crate::wire::PortableMemberSpec),
        "PortableProfile": schema_for!(crate::wire::PortableProfile),
        "PortableSkillSource": schema_for!(crate::wire::PortableSkillSource),
        "PortableSpawnOverlay": schema_for!(crate::wire::PortableSpawnOverlay),
        "PortableSystemPrompt": schema_for!(crate::wire::PortableSystemPrompt),
        "PortableToolConfig": schema_for!(crate::wire::PortableToolConfig),
        "WireMobToolAuthorityContext": schema_for!(crate::wire::WireMobToolAuthorityContext),
        "WireMobToolCallerProvenance": schema_for!(crate::wire::WireMobToolCallerProvenance),
        "WireNonPortableResourceKind": schema_for!(crate::wire::WireNonPortableResourceKind),
        "WireResolvedToolAccessPolicy": schema_for!(crate::wire::WireResolvedToolAccessPolicy),
        "WireSecretBearingFieldKind": schema_for!(crate::wire::WireSecretBearingFieldKind),
        "WireSpawnContinuityIntent": schema_for!(crate::wire::WireSpawnContinuityIntent),
        "WireControlScope": schema_for!(crate::wire::WireControlScope),
        "WireGrantRecord": schema_for!(crate::wire::WireGrantRecord),
        "WireHostBindPhase": schema_for!(crate::wire::WireHostBindPhase),
        "WireHostCapabilityFlags": schema_for!(crate::wire::WireHostCapabilityFlags),
        "WireHostRef": schema_for!(crate::wire::WireHostRef),
        "WireMemberHistoryPageBody": schema_for!(crate::wire::WireMemberHistoryPageBody),
        "WireMemberLifecycleCapabilities": schema_for!(crate::wire::WireMemberLifecycleCapabilities),
        "WireProjectionProvenance": schema_for!(crate::wire::WireProjectionProvenance),
        "WireReachability": schema_for!(crate::wire::WireReachability),
        "WireRouteInstallObligation": schema_for!(crate::wire::WireRouteInstallObligation),
        "WireExternalRouteInstallObligation": schema_for!(crate::wire::WireExternalRouteInstallObligation),
        "WireScopeDeniedDetail": schema_for!(crate::wire::WireScopeDeniedDetail),
        "WireHostUnavailableDetail": schema_for!(crate::wire::WireHostUnavailableDetail),
        "WireInputAdmissionErrorDetail": schema_for!(crate::wire::WireInputAdmissionErrorDetail),
        "WireControllerReadinessFailure": schema_for!(crate::wire::WireControllerReadinessFailure),
        "WireCredentialUseDisposition": schema_for!(crate::wire::WireCredentialUseDisposition),
        "WireStaleCursorDetail": schema_for!(crate::wire::WireStaleCursorDetail),
        "WireStaleFenceDetail": schema_for!(crate::wire::WireStaleFenceDetail),
        "WireStaleDeliveryScopeDetail": schema_for!(crate::wire::WireStaleDeliveryScopeDetail),
        "MobBindHostResult": schema_for!(crate::wire::MobBindHostResult),
        "MobGrantScopesResult": schema_for!(crate::wire::MobGrantScopesResult),
        "MobGrantsResult": schema_for!(crate::wire::MobGrantsResult),
        "MobHardCancelResult": schema_for!(crate::wire::MobHardCancelResult),
        "MobHostStatus": schema_for!(crate::wire::MobHostStatus),
        "MobHostsResult": schema_for!(crate::wire::MobHostsResult),
        "MobMemberHistoryResult": schema_for!(crate::wire::MobMemberHistoryResult),
        "MobRevokeHostResult": schema_for!(crate::wire::MobRevokeHostResult),
        "MobRevokeScopesResult": schema_for!(crate::wire::MobRevokeScopesResult),
        "MobRouteInstallsResult": schema_for!(crate::wire::MobRouteInstallsResult),
        "BridgeSupervisorRotationObservation": schema_for!(crate::wire::BridgeSupervisorRotationObservation),
        "BridgeSupervisorRotationObserve": schema_for!(crate::wire::BridgeSupervisorRotationObserve),
        "BridgeSupervisorRotationOperationReceipt": schema_for!(crate::wire::BridgeSupervisorRotationOperationReceipt),
        "BridgeSupervisorRotationPendingPhase": schema_for!(crate::wire::BridgeSupervisorRotationPendingPhase),
        "BridgeSupervisorRotationRejectionCause": schema_for!(crate::wire::BridgeSupervisorRotationRejectionCause),
        "BridgeSupervisorRotationRejectionReceipt": schema_for!(crate::wire::BridgeSupervisorRotationRejectionReceipt),
        "BridgeSupervisorRotationState": schema_for!(crate::wire::BridgeSupervisorRotationState),
        "BridgeSupervisorRotationSubmit": schema_for!(crate::wire::BridgeSupervisorRotationSubmit),
        "BridgeSupervisorRotationTargetReceipt": schema_for!(crate::wire::BridgeSupervisorRotationTargetReceipt),
        "SupervisorRotationOperationId": schema_for!(crate::wire::SupervisorRotationOperationId),
        "CommsChecksumTokenParams": schema_for!(crate::wire::CommsChecksumTokenParams),
        "CommsChecksumTokenResult": schema_for!(crate::wire::CommsChecksumTokenResult),
        "CommsChecksumTokenResultIntent": schema_for!(crate::wire::CommsChecksumTokenResultIntent),
        "CommsCommandRequest": schema_for!(crate::wire::CommsCommandRequest),
        "CommsPeerLifecycleParams": schema_for!(crate::wire::CommsPeerLifecycleParams),
        "CommsPeerRequestIntent": schema_for!(crate::wire::CommsPeerRequestIntent),
        "CommsPeerRequestParams": schema_for!(crate::wire::CommsPeerRequestParams),
        "CommsPeerResponseResult": schema_for!(crate::wire::CommsPeerResponseResult),
        "CommsSendResult": schema_for!(crate::wire::CommsSendResult),
        "CommsSendErrorData": schema_for!(crate::wire::CommsSendErrorData),
        "PeerId": schema_for!(crate::wire::PeerId),
        "PeerName": schema_for!(crate::wire::WireCommsPeerName),
        "PeerTransport": schema_for!(crate::wire::PeerTransport),
        "PeerAddress": schema_for!(crate::wire::PeerAddress),
        "PeerDirectorySource": schema_for!(crate::wire::PeerDirectorySource),
        "PeerSendability": schema_for!(crate::wire::PeerSendability),
        "PeerCapabilitySet": schema_for!(crate::wire::PeerCapabilitySet),
        "PeerDirectoryEntry": schema_for!(crate::wire::PeerDirectoryEntry),
        "PeerDirectoryListing": schema_for!(crate::wire::PeerDirectoryListing),
        "CommsPeersResult": schema_for!(crate::wire::CommsPeersResult),
        "AgentEventEnvelope": schema_for!(meerkat_core::EventEnvelope<meerkat_core::AgentEvent>),
        "SessionStreamOpenResult": schema_for!(crate::wire::SessionStreamOpenResult),
        "SessionStreamCloseResult": schema_for!(crate::wire::SessionStreamCloseResult),
        // RPC method result types previously declared handler-local in
        // meerkat-rpc (catalog named them; no schema was emitted).
        "ListSessionsResult": schema_for!(crate::wire::ListSessionsResult),
        "InjectSystemContextResult": schema_for!(crate::wire::InjectSystemContextResult),
        "DeferredCreateResult": schema_for!(crate::wire::DeferredCreateResult),
        "ScheduleToolsResult": schema_for!(crate::wire::ScheduleToolsResult),
        "CallbackToolDefinition": schema_for!(crate::wire::CallbackToolDefinition),
        "ToolsRegisterResult": schema_for!(crate::wire::ToolsRegisterResult),
        "InterruptResult": schema_for!(crate::wire::InterruptResult),
        "StopRunResult": schema_for!(crate::wire::StopRunResult),
        "WireRunStopReceipt": schema_for!(crate::wire::WireRunStopReceipt),
        "WireRunStopContributor": schema_for!(crate::wire::WireRunStopContributor),
        "WireRunStopCompletion": schema_for!(crate::wire::WireRunStopCompletion),
        "WireInputTerminalOutcome": schema_for!(crate::wire::runtime::WireInputTerminalOutcome),
        "MobStopMemberRunResult": schema_for!(crate::wire::MobStopMemberRunResult),
        "CompactSessionResult": schema_for!(crate::wire::CompactSessionResult),
        "MobCompactMemberResult": schema_for!(crate::wire::MobCompactMemberResult),
        "WireCompactionRequestOutcome": schema_for!(crate::wire::WireCompactionRequestOutcome),
        "RecallInputResult": schema_for!(crate::wire::RecallInputResult),
        "WireQueuedInputRecall": schema_for!(crate::wire::WireQueuedInputRecall),
        "ConfigEnvelope": schema_for!(meerkat_core::ConfigEnvelope),
        "ConfigSetParams": schema_for!(crate::wire::ConfigSetParams),
        "ConfigPatchParams": schema_for!(crate::wire::ConfigPatchParams),
        "ServerCapabilities": schema_for!(crate::wire::ServerCapabilities),
        "ConfigWriteResult": schema_for!(crate::wire::ConfigWriteResult),
        "WorkItemsResult": schema_for!(crate::wire::WorkItemsResult),
        "WorkEventsResult": schema_for!(crate::wire::WorkEventsResult),
        "WirePromptInput": schema_for!(crate::wire::WirePromptInput),
        "ApprovalRecord": schema_for!(crate::wire::ApprovalRecord),
        "ApprovalListResult": schema_for!(crate::wire::ApprovalListResult),
        "ArtifactRecord": schema_for!(meerkat_core::ArtifactRecord),
        "ArtifactListResult": schema_for!(crate::wire::ArtifactListResult),
        "ArtifactDownloadResult": schema_for!(crate::wire::ArtifactDownloadResult),
        "BlobPayload": schema_for!(meerkat_core::BlobPayload),
        "EventsLatestCursorResult": schema_for!(crate::wire::EventsLatestCursorResult),
        "EventsListSinceResult": schema_for!(crate::wire::EventsListSinceResult),
        "EventsSnapshotResult": schema_for!(crate::wire::EventsSnapshotResult),
        "Schedule": schema_for!(crate::wire::ScheduleAnswer),
        "WireGrantGatedTools": schema_for!(crate::wire::WireGrantGatedTools),
        "WireToolGrantSubject": schema_for!(crate::wire::WireToolGrantSubject),
        "WireToolGrantTarget": schema_for!(crate::wire::WireToolGrantTarget),
        "WireToolGrantIssuer": schema_for!(crate::wire::WireToolGrantIssuer),
        "WireToolGrantScope": schema_for!(crate::wire::WireToolGrantScope),
        "WireToolGrantStatus": schema_for!(crate::wire::WireToolGrantStatus),
        "WireToolGrantExpiryDriver": schema_for!(crate::wire::WireToolGrantExpiryDriver),
        "WireToolGrantRefusalKind": schema_for!(crate::wire::WireToolGrantRefusalKind),
        "WireToolGrantAuditEvent": schema_for!(crate::wire::WireToolGrantAuditEvent),
        "WireToolGrantApplies": schema_for!(crate::wire::WireToolGrantApplies),
        "WireToolGrantGateEntries": schema_for!(crate::wire::WireToolGrantGateEntries),
        "WireToolGrantGateView": schema_for!(crate::wire::WireToolGrantGateView),
        "WireMemberToolGrantGate": schema_for!(crate::wire::WireMemberToolGrantGate),
        "WireToolGrant": schema_for!(crate::wire::WireToolGrant),
        "WireUnreadableToolGrant": schema_for!(crate::wire::WireUnreadableToolGrant),
        "WireToolGrantAuditRow": schema_for!(crate::wire::WireToolGrantAuditRow),
        "WireUnreadableToolGrantAuditRow": schema_for!(crate::wire::WireUnreadableToolGrantAuditRow),
        "GrantToolResult": schema_for!(crate::wire::GrantToolResult),
        "RequestToolGrantResult": schema_for!(crate::wire::RequestToolGrantResult),
        "RevokeToolGrantResult": schema_for!(crate::wire::RevokeToolGrantResult),
        "ListToolGrantsResult": schema_for!(crate::wire::ListToolGrantsResult),
        "ToolGrantAuditResult": schema_for!(crate::wire::ToolGrantAuditResult),
        // Operator instructions: the refusal data, the status vocabulary and
        // the write and status results.
        "InstructionSetErrorCode": schema_for!(meerkat_core::InstructionSetErrorCode),
        "InstructionSetErrorData": schema_for!(crate::wire::InstructionSetErrorData),
        "InstructionEffect": schema_for!(meerkat_core::InstructionEffect),
        "InstructionEntryKind": schema_for!(meerkat_core::InstructionEntryKind),
        "WireInstructionTarget": schema_for!(crate::wire::WireInstructionTarget),
        "WireMobInstructionDisposition": schema_for!(crate::wire::WireMobInstructionDisposition),
        "WireSessionInstructionDisposition": schema_for!(crate::wire::WireSessionInstructionDisposition),
        "WireInstructionPendingReason": schema_for!(crate::wire::WireInstructionPendingReason),
        "WireInstructionBlockReason": schema_for!(crate::wire::WireInstructionBlockReason),
        "WireInstructionResidency": schema_for!(crate::wire::WireInstructionResidency),
        "WireInstructionLowering": schema_for!(crate::wire::WireInstructionLowering),
        "WireInstructionSlotView": schema_for!(crate::wire::WireInstructionSlotView),
        "WireInstructionEffectiveSlot": schema_for!(crate::wire::WireInstructionEffectiveSlot),
        "WireInstructionSlotState": schema_for!(crate::wire::WireInstructionSlotState),
        "WireInstructionRecord": schema_for!(crate::wire::WireInstructionRecord),
        "WireMemberInstructionSlot": schema_for!(crate::wire::WireMemberInstructionSlot),
        "WireMemberInstructionDeliveryState": schema_for!(crate::wire::WireMemberInstructionDeliveryState),
        "WireMemberInstructionDelivery": schema_for!(crate::wire::WireMemberInstructionDelivery),
        "WireInstructionEffectiveRead": schema_for!(crate::wire::WireInstructionEffectiveRead),
        "WireMemberInstructionStatus": schema_for!(crate::wire::WireMemberInstructionStatus),
        "WireInstructionTargetOwner": schema_for!(crate::wire::WireInstructionTargetOwner),
        "WireSessionInstructionSlot": schema_for!(crate::wire::WireSessionInstructionSlot),
        "SessionInstructionWriteResult": schema_for!(crate::wire::SessionInstructionWriteResult),
        "SessionInstructionStatusResult": schema_for!(crate::wire::SessionInstructionStatusResult),
        "WireNoActionRecord": schema_for!(crate::wire::WireNoActionRecord),
        "SessionNoActionRecordResult": schema_for!(crate::wire::SessionNoActionRecordResult),
        "WireGuidanceStatus": schema_for!(crate::wire::WireGuidanceStatus),
        "WireGuidanceRoad": schema_for!(crate::wire::WireGuidanceRoad),
        "WireGuidanceReason": schema_for!(crate::wire::WireGuidanceReason),
        "WireSessionGuidance": schema_for!(crate::wire::WireSessionGuidance),
        "SessionGuidanceStatusResult": schema_for!(crate::wire::SessionGuidanceStatusResult),
        "MobInstructionWriteResult": schema_for!(crate::wire::MobInstructionWriteResult),
        "MobInstructionStatusResult": schema_for!(crate::wire::MobInstructionStatusResult),
        "WireDecisionPhase": schema_for!(crate::wire::WireDecisionPhase),
        "WireDecisionStage": schema_for!(crate::wire::WireDecisionStage),
        "WireDecisionNoticeState": schema_for!(crate::wire::WireDecisionNoticeState),
        "WireDecisionTier": schema_for!(crate::wire::WireDecisionTier),
        "WireDecisionAssurance": schema_for!(crate::wire::WireDecisionAssurance),
        "WireDecisionReviewVerdict": schema_for!(crate::wire::WireDecisionReviewVerdict),
        "WireCanonicalPart": schema_for!(crate::wire::WireCanonicalPart),
        "WirePresentationAudience": schema_for!(crate::wire::WirePresentationAudience),
        "WirePresentationLink": schema_for!(crate::wire::WirePresentationLink),
        "WirePresentationRecord": schema_for!(crate::wire::WirePresentationRecord),
        "WireAskUserAnswer": schema_for!(crate::wire::WireAskUserAnswer),
        "WireAskUserQuestionAnswer": schema_for!(crate::wire::WireAskUserQuestionAnswer),
        "WireDecisionAnswer": schema_for!(crate::wire::WireDecisionAnswer),
        "WireDecisionEvidence": schema_for!(crate::wire::WireDecisionEvidence),
        "WireDecisionOutcome": schema_for!(crate::wire::WireDecisionOutcome),
        "WireDecisionEffect": schema_for!(crate::wire::WireDecisionEffect),
        "WireDecision": schema_for!(crate::wire::WireDecision),
        "WireUnreadableDecision": schema_for!(crate::wire::WireUnreadableDecision),
        "WireDecisionRefusal": schema_for!(crate::wire::WireDecisionRefusal),
        "WireDecisionErrorData": schema_for!(crate::wire::WireDecisionErrorData),
        "DecisionListResult": schema_for!(crate::wire::DecisionListResult),
        "DecisionResult": schema_for!(crate::wire::DecisionResult),
        "DecisionRenderingResult": schema_for!(crate::wire::DecisionRenderingResult),
        "WireDecisionNoticeEvent": schema_for!(crate::wire::WireDecisionNoticeEvent),
        "WireDecisionNoticePresentation": schema_for!(crate::wire::WireDecisionNoticePresentation),
        "WireDecisionNotice": schema_for!(crate::wire::WireDecisionNotice),
    });
    write_pretty_json(output_dir.join("wire-types.json"), &wire_types)?;

    // Params (only contracts-owned param types)
    let params = serde_json::json!({
        "CoreCreateParams": schema_for!(crate::wire::CoreCreateParams),
        "HelpRequest": schema_for!(crate::wire::HelpRequest),
        "CommsParams": schema_for!(crate::wire::CommsParams),
        "SkillsParams": schema_for!(crate::wire::SkillsParams),
        "McpAddParams": schema_for!(crate::wire::McpAddParams),
        "McpRemoveParams": schema_for!(crate::wire::McpRemoveParams),
        "McpReloadParams": schema_for!(crate::wire::McpReloadParams),
        "MobCreateParams": schema_for!(crate::wire::MobCreateParams),
        "MobIdParams": schema_for!(crate::wire::MobIdParams),
        "MobMemberParams": schema_for!(crate::wire::MobMemberParams),
        "MobMemberInboxParams": schema_for!(crate::wire::MobMemberInboxParams),
        "MobReleaseMemberParams": schema_for!(crate::wire::MobReleaseMemberParams),
        "MobReleaseMemberRequest": schema_for!(crate::wire::MobReleaseMemberRequest),
        "MobSpawnParams": schema_for!(crate::wire::MobSpawnParams),
        "MobSpawnManyParams": schema_for!(crate::wire::MobSpawnManyParams),
        "MobRespawnParams": schema_for!(crate::wire::MobRespawnParams),
        "MobEventsParams": schema_for!(crate::wire::MobEventsParams),
        "MobWireParams": schema_for!(crate::wire::MobWireParams),
        "MobUnwireParams": schema_for!(crate::wire::MobUnwireParams),
        "MobLifecycleParams": schema_for!(crate::wire::MobLifecycleParams),
        "MobAppendSystemContextParams": schema_for!(crate::wire::MobAppendSystemContextParams),
        "MobRunParams": schema_for!(crate::wire::MobRunParams),
        "MobFlowRunParams": schema_for!(crate::wire::MobFlowRunParams),
        "MobFlowStatusParams": schema_for!(crate::wire::MobFlowStatusParams),
        "MobFlowCancelParams": schema_for!(crate::wire::MobFlowCancelParams),
        "MobSpawnHelperParams": schema_for!(crate::wire::MobSpawnHelperParams),
        "MobForkHelperParams": schema_for!(crate::wire::MobForkHelperParams),
        "MobForkMemberParams": schema_for!(crate::wire::MobForkMemberParams),
        "MobTurnStartParams": schema_for!(crate::wire::MobTurnStartParams),
        "MobWaitParams": schema_for!(crate::wire::MobWaitParams),
        "MobProfileCreateParams": schema_for!(crate::wire::MobProfileCreateParams),
        "MobProfileNameParams": schema_for!(crate::wire::MobProfileNameParams),
        "MobProfileUpdateParams": schema_for!(crate::wire::MobProfileUpdateParams),
        "MobProfileDeleteParams": schema_for!(crate::wire::MobProfileDeleteParams),
        "MobStreamOpenParams": schema_for!(crate::wire::MobStreamOpenParams),
        "MobStreamCursor": schema_for!(crate::wire::MobStreamCursor),
        "MobStreamCloseParams": schema_for!(crate::wire::MobStreamCloseParams),
        "MobMemberSendParams": schema_for!(crate::wire::MobMemberSendParams),
        "MobIngressInteractionParams": schema_for!(crate::wire::MobIngressInteractionParams),
        "MobEnsureMemberParams": schema_for!(crate::wire::MobEnsureMemberParams),
        "MobReconcileParams": schema_for!(crate::wire::MobReconcileParams),
        "MobListMembersMatchingParams": schema_for!(crate::wire::MobListMembersMatchingParams),
        "MobSubmitWorkParams": schema_for!(crate::wire::MobSubmitWorkParams),
        "MobConcludeObjectiveParams": schema_for!(crate::wire::MobConcludeObjectiveParams),
        "MobCancelWorkParams": schema_for!(crate::wire::MobCancelWorkParams),
        "MobCancelAllWorkParams": schema_for!(crate::wire::MobCancelAllWorkParams),
        "MobMemberHistoryParams": schema_for!(crate::wire::MobMemberHistoryParams),
        "MobMemberJobParams": schema_for!(crate::wire::MobMemberJobParams),
        "MobHardCancelParams": schema_for!(crate::wire::MobHardCancelParams),
        "MobBindHostParams": schema_for!(crate::wire::MobBindHostParams),
        "MobRevokeHostParams": schema_for!(crate::wire::MobRevokeHostParams),
        "MobGrantScopesParams": schema_for!(crate::wire::MobGrantScopesParams),
        "MobRevokeScopesParams": schema_for!(crate::wire::MobRevokeScopesParams),
        "MobMemberLiveOpenParams": schema_for!(crate::wire::MobMemberLiveOpenParams),
        "MobMemberLiveChannelParams": schema_for!(crate::wire::MobMemberLiveChannelParams),
        "MobMemberLiveStatusParams": schema_for!(crate::wire::MobMemberLiveStatusParams),
        "MobMemberLiveControlParams": schema_for!(crate::wire::MobMemberLiveControlParams),
        "RealmIdParams": schema_for!(crate::wire::RealmIdParams),
        "BindingIdParams": schema_for!(crate::wire::BindingIdParams),
        "AuthStatusParams": schema_for!(crate::wire::AuthStatusParams),
        "AuthLogoutParams": schema_for!(crate::wire::AuthLogoutParams),
        "CreateProfileParams": schema_for!(crate::wire::CreateProfileParams),
        "LoginStartParams": schema_for!(crate::wire::LoginStartParams),
        "LoginCompleteParams": schema_for!(crate::wire::LoginCompleteParams),
        "LoginCancelParams": schema_for!(crate::wire::LoginCancelParams),
        "DeviceStartParams": schema_for!(crate::wire::DeviceStartParams),
        "DeviceCompleteParams": schema_for!(crate::wire::DeviceCompleteParams),
        "ProvisionApiKeyParams": schema_for!(crate::wire::ProvisionApiKeyParams),
        "SessionPeerResponseTerminalParams": schema_for!(crate::wire::SessionPeerResponseTerminalParams),
        "SessionStreamOpenParams": schema_for!(crate::wire::SessionStreamOpenParams),
        "SessionStreamCloseParams": schema_for!(crate::wire::SessionStreamCloseParams),
        "ForkSessionAtParams": schema_for!(crate::wire::ForkSessionAtParams),
        "ForkSessionReplaceParams": schema_for!(crate::wire::ForkSessionReplaceParams),
        "RewriteSessionTranscriptParams": schema_for!(crate::wire::RewriteSessionTranscriptParams),
        "UpdateSystemPromptParams": schema_for!(crate::wire::UpdateSystemPromptParams),
        "SystemPromptUpdateResult": schema_for!(meerkat_core::SystemPromptUpdateResult),
        "ActivateInstructionParams": schema_for!(crate::wire::ActivateInstructionParams),
        "InstructionActivationDisposition": schema_for!(meerkat_core::InstructionActivationDisposition),
        "InstructionActivationExpectation": schema_for!(meerkat_core::InstructionActivationExpectation),
        "InstructionActivationId": schema_for!(meerkat_core::InstructionActivationId),
        "InstructionActivationIdentity": schema_for!(meerkat_core::InstructionActivationIdentity),
        "InstructionActivationRecord": schema_for!(meerkat_core::InstructionActivationRecord),
        "InstructionActivationRequest": schema_for!(meerkat_core::InstructionActivationRequest),
        "InstructionActivationReceipt": schema_for!(meerkat_core::InstructionActivationReceipt),
        "InstructionContentDigest": schema_for!(meerkat_core::InstructionContentDigest),
        "InstructionKey": schema_for!(meerkat_core::InstructionKey),
        "InstructionNamespace": schema_for!(meerkat_core::InstructionNamespace),
        "InstructionRevisionId": schema_for!(meerkat_core::InstructionRevisionId),
        "InstructionRevisionRef": schema_for!(meerkat_core::InstructionRevisionRef),
        "ReadInstructionActivationsParams": schema_for!(crate::wire::ReadInstructionActivationsParams),
        "InstructionActivationReadPage": schema_for!(meerkat_core::InstructionActivationReadPage),
        "SetSessionInstructionParams": schema_for!(crate::wire::SetSessionInstructionParams),
        "RevokeSessionInstructionParams": schema_for!(crate::wire::RevokeSessionInstructionParams),
        "SessionInstructionStatusParams": schema_for!(crate::wire::SessionInstructionStatusParams),
        "SessionNoActionRecordParams": schema_for!(crate::wire::SessionNoActionRecordParams),
        "SessionGuidanceStatusParams": schema_for!(crate::wire::SessionGuidanceStatusParams),
        "MobSetInstructionParams": schema_for!(crate::wire::MobSetInstructionParams),
        "MobRevokeInstructionParams": schema_for!(crate::wire::MobRevokeInstructionParams),
        "MobInstructionStatusParams": schema_for!(crate::wire::MobInstructionStatusParams),
        "ReadSessionTranscriptRevisionParams": schema_for!(crate::wire::ReadSessionTranscriptRevisionParams),
        "ListSessionTranscriptRevisionsParams": schema_for!(crate::wire::ListSessionTranscriptRevisionsParams),
        "RestoreSessionTranscriptRevisionParams": schema_for!(crate::wire::RestoreSessionTranscriptRevisionParams),
        "CommsSendParams": schema_for!(crate::wire::CommsSendParams),
        "CommsPeersParams": schema_for!(crate::wire::CommsPeersParams),
        "ScheduleIdParams": schema_for!(crate::wire::ScheduleIdParams),
        "ListSchedulesParams": schema_for!(crate::wire::ListSchedulesParams),
        "ScheduleOccurrencesParams": schema_for!(crate::wire::ScheduleOccurrencesParams),
        // The released contract names; the params read the released
        // requests and the optional members beside them.
        "UpdateScheduleParams": schema_for!(crate::wire::ScheduleUpdateParams),
        "ScheduleToolCallParams": schema_for!(crate::wire::ScheduleToolCallParams),
        "CreateScheduleRequest": schema_for!(crate::wire::ScheduleCreateParams),
        "UpdateScheduleRequest": schema_for!(crate::wire::ScheduleUpdateBody),
        "ApprovalRequestParams": schema_for!(crate::wire::ApprovalRequestParams),
        "ApprovalGetParams": schema_for!(crate::wire::ApprovalGetParams),
        "ApprovalListParams": schema_for!(crate::wire::ApprovalListParams),
        "ApprovalDecideParams": schema_for!(crate::wire::ApprovalDecideParams),
        "ToolGrantSubjectRequest": schema_for!(crate::wire::ToolGrantSubjectRequest),
        "ToolGrantTargetRequest": schema_for!(crate::wire::ToolGrantTargetRequest),
        "ToolGrantScopeRequest": schema_for!(crate::wire::ToolGrantScopeRequest),
        "GrantToolParams": schema_for!(crate::wire::GrantToolParams),
        "RequestToolGrantParams": schema_for!(crate::wire::RequestToolGrantParams),
        "RevokeToolGrantParams": schema_for!(crate::wire::RevokeToolGrantParams),
        "ListToolGrantsParams": schema_for!(crate::wire::ListToolGrantsParams),
        "ToolGrantAuditParams": schema_for!(crate::wire::ToolGrantAuditParams),
        "DecisionListParams": schema_for!(crate::wire::DecisionListParams),
        "DecisionGetParams": schema_for!(crate::wire::DecisionGetParams),
        "DecisionRenderingParams": schema_for!(crate::wire::DecisionRenderingParams),
        "DecisionAudienceRequest": schema_for!(crate::wire::DecisionAudienceRequest),
        "DecisionPresentationRequest": schema_for!(crate::wire::DecisionPresentationRequest),
        "DecisionPresentParams": schema_for!(crate::wire::DecisionPresentParams),
        "DecisionWithdrawParams": schema_for!(crate::wire::DecisionWithdrawParams),
        "DecisionDecideParams": schema_for!(crate::wire::DecisionDecideParams),
        "ArtifactListParams": schema_for!(crate::wire::ArtifactListParams),
        "ArtifactIdParams": schema_for!(crate::wire::ArtifactIdParams),
        "ArtifactDownloadParams": schema_for!(crate::wire::ArtifactDownloadParams),
        "BlobGetParams": schema_for!(crate::wire::BlobGetParams),
        "EventsLatestCursorParams": schema_for!(crate::wire::EventsLatestCursorParams),
        "EventsListSinceParams": schema_for!(crate::wire::EventsListSinceParams),
        "EventsSnapshotParams": schema_for!(crate::wire::EventsSnapshotParams),
        "ListSessionsParams": schema_for!(crate::wire::ListSessionsParams),
        "ReadSessionParams": schema_for!(crate::wire::ReadSessionParams),
        "ReadSessionHistoryParams": schema_for!(crate::wire::ReadSessionHistoryParams),
        "ExportAtifParams": schema_for!(crate::wire::ExportAtifParams),
        "ArchiveSessionParams": schema_for!(crate::wire::ArchiveSessionParams),
        "InjectSystemContextParams": schema_for!(crate::wire::InjectSystemContextParams),
        "SessionInputStateSelector": schema_for!(crate::wire::SessionInputStateSelector),
        "SessionInputStateParams": schema_for!(crate::wire::SessionInputStateParams),
        "SessionInputStateResult": schema_for!(crate::wire::SessionInputStateResult),
        "RecallInputParams": schema_for!(crate::wire::RecallInputParams),
        "InterruptParams": schema_for!(crate::wire::InterruptParams),
        "StopRunParams": schema_for!(crate::wire::StopRunParams),
        "MobStopMemberRunParams": schema_for!(crate::wire::MobStopMemberRunParams),
        "CompactSessionParams": schema_for!(crate::wire::CompactSessionParams),
        "MobCompactMemberParams": schema_for!(crate::wire::MobCompactMemberParams),
        "ToolsRegisterParams": schema_for!(crate::wire::ToolsRegisterParams),
        "WorkGraphIdParams": schema_for!(meerkat_workgraph::WorkGraphIdParams),
        "WorkItemFilter": schema_for!(meerkat_workgraph::WorkItemFilter),
        "ReadyWorkFilter": schema_for!(meerkat_workgraph::ReadyWorkFilter),
        "WorkGraphSnapshotFilter": schema_for!(meerkat_workgraph::WorkGraphSnapshotFilter),
        "WorkGraphEventFilter": schema_for!(meerkat_workgraph::WorkGraphEventFilter),
        "WorkOrderIdParams": schema_for!(crate::wire::WorkOrderIdParams),
        "WorkOrderFilter": schema_for!(meerkat_workgraph::WorkOrderFilter),
        "WorkRegisterCiteParams": schema_for!(crate::wire::WorkRegisterCiteParams),
        "WorkRegisterInputParams": schema_for!(crate::wire::WorkRegisterInputParams),
        "WorkRegisterReadParams": schema_for!(crate::wire::WorkRegisterReadParams),
    });
    write_pretty_json(output_dir.join("params.json"), &params)?;

    // Errors
    let multi_host_jsonrpc_codes = [
        crate::error::ErrorCode::ScopeDenied,
        crate::error::ErrorCode::HostUnavailable,
        crate::error::ErrorCode::StaleCursor,
        crate::error::ErrorCode::StaleFence,
        crate::error::ErrorCode::StaleDeliveryScope,
    ]
    .into_iter()
    .map(|code| (code.to_string(), Value::from(code.jsonrpc_code())))
    .collect::<Map<String, Value>>();
    let errors = serde_json::json!({
        "ErrorCode": schema_for!(crate::error::ErrorCode),
        "ErrorCategory": schema_for!(crate::error::ErrorCategory),
        "WireError": schema_for!(crate::error::WireError),
        // The `rkat run --output json` failure document.
        "WireRunFailure": schema_for!(crate::error::WireRunFailure),
        "CapabilityHint": schema_for!(crate::error::CapabilityHint),
        // Machine-readable numeric allocation for generated SDK factories.
        // ErrorCode remains the semantic vocabulary authority; this projection
        // prevents TypeScript/Python from hand-copying jsonrpc_code().
        "JsonRpcErrorCodes": multi_host_jsonrpc_codes,
    });
    write_pretty_json(output_dir.join("errors.json"), &errors)?;

    // Capabilities
    let capabilities = serde_json::json!({
        "CapabilityId": schema_for!(crate::capability::CapabilityId),
        "CapabilityScope": schema_for!(crate::capability::CapabilityScope),
        "CapabilityStatus": schema_for!(crate::capability::CapabilityStatus),
        "CapabilitiesResponse": schema_for!(crate::capability::CapabilitiesResponse),
    });
    write_pretty_json(output_dir.join("capabilities.json"), &capabilities)?;

    // Runtime host projections
    let runtime_host = serde_json::json!({
        "RuntimeHostIdScope": schema_for!(crate::wire::RuntimeHostIdScope),
        "RuntimeHostHealthStatus": schema_for!(crate::wire::RuntimeHostHealthStatus),
        "RuntimeHostFeatureFlags": schema_for!(crate::wire::RuntimeHostFeatureFlags),
        "RuntimeHostRealmProjection": schema_for!(crate::wire::RuntimeHostRealmProjection),
        "RuntimeHostEndpointProjection": schema_for!(crate::wire::RuntimeHostEndpointProjection),
        "RuntimeHostCapabilities": schema_for!(crate::wire::RuntimeHostCapabilities),
        "RuntimeHostHealth": schema_for!(crate::wire::RuntimeHostHealth),
        "RuntimeHostInfo": schema_for!(crate::wire::RuntimeHostInfo),
    });
    write_pretty_json(output_dir.join("runtime-host.json"), &runtime_host)?;

    // Models catalog
    let models = serde_json::json!({
        "WireModelTier": schema_for!(crate::wire::WireModelTier),
        "WireModelProfile": schema_for!(crate::wire::WireModelProfile),
        "WireResolvedModelCapabilities": schema_for!(crate::wire::WireResolvedModelCapabilities),
        "CatalogModelEntry": schema_for!(crate::wire::CatalogModelEntry),
        "ProviderCatalog": schema_for!(crate::wire::ProviderCatalog),
        "ModelsCatalogResponse": schema_for!(crate::wire::ModelsCatalogResponse),
    });
    write_pretty_json(output_dir.join("models.json"), &models)?;

    // Events — includes canonical event type inventory plus schema-ready
    // payload definitions where available. A `known_payloads` entry is
    // generated from the typed payload, so it describes what the event
    // serializes.
    /// A `tool_config_changed` event's payload, as `AgentEvent` serializes it.
    #[derive(schemars::JsonSchema)]
    #[allow(dead_code)]
    struct ToolConfigChangedEvent {
        payload: meerkat_core::ToolConfigChangedPayload,
    }
    let events = serde_json::json!({
        "AgentEvent": schema_for!(meerkat_core::AgentEvent),
        "ScopedAgentEvent": schema_for!(meerkat_core::ScopedAgentEvent),
        "WireEvent": {
            "description": "Event envelope: session_id, sequence, event (AgentEvent), contract_version",
            "known_event_types": crate::KNOWN_AGENT_EVENT_TYPES,
            "known_payloads": {
                "tool_config_changed": schema_for!(ToolConfigChangedEvent),
            },
            "note": "AgentEvent schema is emitted above. known_event_types stays as a lightweight canonical inventory for surface drift checks."
        }
    });
    write_pretty_json(output_dir.join("events.json"), &events)?;

    // RPC methods — structural description of the method surface.
    // This is documentation, not a consumable schema for codegen.
    let rpc_methods = serde_json::json!({
        "methods": crate::rpc_method_catalog(crate::RpcMethodCatalogOptions::documented_surface()),
        "notifications": crate::rpc_notification_catalog(
            crate::RpcMethodCatalogOptions::documented_surface()
        )
    });
    write_pretty_json(output_dir.join("rpc-methods.json"), &rpc_methods)?;

    // Auth/connection semantic vocabulary consumed by generated SDK helpers.
    // Values are projected from typed provider/auth/source/state enums so Web
    // helpers fail closed without carrying local string authority.
    let openai_backend_kinds: Vec<&'static str> =
        meerkat_core::provider_matrix::OpenAiBackendKind::ALL
            .iter()
            .copied()
            .map(meerkat_core::provider_matrix::OpenAiBackendKind::as_str)
            .collect();
    let anthropic_backend_kinds: Vec<&'static str> =
        meerkat_core::provider_matrix::AnthropicBackendKind::ALL
            .iter()
            .copied()
            .map(meerkat_core::provider_matrix::AnthropicBackendKind::as_str)
            .collect();
    let google_backend_kinds: Vec<&'static str> =
        meerkat_core::provider_matrix::GoogleBackendKind::ALL
            .iter()
            .copied()
            .map(meerkat_core::provider_matrix::GoogleBackendKind::as_str)
            .collect();
    let self_hosted_backend_kinds = ["self_hosted", "openai_compatible"];
    let backend_kinds = unique_contract_values(&[
        &openai_backend_kinds,
        &anthropic_backend_kinds,
        &google_backend_kinds,
        &self_hosted_backend_kinds,
    ]);

    let openai_auth_methods: Vec<&'static str> =
        meerkat_core::provider_matrix::OpenAiAuthMethod::ALL
            .iter()
            .copied()
            .map(meerkat_core::provider_matrix::OpenAiAuthMethod::as_str)
            .collect();
    let anthropic_auth_methods: Vec<&'static str> =
        meerkat_core::provider_matrix::AnthropicAuthMethod::ALL
            .iter()
            .copied()
            .map(meerkat_core::provider_matrix::AnthropicAuthMethod::as_str)
            .collect();
    let google_auth_methods: Vec<&'static str> =
        meerkat_core::provider_matrix::GoogleAuthMethod::ALL
            .iter()
            .copied()
            .map(meerkat_core::provider_matrix::GoogleAuthMethod::as_str)
            .collect();
    let self_hosted_auth_methods = ["api_key", "static_bearer", "none"];
    let auth_methods = unique_contract_values(&[
        &openai_auth_methods,
        &anthropic_auth_methods,
        &google_auth_methods,
        &self_hosted_auth_methods,
    ]);

    let providers: Vec<&'static str> = meerkat_core::Provider::ALL_CONCRETE
        .iter()
        .map(meerkat_core::Provider::as_str)
        .collect();
    let oauth_providers: Vec<&'static str> = meerkat_core::OAuthProviderIdentity::INTERACTIVE
        .iter()
        .copied()
        .map(meerkat_core::OAuthProviderIdentity::canonical_alias)
        .collect();
    let auth_status_states: Vec<&'static str> = meerkat_core::AuthStatusPhase::ALL
        .iter()
        .copied()
        .map(meerkat_core::AuthStatusPhase::as_public_str)
        .collect();
    let auth_connection_contracts = serde_json::json!({
        "providers": providers,
        "oauth_providers": oauth_providers,
        "backend_kinds": backend_kinds,
        "auth_methods": auth_methods,
        "credential_source_kinds": meerkat_core::CredentialSourceSpec::ALL_KIND_LABELS,
        "auth_status_states": auth_status_states,
        "device_complete_states": ["pending", "slow_down", "access_denied", "expired", "ready"],
        "login_ready_state": "ready",
        "provider_backend_kinds": {
            "openai": openai_backend_kinds,
            "anthropic": anthropic_backend_kinds,
            "gemini": google_backend_kinds,
            "self_hosted": self_hosted_backend_kinds,
        },
        "provider_auth_methods": {
            "openai": openai_auth_methods,
            "anthropic": anthropic_auth_methods,
            "gemini": google_auth_methods,
            "self_hosted": self_hosted_auth_methods,
        }
    });
    write_pretty_json(
        output_dir.join("auth-connection-contracts.json"),
        &auth_connection_contracts,
    )?;

    fn schema_ref(name: &str) -> Value {
        serde_json::json!({ "$ref": format!("#/components/schemas/{name}") })
    }

    fn media_content(content_type: &str, schema_name: &str) -> Value {
        serde_json::json!({
            content_type: {
                "schema": schema_ref(schema_name),
            }
        })
    }

    fn rewrite_component_refs(value: &mut Value) {
        match value {
            Value::Object(object) => {
                if let Some(Value::String(reference)) = object.get_mut("$ref")
                    && let Some(name) = reference.strip_prefix("#/$defs/")
                {
                    *reference = format!("#/components/schemas/{name}");
                }
                for nested in object.values_mut() {
                    rewrite_component_refs(nested);
                }
            }
            Value::Array(values) => {
                for nested in values {
                    rewrite_component_refs(nested);
                }
            }
            _ => {}
        }
    }

    fn add_component_schema(components: &mut Map<String, Value>, name: String, mut schema: Value) {
        let defs = schema
            .as_object_mut()
            .and_then(|object| object.remove("$defs"));
        if let Some(Value::Object(defs)) = defs {
            for (def_name, def_schema) in defs {
                add_component_schema(components, def_name, def_schema);
            }
        }
        if let Some(object) = schema.as_object_mut() {
            object.remove("$schema");
        }
        rewrite_component_refs(&mut schema);
        components.entry(name).or_insert(schema);
    }

    fn add_component_section(components: &mut Map<String, Value>, section: &Value) {
        if let Some(schemas) = section.as_object() {
            for (name, schema) in schemas {
                add_component_schema(components, name.clone(), schema.clone());
            }
        }
    }

    fn collect_component_refs(value: &Value, refs: &mut std::collections::BTreeSet<String>) {
        match value {
            Value::Object(object) => {
                if let Some(Value::String(reference)) = object.get("$ref")
                    && let Some(name) = reference.strip_prefix("#/components/schemas/")
                {
                    refs.insert(name.to_string());
                }
                for nested in object.values() {
                    collect_component_refs(nested, refs);
                }
            }
            Value::Array(values) => {
                for nested in values {
                    collect_component_refs(nested, refs);
                }
            }
            _ => {}
        }
    }

    fn referenced_rest_components(
        components: Map<String, Value>,
        rest_paths: &Value,
    ) -> Map<String, Value> {
        let mut needed = std::collections::BTreeSet::new();
        collect_component_refs(rest_paths, &mut needed);

        let mut queue = needed
            .iter()
            .cloned()
            .collect::<std::collections::VecDeque<_>>();
        while let Some(name) = queue.pop_front() {
            let Some(schema) = components.get(&name) else {
                continue;
            };
            let before = needed.clone();
            collect_component_refs(schema, &mut needed);
            for discovered in needed.difference(&before) {
                queue.push_back(discovered.clone());
            }
        }

        components
            .into_iter()
            .filter(|(name, _schema)| needed.contains(name))
            .collect()
    }

    fn json_value_schema() -> Value {
        serde_json::json!({
            "description": "Arbitrary JSON value.",
        })
    }

    /// REST components that are intrinsic protocol markers rather than
    /// projections of any Rust wire struct. Everything else in the REST
    /// OpenAPI document is emitted via `schema_for!` from the actual wire
    /// types (see `rest_contract_types`), so this list must stay limited to
    /// content-type markers and explicitly declared-untyped pass-throughs.
    fn rest_intrinsic_components() -> Map<String, Value> {
        let mut components = Map::new();
        // Declared-untyped JSON pass-through (e.g. webhook payloads, dynamic
        // tool results). Referencing this marker is an explicit statement
        // that the body has no schema, never a fallback.
        components.insert("JsonValue".to_string(), json_value_schema());
        // text/plain response marker.
        components.insert(
            "PlainTextResponse".to_string(),
            serde_json::json!({ "type": "string" }),
        );
        // text/event-stream response marker.
        components.insert(
            "SseEventStream".to_string(),
            serde_json::json!({
                "type": "string",
                "description": "Server-sent event stream."
            }),
        );
        // Ad-hoc `{"status": ...}` acknowledgement envelope. Residual
        // untyped surface: handlers that reference it return handler-built
        // status objects pending a typed acknowledgement contract.
        components.insert(
            "StatusResponse".to_string(),
            serde_json::json!({
                "type": "object",
                "additionalProperties": true
            }),
        );
        components
    }

    fn rest_operation_id(method: &str, path: &str) -> String {
        let mut operation_id = method.to_string();
        for segment in path.split('/').filter(|segment| !segment.is_empty()) {
            operation_id.push('_');
            operation_id.push_str(
                &segment
                    .trim_start_matches('{')
                    .trim_end_matches('}')
                    .replace('-', "_"),
            );
        }
        operation_id
    }

    fn rest_path_parameters(path: &str) -> Vec<Value> {
        let mut seen = Vec::new();
        for segment in path.split('/') {
            if let Some(name) = segment
                .strip_prefix('{')
                .and_then(|value| value.strip_suffix('}'))
                && !seen.contains(&name)
            {
                seen.push(name);
            }
        }
        seen.into_iter()
            .map(|name| {
                serde_json::json!({
                    "name": name,
                    "in": "path",
                    "required": true,
                    "schema": { "type": "string" },
                })
            })
            .collect()
    }

    fn rest_query_parameter(name: &str, schema: Value) -> Value {
        serde_json::json!({
            "name": name,
            "in": "query",
            "required": false,
            "schema": schema,
        })
    }

    fn rest_workgraph_query_parameters(path: &str, method: &str) -> Vec<Value> {
        if method != "get" {
            return Vec::new();
        }
        let string = || serde_json::json!({ "type": "string" });
        let boolean = || serde_json::json!({ "type": "boolean" });
        let integer = || serde_json::json!({ "type": "integer", "format": "int64" });
        let string_array = || {
            serde_json::json!({
                "type": "array",
                "items": { "type": "string" }
            })
        };
        let work_status_array = || {
            serde_json::json!({
                "type": "array",
                "items": { "$ref": "#/components/schemas/WorkStatus" }
            })
        };
        match path {
            "/workgraph/items" | "/workgraph/snapshot" => vec![
                rest_query_parameter("realm_id", string()),
                rest_query_parameter("namespace", string()),
                rest_query_parameter("all_namespaces", boolean()),
                rest_query_parameter("statuses", work_status_array()),
                rest_query_parameter("labels", string_array()),
                rest_query_parameter("include_terminal", boolean()),
                rest_query_parameter("limit", integer()),
                rest_query_parameter("cursor", string()),
            ],
            "/workgraph/items/{id}" => vec![
                rest_query_parameter("realm_id", string()),
                rest_query_parameter("namespace", string()),
            ],
            "/workgraph/ready" => vec![
                rest_query_parameter("realm_id", string()),
                rest_query_parameter("namespace", string()),
                rest_query_parameter("labels", string_array()),
                rest_query_parameter("limit", integer()),
                rest_query_parameter("cursor", string()),
            ],
            "/workgraph/events" => vec![
                rest_query_parameter("realm_id", string()),
                rest_query_parameter("namespace", string()),
                rest_query_parameter("all_namespaces", boolean()),
                rest_query_parameter("after_seq", integer()),
                rest_query_parameter("limit", integer()),
            ],
            _ => Vec::new(),
        }
    }

    fn rest_mob_query_parameters(path: &str, method: &str) -> Vec<Value> {
        if method != "get" {
            return Vec::new();
        }
        match path {
            "/mob/{id}/members/{agent_identity}/history" => vec![
                rest_query_parameter(
                    "from_index",
                    serde_json::json!({
                        "type": "integer",
                        "format": "uint64",
                        "minimum": 0
                    }),
                ),
                rest_query_parameter(
                    "limit",
                    serde_json::json!({
                        "type": "integer",
                        "format": "uint32",
                        "minimum": 0
                    }),
                ),
            ],
            _ => Vec::new(),
        }
    }

    fn rest_responses(operation: &crate::RestOperationDescriptor) -> Value {
        let error_schema = match operation.request_schema {
            Some("WorkRegisterInputParams") => "RestWorkRegisterError",
            _ => "WireError",
        };
        serde_json::json!({
            "200": {
                "description": "Successful response",
                "content": media_content(operation.response_content_type, operation.response_schema),
            },
            "default": {
                "description": "Error response",
                "content": media_content("application/json", error_schema),
            }
        })
    }

    // REST wire-contract components emitted from the actual wire structs —
    // the catalog references these by name, so the advertised body schema is
    // a projection of the type the surface deserializes (no hand-rolled
    // shadow components; see `wire/rest.rs`).
    let rest_contract_types = serde_json::json!({
        "RestWorkRegisterError": schema_for!(crate::wire::RestWorkRegisterError),
        "RestCreateSessionRequest": schema_for!(crate::wire::RestCreateSessionRequest),
        "RestContinueSessionRequest": schema_for!(crate::wire::RestContinueSessionRequest),
        "RestAppendSystemContextRequest": schema_for!(crate::wire::RestAppendSystemContextRequest),
        "StopRunRequest": schema_for!(crate::wire::StopRunRequest),
        "SystemPromptUpdateRequest": schema_for!(meerkat_core::SystemPromptUpdateRequest),
        "SystemPromptUpdateResult": schema_for!(meerkat_core::SystemPromptUpdateResult),
        "RestPeerResponseTerminalRequest": schema_for!(crate::wire::RestPeerResponseTerminalRequest),
        "RestSetConfigRequest": schema_for!(crate::wire::RestSetConfigRequest),
        "RestPatchConfigRequest": schema_for!(crate::wire::RestPatchConfigRequest),
        "RestAuthProfileCreateRequest": schema_for!(crate::wire::RestAuthProfileCreateRequest),
        "RestAuthBindingTestRequest": schema_for!(crate::wire::RestAuthBindingTestRequest),
        "RestMobHelperRequest": schema_for!(crate::wire::RestMobHelperRequest),
        "RestMobForkHelperRequest": schema_for!(crate::wire::RestMobForkHelperRequest),
        "RestMobWaitRequest": schema_for!(crate::wire::RestMobWaitRequest),
        "RestMobWireMembersBatchRequest": schema_for!(crate::wire::RestMobWireMembersBatchRequest),
        "RestAdoptMemberIdentityDeclarationRequest": schema_for!(crate::wire::RestAdoptMemberIdentityDeclarationRequest),
        "RestApplyMemberToolDeclarationRequest": schema_for!(crate::wire::RestApplyMemberToolDeclarationRequest),
        "RestResolveIdentityConvergenceBlockRequest": schema_for!(crate::wire::RestResolveIdentityConvergenceBlockRequest),
        "RestSessionDetailsResponse": schema_for!(crate::wire::RestSessionDetailsResponse),
        "ConfigEnvelope": schema_for!(meerkat_core::ConfigEnvelope),
        "PublicTurnToolOverlay": schema_for!(meerkat_core::PublicTurnToolOverlay),
        "WorkStatus": schema_for!(meerkat_workgraph::WorkStatus),
    });

    let mut rest_components = rest_intrinsic_components();
    for section in [
        &wire_types,
        &params,
        &errors,
        &capabilities,
        &runtime_host,
        &models,
        &rest_contract_types,
    ] {
        add_component_section(&mut rest_components, section);
    }

    // REST OpenAPI — generated wire contract for the documented route surface.
    let rest_paths: Map<String, Value> = crate::rest_path_catalog()
        .into_iter()
        .map(|path| {
            let operations = path
                .operations
                .into_iter()
                .map(|operation| {
                    let mut operation_map = Map::new();
                    operation_map.insert(
                        "operationId".to_string(),
                        Value::String(rest_operation_id(operation.method, path.path)),
                    );
                    operation_map.insert(
                        "summary".to_string(),
                        Value::String(operation.summary.to_string()),
                    );
                    if let Some(description) = operation.description {
                        operation_map.insert(
                            "description".to_string(),
                            Value::String(description.to_string()),
                        );
                    }
                    let mut parameters = rest_path_parameters(path.path);
                    parameters.extend(rest_workgraph_query_parameters(path.path, operation.method));
                    parameters.extend(rest_mob_query_parameters(path.path, operation.method));
                    if !parameters.is_empty() {
                        operation_map.insert("parameters".to_string(), Value::Array(parameters));
                    }
                    if let Some(request_schema) = operation.request_schema {
                        operation_map.insert(
                            "requestBody".to_string(),
                            serde_json::json!({
                                "required": operation.request_required,
                                "content": media_content("application/json", request_schema),
                            }),
                        );
                    }
                    operation_map.insert("responses".to_string(), rest_responses(&operation));
                    (operation.method.to_string(), Value::Object(operation_map))
                })
                .collect();
            (path.path.to_string(), Value::Object(operations))
        })
        .collect();
    let rest_components =
        referenced_rest_components(rest_components, &Value::Object(rest_paths.clone()));
    let rest_openapi = serde_json::json!({
        "openapi": "3.1.0",
        "info": {
            "title": "Meerkat REST API",
            "version": crate::version::ContractVersion::CURRENT.to_string(),
        },
        "paths": Value::Object(rest_paths),
        "components": {
            "schemas": Value::Object(rest_components),
        },
    });
    write_pretty_json(output_dir.join("rest-openapi.json"), &rest_openapi)?;

    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn temp_output_dir(test_name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after unix epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "meerkat-contracts-{test_name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create schema output dir");
        dir
    }

    #[test]
    fn emitted_event_schema_matches_committed_artifact() {
        // Cargo/nextest supplies the runtime crate path, remapped for archives.
        // Bazel runs from workspace runfiles and carries the artifact as data.
        let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("crates/meerkat-contracts"));
        let workspace_root = std::env::var_os("MEERKAT_WORKSPACE_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| manifest_dir.join("../.."));
        if manifest_dir.join(".cargo_vcs_info.json").is_file() {
            eprintln!(
                "committed schema freshness is repository-only; packaged crate has no artifact"
            );
            return;
        }
        let committed: serde_json::Value = serde_json::from_slice(
            &fs::read(workspace_root.join("artifacts/schemas/events.json"))
                .expect("committed event schema must exist in the checkout or runfiles"),
        )
        .expect("committed event schema is JSON");
        let output_dir = temp_output_dir("event-schema-freshness");
        emit_all_schemas(&output_dir).expect("emit schemas");
        let emitted: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("events.json")).unwrap()).unwrap();
        fs::remove_dir_all(&output_dir).unwrap();
        assert_eq!(
            emitted, committed,
            "event schema is stale; run make regen-schemas and commit the artifacts"
        );
    }

    fn assert_schema_accepts(schema: &serde_json::Value, instance: &serde_json::Value) {
        let validator = jsonschema::validator_for(schema).expect("schema compiles");
        let errors = validator
            .iter_errors(instance)
            .map(|error| error.to_string())
            .collect::<Vec<_>>();
        assert!(
            errors.is_empty(),
            "schema should accept {instance}, got errors: {errors:?}"
        );
    }

    fn assert_schema_rejects(schema: &serde_json::Value, instance: &serde_json::Value) {
        let validator = jsonschema::validator_for(schema).expect("schema compiles");
        assert!(
            !validator.is_valid(instance),
            "schema should reject invalid shape {instance}"
        );
    }

    /// The v1 compiled-policy fixtures, as this crate's own copies (so its
    /// tests build from the published package). Each is byte-identical to
    /// meerkat-core's `tests/fixtures/` original, which pins the same SHA-256.
    const COMPILED_POLICY_FIXTURES: [(&str, &[u8], &str); 3] = [
        (
            "compiled_application_tool_policy_valid_v1.json",
            include_bytes!("../tests/fixtures/compiled_application_tool_policy_valid_v1.json"),
            "e39de29b4673bb286441032932224ee0dc59a24d3179c63e9683be27df73e26b",
        ),
        (
            "compiled_application_tool_policy_unknown_field_v1.json",
            include_bytes!(
                "../tests/fixtures/compiled_application_tool_policy_unknown_field_v1.json"
            ),
            "0ff0066878c133de7e69a5c4efb863029c15572cf5cf51cac4603c3d9c6d53c7",
        ),
        (
            "compiled_application_tool_policy_absent_default_deny_v1.json",
            include_bytes!(
                "../tests/fixtures/compiled_application_tool_policy_absent_default_deny_v1.json"
            ),
            "38eab839b8d2fd72623a58a489f3113b82749b38fdd78009d02273837c813631",
        ),
    ];

    fn compiled_policy_fixture(name: &str) -> serde_json::Value {
        let (_, bytes, _) = COMPILED_POLICY_FIXTURES
            .iter()
            .find(|(fixture, _, _)| *fixture == name)
            .unwrap_or_else(|| panic!("unknown compiled policy fixture: {name}"));
        serde_json::from_slice(bytes).expect("parse compiled policy fixture")
    }

    #[test]
    fn compiled_policy_fixtures_keep_the_core_v1_bytes() {
        use sha2::{Digest, Sha256};
        for (name, bytes, sha256) in COMPILED_POLICY_FIXTURES {
            assert_eq!(
                format!("{:x}", Sha256::digest(bytes)),
                sha256,
                "{name} differs from meerkat-core's v1 fixture"
            );
        }
    }

    fn runtime_accepts_compiled_policy(instance: &serde_json::Value) -> bool {
        serde_json::from_value::<meerkat_core::CompiledApplicationToolPolicy>(instance.clone())
            .is_ok_and(|policy| policy.validate().is_ok())
    }

    fn assert_compiled_policy_schema_runtime_agree(
        schema: &serde_json::Value,
        instance: &serde_json::Value,
    ) {
        let schema_accepts = jsonschema::validator_for(schema)
            .expect("compiled policy schema compiles")
            .is_valid(instance);
        let runtime_accepts = runtime_accepts_compiled_policy(instance);
        assert_eq!(
            schema_accepts, runtime_accepts,
            "compiled policy schema/runtime disagreement for {instance}"
        );
    }

    #[test]
    fn emitted_compiled_policy_schema_matches_runtime_on_gated_cases() {
        let output_dir = temp_output_dir("compiled-policy-runtime-agreement");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let schema: serde_json::Value = serde_json::from_slice(
            &fs::read(output_dir.join("compiled-application-tool-policy.json")).unwrap(),
        )
        .unwrap();

        for fixture in [
            "compiled_application_tool_policy_valid_v1.json",
            "compiled_application_tool_policy_unknown_field_v1.json",
            "compiled_application_tool_policy_absent_default_deny_v1.json",
        ] {
            let instance = compiled_policy_fixture(fixture);
            assert_compiled_policy_schema_runtime_agree(&schema, &instance);
        }

        let valid = compiled_policy_fixture("compiled_application_tool_policy_valid_v1.json");
        assert_schema_accepts(&schema, &valid);

        for (pointer, invalid_value) in [
            ("/schema_version", serde_json::json!(2)),
            ("/revision", serde_json::json!(0)),
            ("/default_deny", serde_json::json!(false)),
            ("/policy_digest", serde_json::json!("sha256:NOT-HEX")),
        ] {
            let mut invalid = valid.clone();
            *invalid
                .pointer_mut(pointer)
                .expect("compiled policy fixture pointer exists") = invalid_value;
            assert_compiled_policy_schema_runtime_agree(&schema, &invalid);
            assert_schema_rejects(&schema, &invalid);
        }

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn application_tool_policy_binding_schema_agrees_with_strict_parser() {
        let schema = serde_json::to_value(schemars::schema_for!(
            meerkat_core::ApplicationToolPolicyBinding
        ))
        .expect("serialize application tool policy binding schema");
        let validator = jsonschema::validator_for(&schema).expect("binding schema compiles");

        for instance in [
            serde_json::json!({ "kind": "unmanaged" }),
            serde_json::json!({ "kind": "inherit" }),
            serde_json::json!({
                "kind": "provider",
                "provider_id": "example",
                "policy_id": "team-tools"
            }),
            serde_json::json!({ "kind": "unmanaged", "provider_id": "example" }),
            serde_json::json!({ "kind": "inherit", "policy_id": "team-tools" }),
        ] {
            let schema_accepts = validator.is_valid(&instance);
            let runtime_accepts = serde_json::from_value::<
                meerkat_core::ApplicationToolPolicyBinding,
            >(instance.clone())
            .is_ok();
            assert_eq!(
                schema_accepts, runtime_accepts,
                "binding schema/runtime disagreement for {instance}"
            );
        }
    }

    #[test]
    fn emitted_schemas_catalog_auth_status_detail() {
        let output_dir = temp_output_dir("auth-status-detail");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let wire_types: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("wire-types.json")).unwrap()).unwrap();
        assert!(
            wire_types.get("WireAuthStatus").is_some(),
            "legacy auth status schema must remain emitted"
        );
        let detail = wire_types
            .get("WireAuthStatusDetail")
            .expect("detailed auth status schema must be emitted");
        let detail_props = detail
            .pointer("/properties")
            .expect("detail schema has properties");
        for field in [
            "realm_id",
            "binding_id",
            "auth_binding",
            "profile_id",
            "has_refresh_token",
        ] {
            assert!(
                detail_props.get(field).is_some(),
                "WireAuthStatusDetail schema missing {field}"
            );
        }

        let rpc_methods: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("rpc-methods.json")).unwrap())
                .unwrap();
        let auth_status = rpc_methods["methods"]
            .as_array()
            .expect("methods array")
            .iter()
            .find(|method| method["name"] == "auth/status/get")
            .expect("auth/status/get catalog entry");
        assert_eq!(
            auth_status["result_type"], "WireAuthStatusResult",
            "auth/status/get should catalog its binding-or-MCP status response"
        );

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_schemas_export_named_realtime_image_chunk() {
        let output_dir = temp_output_dir("realtime-image-chunk");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let wire_types: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("wire-types.json")).unwrap()).unwrap();
        let image = wire_types
            .get("RealtimeImageChunk")
            .expect("RealtimeImageChunk must be a top-level SDK schema");
        let properties = image
            .get("properties")
            .and_then(serde_json::Value::as_object)
            .expect("RealtimeImageChunk schema properties");
        assert!(properties.contains_key("idempotency_key"));
        assert!(properties.contains_key("mime_type"));
        assert!(properties.contains_key("data"));
        let required = image
            .get("required")
            .and_then(serde_json::Value::as_array)
            .expect("RealtimeImageChunk schema required fields");
        for field in ["idempotency_key", "mime_type", "data"] {
            assert!(
                required.iter().any(|value| value == field),
                "RealtimeImageChunk schema must require {field}"
            );
        }

        let live_image = wire_types
            .get("LiveInputChunkWire")
            .and_then(|schema| schema.get("oneOf"))
            .and_then(serde_json::Value::as_array)
            .and_then(|variants| {
                variants.iter().find(|variant| {
                    variant
                        .pointer("/properties/kind/const")
                        .and_then(serde_json::Value::as_str)
                        == Some("image")
                })
            })
            .expect("LiveInputChunkWire image variant");
        assert!(live_image.pointer("/properties/idempotency_key").is_some());
        assert!(
            live_image
                .get("required")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|required| {
                    required.iter().any(|value| value == "idempotency_key")
                })
        );

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_supervisor_rotation_schemas_are_named_and_uuid_typed() {
        let output_dir = temp_output_dir("supervisor-rotation");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let wire_types: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("wire-types.json")).unwrap()).unwrap();
        for name in [
            "BridgeSupervisorDelivery",
            "BridgeSupervisorRotationObservation",
            "BridgeSupervisorRotationObserve",
            "BridgeSupervisorRotationOperationReceipt",
            "BridgeSupervisorRotationPendingPhase",
            "BridgeSupervisorRotationRejectionCause",
            "BridgeSupervisorRotationRejectionReceipt",
            "BridgeSupervisorRotationState",
            "BridgeSupervisorRotationSubmit",
            "BridgeSupervisorRotationTargetReceipt",
            "SupervisorRotationOperationId",
        ] {
            assert!(
                wire_types.get(name).is_some(),
                "wire schema inventory must contain {name}"
            );
        }
        assert_eq!(
            wire_types["SupervisorRotationOperationId"]["type"],
            serde_json::json!("string")
        );

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_host_status_schema_requires_typed_runtime_incarnation() {
        let output_dir = temp_output_dir("host-runtime-incarnation");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let wire_types: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("wire-types.json")).unwrap()).unwrap();
        assert_eq!(
            wire_types["BridgeHostRuntimeIncarnation"]["type"],
            serde_json::json!("string")
        );
        assert!(
            wire_types["BridgeHostStatusResponse"]["required"]
                .as_array()
                .is_some_and(|required| required
                    .iter()
                    .any(|field| field == "runtime_incarnation")),
            "HostStatus must require the authenticated process-incarnation fact"
        );

        fs::remove_dir_all(&output_dir).unwrap();
    }

    /// The schedule methods keep their released contract names. The schema
    /// each name publishes is the released one plus optional members: the
    /// same required list, the released properties, and the gained ones.
    #[test]
    fn released_schedule_contract_names_gain_only_optional_members() {
        use schemars::schema_for;
        use std::collections::BTreeSet;
        fn shape(schema: serde_json::Value) -> (BTreeSet<String>, BTreeSet<String>) {
            let properties = schema["properties"]
                .as_object()
                .map(|properties| properties.keys().cloned().collect())
                .unwrap_or_default();
            let required = schema["required"]
                .as_array()
                .map(|required| {
                    required
                        .iter()
                        .filter_map(|name| name.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            (properties, required)
        }
        let value = |schema| serde_json::to_value(schema).expect("a schema encodes");
        let definition_members = [
            "condition",
            "expires_at_utc",
            "overdue",
            "read_at_wake",
            "successor",
        ];
        let cases = [
            (
                "Schedule",
                value(schema_for!(crate::wire::Schedule)),
                value(schema_for!(crate::wire::ScheduleAnswer)),
                &[
                    "condition",
                    "ended",
                    "expires_at_utc",
                    "overdue",
                    "read_at_wake",
                    "successor",
                ][..],
            ),
            (
                "Occurrence",
                value(schema_for!(crate::wire::Occurrence)),
                value(schema_for!(crate::wire::OccurrenceAnswer)),
                &[
                    "condition_not_met",
                    "missed_due_times",
                    "superseded_by_occurrence",
                ][..],
            ),
            (
                "CreateScheduleRequest",
                value(schema_for!(meerkat_schedule::CreateScheduleRequest)),
                value(schema_for!(crate::wire::ScheduleCreateParams)),
                &definition_members[..],
            ),
            (
                "UpdateScheduleRequest",
                value(schema_for!(meerkat_schedule::UpdateScheduleRequest)),
                value(schema_for!(crate::wire::ScheduleUpdateBody)),
                &definition_members[..],
            ),
            (
                "UpdateScheduleParams",
                value(schema_for!(crate::wire::UpdateScheduleParams)),
                value(schema_for!(crate::wire::ScheduleUpdateParams)),
                &definition_members[..],
            ),
        ];
        for (name, released, published, gained) in cases {
            assert_eq!(
                published["title"], name,
                "the schema is published under the released name"
            );
            let (released_properties, released_required) = shape(released);
            let (properties, required) = shape(published);
            assert_eq!(
                required, released_required,
                "{name}: nothing new is required"
            );
            let mut expected = released_properties;
            expected.extend(gained.iter().map(|member| (*member).to_string()));
            assert_eq!(
                properties, expected,
                "{name}: the released members and the gained ones"
            );
        }
    }

    #[test]
    fn emitted_schedule_schema_matches_flat_public_projection() {
        let output_dir = temp_output_dir("flat-public-schedule");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let wire_types: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("wire-types.json")).unwrap()).unwrap();
        let schedule_schema = wire_types
            .get("Schedule")
            .expect("Schedule public schema must be emitted");
        let properties = schedule_schema
            .get("properties")
            .and_then(serde_json::Value::as_object)
            .expect("Schedule schema properties");
        assert!(properties.contains_key("planning_horizon_days"));
        assert!(properties.contains_key("planning_horizon_occurrences"));
        assert!(properties.contains_key("created_at_utc"));
        assert!(properties.contains_key("updated_at_utc"));
        assert!(
            !properties.contains_key("config"),
            "public Schedule must flatten ScheduleConfig"
        );
        assert!(
            !properties.contains_key("machine_state"),
            "public Schedule must not expose durable machine authority"
        );

        let now = chrono::Utc::now();
        let public_schedule = crate::wire::Schedule {
            schedule_id: meerkat_schedule::ScheduleId::new(),
            phase: meerkat_schedule::SchedulePhase::Active,
            revision: meerkat_schedule::ScheduleRevision::initial(),
            trigger: meerkat_schedule::TriggerSpec::Once { due_at_utc: now },
            target: meerkat_schedule::TargetBinding::host_runnable(
                meerkat_schedule::HostRunnableTargetBinding {
                    runnable: meerkat_schedule::HostRunnableName::parse("contract-test")
                        .expect("valid runnable name"),
                    params: None,
                },
            ),
            misfire_policy: meerkat_schedule::MisfirePolicy::default(),
            overlap_policy: meerkat_schedule::OverlapPolicy::default(),
            missing_target_policy: meerkat_schedule::MissingTargetPolicy::default(),
            next_occurrence_ordinal: meerkat_schedule::OccurrenceOrdinal::default(),
            planning_cursor_utc: None,
            superseded_ack_ids: std::collections::BTreeSet::new(),
            config: meerkat_schedule::ScheduleConfig {
                name: Some("contract test".to_string()),
                description: None,
                planning_horizon_days: 30,
                planning_horizon_occurrences: 64,
                labels: std::collections::BTreeMap::new(),
                created_at_utc: now,
                updated_at_utc: now,
                deleted_at_utc: None,
                commissioning_agent: None,
            },
        };
        let public_value = serde_json::to_value(public_schedule).expect("serialize schedule");
        assert!(public_value.get("config").is_none());
        assert!(public_value.get("machine_state").is_none());
        assert_schema_accepts(schedule_schema, &public_value);

        let mut nested_config = public_value;
        let object = nested_config.as_object_mut().expect("schedule object");
        let config = serde_json::json!({
            "planning_horizon_days": object.remove("planning_horizon_days").unwrap(),
            "planning_horizon_occurrences": object
                .remove("planning_horizon_occurrences")
                .unwrap(),
            "created_at_utc": object.remove("created_at_utc").unwrap(),
            "updated_at_utc": object.remove("updated_at_utc").unwrap()
        });
        object.insert("config".to_string(), config);
        assert_schema_rejects(schedule_schema, &nested_config);

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_realtime_transcript_schema_excludes_internal_user_content() {
        let output_dir = temp_output_dir("safe-realtime-transcript-event");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let wire_types: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("wire-types.json")).unwrap()).unwrap();
        let transcript = wire_types
            .get("RealtimeTranscriptEvent")
            .expect("safe realtime transcript event must be a top-level SDK schema");
        let schema_text = serde_json::to_string(transcript).expect("schema serializes");
        assert!(schema_text.contains("user_transcript_final"));
        assert!(!schema_text.contains("user_content_final"));

        let validator = jsonschema::validator_for(transcript).expect("schema compiles");
        assert!(validator.is_valid(&serde_json::json!({
            "type": "user_transcript_final",
            "item_id": "item_user",
            "previous_item_id": null,
            "content_index": 0,
            "text": "hello"
        })));
        assert!(!validator.is_valid(&serde_json::json!({
            "type": "user_content_final",
            "item_id": "item_private",
            "previous_item_id": null,
            "content_index": 0,
            "content": []
        })));

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_principal_schema_preserves_legacy_and_closed_qualification() {
        let output_dir = temp_output_dir("principal-qualification");
        emit_all_schemas(&output_dir).expect("emit schemas");
        let wire_types: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("wire-types.json")).unwrap()).unwrap();
        let validator =
            jsonschema::validator_for(&wire_types["PrincipalRef"]).expect("schema compiles");
        assert!(validator.is_valid(&serde_json::json!({"kind":"human", "id":"alice"})));
        assert!(validator.is_valid(&serde_json::json!({
            "kind":"human", "id":"alice",
            "qualification":{"kind":"qualified", "trust_domain_id":"authority:one"}
        })));
        for qualification in [
            serde_json::json!(null),
            serde_json::json!({"kind":"future"}),
            serde_json::json!({"kind":"unqualified", "trust_domain_id":null}),
            serde_json::json!({"kind":"unqualified", "trust_domain_id":"authority:one"}),
            serde_json::json!({"kind":"qualified"}),
            serde_json::json!({"kind":"qualified", "trust_domain_id":null}),
        ] {
            assert!(!validator.is_valid(&serde_json::json!({
                "kind":"human", "id":"alice", "qualification":qualification
            })));
        }
        let domain_validator = jsonschema::validator_for(&wire_types["TrustDomainId"])
            .expect("domain schema compiles");
        for id in [
            "",
            " ",
            "\t",
            "a\nb",
            "a\r",
            "\u{0085}",
            "a\u{009f}",
            "\u{00a0}",
            "\u{1680}",
            "\u{2000}",
            "\u{2028}",
            "\u{2029}",
            "\u{202f}",
            "\u{205f}",
            "\u{3000}",
            "alice",
            " alice ",
            "\u{200b}",
            "\u{feff}",
            "\u{1f600}",
        ] {
            let domain = serde_json::json!(id);
            assert_eq!(
                domain_validator.is_valid(&domain),
                serde_json::from_value::<crate::TrustDomainId>(domain).is_ok(),
                "domain syntax parity for {id:?}"
            );
            let qualified = serde_json::json!({
                "kind":"human", "id":id,
                "qualification":{"kind":"qualified", "trust_domain_id":"authority:one"}
            });
            assert_eq!(
                validator.is_valid(&qualified),
                serde_json::from_value::<crate::PrincipalRef>(qualified).is_ok(),
                "qualified id syntax parity for {id:?}"
            );
            for legacy in [
                serde_json::json!({"kind":"human", "id":id}),
                serde_json::json!({"kind":"human", "id":id, "qualification":{"kind":"unqualified"}}),
            ] {
                assert!(validator.is_valid(&legacy), "legacy schema for {id:?}");
                assert!(serde_json::from_value::<crate::PrincipalRef>(legacy).is_ok());
            }
        }
        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_auth_connection_contracts_carry_closed_web_vocabularies() {
        let output_dir = temp_output_dir("auth-connection-contracts");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let contracts: serde_json::Value = serde_json::from_slice(
            &fs::read(output_dir.join("auth-connection-contracts.json")).unwrap(),
        )
        .unwrap();

        assert_eq!(
            contracts["providers"],
            serde_json::json!(["anthropic", "openai", "gemini", "self_hosted"])
        );
        assert!(
            contracts["backend_kinds"]
                .as_array()
                .expect("backend kinds")
                .contains(&serde_json::json!("openai_api")),
            "backend vocabulary must include provider-matrix kinds"
        );
        assert!(
            contracts["auth_methods"]
                .as_array()
                .expect("auth methods")
                .contains(&serde_json::json!("managed_chatgpt_oauth")),
            "auth vocabulary must include provider-matrix methods"
        );
        assert!(
            contracts["credential_source_kinds"]
                .as_array()
                .expect("credential source kinds")
                .contains(&serde_json::json!("external_resolver")),
            "source vocabulary must include CredentialSourceSpec labels"
        );
        assert_eq!(
            contracts["auth_status_states"],
            serde_json::json!([
                "valid",
                "expiring",
                "expired",
                "reauth_required",
                "refresh_failed",
                "released",
                "absent",
                "missing_credential"
            ])
        );
        assert_eq!(
            contracts["provider_backend_kinds"]["openai"],
            serde_json::json!(["openai_api", "chatgpt_backend", "azure_openai", "copilot"])
        );
        assert_eq!(
            contracts["oauth_providers"],
            serde_json::json!(["anthropic", "openai", "google", "copilot"])
        );
        assert!(
            contracts["provider_auth_methods"]["openai"]
                .as_array()
                .expect("openai auth methods")
                .contains(&serde_json::json!("azure_api_key")),
            "provider auth relation map must include Azure OpenAI api-key auth"
        );
        assert!(
            contracts["provider_auth_methods"]["openai"]
                .as_array()
                .expect("openai auth methods")
                .contains(&serde_json::json!("managed_chatgpt_oauth")),
            "provider auth relation map must include provider-specific methods"
        );
        assert!(
            !contracts["provider_auth_methods"]["openai"]
                .as_array()
                .expect("openai auth methods")
                .contains(&serde_json::json!("google_oauth")),
            "provider auth relation map must not flatten other provider methods"
        );

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_rpc_catalog_carries_typed_auth_and_mob_contracts() {
        let output_dir = temp_output_dir("typed-rpc-catalog");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let rpc_methods: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("rpc-methods.json")).unwrap())
                .unwrap();
        let methods = rpc_methods["methods"].as_array().expect("methods array");

        for (name, params_type, result_type) in [
            (
                "auth/login/device_complete",
                "DeviceCompleteParams",
                "WireDeviceCompleteResult",
            ),
            (
                "auth/profile/create",
                "CreateProfileParams",
                "WireAuthProfileCreated",
            ),
            (
                "mob/ensure_member",
                "MobEnsureMemberParams",
                "MobEnsureMemberResult",
            ),
            (
                "mob/submit_work",
                "MobSubmitWorkParams",
                "MobSubmitWorkResult",
            ),
            (
                "mob/ingress_interaction",
                "MobIngressInteractionParams",
                "MobIngressInteractionResult",
            ),
            ("mob/spawn", "MobSpawnParams", "MobSpawnResult"),
            ("mob/spawn_many", "MobSpawnManyParams", "MobSpawnManyResult"),
            ("mob/events", "MobEventsParams", "MobEventsResult"),
            (
                "mob/append_system_context",
                "MobAppendSystemContextParams",
                "MobAppendSystemContextResult",
            ),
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
            let method = methods
                .iter()
                .find(|method| method["name"] == name)
                .unwrap_or_else(|| panic!("missing emitted RPC catalog entry for {name}"));
            assert_eq!(
                method["params_type"], params_type,
                "{name} emitted params_type drifted"
            );
            assert_eq!(
                method["result_type"], result_type,
                "{name} emitted result_type drifted"
            );
        }

        let cancel_all_work = methods
            .iter()
            .find(|method| method["name"] == "mob/cancel_all_work")
            .expect("missing emitted RPC catalog entry for mob/cancel_all_work");
        assert_eq!(
            cancel_all_work["params_type"], "MobCancelAllWorkParams",
            "mob/cancel_all_work emitted params_type drifted"
        );
        assert_eq!(
            cancel_all_work["result_type"], "MobCancelAllWorkResult",
            "mob/cancel_all_work emitted result_type drifted"
        );

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_comms_and_session_stream_schemas_validate_public_shapes() {
        let output_dir = temp_output_dir("comms-session-stream-contract-shapes");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let params: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("params.json")).unwrap()).unwrap();
        let wire_types: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("wire-types.json")).unwrap()).unwrap();

        let session_stream_open = params
            .get("SessionStreamOpenParams")
            .expect("SessionStreamOpenParams schema must be emitted");
        assert_schema_accepts(
            session_stream_open,
            &serde_json::json!({ "session_id": "sid_test" }),
        );
        assert_schema_rejects(
            session_stream_open,
            &serde_json::json!({ "stream_id": "not-open-params" }),
        );

        let session_stream_close = params
            .get("SessionStreamCloseParams")
            .expect("SessionStreamCloseParams schema must be emitted");
        assert_schema_accepts(
            session_stream_close,
            &serde_json::json!({ "stream_id": uuid::Uuid::nil().to_string() }),
        );
        assert_schema_rejects(
            session_stream_close,
            &serde_json::json!({ "stream_id": 42 }),
        );

        let comms_send = params
            .get("CommsSendParams")
            .expect("CommsSendParams schema must be emitted");
        assert_schema_accepts(
            comms_send,
            &serde_json::json!({
                "session_id": "sid_test",
                "kind": "input",
                "body": "hello"
            }),
        );
        assert_schema_rejects(
            comms_send,
            &serde_json::json!({
                "session_id": "sid_test",
                "kind": "input"
            }),
        );
        assert_schema_rejects(
            comms_send,
            &serde_json::json!({
                "session_id": "sid_test",
                "kind": "bogus",
                "body": "hello"
            }),
        );
        assert_schema_rejects(
            comms_send,
            &serde_json::json!({
                "session_id": "sid_test",
                "kind": "input",
                "body": "hello",
                "unexpected": true
            }),
        );

        let comms_peers = params
            .get("CommsPeersParams")
            .expect("CommsPeersParams schema must be emitted");
        assert_schema_accepts(
            comms_peers,
            &serde_json::json!({ "session_id": "sid_test" }),
        );
        assert_schema_rejects(comms_peers, &serde_json::json!({ "session": "sid_test" }));

        assert_schema_accepts(
            wire_types
                .get("SessionStreamOpenResult")
                .expect("SessionStreamOpenResult schema must be emitted"),
            &serde_json::json!({
                "stream_id": uuid::Uuid::nil().to_string(),
                "session_id": "sid_test",
                "opened": true
            }),
        );
        assert_schema_accepts(
            wire_types
                .get("SessionStreamCloseResult")
                .expect("SessionStreamCloseResult schema must be emitted"),
            &serde_json::json!({
                "stream_id": uuid::Uuid::nil().to_string(),
                "closed": true,
                "already_closed": false
            }),
        );
        assert_schema_accepts(
            wire_types
                .get("CommsSendResult")
                .expect("CommsSendResult schema must be emitted"),
            &serde_json::json!({
                "kind": "input_accepted",
                "interaction_id": uuid::Uuid::nil().to_string(),
                "stream_reserved": true
            }),
        );
        assert_schema_accepts(
            wire_types
                .get("CommsSendErrorData")
                .expect("CommsSendErrorData schema must be emitted"),
            &serde_json::json!({
                "code": "peer_input_rejected",
                "peer": "peer-a",
                "envelope_id": uuid::Uuid::nil().to_string(),
                "message": format!(
                    "peer 'peer-a' durably rejected envelope {}",
                    uuid::Uuid::nil()
                )
            }),
        );
        assert_schema_accepts(
            wire_types
                .get("CommsSendErrorData")
                .expect("CommsSendErrorData schema must be emitted"),
            &serde_json::json!({
                "code": "send_ambiguous",
                "envelope_id": uuid::Uuid::nil().to_string(),
                "message": format!(
                    "delivery outcome for envelope {} is unknown",
                    uuid::Uuid::nil()
                ),
                "retry_safe": false,
                "required_action": "reconcile"
            }),
        );
        assert_schema_accepts(
            wire_types
                .get("CommsPeersResult")
                .expect("CommsPeersResult schema must be emitted"),
            &serde_json::json!({ "peers": [] }),
        );

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_mob_spawn_params_expose_advanced_fields_as_concrete_wire_schemas() {
        let output_dir = temp_output_dir("mob-spawn-advanced-slots");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let params: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("params.json")).unwrap()).unwrap();
        let spawn = params
            .get("MobSpawnParams")
            .expect("MobSpawnParams schema must be emitted");
        let properties = spawn
            .pointer("/properties")
            .and_then(serde_json::Value::as_object)
            .expect("MobSpawnParams schema must expose properties");

        for (field, expected_ref) in [
            ("launch_mode", "WireMemberLaunchMode"),
            ("tool_access_policy", "WireToolAccessPolicy"),
            ("inherited_tool_filter", "WireToolFilter"),
            ("override_profile", "WireMobProfile"),
        ] {
            let field_schema = properties
                .get(field)
                .unwrap_or_else(|| panic!("MobSpawnParams missing accepted field {field}"));
            let field_schema = serde_json::to_string(field_schema).unwrap();
            assert!(
                field_schema.contains(&format!("#/$defs/{expected_ref}")),
                "MobSpawnParams.{field} must reference concrete {expected_ref} schema, got {field_schema}"
            );
        }
        assert_eq!(
            spawn.get("additionalProperties"),
            Some(&serde_json::Value::Bool(false)),
            "mob/spawn can be closed only when all accepted fields are in the typed schema"
        );

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_session_fork_params_use_closed_tool_access_policy_schema() {
        let output_dir = temp_output_dir("session-fork-tool-policy");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let params: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("params.json")).unwrap()).unwrap();
        for request_type in ["ForkSessionAtParams", "ForkSessionReplaceParams"] {
            let request = params
                .get(request_type)
                .unwrap_or_else(|| panic!("{request_type} schema must be emitted"));
            let policy = request
                .pointer("/properties/tool_access_policy")
                .unwrap_or_else(|| panic!("{request_type} must expose tool_access_policy"));
            let policy_schema = serde_json::to_string(policy).unwrap();
            assert!(
                policy_schema.contains("#/$defs/WireToolAccessPolicy"),
                "{request_type}.tool_access_policy must reference the closed wire union, got {policy_schema}"
            );
        }

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_mob_spawn_override_profile_omits_internal_tool_bundles() {
        let output_dir = temp_output_dir("mob-spawn-public-profile");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let params: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("params.json")).unwrap()).unwrap();
        let spawn_profile = params
            .pointer("/MobSpawnParams/$defs/WireMobProfile")
            .expect("MobSpawnParams must define WireMobProfile");
        assert_eq!(
            spawn_profile.get("additionalProperties"),
            Some(&serde_json::Value::Bool(false)),
            "mob/spawn override_profile must fail closed on unknown profile fields"
        );
        let spawn_tool_config = params
            .pointer("/MobSpawnParams/$defs/WireMobToolConfig")
            .expect("MobSpawnParams must define WireMobToolConfig");
        assert_eq!(
            spawn_tool_config.get("additionalProperties"),
            Some(&serde_json::Value::Bool(false)),
            "mob/spawn override_profile.tools must fail closed on unknown tool fields"
        );
        assert!(
            spawn_tool_config
                .pointer("/properties/rust_bundles")
                .is_none(),
            "mob/spawn override_profile.tools must not expose internal rust_bundles"
        );

        let wire_types: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("wire-types.json")).unwrap()).unwrap();
        let public_tool_config = wire_types
            .get("WireMobToolConfig")
            .expect("WireMobToolConfig schema must be emitted");
        assert!(
            public_tool_config
                .pointer("/properties/rust_bundles")
                .is_none(),
            "top-level WireMobToolConfig must not expose internal rust_bundles"
        );

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_mob_turn_start_params_expose_typed_prompt_and_known_overrides() {
        let output_dir = temp_output_dir("mob-turn-start-typed");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let params: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("params.json")).unwrap()).unwrap();
        let turn_start = params
            .get("MobTurnStartParams")
            .expect("MobTurnStartParams schema must be emitted");
        let properties = turn_start
            .pointer("/properties")
            .and_then(serde_json::Value::as_object)
            .expect("MobTurnStartParams schema must expose properties");
        assert_ne!(
            properties.get("prompt"),
            Some(&serde_json::Value::Bool(true)),
            "mob/turn_start prompt must use the canonical content input schema"
        );
        for field in [
            "skill_refs",
            "turn_tool_overlay",
            "additional_instructions",
            "keep_alive",
            "model",
            "provider",
            "max_tokens",
            "system_prompt",
            "output_schema",
            "structured_output_retries",
            "provider_params",
            "auth_binding",
            "session_events",
        ] {
            assert!(
                properties.contains_key(field),
                "mob/turn_start params missing explicit turn override field {field}"
            );
        }
        // The legacy `clear_*: bool` split is gone: `provider_params` and
        // `auth_binding` now carry the tri-state `WireTurnMetadataOverride`
        // shape (a oneOf with a `set`/`clear` `action` discriminant). Confirm
        // the `clear_*` siblings are no longer emitted and that each override
        // property resolves to that tagged shape.
        for legacy in ["clear_provider_params", "clear_auth_binding"] {
            assert!(
                !properties.contains_key(legacy),
                "mob/turn_start params must not expose retired split field {legacy}"
            );
        }
        let defs = turn_start
            .pointer("/$defs")
            .and_then(serde_json::Value::as_object)
            .expect("MobTurnStartParams schema must expose $defs");
        for field in ["provider_params", "auth_binding"] {
            let ref_path = properties[field]
                .pointer("/anyOf/0/$ref")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_else(|| panic!("{field} must reference a tri-state override schema"));
            let def_name = ref_path.strip_prefix("#/$defs/").unwrap_or_else(|| {
                panic!("{field} override $ref must point into $defs: {ref_path}")
            });
            let override_schema = defs
                .get(def_name)
                .unwrap_or_else(|| panic!("override def {def_name} must be emitted"));
            let variants = override_schema
                .pointer("/oneOf")
                .and_then(serde_json::Value::as_array)
                .unwrap_or_else(|| panic!("{field} override must be a oneOf tri-state"));
            let actions: Vec<&str> = variants
                .iter()
                .filter_map(|variant| {
                    variant
                        .pointer("/properties/action/const")
                        .and_then(serde_json::Value::as_str)
                })
                .collect();
            assert!(
                actions.contains(&"set") && actions.contains(&"clear"),
                "{field} override must expose set/clear `action` discriminant, got {actions:?}"
            );
        }
        // `MobTurnStartParams` now folds the legacy split form via a custom
        // `Deserialize` over an internal `deny_unknown_fields` shadow struct, so
        // the derived schema no longer carries a top-level
        // `additionalProperties: false` annotation. The fail-closed guarantee is
        // preserved at the deserializer instead: arbitrary flattened overrides
        // are rejected at the serde boundary.
        let unknown = serde_json::json!({
            "mob_id": "m1",
            "agent_identity": "w1",
            "prompt": "continue",
            "unexpected_override": true
        });
        let err = serde_json::from_value::<crate::wire::MobTurnStartParams>(unknown)
            .expect_err("mob/turn_start params must fail closed on unknown overrides");
        assert!(
            err.to_string().contains("unknown field"),
            "unexpected error: {err}"
        );

        fs::remove_dir_all(&output_dir).unwrap();
    }

    /// The `rkat run --output json` failure document is an emitted schema:
    /// one required `error`, the wire error envelope.
    #[test]
    fn emitted_errors_schema_has_the_run_failure_document() {
        let output_dir = temp_output_dir("errors-run-failure");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let errors: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("errors.json")).unwrap()).unwrap();
        let run_failure = errors
            .get("WireRunFailure")
            .expect("errors.json should publish WireRunFailure");
        assert_eq!(
            run_failure.pointer("/required"),
            Some(&serde_json::json!(["error"]))
        );
        assert_eq!(
            run_failure.pointer("/properties/error/$ref"),
            Some(&serde_json::json!("#/$defs/WireError"))
        );

        fs::remove_dir_all(&output_dir).unwrap();
    }

    /// A reasoning effort refusal's `route`, `supported` and `facts` are
    /// always present on the wire and `null` when they have no value: the
    /// schema requires each and lets each be null. The two `conflicting_*`
    /// members are left out when absent, so the schema does not require
    /// them.
    #[test]
    fn the_refusals_always_present_members_are_required_and_nullable() {
        fn admits_null(schema: &serde_json::Value) -> bool {
            let ty = &schema["type"];
            ty.as_str() == Some("null")
                || ty
                    .as_array()
                    .is_some_and(|types| types.iter().any(|ty| ty.as_str() == Some("null")))
                || ["anyOf", "oneOf"].iter().any(|key| {
                    schema[*key]
                        .as_array()
                        .is_some_and(|arms| arms.iter().any(admits_null))
                })
        }
        let schema =
            serde_json::to_value(schemars::schema_for!(meerkat_core::ReasoningEffortRefusal))
                .expect("the refusal's schema is JSON");
        let required = schema["required"]
            .as_array()
            .expect("the refusal's schema lists its required members");
        let is_required = |member: &str| required.iter().any(|name| name.as_str() == Some(member));
        for member in ["route", "supported", "facts"] {
            assert!(is_required(member), "{member} is required: {schema}");
            assert!(
                admits_null(&schema["properties"][member]),
                "{member} may be null: {schema}"
            );
        }
        for member in ["conflicting_param", "conflicting_level"] {
            assert!(!is_required(member), "{member} is left out when absent");
        }
    }

    #[test]
    fn emitted_rest_openapi_contains_wire_contracts_not_only_paths() {
        let output_dir = temp_output_dir("rest-openapi-contracts");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let rest_openapi: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("rest-openapi.json")).unwrap())
                .unwrap();
        let components = rest_openapi
            .pointer("/components/schemas")
            .and_then(serde_json::Value::as_object)
            .expect("rest OpenAPI should publish schema components");
        for expected in [
            "RestCreateSessionRequest",
            "RestPeerResponseTerminalRequest",
            "WireRunAnswer",
            "WireSkillResolutionFailure",
            "WireError",
            "ConfigEnvelope",
        ] {
            assert!(
                components.contains_key(expected),
                "rest OpenAPI components missing {expected}"
            );
        }
        let terminal_request = components
            .get("RestPeerResponseTerminalRequest")
            .expect("rest OpenAPI components missing RestPeerResponseTerminalRequest");
        assert_eq!(
            terminal_request.get("additionalProperties"),
            Some(&serde_json::Value::Bool(false)),
            "terminal peer-response request must be closed like RestPeerResponseTerminalBody"
        );
        assert_eq!(
            terminal_request.pointer("/required"),
            Some(&serde_json::json!([
                "peer_id",
                "request_id",
                "status",
                "result"
            ])),
            "terminal peer-response request must require canonical identity and correlation facts"
        );
        let terminal_properties = terminal_request
            .pointer("/properties")
            .and_then(serde_json::Value::as_object)
            .expect("terminal peer-response request must expose object properties");
        assert!(
            terminal_properties.get("peer_name").is_none(),
            "terminal peer-response request must not admit display names as identity"
        );
        assert_eq!(
            terminal_properties
                .get("peer_id")
                .and_then(|schema| schema.pointer("/$ref"))
                .and_then(serde_json::Value::as_str),
            Some("#/components/schemas/PeerId")
        );
        // `display_name` is `Option<PeerName>`: schemars emits the nullable
        // union with the typed ref as its first arm.
        assert_eq!(
            terminal_properties
                .get("display_name")
                .and_then(|schema| schema.pointer("/anyOf/0/$ref"))
                .and_then(serde_json::Value::as_str),
            Some("#/components/schemas/PeerName")
        );
        assert_eq!(
            terminal_properties
                .get("request_id")
                .and_then(|schema| schema.pointer("/$ref"))
                .and_then(serde_json::Value::as_str),
            Some("#/components/schemas/PeerCorrelationId")
        );
        assert_eq!(
            terminal_properties
                .get("status")
                .and_then(|schema| schema.pointer("/$ref"))
                .and_then(serde_json::Value::as_str),
            Some("#/components/schemas/PeerResponseTerminalStatusWire")
        );

        // Drift-regression lock: the create-session component is emitted from
        // the actual wire struct, so surface fields (the historically missing
        // `enable_web_search`) are always part of the advertised contract.
        let create_session_properties = components
            .get("RestCreateSessionRequest")
            .and_then(|schema| schema.pointer("/properties"))
            .and_then(serde_json::Value::as_object)
            .expect("RestCreateSessionRequest must expose object properties");
        for surface_field in ["enable_web_search", "prompt", "keep_alive", "skill_refs"] {
            assert!(
                create_session_properties.contains_key(surface_field),
                "RestCreateSessionRequest schema missing live surface field {surface_field}"
            );
        }
        let continue_session_properties = components
            .get("RestContinueSessionRequest")
            .and_then(|schema| schema.pointer("/properties"))
            .and_then(serde_json::Value::as_object)
            .expect("RestContinueSessionRequest must expose object properties");
        assert!(
            continue_session_properties.contains_key("enable_web_search"),
            "RestContinueSessionRequest schema missing live surface field enable_web_search"
        );
        // The continue's `reasoning_effort` is described as its own type
        // reads it: a bare level, the explicit set form whose value is a
        // level, or clear. Its value is never another override's value type
        // (the document merges components by name). Each documented form
        // reads into the request type.
        let level = serde_json::json!({ "$ref": "#/components/schemas/EffortLevel" });
        assert_eq!(
            continue_session_properties
                .get("reasoning_effort")
                .and_then(|schema| schema.get("anyOf")),
            Some(&serde_json::json!([
                level,
                {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "const": "set" },
                        "value": level
                    },
                    "required": ["action", "value"]
                },
                {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "const": "clear" }
                    },
                    "required": ["action"]
                }
            ])),
            "the continue's reasoning_effort schema states the three forms of a level"
        );
        assert!(
            components.contains_key("EffortLevel"),
            "the level's own component is published"
        );
        for form in [
            serde_json::json!("high"),
            serde_json::json!({ "action": "set", "value": "high" }),
            serde_json::json!({ "action": "clear" }),
        ] {
            let request: Result<crate::wire::RestContinueSessionRequest, _> =
                serde_json::from_value(serde_json::json!({
                    "session_id": "session",
                    "prompt": "next",
                    "reasoning_effort": form,
                }));
            assert!(
                request.is_ok_and(|request| request.reasoning_effort.is_some()),
                "the documented form {form} reads into the request type"
            );
        }

        let create_session = &rest_openapi["paths"]["/sessions"]["post"];
        assert_eq!(
            create_session
                .pointer("/requestBody/content/application~1json/schema/$ref")
                .and_then(serde_json::Value::as_str),
            Some("#/components/schemas/RestCreateSessionRequest")
        );
        assert_eq!(
            create_session
                .pointer("/responses/200/content/application~1json/schema/$ref")
                .and_then(serde_json::Value::as_str),
            Some("#/components/schemas/WireRunAnswer")
        );
        assert_eq!(
            create_session
                .pointer("/responses/default/content/application~1json/schema/$ref")
                .and_then(serde_json::Value::as_str),
            Some("#/components/schemas/WireError")
        );

        let get_session = &rest_openapi["paths"]["/sessions/{id}"]["get"];
        assert_eq!(
            get_session
                .pointer("/parameters/0/name")
                .and_then(serde_json::Value::as_str),
            Some("id")
        );
        assert_eq!(
            get_session
                .pointer("/responses/200/content/application~1json/schema/$ref")
                .and_then(serde_json::Value::as_str),
            Some("#/components/schemas/RestSessionDetailsResponse")
        );

        let workgraph_items = &rest_openapi["paths"]["/workgraph/items"]["get"];
        let workgraph_item_query_names = workgraph_items["parameters"]
            .as_array()
            .expect("workgraph items parameters")
            .iter()
            .filter(|parameter| {
                parameter.get("in").and_then(serde_json::Value::as_str) == Some("query")
            })
            .filter_map(|parameter| parameter.get("name").and_then(serde_json::Value::as_str))
            .collect::<std::collections::BTreeSet<_>>();
        for expected in [
            "realm_id",
            "namespace",
            "all_namespaces",
            "statuses",
            "labels",
            "include_terminal",
            "limit",
            "cursor",
        ] {
            assert!(
                workgraph_item_query_names.contains(expected),
                "WorkGraph items REST OpenAPI must expose query parameter {expected}"
            );
        }

        let member_history =
            &rest_openapi["paths"]["/mob/{id}/members/{agent_identity}/history"]["get"];
        let member_history_parameters = member_history["parameters"]
            .as_array()
            .expect("member history parameters");
        for (expected, expected_format) in [("from_index", "uint64"), ("limit", "uint32")] {
            let parameter = member_history_parameters
                .iter()
                .find(|parameter| {
                    parameter.get("in").and_then(serde_json::Value::as_str) == Some("query")
                        && parameter.get("name").and_then(serde_json::Value::as_str)
                            == Some(expected)
                })
                .unwrap_or_else(|| {
                    panic!("member history REST OpenAPI missing query parameter {expected}")
                });
            assert_eq!(
                parameter.get("required"),
                Some(&serde_json::Value::Bool(false)),
                "member history query parameter {expected} must remain optional"
            );
            assert_eq!(
                parameter
                    .pointer("/schema/type")
                    .and_then(serde_json::Value::as_str),
                Some("integer"),
                "member history query parameter {expected} must be an integer"
            );
            assert_eq!(
                parameter
                    .pointer("/schema/minimum")
                    .and_then(serde_json::Value::as_u64),
                Some(0),
                "member history query parameter {expected} must be nonnegative"
            );
            assert_eq!(
                parameter
                    .pointer("/schema/format")
                    .and_then(serde_json::Value::as_str),
                Some(expected_format),
                "member history query parameter {expected} must retain its unsigned width"
            );
        }

        let input = &rest_openapi["paths"]["/workgraph/register/input"]["post"];
        assert_eq!(
            input["responses"]["default"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/RestWorkRegisterError"
        );
        let schemas = &rest_openapi["components"]["schemas"];
        assert_eq!(
            schemas["RestWorkRegisterError"]["required"],
            serde_json::json!(["error", "code"])
        );
        assert_eq!(
            schemas["RestWorkRegisterErrorDetails"]["anyOf"][0]["$ref"],
            "#/components/schemas/WorkRegisterErrorData"
        );

        for descriptor in meerkat_workgraph::workgraph_rest_path_catalog() {
            for catalog_operation in descriptor.operations {
                let operation = &rest_openapi["paths"][descriptor.path][catalog_operation.method];
                let expected =
                    format!("#/components/schemas/{}", catalog_operation.response_schema);
                assert_eq!(
                    operation
                        .pointer("/responses/200/content/application~1json/schema/$ref")
                        .and_then(serde_json::Value::as_str),
                    Some(expected.as_str()),
                    "{} {} must be present in generated REST OpenAPI",
                    catalog_operation.method,
                    descriptor.path
                );
                if let Some(request_schema) = catalog_operation.request_schema {
                    let expected_request = format!("#/components/schemas/{request_schema}");
                    assert_eq!(
                        operation
                            .pointer("/requestBody/content/application~1json/schema/$ref")
                            .and_then(serde_json::Value::as_str),
                        Some(expected_request.as_str()),
                        "{} {} must expose its generated REST request body",
                        catalog_operation.method,
                        descriptor.path
                    );
                }
            }
        }

        for retired in [
            "/sessions/{id}/submit",
            "/sessions/{id}/retire",
            "/sessions/{id}/reset",
            "/sessions/{id}/submissions",
            "/sessions/{session_id}/submissions/{submission_id}",
        ] {
            assert!(
                rest_openapi["paths"].get(retired).is_none(),
                "retired REST runtime/session control mirror must not be emitted: {retired}"
            );
        }
        let components_json = serde_json::to_string(components).unwrap();
        for retired_schema in [
            "RuntimeAcceptParams",
            "RuntimeAcceptResult",
            "RuntimeAcceptOutcomeType",
            "RuntimeRetireParams",
            "RuntimeResetParams",
            "RuntimeRetireResult",
            "RuntimeResetResult",
            "InputStateParams",
            "InputListParams",
            "InputStateResult",
            "InputListResult",
            "WireInputLifecycleState",
            "WireInputState",
            "WireInputStateHistoryEntry",
        ] {
            assert!(
                !components_json.contains(retired_schema),
                "old REST runtime/session control schema must not be carried by OpenAPI: {retired_schema}"
            );
        }

        for (path, request_schema) in [
            ("/sessions/{id}/mcp/add", "McpAddParams"),
            ("/sessions/{id}/mcp/remove", "McpRemoveParams"),
            ("/sessions/{id}/mcp/reload", "McpReloadParams"),
        ] {
            let operation = &rest_openapi["paths"][path]["post"];
            let expected_request = format!("#/components/schemas/{request_schema}");
            assert_eq!(
                operation
                    .pointer("/requestBody/content/application~1json/schema/$ref")
                    .and_then(serde_json::Value::as_str),
                Some(expected_request.as_str()),
                "{path} request body contract drifted"
            );
            assert_eq!(
                operation
                    .pointer("/responses/200/content/application~1json/schema/$ref")
                    .and_then(serde_json::Value::as_str),
                Some("#/components/schemas/McpLiveOpResponse"),
                "{path} response contract drifted"
            );
        }

        let wait_kickoff = &rest_openapi["paths"]["/mob/{id}/wait-kickoff"]["post"];
        assert_eq!(
            wait_kickoff
                .pointer("/requestBody/content/application~1json/schema/$ref")
                .and_then(serde_json::Value::as_str),
            Some("#/components/schemas/RestMobWaitRequest")
        );
        assert_eq!(
            wait_kickoff
                .pointer("/requestBody/required")
                .and_then(serde_json::Value::as_bool),
            Some(false)
        );
        let wire_members_batch = &rest_openapi["paths"]["/mob/{id}/wire-members-batch"]["post"];
        assert_eq!(
            wire_members_batch
                .pointer("/requestBody/content/application~1json/schema/$ref")
                .and_then(serde_json::Value::as_str),
            Some("#/components/schemas/RestMobWireMembersBatchRequest")
        );
        assert_eq!(
            wire_members_batch
                .pointer("/responses/200/content/application~1json/schema/$ref")
                .and_then(serde_json::Value::as_str),
            Some("#/components/schemas/MobWireMembersBatchResult")
        );
        assert_eq!(
            wait_kickoff
                .pointer("/responses/200/content/application~1json/schema/$ref")
                .and_then(serde_json::Value::as_str),
            Some("#/components/schemas/JsonValue")
        );

        let body = serde_json::to_string(&rest_openapi).unwrap();
        assert!(
            !body.contains("#/$defs/"),
            "OpenAPI component refs must resolve through #/components/schemas"
        );
        fn collect_openapi_component_refs(
            value: &serde_json::Value,
            refs: &mut std::collections::BTreeSet<String>,
        ) {
            match value {
                serde_json::Value::Object(object) => {
                    if let Some(serde_json::Value::String(reference)) = object.get("$ref")
                        && let Some(name) = reference.strip_prefix("#/components/schemas/")
                    {
                        refs.insert(name.to_string());
                    }
                    for nested in object.values() {
                        collect_openapi_component_refs(nested, refs);
                    }
                }
                serde_json::Value::Array(values) => {
                    for nested in values {
                        collect_openapi_component_refs(nested, refs);
                    }
                }
                _ => {}
            }
        }
        let mut refs = std::collections::BTreeSet::new();
        collect_openapi_component_refs(&rest_openapi, &mut refs);
        for reference in refs {
            assert!(
                components.contains_key(&reference),
                "OpenAPI component ref must resolve: {reference}"
            );
        }

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_mob_rpc_contract_names_resolve_to_exported_schemas() {
        let output_dir = temp_output_dir("typed-mob-rpc-catalog-resolution");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let exported_contracts = ["params.json", "wire-types.json"]
            .into_iter()
            .flat_map(|file| {
                let value: serde_json::Value =
                    serde_json::from_slice(&fs::read(output_dir.join(file)).unwrap()).unwrap();
                value
                    .as_object()
                    .expect("schema artifact is an object")
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .collect::<std::collections::BTreeSet<_>>();
        let rpc_methods: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("rpc-methods.json")).unwrap())
                .unwrap();

        for method in rpc_methods["methods"].as_array().expect("methods array") {
            let Some(name) = method["name"].as_str() else {
                continue;
            };
            if !name.starts_with("mob/") {
                continue;
            }
            for field in ["params_type", "result_type"] {
                let Some(contract_name) = method.get(field).and_then(serde_json::Value::as_str)
                else {
                    continue;
                };
                assert!(
                    exported_contracts.contains(contract_name),
                    "{name} advertises {field}={contract_name}, but no emitted schema exports that contract"
                );
            }
        }

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_auth_rpc_contract_names_resolve_to_exported_schemas() {
        let output_dir = temp_output_dir("typed-auth-rpc-catalog-resolution");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let exported_contracts = ["params.json", "wire-types.json"]
            .into_iter()
            .flat_map(|file| {
                let value: serde_json::Value =
                    serde_json::from_slice(&fs::read(output_dir.join(file)).unwrap()).unwrap();
                value
                    .as_object()
                    .expect("schema artifact is an object")
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .collect::<std::collections::BTreeSet<_>>();
        let rpc_methods: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("rpc-methods.json")).unwrap())
                .unwrap();

        for method in rpc_methods["methods"].as_array().expect("methods array") {
            let Some(name) = method["name"].as_str() else {
                continue;
            };
            if !(name.starts_with("auth/") || name.starts_with("realm/")) {
                continue;
            }
            for field in ["params_type", "result_type"] {
                let Some(contract_name) = method.get(field).and_then(serde_json::Value::as_str)
                else {
                    continue;
                };
                assert!(
                    exported_contracts.contains(contract_name),
                    "{name} advertises {field}={contract_name}, but no emitted schema exports that contract"
                );
            }
        }

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_workgraph_rpc_contract_names_resolve_to_exported_schemas() {
        let output_dir = temp_output_dir("typed-workgraph-rpc-catalog-resolution");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let exported_contracts = ["params.json", "wire-types.json"]
            .into_iter()
            .flat_map(|file| {
                let value: serde_json::Value =
                    serde_json::from_slice(&fs::read(output_dir.join(file)).unwrap()).unwrap();
                value
                    .as_object()
                    .expect("schema artifact is an object")
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .collect::<std::collections::BTreeSet<_>>();
        let rpc_methods: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("rpc-methods.json")).unwrap())
                .unwrap();

        for method in rpc_methods["methods"].as_array().expect("methods array") {
            let Some(name) = method["name"].as_str() else {
                continue;
            };
            if !(name.starts_with("workgraph/goal/")
                || name.starts_with("workgraph/attention/")
                || name.starts_with("workgraph/orders/"))
            {
                continue;
            }
            for field in ["params_type", "result_type"] {
                let Some(contract_name) = method.get(field).and_then(serde_json::Value::as_str)
                else {
                    continue;
                };
                assert!(
                    exported_contracts.contains(contract_name),
                    "{name} advertises {field}={contract_name}, but no emitted schema exports that contract"
                );
            }
        }

        fs::remove_dir_all(&output_dir).unwrap();
    }

    /// The contracts the two work order reads name are exported; the
    /// refusal union is tagged by exactly the caller-visible codes; neither
    /// the stored order record nor the host's own refusal code is in any
    /// emitted schema; and the read that takes an id takes nothing else: no
    /// request field names a party.
    #[test]
    fn emitted_work_order_contracts_are_exported_with_their_closed_codes() {
        let output_dir = temp_output_dir("work-order-contracts");
        emit_all_schemas(&output_dir).expect("emit schemas");
        let read_text = |file: &str| fs::read_to_string(output_dir.join(file)).unwrap();
        let read =
            |file: &str| -> serde_json::Value { serde_json::from_str(&read_text(file)).unwrap() };
        let wire_types = read("wire-types.json");
        let params = read("params.json");

        for expected in [
            "WorkOrderRead",
            "WorkOrdersResult",
            "WireWorkOrderRefusal",
            "WorkOrderErrorData",
            "WorkOrderEventKind",
        ] {
            assert!(
                wire_types.get(expected).is_some(),
                "missing work order wire schema {expected}"
            );
        }
        for expected in ["WorkOrderIdParams", "WorkOrderFilter"] {
            assert!(
                params.get(expected).is_some(),
                "missing work order params schema {expected}"
            );
        }

        // A read is made for its reader: the stored record, its decision
        // and its ledger entry are no emitted contract and no definition of
        // one.
        let named = |document: &serde_json::Value, name: &str| {
            document.get(name).is_some()
                || document
                    .as_object()
                    .expect("schema artifact is an object")
                    .values()
                    .any(|schema| schema.pointer(&format!("/$defs/{name}")).is_some())
        };
        for stored in [
            "WorkOrder",
            "WorkOrderDecision",
            "WorkOrderEvent",
            "WorkOrderRefusal",
        ] {
            for (file, document) in [("wire-types.json", &wire_types), ("params.json", &params)] {
                assert!(
                    !named(document, stored),
                    "{stored} must have no schema in {file}"
                );
            }
        }
        assert_eq!(
            wire_types["WorkOrdersResult"]["properties"]["orders"]["items"]["$ref"],
            serde_json::json!("#/$defs/WorkOrderRead"),
            "the page holds reads"
        );

        let codes = wire_types["WireWorkOrderRefusal"]["oneOf"]
            .as_array()
            .expect("the refusal is a tagged union")
            .iter()
            .map(|variant| {
                variant["properties"]["code"]["const"]
                    .as_str()
                    .expect("every refusal variant is tagged by a `code` const")
            })
            .collect::<Vec<_>>();
        let host_only = "authority_not_installed";
        let visible = meerkat_workgraph::WORK_ORDER_REFUSAL_CODES
            .iter()
            .copied()
            .filter(|code| *code != host_only)
            .collect::<Vec<_>>();
        assert_eq!(
            codes, visible,
            "the emitted refusal codes are the caller-visible vocabulary, in its order"
        );
        for file in [
            "wire-types.json",
            "params.json",
            "rpc-methods.json",
            "errors.json",
        ] {
            assert!(
                !read_text(file).contains(host_only),
                "{file} must not name the host's own refusal code"
            );
        }

        let id_params = &params["WorkOrderIdParams"];
        assert_eq!(
            id_params["properties"]
                .as_object()
                .expect("properties")
                .keys()
                .collect::<Vec<_>>(),
            ["order_id"],
            "workgraph/orders/get takes the order id and nothing else"
        );
        assert_eq!(id_params["additionalProperties"], serde_json::json!(false));
        assert_eq!(
            params["WorkOrderFilter"]["additionalProperties"],
            serde_json::json!(false),
            "an order filter refuses a field it does not know"
        );

        fs::remove_dir_all(&output_dir).unwrap();
    }

    /// The contracts the register's readback names are exported; the
    /// refusal union is tagged by exactly the register's refusal codes, in
    /// their order; the request takes the two ways to name a responsibility
    /// and nothing else. The input has a closed set of steps and names no actor.
    #[test]
    fn emitted_work_register_read_contracts_are_exported_with_their_closed_codes() {
        let output_dir = temp_output_dir("work-register-read-contracts");
        emit_all_schemas(&output_dir).expect("emit schemas");
        let read = |file: &str| -> serde_json::Value {
            serde_json::from_str(&fs::read_to_string(output_dir.join(file)).unwrap()).unwrap()
        };
        let wire_types = read("wire-types.json");
        let params = read("params.json");

        for expected in [
            "WorkRegisterCitation",
            "WorkRegisterReadback",
            "WireWorkRegisterRefusal",
            "WorkRegisterErrorData",
        ] {
            assert!(
                wire_types.get(expected).is_some(),
                "missing register wire schema {expected}"
            );
        }
        let cite = &params["WorkRegisterCiteParams"];
        assert_eq!(cite["additionalProperties"], false);
        let fields = cite["properties"].as_object().unwrap();
        let required = cite["required"].as_array().unwrap();
        assert_eq!(fields.len(), 7);
        assert_eq!(required.len(), 7);
        for name in [
            "key",
            "namespace",
            "proposal_id",
            "responsibility_id",
            "ruling_id",
            "topic",
            "work_id",
        ] {
            assert!(fields.contains_key(name) && required.iter().any(|key| key == name));
        }
        let read_params = &params["WorkRegisterReadParams"];
        assert_eq!(
            read_params["properties"]
                .as_object()
                .expect("the register read's params schema has properties")
                .keys()
                .collect::<Vec<_>>(),
            ["responsibility_id", "work_id"],
            "workgraph/register/read takes the two ways to name a responsibility and nothing else"
        );
        assert_eq!(
            read_params["additionalProperties"],
            serde_json::json!(false)
        );

        let codes = wire_types["WireWorkRegisterRefusal"]["oneOf"]
            .as_array()
            .expect("the refusal is a tagged union")
            .iter()
            .map(|variant| {
                variant["properties"]["code"]["const"]
                    .as_str()
                    .expect("every refusal variant is tagged by a `code` const")
            })
            .collect::<Vec<_>>();
        assert_eq!(
            codes,
            meerkat_workgraph::WORK_REGISTER_REFUSAL_CODES,
            "the emitted refusal codes are the register's vocabulary, in its order"
        );
        assert_eq!(
            wire_types["WorkRegisterErrorData"]["properties"]["work_register_refusal"]["$ref"],
            serde_json::json!("#/$defs/WireWorkRegisterRefusal"),
            "the error data carries the refusal"
        );

        let input = &params["WorkRegisterInputParams"];
        assert_eq!(input["additionalProperties"], false);
        assert_eq!(input["required"].as_array().unwrap().len(), 2);
        let steps = input["$defs"]["WorkRegisterInput"]["oneOf"]
            .as_array()
            .unwrap();
        let names: Vec<_> = steps
            .iter()
            .map(|step| {
                assert_eq!(step["additionalProperties"], false);
                assert!(step["properties"].get("actor").is_none());
                let name = &step["properties"]["step"]["const"];
                assert_eq!(
                    step["required"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|key| key == "expected_version"),
                    name != "open"
                );
                name
            })
            .collect();
        let receipt_steps = wire_types["WorkRegisterOutcome"]["$defs"]["WorkRegisterStep"]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| &step["const"])
            .collect::<Vec<_>>();
        assert_eq!(names, receipt_steps);
        // Only the public request, receipt and outcome are on the wire.
        let named = |document: &serde_json::Value, name: &str| {
            document.get(name).is_some()
                || document
                    .as_object()
                    .expect("schema artifact is an object")
                    .values()
                    .any(|schema| schema.pointer(&format!("/$defs/{name}")).is_some())
        };
        for unserved in [
            "WorkRegisterRequest",
            "WorkRegisterEvent",
            "WorkRegisterRefusal",
            "WorkSuccessionRead",
        ] {
            for (file, document) in [("wire-types.json", &wire_types), ("params.json", &params)] {
                assert!(
                    !named(document, unserved),
                    "{unserved} must have no schema in {file}"
                );
            }
        }

        fs::remove_dir_all(&output_dir).unwrap();
    }

    #[test]
    fn emitted_workgraph_goal_attention_contracts_are_exported() {
        let output_dir = temp_output_dir("workgraph-goal-attention-contracts");
        emit_all_schemas(&output_dir).expect("emit schemas");

        let wire_types: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("wire-types.json")).unwrap()).unwrap();
        let contracts = wire_types.as_object().expect("wire-types object");
        for expected in [
            "AttentionBindingRequest",
            "AttentionBindingResult",
            "AttentionContinueOutcome",
            "AttentionContinueResult",
            "AttentionDelegatedAuthority",
            "AttentionContextProjection",
            "AttentionListRequest",
            "AttentionListResult",
            "AttentionContinuityVerdict",
            "AttentionContinuityView",
            "AttentionLedgerEvidence",
            "AttentionWitnessView",
            "AttentionMarkedByView",
            "AttentionReconciliationView",
            "AttentionStartPass",
            "AttentionStartPassDecision",
            "AttentionStartPassNotRunReason",
            "AttentionTurnStarts",
            "AttentionWeighingRecordValue",
            "AttentionWeighingVerdictValue",
            "AttentionWeighingView",
            "AttentionPauseRequest",
            "AttentionProjectionPolicy",
            "AttentionProjectionRequest",
            "AttentionProjectionResult",
            "AttentionProjectionText",
            "AttentionReassignRequest",
            "AttentionReassignResult",
            "GoalAttentionTarget",
            "GoalConfirmRequest",
            "GoalConfirmResult",
            "GoalCreateRequest",
            "GoalCreateResult",
            "GoalRequestCloseRequest",
            "GoalRequestCloseResult",
            "GoalTerminalStatus",
            "GoalStatusRequest",
            "GoalStatusResult",
            "PolicyEscalateRequest",
            "PublicGoalCompletionPolicy",
            "PublicGoalCreateRequest",
            "PublicGoalRequestCloseRequest",
            "ProjectedAttentionAuthority",
            "WorkAttentionBinding",
            "WorkAttentionBindingId",
            "WorkAttentionMode",
            "WorkAttentionStatus",
            "WorkAttentionTarget",
            "WorkCompletionPolicy",
            "WorkItemRef",
        ] {
            assert!(
                contracts.contains_key(expected),
                "missing WorkGraph goal/attention schema {expected}"
            );
        }

        let goal_create = contracts
            .get("GoalCreateRequest")
            .expect("GoalCreateRequest schema");
        assert!(
            goal_create
                .pointer("/properties/target")
                .is_some_and(|target| target.to_string().contains("GoalAttentionTarget")),
            "goal create must use the narrow host target contract"
        );

        fs::remove_dir_all(&output_dir).unwrap();
    }

    /// `WireEvent.known_payloads.tool_config_changed` describes the event as
    /// it is serialized: one built now and one stored by 0.9.3 (served back
    /// with its `persisted` bit) both validate against it.
    #[test]
    fn emitted_known_tool_config_changed_payload_accepts_serialized_events() {
        let output_dir = temp_output_dir("known-tool-config-changed");
        emit_all_schemas(&output_dir).expect("emit schemas");
        let events: serde_json::Value =
            serde_json::from_slice(&fs::read(output_dir.join("events.json")).unwrap()).unwrap();
        let known = &events["WireEvent"]["known_payloads"]["tool_config_changed"];

        let built = serde_json::to_value(meerkat_core::AgentEvent::ToolConfigChanged {
            payload: meerkat_core::ToolConfigChangedPayload::new(
                meerkat_core::ToolConfigChangeOperation::Reload,
                "tool_scope",
                meerkat_core::ToolConfigChangeStatus::boundary_applied(true, false, 3),
            )
            .with_applied_at_turn(Some(2))
            .with_domain(Some(meerkat_core::event::ToolConfigChangeDomain::ToolScope)),
        })
        .unwrap();
        assert_schema_accepts(known, &built);

        let stored_093 = serde_json::json!({
            "type": "tool_config_changed",
            "payload": {
                "operation": "reload",
                "target": "tool_scope",
                "status_info": {
                    "kind": "boundary_applied",
                    "base_changed": true,
                    "visible_changed": false,
                    "revision": 3
                },
                "persisted": false,
                "applied_at_turn": 2,
                "domain": "tool_scope"
            }
        });
        let decoded: meerkat_core::AgentEvent = serde_json::from_value(stored_093.clone()).unwrap();
        let served = serde_json::to_value(&decoded).unwrap();
        assert_eq!(served, stored_093, "a 0.9.3 event is served as stored");
        assert_schema_accepts(known, &served);

        let mut without_status = built;
        without_status["payload"]
            .as_object_mut()
            .unwrap()
            .remove("status_info");
        assert_schema_rejects(known, &without_status);

        fs::remove_dir_all(&output_dir).unwrap();
    }
}
