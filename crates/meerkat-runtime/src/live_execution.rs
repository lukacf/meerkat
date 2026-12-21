//! Runtime-owned sealing of generated GPT Live delegation authority.
//!
//! Provider-neutral vocabulary lives in `meerkat-core`. The generated
//! `MeerkatMachine` effects live here, so this crate is the lowest layer that
//! can turn those effects into unforgeable reconciliation and consequential
//! dispatch witnesses without exposing a public minting constructor.

#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

#[cfg(target_arch = "wasm32")]
use crate::tokio;
use meerkat_core::exact_operation::ExactOperationIdentity;
pub use meerkat_core::{
    CanonicalContextRevision, LiveBridgeCancellationReason, LiveBridgeEffectKind,
    LiveBridgeEffectOutcome, LiveBridgeOperationCorrelation, LiveBridgeOperationPhase,
    LiveBridgeOutputKind, LiveBridgeProviderCorrelation, LiveBridgeRequestDigest,
    LiveBridgeSubmissionObservation, LiveBridgeSubmissionState, LiveExecutionCapabilities,
    LiveExecutionChannelPhase, LiveExecutionMode, MeerkatExecutionTerminal,
};
use meerkat_core::{
    FinalLiveUserTranscriptCommitEvidence, FinalLiveUserTranscriptDisposition,
    LiveAppendDeliveryOutcome, LiveChannelId, LiveHandoffReconciliation, LiveResultDisposition,
    LiveUserTurnCorrelation, NormalizedLiveUserInputDigest, ProvisionalLiveHandoff, SessionId,
    ToolDispatchAdmission, ToolDispatchContext, ToolUnavailableReason,
};
#[cfg(feature = "live")]
use meerkat_live::{
    LiveSidebandAppendAuthority, LiveSidebandDelegationRef, LiveSidebandFinishedNoticeAuthority,
    LiveSidebandNarrationAuthority, LiveSidebandReleaseAuthority, ProviderWebrtcBinding,
};
use sha2::{Digest, Sha256};
#[cfg(feature = "live")]
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
#[cfg(feature = "live")]
use std::sync::atomic::Ordering;

use crate::meerkat_machine::dsl::{
    LiveContextAppendObservation, LiveContextRowDisposition,
    LiveDelegationCancellationOutcome as DslLiveDelegationCancellationOutcome,
    LiveDelegationCancellationReason as DslLiveDelegationCancellationReason,
    LiveDelegationReconciliation,
    LiveDelegationResultDeliveryObservation as DslLiveDelegationResultDeliveryObservation,
    LiveDelegationResultDisposition,
    LiveDelegationWorkerTerminalKind as DslLiveDelegationWorkerTerminalKind, MeerkatMachineEffect,
    OperationId as DslOperationId,
};

use crate::live_context_mirror::CommittedLiveContextRow;

/// Failure while sealing a generated live-delegation effect.
///
/// Values are deliberately absent from every variant so provider correlation
/// and operation identifiers cannot leak through diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LiveExecutionAuthorityError {
    #[error("generated live delegation effect does not match the exact operation correlation")]
    CorrelationMismatch,
    #[error("generated live delegation reconciliation remained provisional")]
    ProvisionalReconciliation,
    #[error("consequential authority requires a confirmed final-user-input receipt")]
    FinalUserInputNotConfirmed,
    #[error("canonical final-user-input evidence does not match the exact live interaction")]
    TranscriptEvidenceMismatch,
    #[error("canonical final-user-input evidence has an invalid terminal shape")]
    InvalidTranscriptEvidence,
    #[error("generated live delegation effect disagrees with canonical transcript evidence")]
    ReconciliationMismatch,
    #[error("generated live append effect does not match the exact pre-send authority")]
    AppendAuthorityMismatch,
    #[error("generated live result delivery effect does not match the exact release authority")]
    ResultDeliveryAuthorityMismatch,
    #[error("live result text does not match the generated delivery digest")]
    ResultDeliveryDigestMismatch,
    #[error("generated live delegation admission does not match the exact operation")]
    DelegationAdmissionMismatch,
    #[error("generated live delegation worker authority does not match the exact operation")]
    DelegationWorkerAuthorityMismatch,
    #[error("generated live context authority does not match the active provider binding")]
    ProviderBindingMismatch,
    #[error("generated live release authority does not match the opaque provider delegation")]
    ProviderDelegationMismatch,
    #[error("generated live context authority was already converted for provider dispatch")]
    ProviderDispatchAlreadyConverted,
    #[error("generated assistant output handle does not match the exact playback target")]
    AssistantOutputMismatch,
    #[error("generated assistant output handle was already consumed")]
    AssistantOutputAlreadyConsumed,
    #[error("generated assistant output handle already has a terminal dispatch in flight")]
    AssistantOutputAlreadyReserved,
    #[error("live delegation tool execution admission is already terminal")]
    ToolExecutionAdmissionTerminal,
    #[error("generated live bridge authority does not match the exact operation")]
    BridgeOperationMismatch,
    #[error("generated live bridge effect authority does not match the exact dispatch")]
    BridgeEffectMismatch,
    #[error("generated live bridge submission authority does not match the exact output")]
    BridgeSubmissionMismatch,
}

/// Read-only projection of the exact generated live runtime binding.
///
/// This carries no mutation authority. Every lifecycle input repeats these
/// atoms and is rejected if the generated binding has changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveDelegationRuntimeBinding {
    session_id: SessionId,
    channel_id: LiveChannelId,
    runtime_id: crate::identifiers::LogicalRuntimeId,
    fence_token: u64,
    generation: u64,
}

impl LiveDelegationRuntimeBinding {
    pub(crate) fn new(
        session_id: SessionId,
        channel_id: LiveChannelId,
        runtime_id: crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
    ) -> Self {
        Self {
            session_id,
            channel_id,
            runtime_id,
            fence_token,
            generation,
        }
    }

    /// Construct an exact binding for downstream lifecycle custody tests.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    #[must_use]
    pub fn __test_new(
        session_id: SessionId,
        channel_id: LiveChannelId,
        runtime_id: crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
    ) -> Self {
        Self::new(session_id, channel_id, runtime_id, fence_token, generation)
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn channel_id(&self) -> &LiveChannelId {
        &self.channel_id
    }

    #[must_use]
    pub fn runtime_id(&self) -> &crate::identifiers::LogicalRuntimeId {
        &self.runtime_id
    }

    #[must_use]
    pub const fn fence_token(&self) -> u64 {
        self.fence_token
    }

    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }
}

/// Session event publication for committed live channel closes. The runtime
/// calls it once per committed close, after `RecordLiveCloseClosed`, with the
/// typed reason the closing path named (a media fault recorded by the
/// generated media-health edge takes precedence) and, for a media fault,
/// whether the session's one reopen is still available.
#[async_trait::async_trait]
pub trait LiveChannelCloseEventPublisher: Send + Sync {
    async fn publish_live_channel_closed(
        &self,
        session_id: &SessionId,
        channel_id: &LiveChannelId,
        reason: meerkat_core::LiveChannelCloseReason,
        reopen_recommended: bool,
    );

    /// Finalized unregister removed the session's runtime entry, so the
    /// machine no longer holds a Closed record for any of its channels and
    /// the close tombstones kept for them may go. Called exactly once per
    /// committed unregister, after its durability transaction; never on a
    /// resume or on an unregister that rolled back.
    async fn retire_live_session_close_tombstones(&self, _session_id: &SessionId) {}
}

/// The generated verdict on one channel's first assistant output
/// (`LiveChannelMediaHealthJudged`): a media fault when the output's
/// transcript was non-empty but the client decoded no audible audio for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveMediaHealthJudgement {
    media_faulted: bool,
    reopen_recommended: bool,
}

impl LiveMediaHealthJudgement {
    pub(crate) const fn new(media_faulted: bool, reopen_recommended: bool) -> Self {
        Self {
            media_faulted,
            reopen_recommended,
        }
    }

    /// The output decoded silent: the channel's media path is broken and the
    /// channel must close with reason `media_fault`.
    #[must_use]
    pub const fn media_faulted(&self) -> bool {
        self.media_faulted
    }

    /// For a media fault: the session's one media-fault reopen is still
    /// available, so the client may reopen with the retained context.
    #[must_use]
    pub const fn reopen_recommended(&self) -> bool {
        self.reopen_recommended
    }
}

pub(crate) fn bridge_phase_from_dsl(
    phase: crate::meerkat_machine::dsl::LiveBridgeOperationPhase,
) -> LiveBridgeOperationPhase {
    match phase {
        crate::meerkat_machine::dsl::LiveBridgeOperationPhase::PreFinalInference => {
            LiveBridgeOperationPhase::PreFinalInference
        }
        crate::meerkat_machine::dsl::LiveBridgeOperationPhase::FinalInputAuthorized => {
            LiveBridgeOperationPhase::FinalInputAuthorized
        }
        crate::meerkat_machine::dsl::LiveBridgeOperationPhase::ExecutionRunning => {
            LiveBridgeOperationPhase::ExecutionRunning
        }
        crate::meerkat_machine::dsl::LiveBridgeOperationPhase::CancellationAuthorized => {
            LiveBridgeOperationPhase::CancellationAuthorized
        }
        crate::meerkat_machine::dsl::LiveBridgeOperationPhase::ExecutionTerminal => {
            LiveBridgeOperationPhase::ExecutionTerminal
        }
    }
}

pub(crate) const fn bridge_terminal_from_dsl(
    terminal: crate::meerkat_machine::dsl::MeerkatExecutionTerminal,
) -> MeerkatExecutionTerminal {
    use crate::meerkat_machine::dsl::MeerkatExecutionTerminal as Dsl;
    match terminal {
        Dsl::Completed => MeerkatExecutionTerminal::Completed,
        Dsl::Rejected => MeerkatExecutionTerminal::Rejected,
        Dsl::Failed => MeerkatExecutionTerminal::Failed,
        Dsl::TimedOut => MeerkatExecutionTerminal::TimedOut,
        Dsl::Unrecoverable => MeerkatExecutionTerminal::Unrecoverable,
        Dsl::Cancelled => MeerkatExecutionTerminal::Cancelled,
        Dsl::Superseded => MeerkatExecutionTerminal::Superseded,
    }
}

pub(crate) const fn bridge_submission_state_from_dsl(
    state: crate::meerkat_machine::dsl::LiveBridgeSubmissionState,
) -> LiveBridgeSubmissionState {
    use crate::meerkat_machine::dsl::LiveBridgeSubmissionState as Dsl;
    match state {
        Dsl::SubmissionAuthorized => LiveBridgeSubmissionState::SubmissionAuthorized,
        Dsl::SubmissionAttemptClaimed => LiveBridgeSubmissionState::SubmissionAttemptClaimed,
        Dsl::LocalWriteCompletedAwaitingProof => {
            LiveBridgeSubmissionState::LocalWriteCompletedAwaitingProof
        }
        Dsl::ProviderProcessed => LiveBridgeSubmissionState::ProviderProcessed,
        Dsl::ProviderRejected => LiveBridgeSubmissionState::ProviderRejected,
        Dsl::SubmissionAmbiguous => LiveBridgeSubmissionState::SubmissionAmbiguous,
        Dsl::CallExpired => LiveBridgeSubmissionState::CallExpired,
        Dsl::CallAbandonedByClose => LiveBridgeSubmissionState::CallAbandonedByClose,
    }
}

pub(crate) const fn bridge_phase_to_dsl(
    phase: LiveBridgeOperationPhase,
) -> crate::meerkat_machine::dsl::LiveBridgeOperationPhase {
    use crate::meerkat_machine::dsl::LiveBridgeOperationPhase as Dsl;
    match phase {
        LiveBridgeOperationPhase::PreFinalInference => Dsl::PreFinalInference,
        LiveBridgeOperationPhase::FinalInputAuthorized => Dsl::FinalInputAuthorized,
        LiveBridgeOperationPhase::ExecutionRunning => Dsl::ExecutionRunning,
        LiveBridgeOperationPhase::CancellationAuthorized => Dsl::CancellationAuthorized,
        LiveBridgeOperationPhase::ExecutionTerminal => Dsl::ExecutionTerminal,
    }
}

pub(crate) const MAX_DURABLE_LIVE_BRIDGE_OPERATIONS: usize = 128;

/// Canonical, payload-free durable image of generated live bridge authority.
///
/// The runtime lifecycle record persists this image alongside the generated
/// lifecycle atoms. It contains only exact correlation, digests, and terminal
/// facts needed to recover without replaying executor work or provider IO.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LiveBridgeRecoveryImage {
    operations: Vec<LiveBridgeRecoveryOperation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    delegations: Vec<LiveDelegationRecoveryOperation>,
}

/// Payload-free persisted image of generated ClientContext execution custody.
/// No provider output capability or process-local tool gate is recoverable.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LiveDelegationRecoveryOperation {
    operation_id: String,
    channel_id: String,
    channel_revoked: bool,
    interaction_id: String,
    provider_turn_ref: String,
    worker_identity: String,
    worker_ownership: LiveDelegationWorkerOwnership,
    phase: crate::meerkat_machine::dsl::LiveDelegationWorkerPhase,
    reconciliation: LiveDelegationReconciliation,
    terminal: Option<DslLiveDelegationWorkerTerminalKind>,
    cancellation_reason: Option<DslLiveDelegationCancellationReason>,
    abandoned: bool,
    late: bool,
    result_eligible: bool,
    /// Generated schedule state. Older images predate parallel scheduling
    /// and derive it from the worker phase and terminal on restore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    schedule_state: Option<crate::meerkat_machine::dsl::LiveDelegationScheduleState>,
    /// The delegation's last authorized narration kind. A `FinishedPending`
    /// narration is never written (#1820): a runtime from before it cannot
    /// decode the kind, so the session's lifecycle record would read as
    /// malformed there and the session would be quarantined. Nothing is lost:
    /// narration memory only gates narration, which needs the channel's live
    /// binding, and an image restores no channel binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_narration: Option<crate::meerkat_machine::dsl::LiveDelegationNarrationKind>,
}

impl LiveDelegationRecoveryOperation {
    /// Schedule state for this durable worker record, deriving one for
    /// images written before the schedule state existed.
    fn effective_schedule_state(&self) -> crate::meerkat_machine::dsl::LiveDelegationScheduleState {
        use crate::meerkat_machine::dsl::{
            LiveDelegationScheduleState as Schedule, LiveDelegationWorkerPhase as Phase,
        };
        if let Some(state) = self.schedule_state {
            return state;
        }
        match (self.phase, self.terminal) {
            (Phase::StartAuthorized, _) => Schedule::Claimed,
            (Phase::Running | Phase::CancelAuthorized, None) => Schedule::Running,
            (Phase::Failed, None) => Schedule::Failed,
            (_, Some(DslLiveDelegationWorkerTerminalKind::Completed)) => Schedule::Completed,
            (_, Some(DslLiveDelegationWorkerTerminalKind::Cancelled)) => Schedule::Cancelled,
            (_, Some(DslLiveDelegationWorkerTerminalKind::Blocked)) => Schedule::Blocked,
            (_, Some(DslLiveDelegationWorkerTerminalKind::Failed) | None) => Schedule::Failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LiveBridgeRecoveryOperation {
    operation_id: String,
    channel_id: String,
    interaction_id: String,
    provider_turn_ref: String,
    provider_delegation_ref: String,
    provider_call_ref: String,
    source_agent_identity: String,
    canonical_context_revision: String,
    request_digest: String,
    phase: LiveBridgeOperationPhase,
    #[serde(default)]
    execution_started: Option<bool>,
    // Older V5 rows predate the explicit projection obligation. Missing is
    // distinct from explicit false so restore can retain conservative debt
    // for a legacy terminal that may have been fabricated after execution
    // started, while new pre-execution cancels encode false explicitly.
    #[serde(default)]
    outcome_receipt_required: Option<bool>,
    #[serde(default)]
    outcome_receipt_recorded: bool,
    terminal: Option<MeerkatExecutionTerminal>,
    result_digest: Option<String>,
    cancellation_reason: Option<LiveBridgeCancellationReason>,
    submission_output_kind: Option<LiveBridgeOutputKind>,
    submission_digest: Option<String>,
    submission_state: Option<LiveBridgeSubmissionState>,
    current_for_channel: bool,
    channel_revoked: bool,
}

impl LiveBridgeRecoveryImage {
    pub(crate) fn validate_bound(&self) -> Result<(), String> {
        if self.operations.len() > MAX_DURABLE_LIVE_BRIDGE_OPERATIONS {
            return Err(format!(
                "durable live bridge recovery image exceeds the hard operation bound of {MAX_DURABLE_LIVE_BRIDGE_OPERATIONS}"
            ));
        }
        Ok(())
    }

    pub(crate) fn capture(
        state: &crate::meerkat_machine::dsl::MeerkatMachineState,
    ) -> Result<Self, String> {
        if state.live_bridge_channel_by_operation.len() > MAX_DURABLE_LIVE_BRIDGE_OPERATIONS {
            return Err(format!(
                "generated live bridge recovery image exceeds the hard operation bound of {MAX_DURABLE_LIVE_BRIDGE_OPERATIONS}"
            ));
        }
        let required = |value: Option<String>, operation_id: &str, field: &str| {
            value.ok_or_else(|| {
                format!("live bridge operation {operation_id} is missing generated {field}")
            })
        };
        let mut operations = Vec::with_capacity(state.live_bridge_channel_by_operation.len());
        for (operation_id, channel_id) in &state.live_bridge_channel_by_operation {
            let key = operation_id.0.as_str();
            let phase = state
                .live_bridge_phase_by_operation
                .get(operation_id)
                .copied()
                .map(bridge_phase_from_dsl)
                .ok_or_else(|| format!("live bridge operation {key} is missing generated phase"))?;
            let terminal = state
                .live_bridge_execution_terminal_by_operation
                .get(operation_id)
                .copied()
                .map(bridge_terminal_from_dsl);
            let execution_started = state
                .live_bridge_execution_started_operations
                .contains(operation_id);
            let outcome_receipt_required = state
                .live_bridge_outcome_receipt_required_operations
                .contains(operation_id);
            let outcome_receipt_recorded = state
                .live_bridge_outcome_receipt_operations
                .contains(operation_id);
            if (phase == LiveBridgeOperationPhase::ExecutionRunning
                || matches!(
                    terminal,
                    Some(MeerkatExecutionTerminal::Completed | MeerkatExecutionTerminal::Failed)
                ))
                && !execution_started
            {
                return Err(format!(
                    "live bridge operation {key} is missing generated execution-start evidence"
                ));
            }
            if execution_started && !outcome_receipt_required {
                return Err(format!(
                    "live bridge operation {key} is missing its generated outcome-receipt obligation"
                ));
            }
            if outcome_receipt_recorded && !outcome_receipt_required {
                return Err(format!(
                    "live bridge operation {key} records an outcome receipt without an obligation"
                ));
            }
            operations.push(LiveBridgeRecoveryOperation {
                operation_id: operation_id.0.clone(),
                channel_id: channel_id.clone(),
                interaction_id: required(
                    state.live_bridge_interaction_by_operation.get(operation_id).cloned(),
                    key,
                    "interaction",
                )?,
                provider_turn_ref: required(
                    state.live_bridge_provider_turn_by_operation.get(operation_id).cloned(),
                    key,
                    "provider turn",
                )?,
                provider_delegation_ref: required(
                    state
                        .live_bridge_provider_delegation_by_operation
                        .get(operation_id)
                        .cloned(),
                    key,
                    "provider delegation",
                )?,
                provider_call_ref: required(
                    state.live_bridge_provider_call_by_operation.get(operation_id).cloned(),
                    key,
                    "provider call",
                )?,
                source_agent_identity: state
                    .live_bridge_agent_identity_by_operation
                    .get(operation_id)
                    .map(|value| value.0.clone())
                    .ok_or_else(|| {
                        format!(
                            "live bridge operation {key} is missing generated source identity"
                        )
                    })?,
                canonical_context_revision: required(
                    state.live_bridge_context_revision_by_operation.get(operation_id).cloned(),
                    key,
                    "context revision",
                )?,
                request_digest: required(
                    state.live_bridge_request_digest_by_operation.get(operation_id).cloned(),
                    key,
                    "request digest",
                )?,
                phase,
                execution_started: Some(execution_started),
                outcome_receipt_required: Some(outcome_receipt_required),
                outcome_receipt_recorded,
                terminal,
                result_digest: state
                    .live_bridge_execution_result_digest_by_operation
                    .get(operation_id)
                    .cloned(),
                cancellation_reason: state
                    .live_bridge_cancellation_reason_by_operation
                    .get(operation_id)
                    .copied()
                    .map(|reason| match reason {
                        crate::meerkat_machine::dsl::LiveBridgeCancellationReason::BargeIn => LiveBridgeCancellationReason::BargeIn,
                        crate::meerkat_machine::dsl::LiveBridgeCancellationReason::ChannelClose => LiveBridgeCancellationReason::ChannelClose,
                        crate::meerkat_machine::dsl::LiveBridgeCancellationReason::Restart => LiveBridgeCancellationReason::Restart,
                        crate::meerkat_machine::dsl::LiveBridgeCancellationReason::ProtocolDrift => LiveBridgeCancellationReason::ProtocolDrift,
                    }),
                submission_output_kind: state
                    .live_bridge_submission_output_kind_by_operation
                    .get(operation_id)
                    .copied()
                    .map(|kind| match kind {
                        crate::meerkat_machine::dsl::LiveBridgeOutputKind::Success => LiveBridgeOutputKind::Success,
                        crate::meerkat_machine::dsl::LiveBridgeOutputKind::FailureProjection => LiveBridgeOutputKind::FailureProjection,
                    }),
                submission_digest: state
                    .live_bridge_submission_digest_by_operation
                    .get(operation_id)
                    .cloned(),
                submission_state: state
                    .live_bridge_submission_state_by_operation
                    .get(operation_id)
                    .copied()
                    .map(bridge_submission_state_from_dsl),
                current_for_channel: state
                    .live_bridge_operation_by_channel
                    .get(channel_id)
                    == Some(operation_id),
                channel_revoked: state.live_revoked_execution_channels.contains(channel_id),
            });
        }
        let mut delegations =
            Vec::with_capacity(state.live_delegation_worker_identity_by_operation.len());
        for (operation_id, worker_identity) in &state.live_delegation_worker_identity_by_operation {
            let key = operation_id.0.as_str();
            let interaction_id = required(
                state
                    .live_delegation_interaction_by_operation
                    .get(operation_id)
                    .cloned(),
                key,
                "delegation interaction",
            )?;
            let channel_id = required(
                state
                    .live_interaction_channel_by_id
                    .get(&interaction_id)
                    .cloned(),
                key,
                "delegation channel",
            )?;
            delegations.push(LiveDelegationRecoveryOperation {
                operation_id: operation_id.0.clone(),
                channel_revoked: state.live_revoked_execution_channels.contains(&channel_id),
                channel_id,
                abandoned: state.live_abandoned_interactions.contains(&interaction_id),
                interaction_id,
                provider_turn_ref: required(
                    state
                        .live_delegation_provider_turn_by_operation
                        .get(operation_id)
                        .cloned(),
                    key,
                    "delegation provider turn",
                )?,
                worker_identity: worker_identity.clone(),
                worker_ownership: if state
                    .live_delegation_existing_member_operations
                    .contains(operation_id)
                {
                    LiveDelegationWorkerOwnership::ExistingMember
                } else {
                    LiveDelegationWorkerOwnership::OwnedMember
                },
                phase: *state
                    .live_delegation_worker_phase_by_operation
                    .get(operation_id)
                    .ok_or_else(|| format!("delegation {key} has no generated worker phase"))?,
                reconciliation: *state
                    .live_delegation_reconciliation_by_operation
                    .get(operation_id)
                    .ok_or_else(|| format!("delegation {key} has no generated reconciliation"))?,
                terminal: state
                    .live_delegation_worker_terminal_by_operation
                    .get(operation_id)
                    .copied(),
                cancellation_reason: state
                    .live_delegation_cancellation_reason_by_operation
                    .get(operation_id)
                    .copied(),
                late: state
                    .live_delegation_late_terminal_operations
                    .contains(operation_id),
                result_eligible: state
                    .live_delegation_result_eligible_operations
                    .contains(operation_id),
                schedule_state: state
                    .live_delegation_schedule_state_by_operation
                    .get(operation_id)
                    .copied(),
                last_narration: state
                    .live_delegation_last_narration_by_operation
                    .get(operation_id)
                    .copied()
                    .filter(|kind| {
                        *kind
                            != crate::meerkat_machine::dsl::LiveDelegationNarrationKind::FinishedPending
                    }),
            });
        }
        delegations.sort_by(|a, b| a.operation_id.cmp(&b.operation_id));
        Ok(Self {
            operations,
            delegations,
        })
    }

    pub(crate) fn restore_into(
        &self,
        state: &mut crate::meerkat_machine::dsl::MeerkatMachineState,
    ) -> Result<(), String> {
        self.validate_bound()?;
        for operation in &self.operations {
            let terminal_proves_execution = matches!(
                operation.terminal,
                Some(MeerkatExecutionTerminal::Completed | MeerkatExecutionTerminal::Failed)
            );
            if operation.execution_started == Some(false)
                && (operation.phase == LiveBridgeOperationPhase::ExecutionRunning
                    || terminal_proves_execution)
            {
                return Err(format!(
                    "durable live bridge operation {} explicitly denies a proven execution start",
                    operation.operation_id
                ));
            }
            let execution_started = operation.execution_started.unwrap_or(matches!(
                operation.phase,
                LiveBridgeOperationPhase::ExecutionRunning
                    | LiveBridgeOperationPhase::ExecutionTerminal
            ));
            let outcome_receipt_required = operation
                .outcome_receipt_required
                .unwrap_or(execution_started);
            if execution_started && !outcome_receipt_required {
                return Err(format!(
                    "durable live bridge operation {} started without an outcome-receipt obligation",
                    operation.operation_id
                ));
            }
            if operation.outcome_receipt_recorded && !outcome_receipt_required {
                return Err(format!(
                    "durable live bridge operation {} records an outcome receipt without a matching obligation",
                    operation.operation_id
                ));
            }
            let operation_id =
                crate::meerkat_machine::dsl::OperationId(operation.operation_id.clone());
            if state
                .live_bridge_channel_by_operation
                .insert(operation_id.clone(), operation.channel_id.clone())
                .is_some()
            {
                return Err(format!(
                    "durable live bridge image duplicates operation {}",
                    operation.operation_id
                ));
            }
            state
                .live_bridge_interaction_by_operation
                .insert(operation_id.clone(), operation.interaction_id.clone());
            state
                .live_bridge_provider_turn_by_operation
                .insert(operation_id.clone(), operation.provider_turn_ref.clone());
            state.live_bridge_provider_delegation_by_operation.insert(
                operation_id.clone(),
                operation.provider_delegation_ref.clone(),
            );
            state
                .live_bridge_provider_call_by_operation
                .insert(operation_id.clone(), operation.provider_call_ref.clone());
            state.live_bridge_agent_identity_by_operation.insert(
                operation_id.clone(),
                crate::meerkat_machine::dsl::AgentIdentity(operation.source_agent_identity.clone()),
            );
            state.live_bridge_context_revision_by_operation.insert(
                operation_id.clone(),
                operation.canonical_context_revision.clone(),
            );
            state
                .live_bridge_request_digest_by_operation
                .insert(operation_id.clone(), operation.request_digest.clone());
            state
                .live_bridge_phase_by_operation
                .insert(operation_id.clone(), bridge_phase_to_dsl(operation.phase));
            if execution_started {
                state
                    .live_bridge_execution_started_operations
                    .insert(operation_id.clone());
            }
            if outcome_receipt_required {
                state
                    .live_bridge_outcome_receipt_required_operations
                    .insert(operation_id.clone());
            }
            if operation.outcome_receipt_recorded {
                state
                    .live_bridge_outcome_receipt_operations
                    .insert(operation_id.clone());
            }
            if let Some(terminal) = operation.terminal {
                state
                    .live_bridge_execution_terminal_by_operation
                    .insert(operation_id.clone(), bridge_terminal_to_dsl(terminal));
            }
            if let Some(result_digest) = &operation.result_digest {
                state
                    .live_bridge_execution_result_digest_by_operation
                    .insert(operation_id.clone(), result_digest.clone());
            }
            if let Some(reason) = operation.cancellation_reason {
                let reason = match reason {
                    LiveBridgeCancellationReason::BargeIn => {
                        crate::meerkat_machine::dsl::LiveBridgeCancellationReason::BargeIn
                    }
                    LiveBridgeCancellationReason::ChannelClose => {
                        crate::meerkat_machine::dsl::LiveBridgeCancellationReason::ChannelClose
                    }
                    LiveBridgeCancellationReason::Restart => {
                        crate::meerkat_machine::dsl::LiveBridgeCancellationReason::Restart
                    }
                    LiveBridgeCancellationReason::ProtocolDrift => {
                        crate::meerkat_machine::dsl::LiveBridgeCancellationReason::ProtocolDrift
                    }
                };
                state
                    .live_bridge_cancellation_reason_by_operation
                    .insert(operation_id.clone(), reason);
            }
            if let Some(kind) = operation.submission_output_kind {
                let kind = match kind {
                    LiveBridgeOutputKind::Success => {
                        crate::meerkat_machine::dsl::LiveBridgeOutputKind::Success
                    }
                    LiveBridgeOutputKind::FailureProjection => {
                        crate::meerkat_machine::dsl::LiveBridgeOutputKind::FailureProjection
                    }
                };
                state
                    .live_bridge_submission_output_kind_by_operation
                    .insert(operation_id.clone(), kind);
            }
            if let Some(digest) = &operation.submission_digest {
                state
                    .live_bridge_submission_digest_by_operation
                    .insert(operation_id.clone(), digest.clone());
            }
            if let Some(submission_state) = operation.submission_state {
                state.live_bridge_submission_state_by_operation.insert(
                    operation_id.clone(),
                    bridge_submission_state_to_dsl(submission_state),
                );
            }
            if operation.current_for_channel
                && state
                    .live_bridge_operation_by_channel
                    .insert(operation.channel_id.clone(), operation_id.clone())
                    .is_some()
            {
                return Err(format!(
                    "durable live bridge image duplicates current channel {}",
                    operation.channel_id
                ));
            }
            if operation.channel_revoked {
                state
                    .live_revoked_execution_channels
                    .insert(operation.channel_id.clone());
                state.live_execution_phase_by_channel.insert(
                    operation.channel_id.clone(),
                    crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Revoked,
                );
            }
        }
        for delegation in &self.delegations {
            let operation = DslOperationId(delegation.operation_id.clone());
            if delegation.channel_revoked {
                state
                    .live_revoked_execution_channels
                    .insert(delegation.channel_id.clone());
                state.live_execution_phase_by_channel.insert(
                    delegation.channel_id.clone(),
                    crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Revoked,
                );
            }
            if state
                .live_delegation_worker_identity_by_operation
                .insert(operation.clone(), delegation.worker_identity.clone())
                .is_some()
            {
                return Err(format!(
                    "durable live image duplicates delegation {}",
                    delegation.operation_id
                ));
            }
            if let Some(channel) = state.live_interaction_channel_by_id.insert(
                delegation.interaction_id.clone(),
                delegation.channel_id.clone(),
            ) && channel != delegation.channel_id
            {
                return Err(
                    "durable delegation interaction has conflicting channel custody".to_string(),
                );
            }
            state
                .live_delegation_interaction_by_operation
                .insert(operation.clone(), delegation.interaction_id.clone());
            state
                .live_delegation_channel_by_operation
                .insert(operation.clone(), delegation.channel_id.clone());
            let schedule_state = delegation.effective_schedule_state();
            state
                .live_delegation_schedule_state_by_operation
                .insert(operation.clone(), schedule_state);
            if let Some(kind) = delegation.last_narration {
                state
                    .live_delegation_last_narration_by_operation
                    .insert(operation.clone(), kind);
            }
            // Worker slots exist only on a channel that is still bound; a
            // cold image never restores one, so the count stays absent.
            if matches!(
                schedule_state,
                crate::meerkat_machine::dsl::LiveDelegationScheduleState::Claimed
                    | crate::meerkat_machine::dsl::LiveDelegationScheduleState::Running
            ) && state
                .live_execution_runtime_id_by_channel
                .contains_key(&delegation.channel_id)
            {
                *state
                    .live_delegation_active_worker_count_by_channel
                    .entry(delegation.channel_id.clone())
                    .or_insert(0) += 1;
            }
            state
                .live_delegation_provider_turn_by_operation
                .insert(operation.clone(), delegation.provider_turn_ref.clone());
            state
                .live_delegation_reconciliation_by_operation
                .insert(operation.clone(), delegation.reconciliation);
            state
                .live_delegation_worker_phase_by_operation
                .insert(operation.clone(), delegation.phase);
            if delegation.worker_ownership == LiveDelegationWorkerOwnership::ExistingMember {
                state
                    .live_delegation_existing_member_operations
                    .insert(operation.clone());
            }
            if let Some(terminal) = delegation.terminal {
                state
                    .live_delegation_worker_terminal_by_operation
                    .insert(operation.clone(), terminal);
            }
            if let Some(reason) = delegation.cancellation_reason {
                state
                    .live_delegation_cancellation_reason_by_operation
                    .insert(operation.clone(), reason);
            }
            if delegation.abandoned {
                state
                    .live_abandoned_interactions
                    .insert(delegation.interaction_id.clone());
            }
            if delegation.late {
                state
                    .live_delegation_late_terminal_operations
                    .insert(operation.clone());
            }
            if delegation.result_eligible {
                state
                    .live_delegation_result_eligible_operations
                    .insert(operation);
            }
        }
        Ok(())
    }
}

#[cfg(feature = "live")]
pub(crate) fn live_execution_mode_to_dsl(
    mode: LiveExecutionMode,
) -> crate::meerkat_machine::dsl::LiveExecutionMode {
    match mode {
        LiveExecutionMode::FunctionBridge => {
            crate::meerkat_machine::dsl::LiveExecutionMode::FunctionBridge
        }
        LiveExecutionMode::ClientContext => {
            crate::meerkat_machine::dsl::LiveExecutionMode::ClientContext
        }
    }
}

#[cfg(feature = "live")]
pub(crate) const fn live_execution_mode_from_dsl(
    mode: crate::meerkat_machine::dsl::LiveExecutionMode,
) -> LiveExecutionMode {
    match mode {
        crate::meerkat_machine::dsl::LiveExecutionMode::FunctionBridge => {
            LiveExecutionMode::FunctionBridge
        }
        crate::meerkat_machine::dsl::LiveExecutionMode::ClientContext => {
            LiveExecutionMode::ClientContext
        }
    }
}

#[derive(Debug, Clone)]
pub struct LiveExecutionModeAdmission {
    session_id: SessionId,
    channel_id: LiveChannelId,
    profile_id: String,
    mode: LiveExecutionMode,
    capabilities: LiveExecutionCapabilities,
}

#[derive(Debug, Clone)]
struct LiveExecutionProfileDefinition {
    profile_id: String,
    mode: LiveExecutionMode,
    capabilities: LiveExecutionCapabilities,
}

impl LiveExecutionProfileDefinition {
    #[cfg(any(feature = "live", test, feature = "test-support"))]
    pub(crate) fn new(
        profile_id: impl Into<String>,
        mode: LiveExecutionMode,
        capabilities: LiveExecutionCapabilities,
    ) -> Result<Self, LiveExecutionAuthorityError> {
        let profile_id = profile_id.into();
        let selected_available = match mode {
            LiveExecutionMode::FunctionBridge => capabilities.function_bridge,
            LiveExecutionMode::ClientContext => capabilities.client_context,
        };
        if profile_id.is_empty() || !selected_available {
            return Err(LiveExecutionAuthorityError::BridgeOperationMismatch);
        }
        Ok(Self {
            profile_id,
            mode,
            capabilities,
        })
    }
}

#[derive(Debug, Clone)]
pub struct LiveExecutionProfileSelection {
    definition: LiveExecutionProfileDefinition,
}

impl LiveExecutionProfileSelection {
    /// Mint a profile selection only while holding lower Gate0 qualification.
    /// Meerkat's admission owner supplies mode and atoms from its configured
    /// catalog; surfaces and Meta never receive this lower witness.
    #[cfg(feature = "live")]
    pub fn from_experimental_qualification(
        _qualification: &meerkat_llm_core::provider_runtime::ExperimentalRealtimeQualificationWitness,
        profile_id: impl Into<String>,
        mode: LiveExecutionMode,
        capabilities: LiveExecutionCapabilities,
    ) -> Result<Self, LiveExecutionAuthorityError> {
        let definition = LiveExecutionProfileDefinition::new(profile_id, mode, capabilities)?;
        Ok(Self { definition })
    }

    /// Select a public (non-experimental) live execution profile. The public
    /// path has no qualification witness: the released catalog row and the
    /// host's configured binding are its admission, so the host facade owns
    /// the profile catalogue and calls this for exactly those profiles.
    #[cfg(feature = "live")]
    pub fn from_public_profile(
        profile_id: impl Into<String>,
        mode: LiveExecutionMode,
        capabilities: LiveExecutionCapabilities,
    ) -> Result<Self, LiveExecutionAuthorityError> {
        let definition = LiveExecutionProfileDefinition::new(profile_id, mode, capabilities)?;
        Ok(Self { definition })
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn __test_new(
        profile_id: impl Into<String>,
        mode: LiveExecutionMode,
        capabilities: LiveExecutionCapabilities,
    ) -> Result<Self, LiveExecutionAuthorityError> {
        let definition = LiveExecutionProfileDefinition::new(profile_id, mode, capabilities)?;
        Ok(Self { definition })
    }

    #[must_use]
    pub fn profile_id(&self) -> &str {
        &self.definition.profile_id
    }

    #[must_use]
    pub const fn mode(&self) -> LiveExecutionMode {
        self.definition.mode
    }

    #[must_use]
    pub const fn capabilities(&self) -> LiveExecutionCapabilities {
        self.definition.capabilities
    }
}

impl LiveExecutionModeAdmission {
    #[cfg(feature = "live")]
    pub(crate) fn from_generated_effect(
        session_id: &SessionId,
        channel_id: &LiveChannelId,
        profile_id: &str,
        mode: LiveExecutionMode,
        capabilities: LiveExecutionCapabilities,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveExecutionModeAdmissionResolved {
            session_id: effect_session,
            channel_id: effect_channel,
            profile_id: effect_profile,
            resolved_mode,
            function_bridge_available,
            client_context_available,
        } = effect
        else {
            return Ok(None);
        };
        if effect_session != &session_id.to_string()
            || effect_channel != channel_id.as_str()
            || effect_profile != profile_id
            || *resolved_mode != live_execution_mode_to_dsl(mode)
            || *function_bridge_available != capabilities.function_bridge
            || *client_context_available != capabilities.client_context
        {
            return Err(LiveExecutionAuthorityError::BridgeOperationMismatch);
        }
        Ok(Some(Self {
            session_id: session_id.clone(),
            channel_id: channel_id.clone(),
            profile_id: profile_id.to_string(),
            mode,
            capabilities,
        }))
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn channel_id(&self) -> &LiveChannelId {
        &self.channel_id
    }

    #[must_use]
    pub fn profile_id(&self) -> &str {
        &self.profile_id
    }

    #[must_use]
    pub const fn mode(&self) -> LiveExecutionMode {
        self.mode
    }

    #[must_use]
    pub const fn capabilities(&self) -> LiveExecutionCapabilities {
        self.capabilities
    }
}

/// The current generated binding of one live channel: the LLM identity the
/// machine admitted when the channel opened, and the execution profile
/// admitted for it, if any.
///
/// A channel with no admitted profile follows its session's identity. A
/// channel opened under an independently selected profile is governed by that
/// profile, never by the session's text identity. This is a read of generated
/// state, not a reservation: every effect taken on it still goes through its
/// own generated authority.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveChannelBinding {
    identity: meerkat_core::SessionLlmIdentity,
    execution_profile_id: Option<String>,
}

impl LiveChannelBinding {
    #[cfg(feature = "live")]
    pub(crate) fn new(
        identity: meerkat_core::SessionLlmIdentity,
        execution_profile_id: Option<String>,
    ) -> Self {
        Self {
            identity,
            execution_profile_id,
        }
    }

    /// The identity the channel was admitted with.
    #[must_use]
    pub fn identity(&self) -> &meerkat_core::SessionLlmIdentity {
        &self.identity
    }

    #[must_use]
    pub fn into_identity(self) -> meerkat_core::SessionLlmIdentity {
        self.identity
    }

    /// The execution profile admitted for the channel, if it was opened under
    /// an independently selected profile.
    #[must_use]
    pub fn execution_profile_id(&self) -> Option<&str> {
        self.execution_profile_id.as_deref()
    }

    /// Whether the channel follows its session's identity: no execution
    /// profile was admitted for it.
    #[must_use]
    pub fn follows_session_identity(&self) -> bool {
        self.execution_profile_id.is_none()
    }
}

#[cfg(feature = "live")]
pub(crate) fn bridge_effect_to_dsl(
    kind: LiveBridgeEffectKind,
) -> crate::meerkat_machine::dsl::LiveBridgeEffectKind {
    match kind {
        LiveBridgeEffectKind::ModelComputation => {
            crate::meerkat_machine::dsl::LiveBridgeEffectKind::ModelComputation
        }
        LiveBridgeEffectKind::ReadOnlyMemorySnapshot => {
            crate::meerkat_machine::dsl::LiveBridgeEffectKind::ReadOnlyMemorySnapshot
        }
        LiveBridgeEffectKind::ToolDispatch => {
            crate::meerkat_machine::dsl::LiveBridgeEffectKind::ToolDispatch
        }
        LiveBridgeEffectKind::DurableMemoryMutation => {
            crate::meerkat_machine::dsl::LiveBridgeEffectKind::DurableMemoryMutation
        }
        LiveBridgeEffectKind::Comms => crate::meerkat_machine::dsl::LiveBridgeEffectKind::Comms,
        LiveBridgeEffectKind::HelperSpawn => {
            crate::meerkat_machine::dsl::LiveBridgeEffectKind::HelperSpawn
        }
        LiveBridgeEffectKind::ExternalIo => {
            crate::meerkat_machine::dsl::LiveBridgeEffectKind::ExternalIo
        }
    }
}

#[cfg(feature = "live")]
pub(crate) fn bridge_effect_outcome_to_dsl(
    outcome: LiveBridgeEffectOutcome,
) -> crate::meerkat_machine::dsl::LiveBridgeEffectOutcome {
    match outcome {
        LiveBridgeEffectOutcome::Committed => {
            crate::meerkat_machine::dsl::LiveBridgeEffectOutcome::Committed
        }
        LiveBridgeEffectOutcome::Failed => {
            crate::meerkat_machine::dsl::LiveBridgeEffectOutcome::Failed
        }
        LiveBridgeEffectOutcome::Unknown => {
            crate::meerkat_machine::dsl::LiveBridgeEffectOutcome::Unknown
        }
    }
}

pub(crate) fn bridge_terminal_to_dsl(
    terminal: MeerkatExecutionTerminal,
) -> crate::meerkat_machine::dsl::MeerkatExecutionTerminal {
    use crate::meerkat_machine::dsl::MeerkatExecutionTerminal as Dsl;
    match terminal {
        MeerkatExecutionTerminal::Completed => Dsl::Completed,
        MeerkatExecutionTerminal::Rejected => Dsl::Rejected,
        MeerkatExecutionTerminal::Failed => Dsl::Failed,
        MeerkatExecutionTerminal::TimedOut => Dsl::TimedOut,
        MeerkatExecutionTerminal::Unrecoverable => Dsl::Unrecoverable,
        MeerkatExecutionTerminal::Cancelled => Dsl::Cancelled,
        MeerkatExecutionTerminal::Superseded => Dsl::Superseded,
    }
}

#[cfg(feature = "live")]
pub(crate) fn bridge_output_kind_to_dsl(
    kind: LiveBridgeOutputKind,
) -> crate::meerkat_machine::dsl::LiveBridgeOutputKind {
    match kind {
        LiveBridgeOutputKind::Success => crate::meerkat_machine::dsl::LiveBridgeOutputKind::Success,
        LiveBridgeOutputKind::FailureProjection => {
            crate::meerkat_machine::dsl::LiveBridgeOutputKind::FailureProjection
        }
    }
}

#[cfg(feature = "live")]
pub(crate) fn bridge_submission_observation_to_dsl(
    observation: LiveBridgeSubmissionObservation,
) -> crate::meerkat_machine::dsl::LiveBridgeSubmissionObservation {
    use crate::meerkat_machine::dsl::LiveBridgeSubmissionObservation as Dsl;
    match observation {
        LiveBridgeSubmissionObservation::ProviderProcessed => Dsl::ProviderProcessed,
        LiveBridgeSubmissionObservation::ProviderRejected => Dsl::ProviderRejected,
        LiveBridgeSubmissionObservation::SubmissionAmbiguous => Dsl::SubmissionAmbiguous,
        LiveBridgeSubmissionObservation::CallExpired => Dsl::CallExpired,
        LiveBridgeSubmissionObservation::CallAbandonedByClose => Dsl::CallAbandonedByClose,
    }
}

#[cfg(feature = "live")]
pub(crate) const fn bridge_submission_state_for_observation(
    observation: LiveBridgeSubmissionObservation,
) -> LiveBridgeSubmissionState {
    match observation {
        LiveBridgeSubmissionObservation::ProviderProcessed => {
            LiveBridgeSubmissionState::ProviderProcessed
        }
        LiveBridgeSubmissionObservation::ProviderRejected => {
            LiveBridgeSubmissionState::ProviderRejected
        }
        LiveBridgeSubmissionObservation::SubmissionAmbiguous => {
            LiveBridgeSubmissionState::SubmissionAmbiguous
        }
        LiveBridgeSubmissionObservation::CallExpired => LiveBridgeSubmissionState::CallExpired,
        LiveBridgeSubmissionObservation::CallAbandonedByClose => {
            LiveBridgeSubmissionState::CallAbandonedByClose
        }
    }
}

pub(crate) fn bridge_submission_state_to_dsl(
    state: LiveBridgeSubmissionState,
) -> crate::meerkat_machine::dsl::LiveBridgeSubmissionState {
    use crate::meerkat_machine::dsl::LiveBridgeSubmissionState as Dsl;
    match state {
        LiveBridgeSubmissionState::SubmissionAuthorized => Dsl::SubmissionAuthorized,
        LiveBridgeSubmissionState::SubmissionAttemptClaimed => Dsl::SubmissionAttemptClaimed,
        LiveBridgeSubmissionState::LocalWriteCompletedAwaitingProof => {
            Dsl::LocalWriteCompletedAwaitingProof
        }
        LiveBridgeSubmissionState::ProviderProcessed => Dsl::ProviderProcessed,
        LiveBridgeSubmissionState::ProviderRejected => Dsl::ProviderRejected,
        LiveBridgeSubmissionState::SubmissionAmbiguous => Dsl::SubmissionAmbiguous,
        LiveBridgeSubmissionState::CallExpired => Dsl::CallExpired,
        LiveBridgeSubmissionState::CallAbandonedByClose => Dsl::CallAbandonedByClose,
    }
}

/// Why a committed bridge operation's original work binding could not be read
/// or resolved for its outcome.
#[derive(Debug, thiserror::Error)]
pub enum LiveBridgeOutcomeBindingError {
    /// The binding is absent, malformed, mismatched or from another runtime,
    /// or its original rows are missing or changed, or this runtime no longer
    /// hosts the session: a governed outcome is unavailable and settles once.
    #[error("live bridge original work binding is unavailable: {0}")]
    Unavailable(crate::traits::RuntimeDriverError),
    /// Infrastructure that may clear without any change to the binding (the
    /// runtime not ready, recovering or busy, an in-progress saga, store I/O,
    /// a hosting claim that can be taken later): the outcome stays pending and
    /// may be retried.
    #[error("live bridge original work binding is temporarily unresolvable: {0}")]
    Transient(crate::traits::RuntimeDriverError),
}

impl From<crate::traits::RuntimeDriverError> for LiveBridgeOutcomeBindingError {
    /// Exhaustive over the runtime's errors: only conditions that can clear
    /// on their own are transient.
    fn from(error: crate::traits::RuntimeDriverError) -> Self {
        use crate::traits::RuntimeDriverError as E;
        match error {
            E::NotReady { .. }
            | E::BuildReleasePending { .. }
            | E::ControllerReadinessUnavailable { .. }
            | E::RecoveryBackoff { .. }
            | E::UnregisterFinalizationOutcomeUnknown { .. }
            | E::InputTerminalNotYetReadable { .. }
            | E::UnregisterInProgress { .. }
            | E::RuntimeStopInProgress { .. }
            | E::RuntimeTerminalPublicationInProgress { .. }
            // Keeps live reconciliation and retry by contract.
            | E::InterruptDispatchOutcomeUnknown { .. }
            // A callback unwind releases the retry slot for the same run.
            | E::InterruptDispatchPanicked { .. }
            // The session's hosting claim clears once it can be taken.
            | E::HostingUnavailable { .. }
            // Clears once the issuing consent owner completes the owner-loss
            // settlement the session's claim lineage owes.
            | E::ConsentOwnerLossUnsettled { .. }
            | E::Internal(_) => Self::Transient(error),
            E::InputRefused { .. }
            | E::ControllerInUse
            | E::NotFound { .. }
            | E::ValidationFailed { .. }
            // A refused reconfiguration is the request's own content.
            | E::ReasoningEffortRefused(_)
            // Provider authentication clears by an act on the account (a
            // new sign-in), not on its own.
            | E::ProviderAuthFailed(_)
            | E::QueuedInputsRefused(_)
            | E::ScopedContextGenerationNotAdvanced { .. }
            | E::InputIdempotencyConflict { .. }
            // An existing-only admission admitted nothing.
            | E::NoExistingAdmission { .. }
            | E::RetainedResumeRefused { .. }
            | E::Destroyed
            | E::LiveContextBarrierRevoked { .. }
            | E::RecoveryCorruption { .. }
            | E::InputTerminalWithoutReceipt { .. }
            | E::ScopedResultWithheld { .. }
            | E::RecoveryRepairBlocked { .. }
            // A reload's refusal to keep an operation answers the same when
            // it is asked again.
            | E::ReloadOperationNotKept { .. }
            // Superseded exact witnesses: a same-state retry is wrong.
            | E::StaleAuthority { .. }
            | E::MaterializationRegistrationNotCurrent { .. }
            | E::MaterializationRegistrationOwned { .. }
            // This runtime no longer hosts the session; another owner never
            // resolves this runtime's bridge rows.
            | E::ServedElsewhere { .. }
            // A broken hosting invariant, as recovery corruption.
            | E::HostingClaimInvariantViolated { .. }
            // A durable tail withheld from resume clears only once it is
            // reconciled, not on its own.
            | E::DurableResumeHeld { .. } => Self::Unavailable(error),
        }
    }
}

/// The historical binding of one committed bridge operation to the original
/// work whose dispatch admitted it, re-resolved from this runtime's own rows at
/// outcome time. It names who requested the work (every original contributor
/// in staged order, the represented subject and the mandates they carry); it
/// is never current permission, which the work, source and audience owners
/// decide at append time. No serde and no public constructor.
pub struct LiveBridgeOutcomeAuthority {
    identity: meerkat_core::retained_work::RetainedWorkIdentity,
    contributors: Vec<crate::input_authority::RetainedInputAuthority>,
    requester: meerkat_core::PrincipalRef,
    logical_executor: meerkat_core::PrincipalRef,
    represented_subject: Option<meerkat_core::PrincipalRef>,
    realm: meerkat_core::connection::RealmId,
}

impl LiveBridgeOutcomeAuthority {
    /// Every contributor must share the participants one native turn may
    /// share (requester, represented subject, logical executor, realm, target,
    /// controller), and the set must be the identity's complete one; an empty
    /// or incompatible set is refused. The participants are taken from the
    /// canonical (first staged) contributor.
    #[cfg(feature = "live")]
    pub(crate) fn new(
        identity: meerkat_core::retained_work::RetainedWorkIdentity,
        contributors: Vec<crate::input_authority::RetainedInputAuthority>,
    ) -> Result<Self, crate::traits::RuntimeDriverError> {
        let canonical = contributors
            .first()
            .ok_or_else(crate::input_authority::unavailable)?;
        if contributors.len() != identity.contributors().len()
            || contributors.iter().any(|contributor| {
                !canonical
                    .association()
                    .batch_compatible_with(contributor.association())
            })
        {
            return Err(crate::input_authority::unavailable());
        }
        let candidate = canonical.association().candidate();
        let requester = candidate.requester.clone();
        let logical_executor = candidate.logical_executor.clone();
        let represented_subject = candidate.represented_subject.clone();
        let realm = candidate.ingress_namespace.realm.clone();
        Ok(Self {
            identity,
            contributors,
            requester,
            logical_executor,
            represented_subject,
            realm,
        })
    }

    /// An authority with the given participants and no resolved contributor
    /// rows, for tests of outcome-append consumers.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    #[must_use]
    pub fn __test_new(
        identity: meerkat_core::retained_work::RetainedWorkIdentity,
        requester: meerkat_core::PrincipalRef,
        logical_executor: meerkat_core::PrincipalRef,
        realm: meerkat_core::connection::RealmId,
    ) -> Self {
        Self {
            identity,
            contributors: Vec::new(),
            requester,
            logical_executor,
            represented_subject: None,
            realm,
        }
    }

    #[must_use]
    pub fn identity(&self) -> &meerkat_core::retained_work::RetainedWorkIdentity {
        &self.identity
    }

    /// Every original contributor, in staged order.
    #[must_use]
    pub fn contributors(&self) -> &[crate::input_authority::RetainedInputAuthority] {
        &self.contributors
    }

    #[must_use]
    pub fn requester(&self) -> &meerkat_core::PrincipalRef {
        &self.requester
    }

    #[must_use]
    pub fn logical_executor(&self) -> &meerkat_core::PrincipalRef {
        &self.logical_executor
    }

    #[must_use]
    pub fn represented_subject(&self) -> Option<&meerkat_core::PrincipalRef> {
        self.represented_subject.as_ref()
    }

    #[must_use]
    pub fn realm(&self) -> &meerkat_core::connection::RealmId {
        &self.realm
    }
}

impl std::fmt::Debug for LiveBridgeOutcomeAuthority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LiveBridgeOutcomeAuthority([REDACTED])")
    }
}

/// Read-only durable projection of one generated bridge operation.
///
/// This contains only correlation and lifecycle facts already owned by the
/// generated machine. It carries no request payload, provider send authority,
/// effect authority, or execution admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveBridgeRecoverySnapshot {
    session_id: SessionId,
    operation: ExactOperationIdentity<LiveBridgeOperationCorrelation>,
    source_agent_identity: String,
    canonical_context_revision: String,
    request_digest: String,
    phase: LiveBridgeOperationPhase,
    terminal: Option<MeerkatExecutionTerminal>,
    result_digest: Option<String>,
    cancellation_reason: Option<LiveBridgeCancellationReason>,
    submission_state: Option<LiveBridgeSubmissionState>,
}

impl LiveBridgeRecoverySnapshot {
    /// A committed (or uncommitted, with `terminal: None`) snapshot for tests
    /// of recovery consumers.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    #[must_use]
    pub fn __test_new(
        session_id: SessionId,
        operation: ExactOperationIdentity<LiveBridgeOperationCorrelation>,
        canonical_context_revision: impl Into<String>,
        request_digest: impl Into<String>,
        terminal: Option<MeerkatExecutionTerminal>,
        result_digest: Option<String>,
    ) -> Self {
        Self {
            session_id,
            operation,
            source_agent_identity: "test-durable-member".to_string(),
            canonical_context_revision: canonical_context_revision.into(),
            request_digest: request_digest.into(),
            phase: LiveBridgeOperationPhase::PreFinalInference,
            terminal,
            result_digest,
            cancellation_reason: None,
            submission_state: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[cfg(feature = "live")]
    pub(crate) fn new(
        session_id: SessionId,
        operation: ExactOperationIdentity<LiveBridgeOperationCorrelation>,
        source_agent_identity: String,
        canonical_context_revision: String,
        request_digest: String,
        phase: LiveBridgeOperationPhase,
        terminal: Option<MeerkatExecutionTerminal>,
        result_digest: Option<String>,
        cancellation_reason: Option<LiveBridgeCancellationReason>,
        submission_state: Option<LiveBridgeSubmissionState>,
    ) -> Self {
        Self {
            session_id,
            operation,
            source_agent_identity,
            canonical_context_revision,
            request_digest,
            phase,
            terminal,
            result_digest,
            cancellation_reason,
            submission_state,
        }
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn operation(&self) -> &ExactOperationIdentity<LiveBridgeOperationCorrelation> {
        &self.operation
    }

    #[must_use]
    pub fn source_agent_identity(&self) -> &str {
        &self.source_agent_identity
    }

    #[must_use]
    pub fn canonical_context_revision(&self) -> &str {
        &self.canonical_context_revision
    }

    #[must_use]
    pub fn request_digest(&self) -> &str {
        &self.request_digest
    }

    #[must_use]
    pub const fn phase(&self) -> LiveBridgeOperationPhase {
        self.phase
    }

    #[must_use]
    pub const fn terminal(&self) -> Option<MeerkatExecutionTerminal> {
        self.terminal
    }

    #[must_use]
    pub fn result_digest(&self) -> Option<&str> {
        self.result_digest.as_deref()
    }

    #[must_use]
    pub const fn cancellation_reason(&self) -> Option<LiveBridgeCancellationReason> {
        self.cancellation_reason
    }

    #[must_use]
    pub const fn submission_state(&self) -> Option<LiveBridgeSubmissionState> {
        self.submission_state
    }
}

/// Sealed generated admission for one Responses bridge operation executed by
/// the channel-bound durable member.
#[derive(Clone)]
pub struct LiveBridgeOperationAdmission {
    session_id: SessionId,
    binding: LiveDelegationRuntimeBinding,
    operation: ExactOperationIdentity<LiveBridgeOperationCorrelation>,
    agent_identity: String,
    canonical_context_revision: CanonicalContextRevision,
    request_digest: LiveBridgeRequestDigest,
    phase: LiveBridgeOperationPhase,
}

impl std::fmt::Debug for LiveBridgeOperationAdmission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveBridgeOperationAdmission")
            .field("session_id", &self.session_id)
            .field("channel_id", self.binding.channel_id())
            .field("operation_id", self.operation.operation_id())
            .field("agent_identity", &self.agent_identity)
            .field("canonical_context_revision", &"[REDACTED]")
            .field("request_digest", &self.request_digest)
            .field("phase", &self.phase)
            .finish()
    }
}

impl LiveBridgeOperationAdmission {
    #[cfg(feature = "live")]
    pub(crate) fn from_generated_effect(
        session_id: &SessionId,
        binding: &LiveDelegationRuntimeBinding,
        operation: &ExactOperationIdentity<LiveBridgeOperationCorrelation>,
        agent_identity: &str,
        canonical_context_revision: &CanonicalContextRevision,
        request_digest: &LiveBridgeRequestDigest,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveBridgeOperationAdmitted {
            session_id: effect_session,
            channel_id,
            interaction_id,
            operation_id,
            provider_turn_ref,
            provider_delegation_ref,
            provider_call_ref,
            agent_identity: effect_agent_identity,
            canonical_context_revision: effect_context_revision,
            request_digest: effect_request_digest,
            phase,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = operation.domain_correlation();
        if effect_session != &session_id.to_string()
            || channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(operation.operation_id())
            || provider_turn_ref != correlation.provider().provider_turn_ref()
            || provider_delegation_ref != correlation.provider().provider_delegation_ref()
            || provider_call_ref != correlation.provider().provider_call_ref()
            || effect_agent_identity.0 != agent_identity
            || effect_context_revision != canonical_context_revision.as_str()
            || effect_request_digest != request_digest.as_str()
            || binding.session_id() != session_id
            || binding.channel_id() != correlation.channel_id()
        {
            return Err(LiveExecutionAuthorityError::BridgeOperationMismatch);
        }
        Ok(Some(Self {
            session_id: session_id.clone(),
            binding: binding.clone(),
            operation: operation.clone(),
            agent_identity: agent_identity.to_string(),
            canonical_context_revision: canonical_context_revision.clone(),
            request_digest: request_digest.clone(),
            phase: bridge_phase_from_dsl(*phase),
        }))
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    #[must_use]
    pub fn __test_new(
        session_id: SessionId,
        binding: LiveDelegationRuntimeBinding,
        operation: ExactOperationIdentity<LiveBridgeOperationCorrelation>,
        agent_identity: impl Into<String>,
        canonical_context_revision: CanonicalContextRevision,
        request_digest: LiveBridgeRequestDigest,
    ) -> Self {
        Self {
            session_id,
            binding,
            operation,
            agent_identity: agent_identity.into(),
            canonical_context_revision,
            request_digest,
            phase: LiveBridgeOperationPhase::PreFinalInference,
        }
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn binding(&self) -> &LiveDelegationRuntimeBinding {
        &self.binding
    }

    #[must_use]
    pub fn operation(&self) -> &ExactOperationIdentity<LiveBridgeOperationCorrelation> {
        &self.operation
    }

    #[must_use]
    pub fn agent_identity(&self) -> &str {
        &self.agent_identity
    }

    #[must_use]
    pub fn canonical_context_revision(&self) -> &CanonicalContextRevision {
        &self.canonical_context_revision
    }

    #[must_use]
    pub fn request_digest(&self) -> &LiveBridgeRequestDigest {
        &self.request_digest
    }

    #[must_use]
    pub const fn phase(&self) -> LiveBridgeOperationPhase {
        self.phase
    }
}

/// Generated one-use boundary proving that the bridge operation crossed into
/// durable executor start custody. It mints no retry or provider-send right.
#[derive(Clone, Debug)]
pub struct LiveBridgeExecutionStartAuthority {
    admission: LiveBridgeOperationAdmission,
}

impl LiveBridgeExecutionStartAuthority {
    #[cfg(feature = "live")]
    pub(crate) fn from_generated_effect(
        admission: &LiveBridgeOperationAdmission,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveBridgeExecutionStartAuthorized {
            channel_id,
            interaction_id,
            operation_id,
            request_digest,
            phase,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = admission.operation().domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(admission.operation().operation_id())
            || request_digest != admission.request_digest().as_str()
            || *phase != crate::meerkat_machine::dsl::LiveBridgeOperationPhase::ExecutionRunning
        {
            return Err(LiveExecutionAuthorityError::BridgeOperationMismatch);
        }
        Ok(Some(Self {
            admission: admission.clone(),
        }))
    }

    #[must_use]
    pub fn admission(&self) -> &LiveBridgeOperationAdmission {
        &self.admission
    }
}

/// Generated receipt for an exact physical executor terminal recovered after
/// the provider channel was revoked. It carries no submission authority.
#[derive(Clone, Debug)]
pub struct LiveBridgeRecoveredTerminalReceipt {
    session_id: SessionId,
    operation: ExactOperationIdentity<LiveBridgeOperationCorrelation>,
    terminal: MeerkatExecutionTerminal,
    result_digest: Option<String>,
    replayed: bool,
}

impl LiveBridgeRecoveredTerminalReceipt {
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    #[must_use]
    pub fn __test_new(
        session_id: SessionId,
        operation: ExactOperationIdentity<LiveBridgeOperationCorrelation>,
        terminal: MeerkatExecutionTerminal,
        result_digest: Option<String>,
    ) -> Self {
        Self {
            session_id,
            operation,
            terminal,
            result_digest,
            replayed: false,
        }
    }

    #[cfg(feature = "live")]
    pub(crate) fn from_generated_effect(
        snapshot: &LiveBridgeRecoverySnapshot,
        terminal: MeerkatExecutionTerminal,
        result_digest: Option<&str>,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveBridgeExecutionTerminalRecorded {
            channel_id,
            interaction_id,
            operation_id,
            terminal: effect_terminal,
            result_digest: effect_result_digest,
            replay,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = snapshot.operation().domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(snapshot.operation().operation_id())
            || *effect_terminal != bridge_terminal_to_dsl(terminal)
            || effect_result_digest.as_deref() != result_digest
        {
            return Err(LiveExecutionAuthorityError::BridgeOperationMismatch);
        }
        Ok(Some(Self {
            session_id: snapshot.session_id().clone(),
            operation: snapshot.operation().clone(),
            terminal,
            result_digest: result_digest.map(str::to_string),
            replayed: *replay,
        }))
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn operation(&self) -> &ExactOperationIdentity<LiveBridgeOperationCorrelation> {
        &self.operation
    }

    #[must_use]
    pub const fn terminal(&self) -> MeerkatExecutionTerminal {
        self.terminal
    }

    #[must_use]
    pub fn result_digest(&self) -> Option<&str> {
        self.result_digest.as_deref()
    }

    #[must_use]
    pub const fn replayed(&self) -> bool {
        self.replayed
    }
}

#[cfg(feature = "live")]
fn same_live_bridge_admission(
    left: &LiveBridgeOperationAdmission,
    right: &LiveBridgeOperationAdmission,
) -> bool {
    left.session_id() == right.session_id()
        && left.operation() == right.operation()
        && left.binding().runtime_id() == right.binding().runtime_id()
        && left.binding().fence_token() == right.binding().fence_token()
        && left.binding().generation() == right.binding().generation()
}

#[derive(Clone)]
#[cfg(feature = "live")]
enum LiveBridgeToolGateState {
    AwaitingFinalInput,
    Released(LiveBridgeFinalInputAuthority),
    Closed,
}

#[cfg(feature = "live")]
struct LiveBridgeToolDispatchGeneratedAuthorityBridgeToken;

#[cfg(feature = "live")]
static LIVE_BRIDGE_TOOL_DISPATCH_GENERATED_AUTHORITY_BRIDGE_TOKEN:
    LiveBridgeToolDispatchGeneratedAuthorityBridgeToken =
    LiveBridgeToolDispatchGeneratedAuthorityBridgeToken;

#[cfg(feature = "live")]
fn live_bridge_tool_dispatch_generated_authority_bridge_token()
-> &'static (dyn std::any::Any + Send + Sync) {
    &LIVE_BRIDGE_TOOL_DISPATCH_GENERATED_AUTHORITY_BRIDGE_TOKEN
}

#[cfg(feature = "live")]
#[doc(hidden)]
#[allow(improper_ctypes_definitions, unsafe_code)]
#[unsafe(export_name = concat!(
    "__meerkat_runtime_generated_authority_bridge_token_is_valid_v1_live_bridge_tool_dispatch_",
    env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
))]
pub extern "Rust" fn live_bridge_tool_dispatch_generated_authority_bridge_token_is_valid(
    token: &(dyn std::any::Any + Send + Sync),
) -> bool {
    token.is::<LiveBridgeToolDispatchGeneratedAuthorityBridgeToken>()
}

#[cfg(feature = "live")]
fn seal_live_bridge_tool_dispatch_admission(
    operation_id: Arc<str>,
    admission: Arc<dyn ToolDispatchAdmission>,
) -> Result<meerkat_core::LiveBridgeToolDispatchAdmission, String> {
    #[allow(improper_ctypes_definitions, unsafe_code)]
    unsafe extern "Rust" {
        #[link_name = concat!(
            "__meerkat_core_runtime_generated_live_bridge_tool_dispatch_admission_build_v1_",
            env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
        )]
        fn core_runtime_generated_live_bridge_tool_dispatch_admission_build(
            token: &'static (dyn std::any::Any + Send + Sync),
            operation_id: Arc<str>,
            admission: Arc<dyn ToolDispatchAdmission>,
        ) -> Result<meerkat_core::LiveBridgeToolDispatchAdmission, String>;
    }

    #[allow(unsafe_code)]
    unsafe {
        core_runtime_generated_live_bridge_tool_dispatch_admission_build(
            live_bridge_tool_dispatch_generated_authority_bridge_token(),
            operation_id,
            admission,
        )
    }
}

/// Process-local dispatch gate for one exact durable-member bridge operation.
/// It waits for generated final-input authority, then authorizes and consumes
/// one generated effect authority immediately before each actual dispatch.
#[cfg(feature = "live")]
pub struct LiveBridgeToolExecutionAdmissionGate {
    machine: crate::meerkat_machine::MeerkatMachine,
    admission: LiveBridgeOperationAdmission,
    state_tx: crate::tokio::sync::watch::Sender<LiveBridgeToolGateState>,
    in_flight: crate::tokio::sync::Mutex<HashMap<String, LiveBridgeInFlightEffect>>,
    reserved_call_ids: crate::tokio::sync::Mutex<HashSet<String>>,
}

#[cfg(feature = "live")]
struct LiveBridgeInFlightEffect {
    dispatch: Arc<LiveBridgeEffectDispatchAuthority>,
    outcome: Option<LiveBridgeEffectOutcome>,
    // Exact publication failure is private native custody, never model text.
    settlement_error: Option<Arc<crate::RuntimeDriverError>>,
}

#[cfg(feature = "live")]
impl std::fmt::Debug for LiveBridgeToolExecutionAdmissionGate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LiveBridgeToolExecutionAdmissionGate")
            .field("session_id", &"[REDACTED]")
            .field("operation_id", &"[REDACTED]")
            .field("provider_correlation", &"[REDACTED]")
            .finish()
    }
}

#[cfg(feature = "live")]
impl LiveBridgeToolExecutionAdmissionGate {
    pub(crate) fn new(
        machine: crate::meerkat_machine::MeerkatMachine,
        admission: LiveBridgeOperationAdmission,
    ) -> Self {
        let (state_tx, _) =
            crate::tokio::sync::watch::channel(LiveBridgeToolGateState::AwaitingFinalInput);
        Self {
            machine,
            admission,
            state_tx,
            in_flight: crate::tokio::sync::Mutex::new(HashMap::new()),
            reserved_call_ids: crate::tokio::sync::Mutex::new(HashSet::new()),
        }
    }

    #[must_use]
    pub fn admission(&self) -> &LiveBridgeOperationAdmission {
        &self.admission
    }

    #[must_use]
    pub fn tool_dispatch_admission(self: &Arc<Self>) -> Arc<dyn ToolDispatchAdmission> {
        Arc::clone(self) as Arc<dyn ToolDispatchAdmission>
    }

    /// Seal this exact generated gate for installation on an Agent's private
    /// noncommitting bridge seam.
    pub fn sealed_agent_dispatch_admission(
        self: &Arc<Self>,
    ) -> Result<meerkat_core::LiveBridgeToolDispatchAdmission, String> {
        seal_live_bridge_tool_dispatch_admission(
            Arc::from(self.admission.operation().operation_id().to_string()),
            self.tool_dispatch_admission(),
        )
    }

    pub fn release_final_input(
        &self,
        authority: &LiveBridgeFinalInputAuthority,
    ) -> Result<(), LiveExecutionAuthorityError> {
        if !same_live_bridge_admission(&self.admission, authority.admission()) {
            return Err(LiveExecutionAuthorityError::BridgeOperationMismatch);
        }
        let mut outcome = Ok(());
        self.state_tx.send_if_modified(|state| match state {
            LiveBridgeToolGateState::AwaitingFinalInput => {
                *state = LiveBridgeToolGateState::Released(authority.clone());
                true
            }
            LiveBridgeToolGateState::Released(existing)
                if same_live_bridge_admission(existing.admission(), authority.admission()) =>
            {
                false
            }
            LiveBridgeToolGateState::Released(_) | LiveBridgeToolGateState::Closed => {
                outcome = Err(LiveExecutionAuthorityError::ToolExecutionAdmissionTerminal);
                false
            }
        });
        outcome
    }

    pub fn close_after_terminal(
        &self,
        terminal: &LiveBridgeExecutionTerminalReceipt,
    ) -> Result<(), LiveExecutionAuthorityError> {
        if !same_live_bridge_admission(&self.admission, terminal.admission()) {
            return Err(LiveExecutionAuthorityError::BridgeOperationMismatch);
        }
        self.state_tx.send_replace(LiveBridgeToolGateState::Closed);
        Ok(())
    }

    /// Close dispatch admission and settle every consumed effect whose
    /// physical callback did not complete. A callback that already chose an
    /// outcome is retried with that exact outcome; a dropped callback becomes
    /// terminal `Unknown` and can never be retried as fresh IO.
    pub async fn settle_effects_before_terminal(
        &self,
        admission: &LiveBridgeOperationAdmission,
    ) -> Result<(), LiveExecutionAuthorityError> {
        if !same_live_bridge_admission(&self.admission, admission) {
            return Err(LiveExecutionAuthorityError::BridgeOperationMismatch);
        }
        self.state_tx.send_replace(LiveBridgeToolGateState::Closed);
        // Take one bounded sweep. A failing record must not prevent the
        // independent remaining admissions from reporting their exact outcome.
        let pending = {
            let mut in_flight = self.in_flight.lock().await;
            in_flight
                .iter_mut()
                .map(|(call_id, effect)| {
                    let outcome = *effect
                        .outcome
                        .get_or_insert(LiveBridgeEffectOutcome::Unknown);
                    (call_id.clone(), Arc::clone(&effect.dispatch), outcome)
                })
                .collect::<Vec<_>>()
        };
        let mut failed = false;
        for (call_id, dispatch, outcome) in pending {
            if self
                .record_selected_outcome(&call_id, dispatch, outcome)
                .await
                .is_err()
            {
                failed = true;
            }
        }
        if failed {
            Err(LiveExecutionAuthorityError::BridgeEffectMismatch)
        } else {
            Ok(())
        }
    }

    async fn record_selected_outcome(
        &self,
        call_id: &str,
        dispatch: Arc<LiveBridgeEffectDispatchAuthority>,
        outcome: LiveBridgeEffectOutcome,
    ) -> Result<(), Arc<crate::RuntimeDriverError>> {
        let recorded = self
            .machine
            .record_live_bridge_effect_outcome(dispatch.as_ref(), outcome)
            .await;
        let mut in_flight = self.in_flight.lock().await;
        if let Err(error) = recorded {
            let error = Arc::new(error);
            if let Some(effect) = in_flight.get_mut(call_id)
                && Arc::ptr_eq(&effect.dispatch, &dispatch)
            {
                effect.settlement_error = Some(Arc::clone(&error));
            }
            return Err(error);
        }
        if in_flight
            .get(call_id)
            .is_some_and(|effect| Arc::ptr_eq(&effect.dispatch, &dispatch))
        {
            in_flight.remove(call_id);
            self.reserved_call_ids.lock().await.remove(call_id);
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) async fn pending_settlement_for_test(
        &self,
        call_id: &str,
    ) -> Option<(
        Option<LiveBridgeEffectOutcome>,
        Option<Arc<crate::RuntimeDriverError>>,
    )> {
        self.in_flight
            .lock()
            .await
            .get(call_id)
            .map(|effect| (effect.outcome, effect.settlement_error.clone()))
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg(feature = "live")]
impl ToolDispatchAdmission for LiveBridgeToolExecutionAdmissionGate {
    async fn await_dispatch_admission(
        &self,
        call: meerkat_core::ToolCallView<'_>,
        context: Option<&ToolDispatchContext>,
        effect_kind: LiveBridgeEffectKind,
    ) -> Result<(), meerkat_core::ToolError> {
        if context
            .and_then(ToolDispatchContext::live_bridge_admission)
            .is_some_and(|context_admission| {
                context_admission.operation_id()
                    != self.admission.operation().operation_id().to_string()
            })
        {
            return Err(meerkat_core::ToolError::unavailable(
                call.name,
                ToolUnavailableReason::RuntimeCommandAuthorityUnavailable,
            ));
        }
        let mut state_rx = self.state_tx.subscribe();
        loop {
            let state = { state_rx.borrow().clone() };
            match state {
                LiveBridgeToolGateState::Released(authority)
                    if same_live_bridge_admission(&self.admission, authority.admission()) =>
                {
                    {
                        let mut reserved = self.reserved_call_ids.lock().await;
                        if !reserved.insert(call.id.to_string()) {
                            return Err(meerkat_core::ToolError::unavailable(
                                call.name,
                                ToolUnavailableReason::RuntimeCommandAuthorityUnavailable,
                            ));
                        }
                    }
                    let issued = self
                        .machine
                        .authorize_live_bridge_effect(&self.admission, effect_kind)
                        .await
                        .map_err(|_| {
                            meerkat_core::ToolError::unavailable(
                                call.name,
                                ToolUnavailableReason::RuntimeCommandAuthorityUnavailable,
                            )
                        });
                    let issued = match issued {
                        Ok(issued) => issued,
                        Err(error) => {
                            self.reserved_call_ids.lock().await.remove(call.id);
                            return Err(error);
                        }
                    };
                    let dispatch = self
                        .machine
                        .consume_live_bridge_effect_authority(&issued)
                        .await
                        .map(Arc::new)
                        .map_err(|_| {
                            meerkat_core::ToolError::unavailable(
                                call.name,
                                ToolUnavailableReason::RuntimeCommandAuthorityUnavailable,
                            )
                        });
                    let dispatch = match dispatch {
                        Ok(dispatch) => dispatch,
                        Err(error) => {
                            self.reserved_call_ids.lock().await.remove(call.id);
                            return Err(error);
                        }
                    };
                    self.in_flight.lock().await.insert(
                        call.id.to_string(),
                        LiveBridgeInFlightEffect {
                            dispatch,
                            outcome: None,
                            settlement_error: None,
                        },
                    );
                    return Ok(());
                }
                LiveBridgeToolGateState::Released(_) | LiveBridgeToolGateState::Closed => {
                    return Err(meerkat_core::ToolError::unavailable(
                        call.name,
                        ToolUnavailableReason::RuntimeCommandAuthorityUnavailable,
                    ));
                }
                LiveBridgeToolGateState::AwaitingFinalInput => {}
            }
            if state_rx.changed().await.is_err() {
                return Err(meerkat_core::ToolError::unavailable(
                    call.name,
                    ToolUnavailableReason::RuntimeCommandAuthorityUnavailable,
                ));
            }
        }
    }

    async fn record_dispatch_outcome(
        &self,
        call: meerkat_core::ToolCallView<'_>,
        context: Option<&ToolDispatchContext>,
        effect_kind: LiveBridgeEffectKind,
        outcome: LiveBridgeEffectOutcome,
    ) -> Result<(), meerkat_core::ToolError> {
        if context
            .and_then(ToolDispatchContext::live_bridge_admission)
            .is_some_and(|context_admission| {
                context_admission.operation_id()
                    != self.admission.operation().operation_id().to_string()
            })
        {
            return Err(meerkat_core::ToolError::unavailable(
                call.name,
                ToolUnavailableReason::RuntimeCommandAuthorityUnavailable,
            ));
        }
        let dispatch = {
            let mut in_flight = self.in_flight.lock().await;
            let effect = in_flight.get_mut(call.id).ok_or_else(|| {
                meerkat_core::ToolError::unavailable(
                    call.name,
                    ToolUnavailableReason::RuntimeCommandAuthorityUnavailable,
                )
            })?;
            if effect.dispatch.effect().kind() != effect_kind
                || effect.outcome.is_some_and(|existing| existing != outcome)
            {
                return Err(meerkat_core::ToolError::unavailable(
                    call.name,
                    ToolUnavailableReason::RuntimeCommandAuthorityUnavailable,
                ));
            }
            effect.outcome = Some(outcome);
            Arc::clone(&effect.dispatch)
        };
        self.record_selected_outcome(call.id, dispatch, outcome)
            .await
            .map_err(|_| {
                meerkat_core::ToolError::unavailable(
                    call.name,
                    ToolUnavailableReason::RuntimeCommandAuthorityUnavailable,
                )
            })
    }
}

/// One-use generated effect authority. Issuance alone does not permit IO;
/// dispatch requires the separately returned consumed receipt.
#[derive(Clone, Debug)]
pub struct LiveBridgeEffectAuthority {
    admission: LiveBridgeOperationAdmission,
    authority_id: String,
    kind: LiveBridgeEffectKind,
}

#[derive(Clone, Debug)]
pub struct LiveBridgeFinalInputAuthority(LiveBridgeOperationAdmission);

impl LiveBridgeFinalInputAuthority {
    #[cfg(feature = "live")]
    pub(crate) fn from_generated_effect(
        admission: &LiveBridgeOperationAdmission,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveBridgeFinalInputAuthorized {
            channel_id,
            interaction_id,
            operation_id,
            phase,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = admission.operation().domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(admission.operation().operation_id())
            || *phase != crate::meerkat_machine::dsl::LiveBridgeOperationPhase::FinalInputAuthorized
        {
            return Err(LiveExecutionAuthorityError::BridgeOperationMismatch);
        }
        let mut confirmed = admission.clone();
        confirmed.phase = LiveBridgeOperationPhase::FinalInputAuthorized;
        Ok(Some(Self(confirmed)))
    }

    #[must_use]
    pub fn admission(&self) -> &LiveBridgeOperationAdmission {
        &self.0
    }
}

impl LiveBridgeEffectAuthority {
    #[cfg(feature = "live")]
    pub(crate) fn from_generated_effect(
        admission: &LiveBridgeOperationAdmission,
        authority_id: &str,
        kind: LiveBridgeEffectKind,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveBridgeEffectAuthorityIssued {
            channel_id,
            interaction_id,
            operation_id,
            authority_id: effect_authority_id,
            kind: effect_kind,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = admission.operation().domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(admission.operation().operation_id())
            || effect_authority_id != authority_id
            || *effect_kind != bridge_effect_to_dsl(kind)
        {
            return Err(LiveExecutionAuthorityError::BridgeEffectMismatch);
        }
        Ok(Some(Self {
            admission: admission.clone(),
            authority_id: authority_id.to_string(),
            kind,
        }))
    }

    #[must_use]
    pub fn admission(&self) -> &LiveBridgeOperationAdmission {
        &self.admission
    }

    #[must_use]
    pub fn authority_id(&self) -> &str {
        &self.authority_id
    }

    #[must_use]
    pub const fn kind(&self) -> LiveBridgeEffectKind {
        self.kind
    }
}

#[derive(Debug)]
pub struct LiveBridgeEffectDispatchAuthority {
    effect: LiveBridgeEffectAuthority,
    #[cfg(feature = "live")]
    run_permit_sealed: AtomicBool,
}

/// Sealed observation of one generated terminal effect outcome.
///
/// Exact replay returns another receipt with `replayed() == true`. A different
/// outcome for the same authority is rejected by generated authority.
#[derive(Clone, Debug)]
pub struct LiveBridgeEffectOutcomeReceipt {
    admission: LiveBridgeOperationAdmission,
    authority_id: String,
    kind: LiveBridgeEffectKind,
    outcome: LiveBridgeEffectOutcome,
    replayed: bool,
}

impl LiveBridgeEffectOutcomeReceipt {
    #[cfg(feature = "live")]
    pub(crate) fn from_generated_effect(
        dispatch: &LiveBridgeEffectDispatchAuthority,
        outcome: LiveBridgeEffectOutcome,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveBridgeEffectOutcomeRecorded {
            channel_id,
            operation_id,
            authority_id,
            kind,
            outcome: recorded_outcome,
            replay,
        } = effect
        else {
            return Ok(None);
        };
        let authority = dispatch.effect();
        if channel_id != authority.admission().binding().channel_id().as_str()
            || operation_id
                != &DslOperationId::from_domain(authority.admission().operation().operation_id())
            || authority_id != authority.authority_id()
            || *kind != bridge_effect_to_dsl(authority.kind())
            || *recorded_outcome != bridge_effect_outcome_to_dsl(outcome)
        {
            return Err(LiveExecutionAuthorityError::BridgeEffectMismatch);
        }
        Ok(Some(Self {
            admission: authority.admission().clone(),
            authority_id: authority.authority_id().to_string(),
            kind: authority.kind(),
            outcome,
            replayed: *replay,
        }))
    }

    #[must_use]
    pub fn admission(&self) -> &LiveBridgeOperationAdmission {
        &self.admission
    }

    #[must_use]
    pub fn authority_id(&self) -> &str {
        &self.authority_id
    }

    #[must_use]
    pub const fn kind(&self) -> LiveBridgeEffectKind {
        self.kind
    }

    #[must_use]
    pub const fn outcome(&self) -> LiveBridgeEffectOutcome {
        self.outcome
    }

    #[must_use]
    pub const fn replayed(&self) -> bool {
        self.replayed
    }
}

#[cfg(feature = "live")]
struct LiveBridgeNoncommittingRunGeneratedAuthorityBridgeToken;

#[cfg(feature = "live")]
static LIVE_BRIDGE_NONCOMMITTING_RUN_GENERATED_AUTHORITY_BRIDGE_TOKEN:
    LiveBridgeNoncommittingRunGeneratedAuthorityBridgeToken =
    LiveBridgeNoncommittingRunGeneratedAuthorityBridgeToken;

#[cfg(feature = "live")]
fn live_bridge_noncommitting_run_generated_authority_bridge_token()
-> &'static (dyn std::any::Any + Send + Sync) {
    &LIVE_BRIDGE_NONCOMMITTING_RUN_GENERATED_AUTHORITY_BRIDGE_TOKEN
}

#[cfg(feature = "live")]
#[doc(hidden)]
#[allow(improper_ctypes_definitions, unsafe_code)]
#[unsafe(export_name = concat!(
    "__meerkat_runtime_generated_authority_bridge_token_is_valid_v1_live_bridge_noncommitting_run_",
    env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
))]
pub extern "Rust" fn live_bridge_noncommitting_run_generated_authority_bridge_token_is_valid(
    token: &(dyn std::any::Any + Send + Sync),
) -> bool {
    token.is::<LiveBridgeNoncommittingRunGeneratedAuthorityBridgeToken>()
}

#[cfg(feature = "live")]
fn seal_live_bridge_noncommitting_run_permit(
    operation_id: Arc<str>,
    session_id: SessionId,
    canonical_context_revision: CanonicalContextRevision,
) -> Result<meerkat_core::LiveBridgeNoncommittingRunPermit, String> {
    #[allow(improper_ctypes_definitions, unsafe_code)]
    unsafe extern "Rust" {
        #[link_name = concat!(
            "__meerkat_core_runtime_generated_live_bridge_noncommitting_run_permit_build_v1_",
            env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
        )]
        fn core_runtime_generated_live_bridge_noncommitting_run_permit_build(
            token: &'static (dyn std::any::Any + Send + Sync),
            operation_id: Arc<str>,
            session_id: SessionId,
            canonical_context_revision: CanonicalContextRevision,
        ) -> Result<meerkat_core::LiveBridgeNoncommittingRunPermit, String>;
    }

    #[allow(unsafe_code)]
    unsafe {
        core_runtime_generated_live_bridge_noncommitting_run_permit_build(
            live_bridge_noncommitting_run_generated_authority_bridge_token(),
            operation_id,
            session_id,
            canonical_context_revision,
        )
    }
}

impl LiveBridgeEffectDispatchAuthority {
    #[cfg(feature = "live")]
    pub(crate) fn from_generated_effect(
        authority: &LiveBridgeEffectAuthority,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveBridgeEffectDispatchAuthorized {
            channel_id,
            operation_id,
            authority_id,
            kind,
        } = effect
        else {
            return Ok(None);
        };
        if channel_id != authority.admission.binding().channel_id().as_str()
            || operation_id
                != &DslOperationId::from_domain(authority.admission.operation().operation_id())
            || authority_id != authority.authority_id()
            || *kind != bridge_effect_to_dsl(authority.kind())
        {
            return Err(LiveExecutionAuthorityError::BridgeEffectMismatch);
        }
        Ok(Some(Self {
            effect: authority.clone(),
            run_permit_sealed: AtomicBool::new(false),
        }))
    }

    #[must_use]
    pub fn effect(&self) -> &LiveBridgeEffectAuthority {
        &self.effect
    }

    /// Seal the already-consumed model-computation authority into the one-use
    /// permit required by the private Agent runner.
    #[cfg(feature = "live")]
    pub fn sealed_noncommitting_run_permit(
        &self,
    ) -> Result<meerkat_core::LiveBridgeNoncommittingRunPermit, String> {
        if self.effect().kind() != LiveBridgeEffectKind::ModelComputation {
            return Err(
                "only consumed model-computation authority can seal a live bridge run permit"
                    .to_string(),
            );
        }
        self.run_permit_sealed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| {
                "model-computation authority already sealed a noncommitting run permit".to_string()
            })?;
        let admission = self.effect().admission();
        seal_live_bridge_noncommitting_run_permit(
            Arc::from(admission.operation().operation_id().to_string()),
            admission.session_id().clone(),
            admission.canonical_context_revision().clone(),
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    #[must_use]
    pub fn __test_new(admission: LiveBridgeOperationAdmission, kind: LiveBridgeEffectKind) -> Self {
        Self {
            effect: LiveBridgeEffectAuthority {
                admission,
                authority_id: "test-live-bridge-effect-authority".to_string(),
                kind,
            },
            #[cfg(feature = "live")]
            run_permit_sealed: AtomicBool::new(false),
        }
    }
}

#[derive(Clone, Debug)]
pub struct LiveBridgeOperationCancellationAuthority {
    admission: LiveBridgeOperationAdmission,
    reason: LiveBridgeCancellationReason,
}

impl LiveBridgeOperationCancellationAuthority {
    #[cfg(feature = "live")]
    pub(crate) fn from_generated_effect(
        admission: &LiveBridgeOperationAdmission,
        reason: LiveBridgeCancellationReason,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveBridgeOperationCancellationAuthorized {
            channel_id,
            interaction_id,
            operation_id,
            agent_identity,
            reason: _,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = admission.operation().domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(admission.operation().operation_id())
            || agent_identity.0 != admission.agent_identity()
        {
            return Err(LiveExecutionAuthorityError::BridgeOperationMismatch);
        }
        Ok(Some(Self {
            admission: admission.clone(),
            reason,
        }))
    }

    #[must_use]
    pub fn admission(&self) -> &LiveBridgeOperationAdmission {
        &self.admission
    }

    #[must_use]
    pub const fn reason(&self) -> LiveBridgeCancellationReason {
        self.reason
    }
}

#[derive(Clone, Debug)]
pub struct LiveBridgeExecutionTerminalReceipt {
    admission: LiveBridgeOperationAdmission,
    terminal: MeerkatExecutionTerminal,
    result_digest: Option<String>,
    replayed: bool,
}

impl LiveBridgeExecutionTerminalReceipt {
    #[cfg(feature = "live")]
    pub(crate) fn from_generated_effect(
        admission: &LiveBridgeOperationAdmission,
        terminal: MeerkatExecutionTerminal,
        result_digest: Option<&str>,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveBridgeExecutionTerminalRecorded {
            channel_id,
            interaction_id,
            operation_id,
            terminal: effect_terminal,
            result_digest: effect_result_digest,
            replay,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = admission.operation().domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(admission.operation().operation_id())
            || *effect_terminal != bridge_terminal_to_dsl(terminal)
            || effect_result_digest.as_deref() != result_digest
        {
            return Err(LiveExecutionAuthorityError::BridgeOperationMismatch);
        }
        Ok(Some(Self {
            admission: admission.clone(),
            terminal,
            result_digest: result_digest.map(str::to_string),
            replayed: *replay,
        }))
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    #[must_use]
    pub fn __test_new(
        admission: LiveBridgeOperationAdmission,
        terminal: MeerkatExecutionTerminal,
        result_digest: Option<String>,
    ) -> Self {
        Self {
            admission,
            terminal,
            result_digest,
            replayed: false,
        }
    }

    #[must_use]
    pub fn admission(&self) -> &LiveBridgeOperationAdmission {
        &self.admission
    }

    #[must_use]
    pub const fn terminal(&self) -> MeerkatExecutionTerminal {
        self.terminal
    }

    #[must_use]
    pub fn result_digest(&self) -> Option<&str> {
        self.result_digest.as_deref()
    }

    #[must_use]
    pub const fn replayed(&self) -> bool {
        self.replayed
    }
}

#[derive(Clone, Debug)]
pub struct LiveBridgeSubmissionAuthority {
    terminal: LiveBridgeExecutionTerminalReceipt,
    output_kind: LiveBridgeOutputKind,
    output_digest: String,
}

impl LiveBridgeSubmissionAuthority {
    #[cfg(feature = "live")]
    pub(crate) fn from_generated_effect(
        terminal: &LiveBridgeExecutionTerminalReceipt,
        output_kind: LiveBridgeOutputKind,
        output_digest: &str,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveBridgeSubmissionAuthorized {
            channel_id,
            interaction_id,
            operation_id,
            output_kind: effect_output_kind,
            output_digest: effect_digest,
            state,
            ..
        } = effect
        else {
            return Ok(None);
        };
        let admission = terminal.admission();
        let correlation = admission.operation().domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(admission.operation().operation_id())
            || *effect_output_kind != bridge_output_kind_to_dsl(output_kind)
            || effect_digest != output_digest
            || *state
                != crate::meerkat_machine::dsl::LiveBridgeSubmissionState::SubmissionAuthorized
        {
            return Err(LiveExecutionAuthorityError::BridgeSubmissionMismatch);
        }
        Ok(Some(Self {
            terminal: terminal.clone(),
            output_kind,
            output_digest: output_digest.to_string(),
        }))
    }

    #[must_use]
    pub fn terminal(&self) -> &LiveBridgeExecutionTerminalReceipt {
        &self.terminal
    }

    #[must_use]
    pub const fn output_kind(&self) -> LiveBridgeOutputKind {
        self.output_kind
    }

    #[must_use]
    pub fn output_digest(&self) -> &str {
        &self.output_digest
    }
}

/// Durable pre-IO claim. Possession permits exactly one transport attempt.
#[derive(Debug)]
pub struct LiveBridgeSubmissionAttemptAuthority(LiveBridgeSubmissionAuthority);

impl LiveBridgeSubmissionAttemptAuthority {
    #[cfg(feature = "live")]
    pub(crate) fn from_generated_effect(
        submission: &LiveBridgeSubmissionAuthority,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveBridgeSubmissionAttemptClaimed {
            channel_id,
            operation_id,
            output_digest,
            state,
            ..
        } = effect
        else {
            return Ok(None);
        };
        let admission = submission.terminal().admission();
        if channel_id != admission.binding().channel_id().as_str()
            || operation_id != &DslOperationId::from_domain(admission.operation().operation_id())
            || output_digest != submission.output_digest()
            || *state
                != crate::meerkat_machine::dsl::LiveBridgeSubmissionState::SubmissionAttemptClaimed
        {
            return Err(LiveExecutionAuthorityError::BridgeSubmissionMismatch);
        }
        Ok(Some(Self(submission.clone())))
    }

    #[must_use]
    pub fn submission(&self) -> &LiveBridgeSubmissionAuthority {
        &self.0
    }
}

#[derive(Clone, Debug)]
pub struct LiveBridgeSubmissionReceipt {
    submission: LiveBridgeSubmissionAuthority,
    state: LiveBridgeSubmissionState,
    retry_allowed: bool,
}

impl LiveBridgeSubmissionReceipt {
    #[cfg(feature = "live")]
    pub(crate) fn from_generated_effect(
        submission: &LiveBridgeSubmissionAuthority,
        state: LiveBridgeSubmissionState,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let (channel_id, operation_id, output_digest, effect_state, retry_allowed) = match effect {
            MeerkatMachineEffect::LiveBridgeSubmissionLocalWriteRecorded {
                channel_id,
                operation_id,
                output_digest,
                state,
                ..
            } => (channel_id, operation_id, output_digest, state, false),
            MeerkatMachineEffect::LiveBridgeSubmissionResolved {
                channel_id,
                operation_id,
                output_digest,
                state,
                retry_allowed,
                ..
            }
            | MeerkatMachineEffect::LiveBridgeSubmissionRecoveredAmbiguous {
                channel_id,
                operation_id,
                output_digest,
                state,
                retry_allowed,
                ..
            } => (
                channel_id,
                operation_id,
                output_digest,
                state,
                *retry_allowed,
            ),
            _ => return Ok(None),
        };
        let admission = submission.terminal().admission();
        if channel_id != admission.binding().channel_id().as_str()
            || operation_id != &DslOperationId::from_domain(admission.operation().operation_id())
            || output_digest != submission.output_digest()
            || *effect_state != bridge_submission_state_to_dsl(state)
            || retry_allowed
        {
            return Err(LiveExecutionAuthorityError::BridgeSubmissionMismatch);
        }
        Ok(Some(Self {
            submission: submission.clone(),
            state,
            retry_allowed,
        }))
    }

    #[must_use]
    pub fn submission(&self) -> &LiveBridgeSubmissionAuthority {
        &self.submission
    }

    #[must_use]
    pub const fn state(&self) -> LiveBridgeSubmissionState {
        self.state
    }

    #[must_use]
    pub const fn retry_allowed(&self) -> bool {
        self.retry_allowed
    }
}

/// Recovery receipt for a durable claim that may already have touched IO.
/// It intentionally contains no transport attempt authority, so recovery can
/// only report ambiguity and can never resend.
#[derive(Clone, Debug)]
pub struct LiveBridgeRecoveredSubmissionReceipt {
    session_id: SessionId,
    operation: ExactOperationIdentity<LiveBridgeOperationCorrelation>,
    output_digest: String,
}

impl LiveBridgeRecoveredSubmissionReceipt {
    #[cfg(feature = "live")]
    pub(crate) fn from_generated_effect(
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveBridgeOperationCorrelation>,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveBridgeSubmissionRecoveredAmbiguous {
            channel_id,
            operation_id,
            provider_call_ref,
            output_digest,
            state,
            retry_allowed,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = operation.domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || operation_id != &DslOperationId::from_domain(operation.operation_id())
            || provider_call_ref != correlation.provider().provider_call_ref()
            || *state != crate::meerkat_machine::dsl::LiveBridgeSubmissionState::SubmissionAmbiguous
            || *retry_allowed
        {
            return Err(LiveExecutionAuthorityError::BridgeSubmissionMismatch);
        }
        Ok(Some(Self {
            session_id: session_id.clone(),
            operation: operation.clone(),
            output_digest: output_digest.clone(),
        }))
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn operation(&self) -> &ExactOperationIdentity<LiveBridgeOperationCorrelation> {
        &self.operation
    }

    #[must_use]
    pub fn output_digest(&self) -> &str {
        &self.output_digest
    }

    #[must_use]
    pub const fn state(&self) -> LiveBridgeSubmissionState {
        LiveBridgeSubmissionState::SubmissionAmbiguous
    }

    #[must_use]
    pub const fn retry_allowed(&self) -> bool {
        false
    }
}

#[derive(Clone, PartialEq, Eq)]
enum LiveToolExecutionAdmissionState {
    AwaitingFinalInput,
    Released(FinalUserInputOperationWitness),
    Closed,
}

struct LiveToolExecutionAdmissionGate {
    operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
    state_tx: crate::tokio::sync::watch::Sender<LiveToolExecutionAdmissionState>,
}

impl LiveToolExecutionAdmissionGate {
    fn new(operation: ExactOperationIdentity<LiveUserTurnCorrelation>) -> Self {
        let (state_tx, _) =
            crate::tokio::sync::watch::channel(LiveToolExecutionAdmissionState::AwaitingFinalInput);
        Self {
            operation,
            state_tx,
        }
    }

    fn release(
        &self,
        witness: &FinalUserInputOperationWitness,
    ) -> Result<(), LiveExecutionAuthorityError> {
        if !witness.authorizes(witness.session_id(), &self.operation) {
            return Err(LiveExecutionAuthorityError::CorrelationMismatch);
        }
        // Inspect and publish under one write lock. A read-then-send sequence
        // can deadlock by trying to upgrade the watch read guard in place.
        let mut outcome = Ok(());
        self.state_tx.send_if_modified(|state| match state {
            LiveToolExecutionAdmissionState::AwaitingFinalInput => {
                *state = LiveToolExecutionAdmissionState::Released(witness.clone());
                true
            }
            LiveToolExecutionAdmissionState::Released(existing) if *existing == *witness => false,
            LiveToolExecutionAdmissionState::Released(_)
            | LiveToolExecutionAdmissionState::Closed => {
                outcome = Err(LiveExecutionAuthorityError::ToolExecutionAdmissionTerminal);
                false
            }
        });
        outcome
    }

    fn close(&self) {
        self.state_tx
            .send_replace(LiveToolExecutionAdmissionState::Closed);
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl ToolDispatchAdmission for LiveToolExecutionAdmissionGate {
    async fn await_dispatch_admission(
        &self,
        call: meerkat_core::ToolCallView<'_>,
        _context: Option<&ToolDispatchContext>,
        _effect_kind: meerkat_core::LiveBridgeEffectKind,
    ) -> Result<(), meerkat_core::ToolError> {
        let mut state_rx = self.state_tx.subscribe();
        loop {
            match state_rx.borrow().clone() {
                LiveToolExecutionAdmissionState::Released(witness)
                    if witness.operation() == &self.operation =>
                {
                    return Ok(());
                }
                LiveToolExecutionAdmissionState::Released(_)
                | LiveToolExecutionAdmissionState::Closed => {
                    return Err(meerkat_core::ToolError::unavailable(
                        call.name,
                        ToolUnavailableReason::RuntimeCommandAuthorityUnavailable,
                    ));
                }
                LiveToolExecutionAdmissionState::AwaitingFinalInput => {}
            }
            if state_rx.changed().await.is_err() {
                return Err(meerkat_core::ToolError::unavailable(
                    call.name,
                    ToolUnavailableReason::RuntimeCommandAuthorityUnavailable,
                ));
            }
        }
    }
}

/// Machine-admitted GPT Live delegation execution.
///
/// The value carries exact live operation identity and a process-local tool
/// admission gate. It is sealed from `LiveDelegationAdmitted`; provider and
/// surface code cannot construct one from copied identifiers.
#[derive(Clone)]
pub struct LiveDelegationExecutionAdmission {
    session_id: SessionId,
    operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
    worker_identity: String,
    worker_ownership: LiveDelegationWorkerOwnership,
    tool_gate: Arc<LiveToolExecutionAdmissionGate>,
    /// The member-turn reasoning preference the channel's open sealed,
    /// copied from the generated start authorization (#1823).
    member_turn_reasoning:
        Option<meerkat_core::lifecycle::run_primitive::RequestReasoningPreference>,
}

impl std::fmt::Debug for LiveDelegationExecutionAdmission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveDelegationExecutionAdmission")
            .field("session_id", &self.session_id)
            .field("operation_id", self.operation.operation_id())
            .field("worker_identity", &self.worker_identity)
            .field(
                "channel_id",
                self.operation.domain_correlation().channel_id(),
            )
            .field(
                "interaction_id",
                &self.operation.domain_correlation().interaction_id(),
            )
            .field("provider_correlation", &"[REDACTED]")
            .finish()
    }
}

impl LiveDelegationExecutionAdmission {
    pub(crate) fn from_generated_effect(
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        provisional: &ProvisionalLiveHandoff,
        worker_identity: &str,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveDelegationWorkerStartAuthorized {
            channel_id,
            interaction_id,
            operation_id,
            worker_identity: authorized_worker_identity,
            worker_ownership,
            member_turn_reasoning,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = operation.domain_correlation();
        if provisional.correlation() != correlation
            || channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(operation.operation_id())
            || authorized_worker_identity != worker_identity
        {
            return Err(LiveExecutionAuthorityError::DelegationAdmissionMismatch);
        }
        Ok(Some(Self {
            session_id: session_id.clone(),
            operation: operation.clone(),
            worker_identity: worker_identity.to_string(),
            worker_ownership: *worker_ownership,
            tool_gate: Arc::new(LiveToolExecutionAdmissionGate::new(operation.clone())),
            member_turn_reasoning: member_turn_reasoning
                .map(crate::meerkat_machine::dsl::LiveMemberTurnReasoning::into_domain),
        }))
    }

    /// The reasoning-effort preference for this worker's member turn, as the
    /// channel's open sealed it; `None` takes the member's profile as is.
    #[must_use]
    pub fn member_turn_reasoning(
        &self,
    ) -> Option<meerkat_core::lifecycle::run_primitive::RequestReasoningPreference> {
        self.member_turn_reasoning
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn operation(&self) -> &ExactOperationIdentity<LiveUserTurnCorrelation> {
        &self.operation
    }

    #[must_use]
    pub fn interaction_id(&self) -> meerkat_core::InteractionId {
        self.operation.domain_correlation().interaction_id()
    }

    #[must_use]
    pub fn worker_identity(&self) -> &str {
        &self.worker_identity
    }

    #[must_use]
    pub fn worker_ownership(&self) -> LiveDelegationWorkerOwnership {
        self.worker_ownership
    }

    /// Existing-member admission must cross final-input authority before any
    /// work is queued; its session-wide tool gate cannot be replaced.
    pub fn require_released_execution(&self) -> Result<(), LiveExecutionAuthorityError> {
        match &*self.tool_gate.state_tx.borrow() {
            LiveToolExecutionAdmissionState::Released(witness)
                if witness.authorizes(&self.session_id, &self.operation) =>
            {
                Ok(())
            }
            _ => Err(LiveExecutionAuthorityError::ToolExecutionAdmissionTerminal),
        }
    }

    #[must_use]
    pub fn tool_dispatch_admission(&self) -> Arc<dyn ToolDispatchAdmission> {
        Arc::clone(&self.tool_gate) as Arc<dyn ToolDispatchAdmission>
    }

    /// Release the exact worker's tool gate with machine-minted final-input
    /// authority. This method performs identity matching only; it never
    /// classifies transcript confirmation itself.
    pub fn release_tool_execution(
        &self,
        witness: &FinalUserInputOperationWitness,
    ) -> Result<(), LiveExecutionAuthorityError> {
        if witness.session_id() != &self.session_id || witness.operation() != &self.operation {
            return Err(LiveExecutionAuthorityError::CorrelationMismatch);
        }
        self.tool_gate.release(witness)
    }

    /// Close a provisional gate after its generated operation terminalizes.
    ///
    /// Crate-visible by design: only the runtime method that consumes the
    /// generated abandon/supersede/cancel effect may close it.
    pub(crate) fn close_tool_execution_after_generated_terminal(&self) {
        self.tool_gate.close();
    }
}

/// Machine-derived reason authorizing cancellation of one exact live worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveDelegationCancellationReason {
    Abandoned,
    Superseded,
    TranscriptConflict,
    TranscriptMissing,
}

impl From<DslLiveDelegationCancellationReason> for LiveDelegationCancellationReason {
    fn from(reason: DslLiveDelegationCancellationReason) -> Self {
        match reason {
            DslLiveDelegationCancellationReason::Abandoned => Self::Abandoned,
            DslLiveDelegationCancellationReason::Superseded => Self::Superseded,
            DslLiveDelegationCancellationReason::TranscriptConflict => Self::TranscriptConflict,
            DslLiveDelegationCancellationReason::TranscriptMissing => Self::TranscriptMissing,
        }
    }
}

/// Runtime-sealed authority to cancel one exact generated worker binding.
#[derive(Clone)]
pub struct LiveDelegationCancellationAuthority {
    session_id: SessionId,
    operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
    worker_identity: String,
    reason: LiveDelegationCancellationReason,
}

impl std::fmt::Debug for LiveDelegationCancellationAuthority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveDelegationCancellationAuthority")
            .field("operation_id", self.operation.operation_id())
            .field("worker_identity", &"[REDACTED]")
            .field("reason", &self.reason)
            .finish()
    }
}

impl LiveDelegationCancellationAuthority {
    pub(crate) fn from_recovered_generated_state(
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        worker_identity: &str,
        reason: LiveDelegationCancellationReason,
    ) -> Self {
        Self {
            session_id: session_id.clone(),
            operation: operation.clone(),
            worker_identity: worker_identity.to_string(),
            reason,
        }
    }

    pub(crate) fn from_generated_effect(
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        worker_identity: &str,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveDelegationCancellationAuthorized {
            channel_id,
            interaction_id,
            operation_id,
            worker_identity: authorized_worker_identity,
            reason,
            ..
        } = effect
        else {
            return Ok(None);
        };
        let correlation = operation.domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(operation.operation_id())
            || authorized_worker_identity != worker_identity
        {
            return Err(LiveExecutionAuthorityError::DelegationWorkerAuthorityMismatch);
        }
        Ok(Some(Self {
            session_id: session_id.clone(),
            operation: operation.clone(),
            worker_identity: worker_identity.to_string(),
            reason: (*reason).into(),
        }))
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn operation(&self) -> &ExactOperationIdentity<LiveUserTurnCorrelation> {
        &self.operation
    }

    #[must_use]
    pub fn worker_identity(&self) -> &str {
        &self.worker_identity
    }

    #[must_use]
    pub const fn reason(&self) -> LiveDelegationCancellationReason {
        self.reason
    }

    pub(crate) fn from_generated_supersession_effect(
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        worker_identity: &str,
        superseding_interaction_id: meerkat_core::InteractionId,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveDelegationCancellationAuthorized {
            reason,
            superseding_interaction_id: Some(recorded_superseding_interaction_id),
            ..
        } = effect
        else {
            return Ok(None);
        };
        if *reason != DslLiveDelegationCancellationReason::Superseded
            || recorded_superseding_interaction_id != &superseding_interaction_id.to_string()
        {
            return Err(LiveExecutionAuthorityError::DelegationWorkerAuthorityMismatch);
        }
        Self::from_generated_effect(session_id, operation, worker_identity, effect)
    }
}

/// Machine-sealed proof that supersession or abandonment does not require a
/// worker cancellation attempt for the exact operation.
#[derive(Clone)]
pub struct LiveDelegationNoCancellationReceipt {
    operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
}

impl std::fmt::Debug for LiveDelegationNoCancellationReceipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveDelegationNoCancellationReceipt")
            .field("operation_id", self.operation.operation_id())
            .finish()
    }
}

impl LiveDelegationNoCancellationReceipt {
    pub(crate) fn from_recovered_generated_state(
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
    ) -> Self {
        Self {
            operation: operation.clone(),
        }
    }

    pub(crate) fn from_generated_supersession_effect(
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        superseding_interaction_id: meerkat_core::InteractionId,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveInteractionSupersededWithoutCancellation {
            channel_id,
            interaction_id,
            operation_id,
            superseding_interaction_id: recorded_superseding_interaction_id,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = operation.domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(operation.operation_id())
            || recorded_superseding_interaction_id != &superseding_interaction_id.to_string()
        {
            return Err(LiveExecutionAuthorityError::DelegationWorkerAuthorityMismatch);
        }
        Ok(Some(Self {
            operation: operation.clone(),
        }))
    }

    pub(crate) fn from_generated_abandonment_effect(
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveInteractionAbandoned {
            channel_id,
            interaction_id,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = operation.domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
        {
            return Err(LiveExecutionAuthorityError::DelegationWorkerAuthorityMismatch);
        }
        Ok(Some(Self {
            operation: operation.clone(),
        }))
    }

    #[must_use]
    pub fn operation(&self) -> &ExactOperationIdentity<LiveUserTurnCorrelation> {
        &self.operation
    }
}

/// Total machine classification of whether one lifecycle edge requires a
/// mechanical worker cancellation attempt.
#[derive(Clone, Debug)]
pub enum LiveDelegationCancellationDirective {
    CancellationAuthorized(LiveDelegationCancellationAuthority),
    NoCancellationRequired(LiveDelegationNoCancellationReceipt),
}

/// Mechanical cancellation observation reported back to the generated machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveDelegationCancellationOutcome {
    Cancelled,
    AlreadyTerminal,
    Failed,
}

impl From<LiveDelegationCancellationOutcome> for DslLiveDelegationCancellationOutcome {
    fn from(outcome: LiveDelegationCancellationOutcome) -> Self {
        match outcome {
            LiveDelegationCancellationOutcome::Cancelled => Self::Cancelled,
            LiveDelegationCancellationOutcome::AlreadyTerminal => Self::AlreadyTerminal,
            LiveDelegationCancellationOutcome::Failed => Self::Failed,
        }
    }
}

/// Mechanical terminal observation for one exact delegated worker.
///
/// `Blocked` is a worker whose bounded turn ended after it handed its
/// WorkGraph item back with unresolved dependencies. It is never result
/// eligible; the coordinator requeues the operation once the item is ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveDelegationWorkerTerminalKind {
    Completed,
    Cancelled,
    Failed,
    Blocked,
}

/// Durable generated worker phase exposed only for restart observation.
///
/// This is a read-only projection. It carries no execution admission,
/// provider-send authority, or permission to retry work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveDelegationRecoveryPhase {
    StartAuthorized,
    Running,
    CancelAuthorized,
    Terminal,
    RetirementAuthorized,
    Retired,
    Failed,
}

pub use crate::meerkat_machine::dsl::LiveDelegationWorkerOwnership;
pub use crate::meerkat_machine::dsl::{LiveDelegationNarrationKind, LiveDelegationScheduleState};

/// Why a delegation narration is not attempted. These are lifecycle facts the
/// machine would otherwise turn into a guard rejection of
/// `AuthorizeLiveDelegationNarration`; the coordinator reads them first and
/// skips the narration with a typed reason instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveDelegationNarrationSkip {
    /// The session's runtime lifecycle phase is outside the phases in which
    /// narration authority is granted (`Idle`, `Attached`, `Running`); for
    /// example the runtime executor has stopped.
    SessionLifecycle(String),
    /// The channel is no longer the session's active live channel, or the
    /// execution binding on the channel no longer matches the narrating
    /// worker's binding.
    ChannelInactive,
    /// The session is no longer registered with the machine.
    SessionGone,
}

impl std::fmt::Display for LiveDelegationNarrationSkip {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SessionLifecycle(phase) => {
                write!(
                    formatter,
                    "session lifecycle phase {phase} grants no narration authority"
                )
            }
            Self::ChannelInactive => {
                formatter.write_str("channel is no longer the session's active live channel")
            }
            Self::SessionGone => formatter.write_str("session is no longer registered"),
        }
    }
}

/// Generated per-channel bound on concurrently running live delegation
/// workers. The machine initial state carries the same value; the runtime
/// test suite asserts the two never drift.
pub const LIVE_DELEGATION_CHANNEL_WORKER_CAP: u64 = 4;

/// Outcome of delivering owner request-only context straight into a session's
/// running turn ([`crate::MeerkatMachine::deliver_live_owner_request_context`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveOwnerContextDelivery {
    /// The context reached the run's model request at this checkpoint; the
    /// runtime recorded it on that boundary's receipt.
    Delivered {
        run_id: meerkat_core::lifecycle::RunId,
        boundary_sequence: u64,
    },
    /// No run was active, or the run ended before its next model boundary:
    /// nothing was delivered and nothing was recorded. It never becomes a turn.
    NotDelivered,
}

/// Runtime-sealed authority to deliver one continuation of a user's utterance
/// (speech after the provider created the delegation at a pause) to that
/// delegation's worker as a steer. Generated by `AuthorizeLiveDelegationSteer`
/// only while the worker accepts input and the continuation's canonical row
/// is committed; each continuation is authorized at most once.
#[derive(Clone)]
pub struct LiveDelegationSteerAuthority {
    session_id: SessionId,
    operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
    continuation_id: String,
}

impl std::fmt::Debug for LiveDelegationSteerAuthority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveDelegationSteerAuthority")
            .field("session_id", &self.session_id)
            .field("operation_id", self.operation.operation_id())
            .field(
                "channel_id",
                self.operation.domain_correlation().channel_id(),
            )
            .field("continuation_id", &self.continuation_id)
            .finish()
    }
}

impl LiveDelegationSteerAuthority {
    pub(crate) fn from_generated_effect(
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        continuation_id: &str,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveDelegationSteerAuthorized {
            channel_id,
            interaction_id,
            operation_id,
            continuation_id: authorized_continuation,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = operation.domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(operation.operation_id())
            || authorized_continuation != continuation_id
        {
            return Err(LiveExecutionAuthorityError::CorrelationMismatch);
        }
        Ok(Some(Self {
            session_id: session_id.clone(),
            operation: operation.clone(),
            continuation_id: continuation_id.to_owned(),
        }))
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn operation(&self) -> &ExactOperationIdentity<LiveUserTurnCorrelation> {
        &self.operation
    }

    #[must_use]
    pub fn continuation_id(&self) -> &str {
        &self.continuation_id
    }
}

/// Runtime-sealed authority to place one templated executor-state narration
/// for an exact delegation into the live conversation. It carries no result
/// text and cannot be converted into result release or delivery authority.
#[derive(Clone)]
pub struct LiveDelegationNarrationAuthority {
    session_id: SessionId,
    operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
    kind: LiveDelegationNarrationKind,
    #[cfg(feature = "live")]
    provider_dispatch_consumed: Arc<AtomicBool>,
}

impl std::fmt::Debug for LiveDelegationNarrationAuthority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveDelegationNarrationAuthority")
            .field("session_id", &self.session_id)
            .field("operation_id", self.operation.operation_id())
            .field(
                "channel_id",
                self.operation.domain_correlation().channel_id(),
            )
            .field("kind", &self.kind)
            .finish()
    }
}

impl LiveDelegationNarrationAuthority {
    pub(crate) fn from_generated_effect(
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        kind: LiveDelegationNarrationKind,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveDelegationNarrationAuthorized {
            channel_id,
            interaction_id,
            operation_id,
            provider_turn_correlation,
            kind: authorized_kind,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = operation.domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(operation.operation_id())
            || provider_turn_correlation != correlation.provider().user_turn_id()
            || *authorized_kind != kind
        {
            return Err(LiveExecutionAuthorityError::CorrelationMismatch);
        }
        Ok(Some(Self {
            session_id: session_id.clone(),
            operation: operation.clone(),
            kind,
            #[cfg(feature = "live")]
            provider_dispatch_consumed: Arc::new(AtomicBool::new(false)),
        }))
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn operation(&self) -> &ExactOperationIdentity<LiveUserTurnCorrelation> {
        &self.operation
    }

    #[must_use]
    pub const fn kind(&self) -> LiveDelegationNarrationKind {
        self.kind
    }

    /// Check the provider binding and delegation of one provider dispatch
    /// and spend this authority's single conversion.
    #[cfg(feature = "live")]
    fn claim_provider_dispatch(
        &self,
        binding: &ProviderWebrtcBinding,
        delegation: &LiveSidebandDelegationRef,
    ) -> Result<String, LiveExecutionAuthorityError> {
        let correlation = self.operation.domain_correlation();
        if self.session_id != *binding.session_id()
            || correlation.channel_id() != binding.channel_id()
        {
            return Err(LiveExecutionAuthorityError::ProviderBindingMismatch);
        }
        if !delegation.__matches_adapter_key(correlation.provider().delegation_item_id()) {
            return Err(LiveExecutionAuthorityError::ProviderDelegationMismatch);
        }
        self.provider_dispatch_consumed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| LiveExecutionAuthorityError::ProviderDispatchAlreadyConverted)?;
        Ok(format!(
            "{}:{}",
            self.operation.operation_id(),
            match self.kind {
                LiveDelegationNarrationKind::Queued => "queued",
                LiveDelegationNarrationKind::Claimed => "claimed",
                LiveDelegationNarrationKind::Blocked => "blocked",
                LiveDelegationNarrationKind::Completed => "completed",
                LiveDelegationNarrationKind::SourceBusy => "source-busy",
                LiveDelegationNarrationKind::Failed => "failed",
                LiveDelegationNarrationKind::FinishedPending => "finished-pending",
            }
        ))
    }

    /// Convert into the one-shot provider sideband finished-notice
    /// authority: this delegation's work finished while its result has not
    /// been handed to delivery. Only a `FinishedPending` authority converts;
    /// the delegation reference must be the exact provider delegation this
    /// operation was admitted for.
    #[cfg(feature = "live")]
    pub fn into_sideband_finished_notice_authority(
        &self,
        binding: ProviderWebrtcBinding,
        delegation: &LiveSidebandDelegationRef,
    ) -> Result<LiveSidebandFinishedNoticeAuthority, LiveExecutionAuthorityError> {
        if self.kind != LiveDelegationNarrationKind::FinishedPending {
            return Err(LiveExecutionAuthorityError::CorrelationMismatch);
        }
        let narration_id = self.claim_provider_dispatch(&binding, delegation)?;
        LiveSidebandFinishedNoticeAuthority::__from_generated_finished_notice_authority(
            binding,
            narration_id,
            delegation.clone(),
        )
        .ok_or(LiveExecutionAuthorityError::CorrelationMismatch)
    }

    /// Convert into the one-shot provider sideband narration authority. The
    /// delegation reference must be the exact provider delegation this
    /// operation was admitted for. A `FinishedPending` authority is not
    /// spoken narration and never converts here
    /// ([`Self::into_sideband_finished_notice_authority`]).
    #[cfg(feature = "live")]
    pub fn into_sideband_narration_authority(
        &self,
        binding: ProviderWebrtcBinding,
        delegation: &LiveSidebandDelegationRef,
    ) -> Result<LiveSidebandNarrationAuthority, LiveExecutionAuthorityError> {
        if self.kind == LiveDelegationNarrationKind::FinishedPending {
            return Err(LiveExecutionAuthorityError::CorrelationMismatch);
        }
        let narration_id = self.claim_provider_dispatch(&binding, delegation)?;
        LiveSidebandNarrationAuthority::__from_generated_narration_authority(binding, narration_id)
            .map(|authority| {
                // A Failed narration is the delegation's last word: it ends
                // without a result, so the provider session stops naming it as
                // still running.
                if self.kind == LiveDelegationNarrationKind::Failed {
                    authority.__ending_the_delegation()
                } else {
                    authority
                }
            })
            .ok_or(LiveExecutionAuthorityError::CorrelationMismatch)
    }
}

/// Read-only durable projection of one ClientContext worker operation.
///
/// Provider delegation identity is deliberately absent. After restart the
/// coordinator needs only the machine-owned operation and interaction ids to
/// recover the exact Mob delivery fact. The projection cannot be converted
/// into provider output authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveDelegationRecoverySnapshot {
    session_id: SessionId,
    channel_id: LiveChannelId,
    operation_id: meerkat_core::OperationId,
    interaction_id: meerkat_core::InteractionId,
    worker_identity: String,
    worker_ownership: LiveDelegationWorkerOwnership,
    phase: LiveDelegationRecoveryPhase,
    terminal: Option<LiveDelegationWorkerTerminalKind>,
    late: bool,
    result_eligible: bool,
    #[cfg(any(test, feature = "test-support"))]
    result_delivery: Option<LiveDelegationResultDeliveryObservation>,
}

impl LiveDelegationRecoverySnapshot {
    #[allow(clippy::too_many_arguments)]
    #[cfg(feature = "live")]
    pub(crate) fn new(
        session_id: SessionId,
        channel_id: LiveChannelId,
        operation_id: meerkat_core::OperationId,
        interaction_id: meerkat_core::InteractionId,
        worker_identity: String,
        worker_ownership: LiveDelegationWorkerOwnership,
        phase: LiveDelegationRecoveryPhase,
        terminal: Option<LiveDelegationWorkerTerminalKind>,
        late: bool,
        result_eligible: bool,
    ) -> Self {
        Self {
            session_id,
            channel_id,
            operation_id,
            interaction_id,
            worker_identity,
            worker_ownership,
            phase,
            terminal,
            late,
            result_eligible,
            #[cfg(any(test, feature = "test-support"))]
            result_delivery: None,
        }
    }

    /// The generated result-delivery observation, once the result append
    /// for this operation resolved.
    #[cfg(all(feature = "live", any(test, feature = "test-support")))]
    #[must_use]
    pub(crate) fn with_result_delivery(
        mut self,
        result_delivery: Option<LiveDelegationResultDeliveryObservation>,
    ) -> Self {
        self.result_delivery = result_delivery;
        self
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn channel_id(&self) -> &LiveChannelId {
        &self.channel_id
    }

    #[must_use]
    pub fn operation_id(&self) -> &meerkat_core::OperationId {
        &self.operation_id
    }

    #[must_use]
    pub const fn interaction_id(&self) -> meerkat_core::InteractionId {
        self.interaction_id
    }

    #[must_use]
    pub fn worker_identity(&self) -> &str {
        &self.worker_identity
    }

    #[must_use]
    pub fn worker_ownership(&self) -> LiveDelegationWorkerOwnership {
        self.worker_ownership
    }

    #[must_use]
    pub const fn phase(&self) -> LiveDelegationRecoveryPhase {
        self.phase
    }

    #[must_use]
    pub const fn terminal(&self) -> Option<LiveDelegationWorkerTerminalKind> {
        self.terminal
    }

    #[must_use]
    pub const fn late(&self) -> bool {
        self.late
    }

    #[must_use]
    pub const fn result_eligible(&self) -> bool {
        self.result_eligible
    }

    /// How the operation's result append to the provider resolved
    /// (`Delivered` once the provider acknowledged it); `None` while no
    /// result has been released or its append is in flight. Test support.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub const fn result_delivery(&self) -> Option<LiveDelegationResultDeliveryObservation> {
        self.result_delivery
    }
}

impl From<LiveDelegationWorkerTerminalKind> for DslLiveDelegationWorkerTerminalKind {
    fn from(terminal: LiveDelegationWorkerTerminalKind) -> Self {
        match terminal {
            LiveDelegationWorkerTerminalKind::Completed => Self::Completed,
            LiveDelegationWorkerTerminalKind::Cancelled => Self::Cancelled,
            LiveDelegationWorkerTerminalKind::Failed => Self::Failed,
            LiveDelegationWorkerTerminalKind::Blocked => Self::Blocked,
        }
    }
}

/// Generated terminal classification. Late terminals are evidence only and
/// can never regain result eligibility.
#[derive(Debug, Clone)]
pub struct LiveDelegationWorkerTerminalReceipt {
    operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
    worker_identity: String,
    terminal: LiveDelegationWorkerTerminalKind,
    late: bool,
    result_eligible: bool,
}

impl LiveDelegationWorkerTerminalReceipt {
    pub(crate) fn from_recovered_generated_state(
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        worker_identity: &str,
        terminal: LiveDelegationWorkerTerminalKind,
        late: bool,
        result_eligible: bool,
    ) -> Self {
        Self {
            operation: operation.clone(),
            worker_identity: worker_identity.to_string(),
            terminal,
            late,
            result_eligible,
        }
    }

    pub(crate) fn from_generated_effect(
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        worker_identity: &str,
        terminal: LiveDelegationWorkerTerminalKind,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveDelegationWorkerTerminalRecorded {
            channel_id,
            interaction_id,
            operation_id,
            worker_identity: recorded_worker_identity,
            terminal: recorded_terminal,
            late,
            result_eligible,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = operation.domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(operation.operation_id())
            || recorded_worker_identity != worker_identity
            || *recorded_terminal != DslLiveDelegationWorkerTerminalKind::from(terminal)
        {
            return Err(LiveExecutionAuthorityError::DelegationWorkerAuthorityMismatch);
        }
        Ok(Some(Self {
            operation: operation.clone(),
            worker_identity: worker_identity.to_string(),
            terminal,
            late: *late,
            result_eligible: *result_eligible,
        }))
    }

    #[must_use]
    pub fn operation(&self) -> &ExactOperationIdentity<LiveUserTurnCorrelation> {
        &self.operation
    }

    #[must_use]
    pub fn worker_identity(&self) -> &str {
        &self.worker_identity
    }

    #[must_use]
    pub const fn terminal(&self) -> LiveDelegationWorkerTerminalKind {
        self.terminal
    }

    #[must_use]
    pub const fn late(&self) -> bool {
        self.late
    }

    #[must_use]
    pub const fn result_eligible(&self) -> bool {
        self.result_eligible
    }
}

/// Runtime-sealed authority to retire one exact terminal worker binding.
#[derive(Clone)]
pub struct LiveDelegationWorkerRetirementAuthority {
    session_id: SessionId,
    operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
    worker_identity: String,
}

impl LiveDelegationWorkerRetirementAuthority {
    pub(crate) fn from_recovered_generated_state(
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        worker_identity: &str,
    ) -> Self {
        Self {
            session_id: session_id.clone(),
            operation: operation.clone(),
            worker_identity: worker_identity.to_string(),
        }
    }

    pub(crate) fn from_generated_effect(
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        worker_identity: &str,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveDelegationWorkerRetirementAuthorized {
            channel_id,
            interaction_id,
            operation_id,
            worker_identity: authorized_worker_identity,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = operation.domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(operation.operation_id())
            || authorized_worker_identity != worker_identity
        {
            return Err(LiveExecutionAuthorityError::DelegationWorkerAuthorityMismatch);
        }
        Ok(Some(Self {
            session_id: session_id.clone(),
            operation: operation.clone(),
            worker_identity: worker_identity.to_string(),
        }))
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn operation(&self) -> &ExactOperationIdentity<LiveUserTurnCorrelation> {
        &self.operation
    }

    #[must_use]
    pub fn worker_identity(&self) -> &str {
        &self.worker_identity
    }
}

/// Derive the runtime classification from sealed canonical transcript evidence.
///
/// Callers cannot select `Confirmed`: exact normalized digest equality is the
/// only path to it. A committed mismatch is a material conflict, while a
/// machine-terminal missing observation remains a distinct transition.
pub(crate) fn reconciliation_from_final_transcript(
    operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
    provisional: &ProvisionalLiveHandoff,
    evidence: &FinalLiveUserTranscriptCommitEvidence,
) -> Result<LiveHandoffReconciliation, LiveExecutionAuthorityError> {
    let correlation = operation.domain_correlation();
    if provisional.correlation() != correlation
        || evidence.channel_id() != correlation.channel_id()
        || evidence.interaction_id() != correlation.interaction_id()
    {
        return Err(LiveExecutionAuthorityError::TranscriptEvidenceMismatch);
    }

    reconciliation_from_terminal_digest(
        &provisional.normalized_input_digest(),
        evidence.disposition(),
        evidence.normalized_final_input_digest(),
    )
}

fn reconciliation_from_terminal_digest(
    provisional_digest: &NormalizedLiveUserInputDigest,
    disposition: FinalLiveUserTranscriptDisposition,
    final_digest: Option<&NormalizedLiveUserInputDigest>,
) -> Result<LiveHandoffReconciliation, LiveExecutionAuthorityError> {
    match (disposition, final_digest) {
        (FinalLiveUserTranscriptDisposition::Committed, Some(final_digest)) => {
            Ok(if provisional_digest == final_digest {
                LiveHandoffReconciliation::Confirmed
            } else {
                LiveHandoffReconciliation::MaterialConflict
            })
        }
        (FinalLiveUserTranscriptDisposition::Missing, None) => {
            Ok(LiveHandoffReconciliation::Missing)
        }
        _ => Err(LiveExecutionAuthorityError::InvalidTranscriptEvidence),
    }
}

/// Machine-admitted final-user-input reconciliation for one exact operation.
///
/// The type is public so the outer dispatcher can receive it, but only this
/// crate can construct it from a generated `MeerkatMachine` effect.
#[derive(Clone, PartialEq, Eq)]
pub struct FinalLiveUserInputAdmission {
    session_id: SessionId,
    operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
    disposition: LiveHandoffReconciliation,
    cancellation_required: bool,
}

impl std::fmt::Debug for FinalLiveUserInputAdmission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FinalLiveUserInputAdmission")
            .field("session_id", &self.session_id)
            .field("operation_id", self.operation.operation_id())
            .field(
                "channel_id",
                self.operation.domain_correlation().channel_id(),
            )
            .field(
                "interaction_id",
                &self.operation.domain_correlation().interaction_id(),
            )
            .field("provider_correlation", &"[REDACTED]")
            .field("disposition", &self.disposition)
            .field("cancellation_required", &self.cancellation_required)
            .finish()
    }
}

impl FinalLiveUserInputAdmission {
    fn from_generated_reconciliation(
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveDelegationTranscriptReconciled {
            channel_id,
            interaction_id,
            operation_id,
            reconciliation,
            cancellation_required,
        } = effect
        else {
            return Ok(None);
        };

        let correlation = operation.domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(operation.operation_id())
        {
            return Err(LiveExecutionAuthorityError::CorrelationMismatch);
        }

        let disposition = match reconciliation {
            LiveDelegationReconciliation::Confirmed => LiveHandoffReconciliation::Confirmed,
            LiveDelegationReconciliation::MaterialConflict => {
                LiveHandoffReconciliation::MaterialConflict
            }
            LiveDelegationReconciliation::Missing => LiveHandoffReconciliation::Missing,
            LiveDelegationReconciliation::Provisional => {
                return Err(LiveExecutionAuthorityError::ProvisionalReconciliation);
            }
        };
        if disposition == LiveHandoffReconciliation::Confirmed && *cancellation_required {
            return Err(LiveExecutionAuthorityError::ReconciliationMismatch);
        }

        Ok(Some(Self {
            session_id: session_id.clone(),
            operation: operation.clone(),
            disposition,
            cancellation_required: *cancellation_required,
        }))
    }

    #[must_use]
    pub fn operation(&self) -> &ExactOperationIdentity<LiveUserTurnCorrelation> {
        &self.operation
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub const fn disposition(&self) -> LiveHandoffReconciliation {
        self.disposition
    }

    #[must_use]
    pub const fn cancellation_required(&self) -> bool {
        self.cancellation_required
    }
}

/// Typed reconciliation receipt sealed from generated authority.
#[derive(Clone, PartialEq, Eq)]
pub struct LiveHandoffReconciliationReceipt {
    admission: FinalLiveUserInputAdmission,
}

impl std::fmt::Debug for LiveHandoffReconciliationReceipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveHandoffReconciliationReceipt")
            .field("operation_id", self.admission.operation.operation_id())
            .field(
                "channel_id",
                self.admission.operation.domain_correlation().channel_id(),
            )
            .field(
                "interaction_id",
                &self
                    .admission
                    .operation
                    .domain_correlation()
                    .interaction_id(),
            )
            .field("provider_correlation", &"[REDACTED]")
            .field("disposition", &self.admission.disposition)
            .field(
                "cancellation_required",
                &self.admission.cancellation_required,
            )
            .finish()
    }
}

impl LiveHandoffReconciliationReceipt {
    /// Seal the machine's reconciliation effect against the exact staged input.
    ///
    /// This is crate-visible rather than public: provider adapters and hosts
    /// cannot construct an authority receipt from copied public identifiers.
    pub(crate) fn from_generated_effect(
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        provisional: &ProvisionalLiveHandoff,
        expected_reconciliation: LiveHandoffReconciliation,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        if provisional.correlation() != operation.domain_correlation() {
            return Err(LiveExecutionAuthorityError::CorrelationMismatch);
        }
        let admission = FinalLiveUserInputAdmission::from_generated_reconciliation(
            session_id, operation, effect,
        )?;
        if let Some(admission) = admission {
            if admission.disposition != expected_reconciliation {
                return Err(LiveExecutionAuthorityError::ReconciliationMismatch);
            }
            Ok(Some(Self { admission }))
        } else {
            Ok(None)
        }
    }

    #[must_use]
    pub fn admission(&self) -> &FinalLiveUserInputAdmission {
        &self.admission
    }

    #[must_use]
    pub const fn disposition(&self) -> LiveHandoffReconciliation {
        self.admission.disposition
    }

    /// Whether the generated reconciliation edge requires a distinct
    /// cancellation authorization for the exact still-running worker.
    #[must_use]
    pub const fn cancellation_required(&self) -> bool {
        self.admission.cancellation_required
    }
}

/// Sealed witness authorizing consequential dispatch for one exact operation.
///
/// Minting requires both a confirmed final-user-input receipt and the distinct
/// generated `LiveConsequentialEffectAuthorized` effect. The witness is not
/// serializable and exposes no public constructor.
#[derive(Clone, PartialEq, Eq)]
pub struct FinalUserInputOperationWitness {
    session_id: SessionId,
    operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
}

impl std::fmt::Debug for FinalUserInputOperationWitness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FinalUserInputOperationWitness")
            .field("session_id", &self.session_id)
            .field("operation_id", self.operation.operation_id())
            .field(
                "channel_id",
                self.operation.domain_correlation().channel_id(),
            )
            .field(
                "interaction_id",
                &self.operation.domain_correlation().interaction_id(),
            )
            .field("provider_correlation", &"[REDACTED]")
            .finish()
    }
}

impl FinalUserInputOperationWitness {
    /// Consume the distinct generated consequential-effect authority.
    pub(crate) fn from_generated_effect(
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        reconciliation: &LiveHandoffReconciliationReceipt,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveConsequentialEffectAuthorized {
            channel_id,
            interaction_id,
            operation_id,
            ..
        } = effect
        else {
            return Ok(None);
        };

        if reconciliation.disposition() != LiveHandoffReconciliation::Confirmed {
            return Err(LiveExecutionAuthorityError::FinalUserInputNotConfirmed);
        }
        let correlation = operation.domain_correlation();
        if reconciliation.admission.session_id != *session_id
            || reconciliation.admission.operation != *operation
            || channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(operation.operation_id())
        {
            return Err(LiveExecutionAuthorityError::CorrelationMismatch);
        }

        Ok(Some(Self {
            session_id: session_id.clone(),
            operation: operation.clone(),
        }))
    }

    #[must_use]
    pub fn operation(&self) -> &ExactOperationIdentity<LiveUserTurnCorrelation> {
        &self.operation
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    /// True only for the exact operation admitted by both generated effects.
    #[must_use]
    pub fn authorizes(
        &self,
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
    ) -> bool {
        self.session_id == *session_id && self.operation == *operation
    }
}

/// Pre-send authority for one exact context append edge.
///
/// Only a generated `LiveContextAppendAuthorized` effect can construct this
/// carrier. Provider code receives it before sending and must return it with
/// the delivery observation, so post-send resolution cannot be forged from
/// copied channel and cursor values.
#[derive(Clone)]
pub struct LiveContextAppendAuthority {
    session_id: SessionId,
    channel_id: LiveChannelId,
    append_id: String,
    previous_cursor: u64,
    next_cursor: u64,
    kind: LiveContextAppendKind,
    provider_dispatch_consumed: Arc<AtomicBool>,
}

/// Heading between a superseded typed row and the user speech that
/// superseded it, carried in the same append so the model never holds the
/// stale value without its correction.
pub const LIVE_SUPERSEDING_SPEECH_HEADING: &str =
    "Said aloud later in this call, superseding it where they conflict:";

/// Line after the superseding speech: it reasserts the typed row's content
/// that the speech did not change. Ending on the correction alone, gpt-live-1
/// dropped the whole typed update (Turbo S S99: only the code word was
/// corrected aloud, and the model answered the pre-typed favourite flower;
/// s99re R1 and the 0.8.51 live gate, #1629). It also ranks that content
/// above the late summary, which was snapshotted before the row was typed and
/// still states the replaced value as current: without it the model kept the
/// summary's flower (S99 "Cobalt and daffodil", #1800).
pub const LIVE_SUPERSEDED_TYPED_STILL_CURRENT: &str = "Everything in the typed text above that this later speech does not change is still current, and replaces what any conversation history summary says about it.";

/// Line after [`LIVE_SUPERSEDED_TYPED_STILL_CURRENT`] on a superseded typed
/// user input only: a typed request the later speech did not replace still
/// needs a response. A typed turn's reply is never a request, so its append
/// does not invite one (the model answered the reply's clause aloud with only
/// the corrected value, then dropped the rest of the typed update; S99, #1629).
pub const LIVE_SUPERSEDED_TYPED_REQUEST_STILL_OPEN: &str = "If the typed text is a user request that this later speech did not replace, it still needs a response.";

/// Who wrote a superseded typed row, from the committed row's typed author.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupersededTypedRowRole {
    /// The user's typed input: it may be a request that still needs a
    /// response.
    UserInput,
    /// The reply to a typed turn: context, never a request.
    Reply,
}

/// Payload of a superseded typed row: the row, then every later heard user
/// speech row still queued behind it, in canonical order, then
/// [`LIVE_SUPERSEDED_TYPED_STILL_CURRENT`], then, for a user input only,
/// [`LIVE_SUPERSEDED_TYPED_REQUEST_STILL_OPEN`]. `None` when no
/// superseding row is given: the generated edge only supersedes a row with at
/// least one later heard-speech row queued, and sending the typed row without
/// its correction is the failure this bundling exists to prevent (S99), so a
/// caller must fail closed instead of sending it bare.
/// A post-close merge reply replayed on a reopened channel, framed as the
/// result of its own voice request: the delegation's title (the user's own
/// words) and the typed fact that the result never reached the user, since
/// a merge only runs for a result that did not cross the provider boundary
/// before the close (Turbo S S104 R3/R4 on 10f4f053c: the executor's recap
/// claimed the ode was "read back", and the voice relayed that recap instead
/// of reading the replayed ode).
#[must_use]
pub fn post_close_result_context(title: &str, context: &str) -> String {
    format!(
        "Finished voice request: \"{title}\". It finished after the call closed, so the user has not heard this result. The result follows. If the user asked to have it read back, read it back word for word.\n{context}"
    )
}

#[must_use]
pub fn superseded_typed_row_context<'a>(
    typed: &str,
    role: SupersededTypedRowRole,
    superseding_speech: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    let mut speech = superseding_speech.into_iter().peekable();
    speech.peek()?;
    let mut context = typed.to_string();
    context.push('\n');
    context.push_str(LIVE_SUPERSEDING_SPEECH_HEADING);
    for row in speech {
        context.push('\n');
        context.push_str(row);
    }
    context.push('\n');
    context.push_str(LIVE_SUPERSEDED_TYPED_STILL_CURRENT);
    if role == SupersededTypedRowRole::UserInput {
        context.push(' ');
        context.push_str(LIVE_SUPERSEDED_TYPED_REQUEST_STILL_OPEN);
    }
    Some(context)
}

/// Generated purpose of an append, never a caller-selected provider role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveContextAppendKind {
    Ordinary,
    CausalReassertion,
    /// A typed row the provider never received (voiced or text chat), held
    /// behind the late summary while the user said something newer aloud:
    /// delivered quietly, never described as heard or answered.
    SupersededTypedRow,
    /// Runtime work output the model has never seen (a job result merged
    /// while the call was down): delivered quietly as background context,
    /// never described as heard or answered.
    RuntimeWorkReplay,
    /// A row of a host-typed turn (the text chat: the typed input or its
    /// reply), which the user typed and read in the chat: delivered quietly
    /// as text-chat context, never voiced (#1614). A text-chat row the user's
    /// newer speech superseded arrives as [`Self::SupersededTypedRow`].
    TextChatReplay,
    HistoryBootstrap,
}

pub use crate::meerkat_machine::dsl::LiveContextPreparationFailure;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveContextPreparationStage {
    Capturing,
    Generating,
    Delivering,
}

/// Independent of the media channel's Pending/Active lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveContextPreparationStatus {
    NotRequested,
    Preparing(LiveContextPreparationStage),
    ProviderAcknowledged,
    Failed(LiveContextPreparationFailure),
}

#[cfg_attr(not(feature = "live"), allow(dead_code))]
impl LiveContextPreparationStatus {
    pub(crate) fn from_state(
        state: &crate::meerkat_machine::dsl::MeerkatMachineState,
        channel: &str,
    ) -> Result<Self, LiveExecutionAuthorityError> {
        use crate::meerkat_machine::dsl::LiveContextPreparationPhase as Phase;
        Ok(
            match state.live_context_preparation_phase_by_channel.get(channel) {
                None => Self::NotRequested,
                Some(Phase::Capturing) => Self::Preparing(LiveContextPreparationStage::Capturing),
                Some(Phase::Generating) => Self::Preparing(LiveContextPreparationStage::Generating),
                Some(Phase::Delivering) => Self::Preparing(LiveContextPreparationStage::Delivering),
                Some(Phase::ProviderAcknowledged) => Self::ProviderAcknowledged,
                Some(Phase::Failed) => Self::Failed(
                    *state
                        .live_context_preparation_failure_by_channel
                        .get(channel)
                        .ok_or(LiveExecutionAuthorityError::AppendAuthorityMismatch)?,
                ),
            },
        )
    }
}

/// One capture/generation job for one exact channel. Clones share cancellation
/// and never grant restart or replacement-channel authority.
#[derive(Clone, Debug, Default)]
pub struct LiveContextPreparationCancellation {
    cancelled: Arc<AtomicBool>,
    pub(crate) changed: Arc<tokio::sync::Notify>,
}

#[cfg_attr(not(feature = "live"), allow(dead_code))]
impl LiveContextPreparationCancellation {
    pub(crate) fn cancel(&self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Release);
        self.changed.notify_waiters();
    }
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::Acquire)
    }
    pub async fn cancelled(&self) {
        loop {
            let changed = self.changed.notified();
            if self.is_cancelled() {
                return;
            }
            changed.await;
        }
    }
}

#[derive(Clone)]
pub struct LiveContextPreparationLease {
    pub(crate) session_id: SessionId,
    pub(crate) channel_id: LiveChannelId,
    #[cfg_attr(not(feature = "live"), allow(dead_code))]
    pub(crate) lease_id: String,
    pub(crate) reserved_cursor: u64,
    #[cfg(feature = "live")]
    pub(crate) binding: LiveDelegationRuntimeBinding,
    pub(crate) cancellation: LiveContextPreparationCancellation,
}

impl std::fmt::Debug for LiveContextPreparationLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveContextPreparationLease")
            .field("identity", &"[REDACTED]")
            .field("cancelled", &self.cancellation.is_cancelled())
            .finish_non_exhaustive()
    }
}

impl LiveContextPreparationLease {
    /// Allocate an identifier only. Admission/order requires the generated
    /// record step; copying or constructing an ID does not grant a claim.
    #[must_use]
    pub fn new_observation_id(&self) -> meerkat_core::LiveContextObservationId {
        meerkat_core::LiveContextObservationId::new(self.lease_id.clone(), self.channel_id.clone())
    }
    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }
    #[must_use]
    pub fn channel_id(&self) -> &LiveChannelId {
        &self.channel_id
    }
    #[must_use]
    pub const fn reserved_cursor(&self) -> u64 {
        self.reserved_cursor
    }
    #[must_use]
    pub fn cancellation_token(&self) -> LiveContextPreparationCancellation {
        self.cancellation.clone()
    }
}

#[derive(Debug, Clone)]
pub struct LiveContextObservationReceipt {
    pub(crate) observation_id: meerkat_core::LiveContextObservationId,
    pub(crate) ordinal: u64,
}

impl LiveContextObservationReceipt {
    #[must_use]
    pub fn observation_id(&self) -> &meerkat_core::LiveContextObservationId {
        &self.observation_id
    }
    #[must_use]
    pub const fn ordinal(&self) -> u64 {
        self.ordinal
    }
}

/// Dedicated quiet bootstrap lane. It cannot be used as an ordinary
/// canonical-row append or advance a cursor without its exact provider ACK.
#[derive(Clone)]
#[cfg_attr(not(feature = "live"), allow(dead_code))]
pub struct LiveContextBootstrapAppendAuthority {
    pub(crate) lease: LiveContextPreparationLease,
    pub(crate) append_id: String,
    pub(crate) content_digest: String,
    provider_dispatch_consumed: Arc<AtomicBool>,
}

impl std::fmt::Debug for LiveContextBootstrapAppendAuthority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveContextBootstrapAppendAuthority")
            .field("lease", &self.lease)
            .finish_non_exhaustive()
    }
}

#[cfg_attr(not(feature = "live"), allow(dead_code))]
impl LiveContextBootstrapAppendAuthority {
    #[must_use]
    pub const fn kind(&self) -> LiveContextAppendKind {
        LiveContextAppendKind::HistoryBootstrap
    }

    pub(crate) fn from_generated_effect(
        lease: &LiveContextPreparationLease,
        append_id: &str,
        content_digest: &str,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveContextBootstrapAppendAuthorized {
            session_id,
            channel_id,
            lease_id,
            append_id: observed_append,
            content_digest: observed_digest,
            reserved_cursor,
        } = effect
        else {
            return Ok(None);
        };
        if session_id != &lease.session_id.to_string()
            || channel_id != lease.channel_id.as_str()
            || lease_id != &lease.lease_id
            || observed_append != append_id
            || observed_digest != content_digest
            || reserved_cursor != &lease.reserved_cursor
        {
            return Err(LiveExecutionAuthorityError::AppendAuthorityMismatch);
        }
        Ok(Some(Self {
            lease: lease.clone(),
            append_id: append_id.to_string(),
            content_digest: content_digest.to_string(),
            provider_dispatch_consumed: Arc::new(AtomicBool::new(false)),
        }))
    }
    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        self.lease.session_id()
    }
    #[must_use]
    pub fn channel_id(&self) -> &LiveChannelId {
        self.lease.channel_id()
    }
    #[must_use]
    pub fn append_id(&self) -> &str {
        &self.append_id
    }
    #[must_use]
    pub const fn previous_cursor(&self) -> u64 {
        0
    }
    #[must_use]
    pub const fn next_cursor(&self) -> u64 {
        self.lease.reserved_cursor
    }
    #[must_use]
    pub fn cancellation_token(&self) -> LiveContextPreparationCancellation {
        self.lease.cancellation_token()
    }

    #[cfg(feature = "live")]
    pub fn into_sideband_append_authority(
        self,
        binding: ProviderWebrtcBinding,
        context: &str,
    ) -> Result<(Self, LiveSidebandAppendAuthority), LiveExecutionAuthorityError> {
        if self.session_id() != binding.session_id()
            || self.channel_id() != binding.channel_id()
            || self.lease.cancellation.is_cancelled()
        {
            return Err(LiveExecutionAuthorityError::ProviderBindingMismatch);
        }
        if format!("{:x}", Sha256::digest(context.as_bytes())) != self.content_digest {
            return Err(LiveExecutionAuthorityError::AppendAuthorityMismatch);
        }
        self.provider_dispatch_consumed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| LiveExecutionAuthorityError::ProviderDispatchAlreadyConverted)?;
        let sideband = LiveSidebandAppendAuthority::__from_generated_authority(
            binding,
            self.append_id.clone(),
            self.next_cursor(),
        )
        .ok_or(LiveExecutionAuthorityError::AppendAuthorityMismatch)?;
        Ok((self, sideband))
    }
}

/// Generated disposition of one exact queued context-append attempt.
#[derive(Debug)]
pub enum LiveContextAppendAdmission {
    Authorized(LiveContextAppendAuthority),
    Deferred,
    AlreadyCovered,
}

/// Sealed custody for one SessionDocument-classified row admitted into the
/// generated per-session live-context outbox.
#[derive(Debug, Clone)]
pub struct LiveContextQueuedRow {
    binding: LiveDelegationRuntimeBinding,
    append_id: String,
    row: CommittedLiveContextRow,
    disposition: LiveContextRowDisposition,
}

impl LiveContextQueuedRow {
    #[cfg(feature = "live")]
    pub(crate) fn from_generated_effect(
        binding: &LiveDelegationRuntimeBinding,
        append_id: &str,
        row: CommittedLiveContextRow,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveContextRowQueued {
            session_id,
            channel_id,
            append_id: effect_append_id,
            canonical_cursor,
            disposition,
        } = effect
        else {
            return Ok(None);
        };
        let expected_disposition = match row.disposition() {
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::MirrorParentText => LiveContextRowDisposition::MirrorParentText,
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::AlreadyPresentInLiveChannel => LiveContextRowDisposition::AlreadyPresentInLiveChannel,
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::AssistantObservation => LiveContextRowDisposition::AssistantObservation,
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::ExcludedFromLiveContext => LiveContextRowDisposition::ExcludedFromLiveContext,
        };
        let materializable = row.payload_availability()
            == crate::meerkat_machine::dsl::LiveContextPayloadAvailability::Materializable;
        // Heard user speech replays as ReassertCausalTail, the assistant's own
        // speech as ReassertAssistantOutput, runtime work output as
        // ReplayRuntimeWork, text-chat rows as ReplayTextChat.
        let user_authored = row.author() == crate::meerkat_machine::dsl::LiveContextRowAuthor::User;
        let reasserted_speech = *disposition == LiveContextRowDisposition::ReassertCausalTail
            && materializable
            && user_authored;
        let reasserted_output =
            *disposition == LiveContextRowDisposition::ReassertAssistantOutput && materializable;
        let disposition_matches = match expected_disposition {
            LiveContextRowDisposition::AssistantObservation => {
                *disposition == LiveContextRowDisposition::ExcludedFromLiveContext
                    || reasserted_output
            }
            // A live transcript row is present whoever spoke it; heard user
            // speech replays as ReassertCausalTail, the assistant's own as
            // ReassertAssistantOutput.
            LiveContextRowDisposition::AlreadyPresentInLiveChannel => {
                *disposition == LiveContextRowDisposition::AlreadyPresentInLiveChannel
                    || reasserted_speech
                    || (reasserted_output && !user_authored)
            }
            // Runtime work output and text-chat rows are replayed quietly
            // instead of voiced.
            LiveContextRowDisposition::MirrorParentText => {
                *disposition == LiveContextRowDisposition::MirrorParentText
                    || (*disposition == LiveContextRowDisposition::ReplayRuntimeWork
                        && row.source()
                            == crate::meerkat_machine::dsl::LiveContextRowSource::RuntimeWork)
                    || (*disposition == LiveContextRowDisposition::ReplayTextChat
                        && row.source()
                            == crate::meerkat_machine::dsl::LiveContextRowSource::TextChat)
            }
            _ => disposition == &expected_disposition,
        };
        if session_id != &binding.session_id().to_string()
            || channel_id != binding.channel_id().as_str()
            || effect_append_id != append_id
            || *canonical_cursor != row.canonical_row_sequence()
            || !disposition_matches
            || row.session_id() != binding.session_id()
        {
            return Err(LiveExecutionAuthorityError::AppendAuthorityMismatch);
        }
        Ok(Some(Self {
            binding: binding.clone(),
            append_id: append_id.to_string(),
            row,
            disposition: *disposition,
        }))
    }

    #[must_use]
    pub fn binding(&self) -> &LiveDelegationRuntimeBinding {
        &self.binding
    }

    #[must_use]
    pub fn append_id(&self) -> &str {
        &self.append_id
    }

    #[must_use]
    pub fn row(&self) -> &CommittedLiveContextRow {
        &self.row
    }

    #[must_use]
    pub fn provider_context(&self) -> Option<&str> {
        match self.disposition {
            LiveContextRowDisposition::MirrorParentText => self.row.provider_context(),
            LiveContextRowDisposition::ReassertCausalTail
            | LiveContextRowDisposition::ReassertAssistantOutput
            | LiveContextRowDisposition::ReplayRuntimeWork
            | LiveContextRowDisposition::ReplayTextChat => self.row.causal_context(),
            LiveContextRowDisposition::AlreadyPresentInLiveChannel
            | LiveContextRowDisposition::AssistantObservation
            | LiveContextRowDisposition::ExcludedFromLiveContext => None,
        }
    }

    /// A quiet replay of speech this call already heard (the user's or the
    /// assistant's own).
    #[must_use]
    pub fn is_causal_reassertion(&self) -> bool {
        matches!(
            self.disposition,
            LiveContextRowDisposition::ReassertCausalTail
                | LiveContextRowDisposition::ReassertAssistantOutput
        )
    }

    /// A quiet replay of user speech this call heard live: the rows that can
    /// supersede a typed row held behind a late summary.
    #[must_use]
    pub fn is_heard_speech_replay(&self) -> bool {
        self.disposition == LiveContextRowDisposition::ReassertCausalTail
    }

    /// A quiet replay of runtime work output the model has never seen, such
    /// as the reply to a job result merged while the call was down.
    #[must_use]
    pub fn is_runtime_work_replay(&self) -> bool {
        self.disposition == LiveContextRowDisposition::ReplayRuntimeWork
    }

    /// A quiet replay of a text-chat row (a host-typed turn's input or
    /// reply), which the user typed and read in the chat (#1614).
    #[must_use]
    pub fn is_text_chat_replay(&self) -> bool {
        self.disposition == LiveContextRowDisposition::ReplayTextChat
    }
}

/// Generated acknowledgement that a no-send row advanced canonical coverage.
#[derive(Debug, Clone)]
pub struct LiveContextCanonicalCoverageReceipt {
    queued: LiveContextQueuedRow,
}

impl LiveContextCanonicalCoverageReceipt {
    pub(crate) fn from_generated_effect(
        queued: &LiveContextQueuedRow,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveContextCanonicalCoverageAdvanced {
            channel_id,
            append_id,
            previous_cursor,
            next_cursor,
            disposition,
        } = effect
        else {
            return Ok(None);
        };
        let expected_disposition = match queued.row.disposition() {
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::AlreadyPresentInLiveChannel => LiveContextRowDisposition::AlreadyPresentInLiveChannel,
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::ExcludedFromLiveContext => LiveContextRowDisposition::ExcludedFromLiveContext,
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::AssistantObservation => LiveContextRowDisposition::ExcludedFromLiveContext,
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::MirrorParentText => return Err(LiveExecutionAuthorityError::AppendAuthorityMismatch),
        };
        if channel_id != queued.binding.channel_id().as_str()
            || append_id != &queued.append_id
            || *next_cursor != queued.row.canonical_row_sequence()
            || previous_cursor.checked_add(1) != Some(*next_cursor)
            || disposition != &expected_disposition
        {
            return Err(LiveExecutionAuthorityError::AppendAuthorityMismatch);
        }
        Ok(Some(Self {
            queued: queued.clone(),
        }))
    }

    #[must_use]
    pub fn queued(&self) -> &LiveContextQueuedRow {
        &self.queued
    }
}

/// Generated no-retry recovery authority for one ambiguous provider append.
#[derive(Debug, Clone)]
pub struct LiveContextAmbiguityRecoveryAuthority {
    session_id: SessionId,
    closing_channel_id: LiveChannelId,
    replacement_channel_id: LiveChannelId,
    append_id: String,
    canonical_seed_cursor: u64,
    llm_identity: meerkat_core::SessionLlmIdentity,
    runtime_id: crate::identifiers::LogicalRuntimeId,
    fence_token: u64,
    generation: u64,
}

impl LiveContextAmbiguityRecoveryAuthority {
    pub(crate) fn from_generated_effect(
        append: &LiveContextAppendAuthority,
        replacement_channel_id: &LiveChannelId,
        expected_canonical_seed_cursor: u64,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveContextAmbiguityRecoveryAuthorized {
            session_id,
            closing_channel_id,
            replacement_channel_id: effect_replacement,
            append_id,
            canonical_seed_cursor,
            llm_identity,
            runtime_id,
            fence_token,
            generation,
        } = effect
        else {
            return Ok(None);
        };
        if session_id != &append.session_id.to_string()
            || closing_channel_id != append.channel_id.as_str()
            || effect_replacement != replacement_channel_id.as_str()
            || append_id != &append.append_id
            || *canonical_seed_cursor != expected_canonical_seed_cursor
            || *canonical_seed_cursor < append.next_cursor
        {
            return Err(LiveExecutionAuthorityError::AppendAuthorityMismatch);
        }
        let llm_identity = llm_identity
            .clone()
            .try_into()
            .map_err(|_| LiveExecutionAuthorityError::AppendAuthorityMismatch)?;
        Ok(Some(Self {
            session_id: append.session_id.clone(),
            closing_channel_id: append.channel_id.clone(),
            replacement_channel_id: replacement_channel_id.clone(),
            append_id: append.append_id.clone(),
            canonical_seed_cursor: *canonical_seed_cursor,
            llm_identity,
            runtime_id: crate::identifiers::LogicalRuntimeId::new(runtime_id.0.clone()),
            fence_token: fence_token.0,
            generation: generation.0,
        }))
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }
    #[must_use]
    pub fn closing_channel_id(&self) -> &LiveChannelId {
        &self.closing_channel_id
    }
    #[must_use]
    pub fn replacement_channel_id(&self) -> &LiveChannelId {
        &self.replacement_channel_id
    }
    #[must_use]
    pub fn append_id(&self) -> &str {
        &self.append_id
    }
    #[must_use]
    pub const fn canonical_seed_cursor(&self) -> u64 {
        self.canonical_seed_cursor
    }
    #[must_use]
    pub fn llm_identity(&self) -> &meerkat_core::SessionLlmIdentity {
        &self.llm_identity
    }
    #[must_use]
    pub fn runtime_id(&self) -> &crate::identifiers::LogicalRuntimeId {
        &self.runtime_id
    }
    #[must_use]
    pub const fn fence_token(&self) -> u64 {
        self.fence_token
    }
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }
}

/// Exact generated result of one provider delivery observation.
#[derive(Debug, Clone)]
pub enum LiveContextAppendResolution {
    Resolved(LiveContextAppendResolutionReceipt),
    AmbiguityRecovery(LiveContextAmbiguityRecoveryAuthority),
}

impl PartialEq for LiveContextAppendAuthority {
    fn eq(&self, other: &Self) -> bool {
        self.session_id == other.session_id
            && self.channel_id == other.channel_id
            && self.append_id == other.append_id
            && self.previous_cursor == other.previous_cursor
            && self.next_cursor == other.next_cursor
            && self.kind == other.kind
            && Arc::ptr_eq(
                &self.provider_dispatch_consumed,
                &other.provider_dispatch_consumed,
            )
    }
}

impl Eq for LiveContextAppendAuthority {}

impl std::fmt::Debug for LiveContextAppendAuthority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveContextAppendAuthority")
            .field("session_id", &"[REDACTED]")
            .field("channel_id", &"[REDACTED]")
            .field("append_id", &"[REDACTED]")
            .field("previous_cursor", &"[REDACTED]")
            .field("next_cursor", &"[REDACTED]")
            .finish()
    }
}

impl LiveContextAppendAuthority {
    pub(crate) fn from_queued_generated_effect(
        queued: &LiveContextQueuedRow,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let next_cursor = queued.row.canonical_row_sequence();
        let previous_cursor = next_cursor
            .checked_sub(1)
            .ok_or(LiveExecutionAuthorityError::AppendAuthorityMismatch)?;
        Self::from_generated_effect(
            queued.binding.session_id(),
            queued.binding.channel_id(),
            queued.append_id(),
            previous_cursor,
            next_cursor,
            effect,
        )
        .map(|authority| {
            authority.map(|mut authority| {
                // The generated edge reports a typed row (voiced, or a quiet
                // text-chat row) whose channel already heard newer user
                // speech; it travels quietly with its own superseded framing,
                // distinct from replayed heard speech and from current
                // text-chat context (S99: framed as current text chat, the
                // stale typed value outranked the later spoken correction).
                authority.kind = if authority.kind == LiveContextAppendKind::SupersededTypedRow {
                    debug_assert_eq!(
                        queued.row().disposition(),
                        meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::MirrorParentText,
                        "only a parent text row can be superseded"
                    );
                    LiveContextAppendKind::SupersededTypedRow
                } else if queued.is_text_chat_replay() {
                    LiveContextAppendKind::TextChatReplay
                } else if queued.is_runtime_work_replay() {
                    LiveContextAppendKind::RuntimeWorkReplay
                } else if queued.is_causal_reassertion() {
                    LiveContextAppendKind::CausalReassertion
                } else {
                    LiveContextAppendKind::Ordinary
                };
                authority
            })
        })
    }

    /// Authority for a heard-speech run or a text-chat pair spanning
    /// (previous, next] at the outbox head (generated edge
    /// AuthorizeLiveContextCausalTailBatch): the head row's append identity
    /// over the whole range, lowered as one quiet replay. Live-only, like its
    /// one caller (the outbox drain).
    #[cfg(feature = "live")]
    pub(crate) fn from_quiet_batch_effect(
        head: &LiveContextQueuedRow,
        previous_cursor: u64,
        next_cursor: u64,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        Self::from_generated_effect(
            head.binding.session_id(),
            head.binding.channel_id(),
            head.append_id(),
            previous_cursor,
            next_cursor,
            effect,
        )
        .map(|authority| {
            authority.map(|mut authority| {
                authority.kind = if head.is_text_chat_replay() {
                    LiveContextAppendKind::TextChatReplay
                } else {
                    LiveContextAppendKind::CausalReassertion
                };
                authority
            })
        })
    }

    pub(crate) fn from_generated_effect(
        session_id: &SessionId,
        channel_id: &LiveChannelId,
        append_id: &str,
        previous_cursor: u64,
        next_cursor: u64,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveContextAppendAuthorized {
            channel_id: effect_channel_id,
            append_id: effect_append_id,
            previous_cursor: effect_previous_cursor,
            next_cursor: effect_next_cursor,
            superseded_by_heard_speech,
        } = effect
        else {
            return Ok(None);
        };
        if effect_channel_id != channel_id.as_str()
            || effect_append_id != append_id
            || *effect_previous_cursor != previous_cursor
            || *effect_next_cursor != next_cursor
        {
            return Err(LiveExecutionAuthorityError::AppendAuthorityMismatch);
        }
        Ok(Some(Self {
            session_id: session_id.clone(),
            channel_id: channel_id.clone(),
            append_id: append_id.to_string(),
            previous_cursor,
            next_cursor,
            kind: if *superseded_by_heard_speech {
                LiveContextAppendKind::SupersededTypedRow
            } else {
                LiveContextAppendKind::Ordinary
            },
            provider_dispatch_consumed: Arc::new(AtomicBool::new(false)),
        }))
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn channel_id(&self) -> &LiveChannelId {
        &self.channel_id
    }

    #[must_use]
    pub fn append_id(&self) -> &str {
        &self.append_id
    }

    #[must_use]
    pub const fn previous_cursor(&self) -> u64 {
        self.previous_cursor
    }

    #[must_use]
    pub const fn next_cursor(&self) -> u64 {
        self.next_cursor
    }

    #[must_use]
    pub const fn kind(&self) -> LiveContextAppendKind {
        self.kind
    }

    /// Convert one generated append edge into the provider-neutral send
    /// carrier while retaining this same authority for typed post-send
    /// resolution. Clones share the one-use conversion fence.
    #[cfg(feature = "live")]
    pub fn into_sideband_append_authority(
        self,
        binding: ProviderWebrtcBinding,
    ) -> Result<(Self, LiveSidebandAppendAuthority), LiveExecutionAuthorityError> {
        if self.session_id != *binding.session_id() || self.channel_id != *binding.channel_id() {
            return Err(LiveExecutionAuthorityError::ProviderBindingMismatch);
        }
        self.provider_dispatch_consumed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| LiveExecutionAuthorityError::ProviderDispatchAlreadyConverted)?;
        let sideband = LiveSidebandAppendAuthority::__from_generated_authority(
            binding,
            self.append_id.clone(),
            self.next_cursor,
        )
        .ok_or(LiveExecutionAuthorityError::AppendAuthorityMismatch)?;
        Ok((self, sideband))
    }
}

/// Machine-sealed resolution of one pre-authorized context append.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveContextAppendResolutionReceipt {
    authority: LiveContextAppendAuthority,
    outcome: LiveAppendDeliveryOutcome,
    cursor: u64,
    retry_allowed: bool,
}

impl LiveContextAppendResolutionReceipt {
    pub(crate) fn from_generated_effect(
        authority: &LiveContextAppendAuthority,
        expected_outcome: LiveAppendDeliveryOutcome,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveContextAppendResolved {
            channel_id,
            append_id,
            cursor,
            observation,
            retry_allowed,
        } = effect
        else {
            return Ok(None);
        };
        let effect_outcome = match observation {
            LiveContextAppendObservation::Delivered => LiveAppendDeliveryOutcome::Acknowledged,
            LiveContextAppendObservation::Rejected => LiveAppendDeliveryOutcome::Rejected,
            LiveContextAppendObservation::Ambiguous => LiveAppendDeliveryOutcome::Ambiguous,
            LiveContextAppendObservation::InterruptedByClose => {
                LiveAppendDeliveryOutcome::InterruptedByClose
            }
        };
        let expected_cursor = if matches!(expected_outcome, LiveAppendDeliveryOutcome::Acknowledged)
        {
            authority.next_cursor
        } else {
            authority.previous_cursor
        };
        let expected_retry = matches!(expected_outcome, LiveAppendDeliveryOutcome::Rejected);
        if channel_id != authority.channel_id.as_str()
            || append_id != &authority.append_id
            || *cursor != expected_cursor
            || effect_outcome != expected_outcome
            || *retry_allowed != expected_retry
        {
            return Err(LiveExecutionAuthorityError::AppendAuthorityMismatch);
        }
        Ok(Some(Self {
            authority: authority.clone(),
            outcome: effect_outcome,
            cursor: *cursor,
            retry_allowed: *retry_allowed,
        }))
    }

    #[must_use]
    pub fn authority(&self) -> &LiveContextAppendAuthority {
        &self.authority
    }

    #[must_use]
    pub const fn outcome(&self) -> LiveAppendDeliveryOutcome {
        self.outcome
    }

    #[must_use]
    pub const fn cursor(&self) -> u64 {
        self.cursor
    }

    #[must_use]
    pub const fn retry_allowed(&self) -> bool {
        self.retry_allowed
    }
}

/// Pre-send authority to place one confirmed executor result in the live
/// conversation. This is distinct from consequential tool-effect authority.
#[derive(Clone)]
pub struct LiveDelegationResultReleaseAuthority {
    session_id: SessionId,
    operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
    disposition: LiveResultDisposition,
}

impl PartialEq for LiveDelegationResultReleaseAuthority {
    fn eq(&self, other: &Self) -> bool {
        self.session_id == other.session_id
            && self.operation == other.operation
            && self.disposition == other.disposition
    }
}

impl Eq for LiveDelegationResultReleaseAuthority {}

impl std::fmt::Debug for LiveDelegationResultReleaseAuthority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveDelegationResultReleaseAuthority")
            .field("session_id", &self.session_id)
            .field("operation_id", self.operation.operation_id())
            .field(
                "channel_id",
                self.operation.domain_correlation().channel_id(),
            )
            .field(
                "interaction_id",
                &self.operation.domain_correlation().interaction_id(),
            )
            .field("provider_correlation", &"[REDACTED]")
            .field("disposition", &self.disposition)
            .finish()
    }
}

impl LiveDelegationResultReleaseAuthority {
    pub(crate) fn from_recovered_generated_state(
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        disposition: LiveResultDisposition,
    ) -> Self {
        Self {
            session_id: session_id.clone(),
            operation: operation.clone(),
            disposition,
        }
    }

    pub(crate) fn from_generated_effect(
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        reconciliation: &LiveHandoffReconciliationReceipt,
        expected_disposition: LiveResultDisposition,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveDelegationResultReleaseAuthorized {
            channel_id,
            interaction_id,
            operation_id,
            provider_turn_correlation,
            disposition,
        } = effect
        else {
            return Ok(None);
        };
        if reconciliation.disposition() != LiveHandoffReconciliation::Confirmed {
            return Err(LiveExecutionAuthorityError::FinalUserInputNotConfirmed);
        }
        let correlation = operation.domain_correlation();
        let effect_disposition = match disposition {
            LiveDelegationResultDisposition::OpenTurn => LiveResultDisposition::OpenTurn,
            LiveDelegationResultDisposition::DeferredContext => {
                LiveResultDisposition::DeferredContext
            }
        };
        if reconciliation.admission.session_id != *session_id
            || reconciliation.admission.operation != *operation
            || channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(operation.operation_id())
            || provider_turn_correlation != correlation.provider().user_turn_id()
            || effect_disposition != expected_disposition
        {
            return Err(LiveExecutionAuthorityError::CorrelationMismatch);
        }
        Ok(Some(Self {
            session_id: session_id.clone(),
            operation: operation.clone(),
            disposition: effect_disposition,
        }))
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn operation(&self) -> &ExactOperationIdentity<LiveUserTurnCorrelation> {
        &self.operation
    }

    #[must_use]
    pub const fn disposition(&self) -> LiveResultDisposition {
        self.disposition
    }

    #[must_use]
    pub fn authorizes(
        &self,
        session_id: &SessionId,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
    ) -> bool {
        self.session_id == *session_id && self.operation == *operation
    }
}

pub(crate) fn live_delegation_result_digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// Machine-sealed authority for one provider-context delivery of an exact
/// released delegation result. It carries no canonical session cursor and is
/// not interchangeable with ordinary context append authority.
#[derive(Clone)]
pub struct LiveDelegationResultDeliveryAuthority {
    release: LiveDelegationResultReleaseAuthority,
    result_digest: String,
    #[cfg(feature = "live")]
    provider_dispatch_consumed: Arc<AtomicBool>,
}

impl std::fmt::Debug for LiveDelegationResultDeliveryAuthority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveDelegationResultDeliveryAuthority")
            .field("release", &self.release)
            .field("result_digest", &"[REDACTED]")
            .finish()
    }
}

impl LiveDelegationResultDeliveryAuthority {
    pub(crate) fn from_recovered_generated_state(
        release: &LiveDelegationResultReleaseAuthority,
        result_digest: String,
    ) -> Self {
        Self {
            release: release.clone(),
            result_digest,
            #[cfg(feature = "live")]
            provider_dispatch_consumed: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) fn from_generated_effect(
        release: &LiveDelegationResultReleaseAuthority,
        expected_result_digest: &str,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveDelegationResultDeliveryAuthorized {
            channel_id,
            interaction_id,
            operation_id,
            provider_turn_correlation,
            result_digest,
            disposition,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = release.operation.domain_correlation();
        let effect_disposition = match disposition {
            LiveDelegationResultDisposition::OpenTurn => LiveResultDisposition::OpenTurn,
            LiveDelegationResultDisposition::DeferredContext => {
                LiveResultDisposition::DeferredContext
            }
        };
        if channel_id != correlation.channel_id().as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(release.operation.operation_id())
            || provider_turn_correlation != correlation.provider().user_turn_id()
            || result_digest != expected_result_digest
            || effect_disposition != release.disposition
        {
            return Err(LiveExecutionAuthorityError::ResultDeliveryAuthorityMismatch);
        }
        Ok(Some(Self {
            release: release.clone(),
            result_digest: result_digest.clone(),
            #[cfg(feature = "live")]
            provider_dispatch_consumed: Arc::new(AtomicBool::new(false)),
        }))
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        self.release.session_id()
    }

    #[must_use]
    pub fn operation(&self) -> &ExactOperationIdentity<LiveUserTurnCorrelation> {
        self.release.operation()
    }

    #[must_use]
    pub const fn disposition(&self) -> LiveResultDisposition {
        self.release.disposition()
    }

    #[must_use]
    pub fn authorizes_text(&self, text: &str) -> bool {
        self.result_digest == live_delegation_result_digest(text)
    }

    pub(crate) fn result_digest(&self) -> &str {
        &self.result_digest
    }

    #[cfg(feature = "live")]
    pub fn into_sideband_release_authority(
        self,
        binding: ProviderWebrtcBinding,
        delegation: &LiveSidebandDelegationRef,
        text: &str,
    ) -> Result<(Self, LiveSidebandReleaseAuthority), LiveExecutionAuthorityError> {
        let correlation = self.operation().domain_correlation();
        if self.session_id() != binding.session_id()
            || correlation.channel_id() != binding.channel_id()
        {
            return Err(LiveExecutionAuthorityError::ProviderBindingMismatch);
        }
        if !delegation.__matches_adapter_key(correlation.provider().delegation_item_id()) {
            return Err(LiveExecutionAuthorityError::ProviderDelegationMismatch);
        }
        if !self.authorizes_text(text) {
            return Err(LiveExecutionAuthorityError::ResultDeliveryDigestMismatch);
        }
        self.provider_dispatch_consumed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| LiveExecutionAuthorityError::ProviderDispatchAlreadyConverted)?;
        let sideband = LiveSidebandReleaseAuthority::__from_generated_result_authority(
            binding,
            self.operation().operation_id().to_string(),
            self.disposition(),
            self.result_digest.clone(),
        )
        .ok_or(LiveExecutionAuthorityError::ResultDeliveryAuthorityMismatch)?;
        Ok((self, sideband))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveDelegationResultDeliveryObservation {
    Delivered,
    Rejected,
    Ambiguous,
    /// Close interrupted completion; partial provider consumption is unknown.
    InterruptedByClose,
}

/// Generated disposition of any assistant speech that could follow a
/// delegation-result delivery. Delivery truth is independent: a result can
/// be delivered while speech for its older interaction is suppressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveDelegationResultSpeechDisposition {
    Eligible,
    SuppressedByNewerUserTurn,
    NotDelivered,
    /// Close interruption establishes no claim about partial result readout.
    Unmeasured,
}

#[derive(Debug, Clone)]
pub struct LiveDelegationResultDeliveryReceipt {
    authority: LiveDelegationResultDeliveryAuthority,
    observation: LiveDelegationResultDeliveryObservation,
    speech_disposition: LiveDelegationResultSpeechDisposition,
    retry_allowed: bool,
    recovery_required: bool,
}

/// Generated non-replay recovery authority for one ambiguous delegation
/// result delivery. It is keyed by exact operation and result digest, and is
/// deliberately distinct from canonical context append recovery.
#[derive(Debug, Clone)]
pub struct LiveDelegationResultAmbiguityRecoveryAuthority {
    delivery: LiveDelegationResultDeliveryAuthority,
    closing_channel_id: LiveChannelId,
    replacement_channel_id: LiveChannelId,
    canonical_seed_cursor: u64,
    llm_identity: meerkat_core::SessionLlmIdentity,
    runtime_id: crate::identifiers::LogicalRuntimeId,
    fence_token: u64,
    generation: u64,
}

impl LiveDelegationResultAmbiguityRecoveryAuthority {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_recovered_generated_state(
        delivery: &LiveDelegationResultDeliveryAuthority,
        closing_channel_id: LiveChannelId,
        replacement_channel_id: LiveChannelId,
        canonical_seed_cursor: u64,
        llm_identity: meerkat_core::SessionLlmIdentity,
        runtime_id: crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
    ) -> Self {
        Self {
            delivery: delivery.clone(),
            closing_channel_id,
            replacement_channel_id,
            canonical_seed_cursor,
            llm_identity,
            runtime_id,
            fence_token,
            generation,
        }
    }

    pub(crate) fn from_generated_effect(
        delivery: &LiveDelegationResultDeliveryAuthority,
        replacement_channel_id: &LiveChannelId,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveDelegationResultAmbiguityRecoveryAuthorized {
            session_id,
            closing_channel_id,
            replacement_channel_id: effect_replacement,
            interaction_id,
            operation_id,
            provider_turn_correlation,
            result_digest,
            disposition,
            canonical_seed_cursor,
            llm_identity,
            runtime_id,
            fence_token,
            generation,
        } = effect
        else {
            return Ok(None);
        };
        let correlation = delivery.operation().domain_correlation();
        let effect_disposition = match disposition {
            LiveDelegationResultDisposition::OpenTurn => LiveResultDisposition::OpenTurn,
            LiveDelegationResultDisposition::DeferredContext => {
                LiveResultDisposition::DeferredContext
            }
        };
        if session_id != &delivery.session_id().to_string()
            || closing_channel_id != correlation.channel_id().as_str()
            || effect_replacement != replacement_channel_id.as_str()
            || interaction_id != &correlation.interaction_id().to_string()
            || operation_id != &DslOperationId::from_domain(delivery.operation().operation_id())
            || provider_turn_correlation != correlation.provider().user_turn_id()
            || result_digest != delivery.result_digest()
            || effect_disposition != delivery.disposition()
        {
            return Err(LiveExecutionAuthorityError::ResultDeliveryAuthorityMismatch);
        }
        let llm_identity = llm_identity
            .clone()
            .try_into()
            .map_err(|_| LiveExecutionAuthorityError::ResultDeliveryAuthorityMismatch)?;
        Ok(Some(Self {
            delivery: delivery.clone(),
            closing_channel_id: correlation.channel_id().clone(),
            replacement_channel_id: replacement_channel_id.clone(),
            canonical_seed_cursor: *canonical_seed_cursor,
            llm_identity,
            runtime_id: crate::identifiers::LogicalRuntimeId::new(runtime_id.0.clone()),
            fence_token: fence_token.0,
            generation: generation.0,
        }))
    }

    #[must_use]
    pub fn delivery(&self) -> &LiveDelegationResultDeliveryAuthority {
        &self.delivery
    }
    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        self.delivery.session_id()
    }
    #[must_use]
    pub fn closing_channel_id(&self) -> &LiveChannelId {
        &self.closing_channel_id
    }
    #[must_use]
    pub fn replacement_channel_id(&self) -> &LiveChannelId {
        &self.replacement_channel_id
    }
    #[must_use]
    pub const fn canonical_seed_cursor(&self) -> u64 {
        self.canonical_seed_cursor
    }
    #[must_use]
    pub fn llm_identity(&self) -> &meerkat_core::SessionLlmIdentity {
        &self.llm_identity
    }
    #[must_use]
    pub fn runtime_id(&self) -> &crate::identifiers::LogicalRuntimeId {
        &self.runtime_id
    }
    #[must_use]
    pub const fn fence_token(&self) -> u64 {
        self.fence_token
    }
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }
}

#[derive(Debug, Clone)]
pub enum LiveDelegationResultDeliveryResolution {
    Resolved(LiveDelegationResultDeliveryReceipt),
    AmbiguityRecovery(LiveDelegationResultAmbiguityRecoveryAuthority),
}

impl LiveDelegationResultDeliveryReceipt {
    pub(crate) fn from_recovered_generated_state(
        authority: &LiveDelegationResultDeliveryAuthority,
        observation: LiveDelegationResultDeliveryObservation,
        speech_disposition: LiveDelegationResultSpeechDisposition,
    ) -> Self {
        Self {
            authority: authority.clone(),
            observation,
            speech_disposition,
            retry_allowed: false,
            recovery_required: matches!(
                observation,
                LiveDelegationResultDeliveryObservation::Ambiguous
            ),
        }
    }

    pub(crate) fn from_generated_effect(
        authority: &LiveDelegationResultDeliveryAuthority,
        expected_observation: LiveDelegationResultDeliveryObservation,
        effect: &MeerkatMachineEffect,
    ) -> Result<Option<Self>, LiveExecutionAuthorityError> {
        let MeerkatMachineEffect::LiveDelegationResultDeliveryResolved {
            channel_id,
            operation_id,
            result_digest,
            disposition,
            observation,
            speech_disposition,
            retry_allowed,
            recovery_required,
        } = effect
        else {
            return Ok(None);
        };
        let effect_disposition = match disposition {
            LiveDelegationResultDisposition::OpenTurn => LiveResultDisposition::OpenTurn,
            LiveDelegationResultDisposition::DeferredContext => {
                LiveResultDisposition::DeferredContext
            }
        };
        let effect_observation = match observation {
            DslLiveDelegationResultDeliveryObservation::Delivered => {
                LiveDelegationResultDeliveryObservation::Delivered
            }
            DslLiveDelegationResultDeliveryObservation::Rejected => {
                LiveDelegationResultDeliveryObservation::Rejected
            }
            DslLiveDelegationResultDeliveryObservation::Ambiguous => {
                LiveDelegationResultDeliveryObservation::Ambiguous
            }
            DslLiveDelegationResultDeliveryObservation::InterruptedByClose => {
                LiveDelegationResultDeliveryObservation::InterruptedByClose
            }
        };
        let effect_speech_disposition = match speech_disposition {
            crate::meerkat_machine::dsl::LiveDelegationResultSpeechDisposition::Eligible => {
                LiveDelegationResultSpeechDisposition::Eligible
            }
            crate::meerkat_machine::dsl::LiveDelegationResultSpeechDisposition::SuppressedByNewerUserTurn => {
                LiveDelegationResultSpeechDisposition::SuppressedByNewerUserTurn
            }
            crate::meerkat_machine::dsl::LiveDelegationResultSpeechDisposition::NotDelivered => {
                LiveDelegationResultSpeechDisposition::NotDelivered
            }
            crate::meerkat_machine::dsl::LiveDelegationResultSpeechDisposition::Unmeasured => {
                LiveDelegationResultSpeechDisposition::Unmeasured
            }
        };
        let speech_matches = match effect_observation {
            LiveDelegationResultDeliveryObservation::Delivered => matches!(
                effect_speech_disposition,
                LiveDelegationResultSpeechDisposition::Eligible
                    | LiveDelegationResultSpeechDisposition::SuppressedByNewerUserTurn
            ),
            LiveDelegationResultDeliveryObservation::InterruptedByClose => {
                effect_speech_disposition == LiveDelegationResultSpeechDisposition::Unmeasured
            }
            LiveDelegationResultDeliveryObservation::Rejected
            | LiveDelegationResultDeliveryObservation::Ambiguous => {
                effect_speech_disposition == LiveDelegationResultSpeechDisposition::NotDelivered
            }
        };
        let correlation = authority.operation().domain_correlation();
        if channel_id != correlation.channel_id().as_str()
            || operation_id != &DslOperationId::from_domain(authority.operation().operation_id())
            || result_digest != &authority.result_digest
            || effect_disposition != authority.disposition()
            || effect_observation != expected_observation
            || !speech_matches
            || *retry_allowed
            || *recovery_required
                != matches!(
                    effect_observation,
                    LiveDelegationResultDeliveryObservation::Ambiguous
                )
        {
            return Err(LiveExecutionAuthorityError::ResultDeliveryAuthorityMismatch);
        }
        Ok(Some(Self {
            authority: authority.clone(),
            observation: effect_observation,
            speech_disposition: effect_speech_disposition,
            retry_allowed: *retry_allowed,
            recovery_required: *recovery_required,
        }))
    }

    #[must_use]
    pub fn authority(&self) -> &LiveDelegationResultDeliveryAuthority {
        &self.authority
    }

    #[must_use]
    pub const fn observation(&self) -> LiveDelegationResultDeliveryObservation {
        self.observation
    }

    #[must_use]
    pub const fn speech_disposition(&self) -> LiveDelegationResultSpeechDisposition {
        self.speech_disposition
    }

    #[must_use]
    pub const fn retry_allowed(&self) -> bool {
        self.retry_allowed
    }

    #[must_use]
    pub const fn recovery_required(&self) -> bool {
        self.recovery_required
    }
}

#[cfg(test)]
mod tests {

    /// A post-close merge reply is framed as its voice request's result: the
    /// user's own words, the typed fact that they have not heard it, and the
    /// read-back clause every live result carries, ahead of the row.
    #[test]
    fn a_post_close_result_is_framed_as_its_voice_request() {
        let framed = super::post_close_result_context(
            "Start a job for me. Read it back to me.",
            r#"{"role":"assistant","text":"O coffee"}"#,
        );
        assert!(
            framed.starts_with(
                "Finished voice request: \"Start a job for me. Read it back to me.\"."
            )
        );
        assert!(framed.contains("the user has not heard this result"));
        assert!(
            framed.contains("If the user asked to have it read back, read it back word for word.")
        );
        assert!(framed.ends_with("\n{\"role\":\"assistant\",\"text\":\"O coffee\"}"));
        assert!(!framed.to_lowercase().contains("delegat"));
    }
    /// A superseded typed row is never composed without its correction: the
    /// empty set is typed as `None` so the drain fails closed.
    #[test]
    fn superseded_typed_row_context_requires_superseding_speech() {
        use super::SupersededTypedRowRole::{Reply, UserInput};
        assert_eq!(
            super::superseded_typed_row_context("typed", UserInput, std::iter::empty()),
            None
        );
        let composed = super::superseded_typed_row_context(
            "typed",
            UserInput,
            ["first spoken", "second spoken"],
        )
        .expect("superseding speech present");
        let typed_at = composed.find("typed").expect("typed row");
        let heading_at = composed
            .find(super::LIVE_SUPERSEDING_SPEECH_HEADING)
            .expect("heading");
        let first_at = composed.find("first spoken").expect("first");
        let second_at = composed.find("second spoken").expect("second");
        let still_current_at = composed
            .find(super::LIVE_SUPERSEDED_TYPED_STILL_CURRENT)
            .expect("the unchanged typed content is reasserted");
        assert!(typed_at < heading_at && heading_at < first_at && first_at < second_at);
        assert!(
            second_at < still_current_at,
            "the reassertion comes after the correction"
        );
        assert!(
            composed.ends_with(super::LIVE_SUPERSEDED_TYPED_REQUEST_STILL_OPEN),
            "a typed user input may still be an open request"
        );
    }

    /// #1629: a typed turn's reply is never a request, so its superseded
    /// append ends on the reassertion and invites no response.
    #[test]
    fn a_superseded_typed_reply_invites_no_response() {
        let composed = super::superseded_typed_row_context(
            "Acknowledged: Violet and Marigold.",
            super::SupersededTypedRowRole::Reply,
            ["Correction: the code word is Cobalt."],
        )
        .expect("superseding speech present");
        assert!(composed.ends_with(super::LIVE_SUPERSEDED_TYPED_STILL_CURRENT));
        // #1800: the typed content outranks the earlier summary's values.
        assert!(
            composed.ends_with("and replaces what any conversation history summary says about it.")
        );
        assert!(!composed.contains(super::LIVE_SUPERSEDED_TYPED_REQUEST_STILL_OPEN));
        assert!(!composed.contains("needs a response"));
    }

    use super::*;
    use meerkat_core::ops::OperationId;
    use meerkat_core::{
        InteractionId, LiveChannelId, LiveHandoffInputProvenance, OpaqueProviderCorrelation,
    };

    fn session(seed: u128) -> SessionId {
        SessionId::from_uuid(uuid::Uuid::from_u128(seed))
    }

    fn exact_operation(
        channel: &str,
        provider_turn: &str,
        operation_seed: u128,
    ) -> ExactOperationIdentity<LiveUserTurnCorrelation> {
        let correlation = LiveUserTurnCorrelation::new(
            LiveChannelId::new(channel),
            InteractionId(uuid::Uuid::from_u128(7)),
            OpaqueProviderCorrelation::new("delegation-secret", provider_turn)
                .expect("provider correlation"),
        )
        .expect("turn correlation");
        ExactOperationIdentity::for_domain(
            OperationId(uuid::Uuid::from_u128(operation_seed)),
            correlation,
        )
    }

    fn reconciliation_effect(
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        reconciliation: LiveDelegationReconciliation,
    ) -> MeerkatMachineEffect {
        MeerkatMachineEffect::LiveDelegationTranscriptReconciled {
            channel_id: operation.domain_correlation().channel_id().to_string(),
            interaction_id: operation.domain_correlation().interaction_id().to_string(),
            operation_id: DslOperationId::from_domain(operation.operation_id()),
            reconciliation,
            cancellation_required: reconciliation != LiveDelegationReconciliation::Confirmed,
        }
    }

    fn consequential_effect(
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
    ) -> MeerkatMachineEffect {
        MeerkatMachineEffect::LiveConsequentialEffectAuthorized {
            channel_id: operation.domain_correlation().channel_id().to_string(),
            interaction_id: operation.domain_correlation().interaction_id().to_string(),
            operation_id: DslOperationId::from_domain(operation.operation_id()),
            authority_id: "machine-authority-1".to_string(),
        }
    }

    fn context_authorized_effect(
        channel_id: &str,
        append_id: &str,
        previous_cursor: u64,
        next_cursor: u64,
    ) -> MeerkatMachineEffect {
        MeerkatMachineEffect::LiveContextAppendAuthorized {
            channel_id: channel_id.to_string(),
            append_id: append_id.to_string(),
            previous_cursor,
            next_cursor,
            superseded_by_heard_speech: false,
        }
    }

    fn context_resolved_effect(
        channel_id: &str,
        append_id: &str,
        cursor: u64,
        observation: LiveContextAppendObservation,
        retry_allowed: bool,
    ) -> MeerkatMachineEffect {
        MeerkatMachineEffect::LiveContextAppendResolved {
            channel_id: channel_id.to_string(),
            append_id: append_id.to_string(),
            cursor,
            observation,
            retry_allowed,
        }
    }

    fn result_release_effect(
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        disposition: LiveDelegationResultDisposition,
    ) -> MeerkatMachineEffect {
        let correlation = operation.domain_correlation();
        MeerkatMachineEffect::LiveDelegationResultReleaseAuthorized {
            channel_id: correlation.channel_id().to_string(),
            interaction_id: correlation.interaction_id().to_string(),
            operation_id: DslOperationId::from_domain(operation.operation_id()),
            provider_turn_correlation: correlation.provider().user_turn_id().to_string(),
            disposition,
        }
    }

    fn result_delivery_authorized_effect(
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        result_digest: &str,
        disposition: LiveDelegationResultDisposition,
    ) -> MeerkatMachineEffect {
        let correlation = operation.domain_correlation();
        MeerkatMachineEffect::LiveDelegationResultDeliveryAuthorized {
            channel_id: correlation.channel_id().to_string(),
            interaction_id: correlation.interaction_id().to_string(),
            operation_id: DslOperationId::from_domain(operation.operation_id()),
            provider_turn_correlation: correlation.provider().user_turn_id().to_string(),
            result_digest: result_digest.to_string(),
            disposition,
        }
    }

    fn provisional(
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
    ) -> ProvisionalLiveHandoff {
        ProvisionalLiveHandoff::new(
            operation.domain_correlation().clone(),
            "executor-input-secret",
            LiveHandoffInputProvenance::NormalizedHandoff,
        )
        .expect("provisional")
    }

    #[test]
    fn generated_reconciliation_and_consequential_effect_mint_exact_witness() {
        let session_id = session(1);
        let operation = exact_operation("channel-a", "provider-turn-secret", 11);
        let receipt = LiveHandoffReconciliationReceipt::from_generated_effect(
            &session_id,
            &operation,
            &provisional(&operation),
            LiveHandoffReconciliation::Confirmed,
            &reconciliation_effect(&operation, LiveDelegationReconciliation::Confirmed),
        )
        .expect("reconciliation")
        .expect("generated effect");
        let witness = FinalUserInputOperationWitness::from_generated_effect(
            &session_id,
            &operation,
            &receipt,
            &consequential_effect(&operation),
        )
        .expect("consequential authority")
        .expect("generated effect");

        assert!(witness.authorizes(&session_id, &operation));
        assert!(!witness.authorizes(
            &session_id,
            &exact_operation("channel-a", "provider-turn-secret", 12,)
        ));
        assert!(!witness.authorizes(&session(2), &operation));
    }

    #[test]
    fn live_tool_execution_release_drops_watch_read_before_publication() {
        let session_id = session(1);
        let operation = exact_operation("channel-a", "provider-turn-secret", 11);
        let receipt = LiveHandoffReconciliationReceipt::from_generated_effect(
            &session_id,
            &operation,
            &provisional(&operation),
            LiveHandoffReconciliation::Confirmed,
            &reconciliation_effect(&operation, LiveDelegationReconciliation::Confirmed),
        )
        .expect("reconciliation")
        .expect("generated effect");
        let witness = FinalUserInputOperationWitness::from_generated_effect(
            &session_id,
            &operation,
            &receipt,
            &consequential_effect(&operation),
        )
        .expect("consequential authority")
        .expect("generated effect");
        let gate = LiveToolExecutionAdmissionGate::new(operation);
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = result_tx.send(gate.release(&witness));
        });

        assert_eq!(
            result_rx.recv_timeout(std::time::Duration::from_secs(1)),
            Ok(Ok(())),
            "tool gate release must not hold a watch read lock across publication"
        );
    }

    #[test]
    fn context_append_authority_is_pre_send_exact_and_resolution_is_sealed() {
        let session_id = session(1);
        let channel_id = LiveChannelId::new("channel-a");
        let authority = LiveContextAppendAuthority::from_generated_effect(
            &session_id,
            &channel_id,
            "append-1",
            3,
            4,
            &context_authorized_effect("channel-a", "append-1", 3, 4),
        )
        .expect("authority effect is valid")
        .expect("matching authority effect");
        assert_eq!(authority.previous_cursor(), 3);
        assert_eq!(authority.next_cursor(), 4);

        let receipt = LiveContextAppendResolutionReceipt::from_generated_effect(
            &authority,
            LiveAppendDeliveryOutcome::Ambiguous,
            &context_resolved_effect(
                "channel-a",
                "append-1",
                3,
                LiveContextAppendObservation::Ambiguous,
                false,
            ),
        )
        .expect("resolution effect is valid")
        .expect("matching resolution effect");
        assert_eq!(receipt.outcome(), LiveAppendDeliveryOutcome::Ambiguous);
        assert_eq!(receipt.cursor(), 3);
        assert!(!receipt.retry_allowed());

        assert_eq!(
            LiveContextAppendAuthority::from_generated_effect(
                &session_id,
                &channel_id,
                "append-1",
                3,
                4,
                &context_authorized_effect("channel-a", "other-append", 3, 4),
            ),
            Err(LiveExecutionAuthorityError::AppendAuthorityMismatch)
        );
    }

    #[cfg(feature = "live")]
    #[test]
    fn bootstrap_append_is_digest_bound_one_use_and_cancelled_before_conversion() {
        let lease = LiveContextPreparationLease {
            session_id: session(1),
            channel_id: LiveChannelId::new("bootstrap-channel"),
            lease_id: "one-job".into(),
            reserved_cursor: 7,
            binding: LiveDelegationRuntimeBinding::new(
                session(1),
                LiveChannelId::new("bootstrap-channel"),
                crate::identifiers::LogicalRuntimeId::new("test-runtime"),
                9,
                7,
            ),
            cancellation: Default::default(),
        };
        let digest = format!("{:x}", Sha256::digest(b"exact captured summary"));
        let effect = MeerkatMachineEffect::LiveContextBootstrapAppendAuthorized {
            session_id: lease.session_id.to_string(),
            channel_id: lease.channel_id.to_string(),
            lease_id: lease.lease_id.clone(),
            append_id: "one-append".into(),
            content_digest: digest.clone(),
            reserved_cursor: 7,
        };
        let authority = LiveContextBootstrapAppendAuthority::from_generated_effect(
            &lease,
            "one-append",
            &digest,
            &effect,
        )
        .expect("exact effect")
        .expect("sealed authority");
        let binding = ProviderWebrtcBinding::new(
            lease.channel_id.clone(),
            lease.session_id.clone(),
            meerkat_live::LiveRuntimeBindingGeneration::new(7),
            meerkat_live::LiveRuntimeBindingFence::new(9),
        );
        assert!(matches!(
            authority
                .clone()
                .into_sideband_append_authority(binding.clone(), "changed summary"),
            Err(LiveExecutionAuthorityError::AppendAuthorityMismatch)
        ));
        authority
            .clone()
            .into_sideband_append_authority(binding.clone(), "exact captured summary")
            .expect("first exact send");
        assert!(matches!(
            authority.into_sideband_append_authority(binding.clone(), "exact captured summary"),
            Err(LiveExecutionAuthorityError::ProviderDispatchAlreadyConverted)
        ));
        let cancelled = LiveContextBootstrapAppendAuthority::from_generated_effect(
            &lease,
            "one-append",
            &digest,
            &effect,
        )
        .expect("test effect")
        .expect("test authority");
        lease.cancellation.cancel();
        assert!(matches!(
            cancelled.into_sideband_append_authority(binding, "exact captured summary"),
            Err(LiveExecutionAuthorityError::ProviderBindingMismatch)
        ));
    }

    /// A Failed narration is a delegation's last word: its sideband
    /// authority, and so the provider command it authorizes, says the
    /// delegation ended without a result, which stops the provider session
    /// naming it as still running. Every other narration kind leaves it
    /// running.
    #[cfg(feature = "live")]
    #[test]
    fn only_a_failed_narration_ends_its_delegation_at_the_provider() {
        use meerkat_live::{LiveSidebandCommand, LiveSidebandProviderCommand};
        for kind in [
            LiveDelegationNarrationKind::Queued,
            LiveDelegationNarrationKind::Claimed,
            LiveDelegationNarrationKind::Blocked,
            LiveDelegationNarrationKind::Completed,
            LiveDelegationNarrationKind::SourceBusy,
            LiveDelegationNarrationKind::Failed,
        ] {
            let session_id = session(1);
            let operation = exact_operation("channel-a", "provider-turn-secret", 11);
            let correlation = operation.domain_correlation();
            let effect = MeerkatMachineEffect::LiveDelegationNarrationAuthorized {
                channel_id: correlation.channel_id().to_string(),
                interaction_id: correlation.interaction_id().to_string(),
                operation_id: DslOperationId::from_domain(operation.operation_id()),
                provider_turn_correlation: correlation.provider().user_turn_id().to_owned(),
                kind,
            };
            let authority = LiveDelegationNarrationAuthority::from_generated_effect(
                &session_id,
                &operation,
                kind,
                &effect,
            )
            .expect("narration effect")
            .expect("matching narration effect");
            let binding = ProviderWebrtcBinding::new(
                correlation.channel_id().clone(),
                session_id,
                meerkat_live::LiveRuntimeBindingGeneration::new(7),
                meerkat_live::LiveRuntimeBindingFence::new(9),
            );
            let delegation = LiveSidebandDelegationRef::__from_provider_observation(
                "delegation-secret".to_string(),
                "private-provider-delegation-id".to_string(),
            )
            .expect("delegation");
            let sideband = authority
                .into_sideband_narration_authority(binding, &delegation)
                .expect("narration conversion");
            let command =
                LiveSidebandCommand::narrate_delegation(sideband, delegation, "narration")
                    .expect("narration command");
            let LiveSidebandProviderCommand::NarrateDelegationContext {
                ends_delegation, ..
            } = command.__into_provider_command()
            else {
                panic!("a narration lowers to a narration command");
            };
            assert_eq!(
                ends_delegation,
                kind == LiveDelegationNarrationKind::Failed,
                "{kind:?}"
            );
        }
    }

    /// A `FinishedPending` authority is not spoken narration (#1820): it
    /// converts only into the finished-notice authority, whose command
    /// lowers to the provider's finished notice for that delegation, and a
    /// spoken kind never converts into one. A refused conversion spends
    /// nothing.
    #[cfg(feature = "live")]
    #[test]
    fn only_a_finished_pending_authority_converts_into_a_finished_notice() {
        use meerkat_live::{LiveSidebandCommand, LiveSidebandProviderCommand};
        for kind in [
            LiveDelegationNarrationKind::Queued,
            LiveDelegationNarrationKind::Claimed,
            LiveDelegationNarrationKind::Blocked,
            LiveDelegationNarrationKind::Completed,
            LiveDelegationNarrationKind::SourceBusy,
            LiveDelegationNarrationKind::Failed,
            LiveDelegationNarrationKind::FinishedPending,
        ] {
            let session_id = session(1);
            let operation = exact_operation("channel-a", "provider-turn-secret", 11);
            let correlation = operation.domain_correlation();
            let effect = MeerkatMachineEffect::LiveDelegationNarrationAuthorized {
                channel_id: correlation.channel_id().to_string(),
                interaction_id: correlation.interaction_id().to_string(),
                operation_id: DslOperationId::from_domain(operation.operation_id()),
                provider_turn_correlation: correlation.provider().user_turn_id().to_owned(),
                kind,
            };
            let authority = LiveDelegationNarrationAuthority::from_generated_effect(
                &session_id,
                &operation,
                kind,
                &effect,
            )
            .expect("narration effect")
            .expect("matching narration effect");
            let binding = ProviderWebrtcBinding::new(
                correlation.channel_id().clone(),
                session_id,
                meerkat_live::LiveRuntimeBindingGeneration::new(7),
                meerkat_live::LiveRuntimeBindingFence::new(9),
            );
            let delegation = LiveSidebandDelegationRef::__from_provider_observation(
                "delegation-secret".to_string(),
                "private-provider-delegation-id".to_string(),
            )
            .expect("delegation");
            if kind == LiveDelegationNarrationKind::FinishedPending {
                assert!(matches!(
                    authority.into_sideband_narration_authority(binding.clone(), &delegation),
                    Err(LiveExecutionAuthorityError::CorrelationMismatch)
                ));
                let sideband = authority
                    .into_sideband_finished_notice_authority(binding, &delegation)
                    .expect("the refused narration conversion spent nothing");
                let command = LiveSidebandCommand::note_delegation_finished(sideband)
                    .expect("finished notice command");
                assert!(!command.is_spoken(), "a finished notice is never spoken");
                assert!(matches!(
                    command.__into_provider_command(),
                    LiveSidebandProviderCommand::NoteDelegationFinishedContext { delegation, .. }
                        if delegation.adapter_key() == "delegation-secret"
                ));
            } else {
                assert!(
                    matches!(
                        authority
                            .into_sideband_finished_notice_authority(binding.clone(), &delegation),
                        Err(LiveExecutionAuthorityError::CorrelationMismatch)
                    ),
                    "{kind:?}"
                );
                authority
                    .into_sideband_narration_authority(binding, &delegation)
                    .expect("a spoken kind still converts into narration");
            }
        }
    }

    #[cfg(feature = "live")]
    #[test]
    fn generated_append_conversion_is_exact_and_one_use_across_clones() {
        let session_id = session(1);
        let channel_id = LiveChannelId::new("channel-a");
        let authority = LiveContextAppendAuthority::from_generated_effect(
            &session_id,
            &channel_id,
            "append-1",
            3,
            4,
            &context_authorized_effect("channel-a", "append-1", 3, 4),
        )
        .expect("authority effect")
        .expect("matching authority effect");
        let duplicate = authority.clone();
        let binding = ProviderWebrtcBinding::new(
            channel_id,
            session_id,
            meerkat_live::LiveRuntimeBindingGeneration::new(7),
            meerkat_live::LiveRuntimeBindingFence::new(9),
        );

        let (authority, _sideband) = authority
            .into_sideband_append_authority(binding.clone())
            .expect("first conversion");
        assert_eq!(authority.next_cursor(), 4);
        assert!(matches!(
            duplicate.into_sideband_append_authority(binding),
            Err(LiveExecutionAuthorityError::ProviderDispatchAlreadyConverted)
        ));
    }

    #[cfg(feature = "live")]
    #[test]
    fn result_delivery_conversion_is_digest_bound_and_has_no_canonical_cursor() {
        let session_id = session(1);
        let operation = exact_operation("channel-a", "provider-turn-secret", 11);
        let reconciliation = LiveHandoffReconciliationReceipt::from_generated_effect(
            &session_id,
            &operation,
            &provisional(&operation),
            LiveHandoffReconciliation::Confirmed,
            &reconciliation_effect(&operation, LiveDelegationReconciliation::Confirmed),
        )
        .expect("reconciliation")
        .expect("effect");
        let release = LiveDelegationResultReleaseAuthority::from_generated_effect(
            &session_id,
            &operation,
            &reconciliation,
            LiveResultDisposition::DeferredContext,
            &result_release_effect(&operation, LiveDelegationResultDisposition::DeferredContext),
        )
        .expect("release")
        .expect("effect");
        let result_text = "bounded worker result";
        let result_digest = live_delegation_result_digest(result_text);
        let delivery = LiveDelegationResultDeliveryAuthority::from_generated_effect(
            &release,
            &result_digest,
            &result_delivery_authorized_effect(
                &operation,
                &result_digest,
                LiveDelegationResultDisposition::DeferredContext,
            ),
        )
        .expect("delivery")
        .expect("effect");
        let duplicate = delivery.clone();
        let binding = ProviderWebrtcBinding::new(
            operation.domain_correlation().channel_id().clone(),
            session_id,
            meerkat_live::LiveRuntimeBindingGeneration::new(7),
            meerkat_live::LiveRuntimeBindingFence::new(9),
        );
        let delegation = LiveSidebandDelegationRef::__from_provider_observation(
            "delegation-secret".to_string(),
            "private-provider-delegation-id".to_string(),
        )
        .expect("delegation");

        let (_, _sideband) = delivery
            .into_sideband_release_authority(binding.clone(), &delegation, result_text)
            .expect("joined release");
        assert!(matches!(
            duplicate.into_sideband_release_authority(binding, &delegation, result_text),
            Err(LiveExecutionAuthorityError::ProviderDispatchAlreadyConverted)
        ));
    }

    #[test]
    fn result_release_authority_requires_exact_confirmed_operation_and_disposition() {
        let session_id = session(1);
        let operation = exact_operation("channel-a", "provider-turn-secret", 11);
        let receipt = LiveHandoffReconciliationReceipt::from_generated_effect(
            &session_id,
            &operation,
            &provisional(&operation),
            LiveHandoffReconciliation::Confirmed,
            &reconciliation_effect(&operation, LiveDelegationReconciliation::Confirmed),
        )
        .expect("reconciliation")
        .expect("generated effect");
        let authority = LiveDelegationResultReleaseAuthority::from_generated_effect(
            &session_id,
            &operation,
            &receipt,
            LiveResultDisposition::DeferredContext,
            &result_release_effect(&operation, LiveDelegationResultDisposition::DeferredContext),
        )
        .expect("release effect is valid")
        .expect("matching release effect");
        assert!(authority.authorizes(&session_id, &operation));
        assert_eq!(
            authority.disposition(),
            LiveResultDisposition::DeferredContext
        );

        assert_eq!(
            LiveDelegationResultReleaseAuthority::from_generated_effect(
                &session_id,
                &operation,
                &receipt,
                LiveResultDisposition::OpenTurn,
                &result_release_effect(
                    &operation,
                    LiveDelegationResultDisposition::DeferredContext,
                ),
            ),
            Err(LiveExecutionAuthorityError::CorrelationMismatch)
        );
    }

    #[test]
    fn nonconfirmed_reconciliation_cannot_mint_consequential_witness() {
        let session_id = session(1);
        let operation = exact_operation("channel-a", "provider-turn-secret", 11);
        for reconciliation in [
            LiveDelegationReconciliation::MaterialConflict,
            LiveDelegationReconciliation::Missing,
        ] {
            let receipt = LiveHandoffReconciliationReceipt::from_generated_effect(
                &session_id,
                &operation,
                &provisional(&operation),
                match reconciliation {
                    LiveDelegationReconciliation::MaterialConflict => {
                        LiveHandoffReconciliation::MaterialConflict
                    }
                    LiveDelegationReconciliation::Missing => LiveHandoffReconciliation::Missing,
                    _ => unreachable!("test only supplies terminal non-confirmed states"),
                },
                &reconciliation_effect(&operation, reconciliation),
            )
            .expect("reconciliation")
            .expect("generated effect");
            assert_eq!(
                FinalUserInputOperationWitness::from_generated_effect(
                    &session_id,
                    &operation,
                    &receipt,
                    &consequential_effect(&operation),
                ),
                Err(LiveExecutionAuthorityError::FinalUserInputNotConfirmed)
            );
        }
    }

    #[test]
    fn stale_channel_generated_effect_is_rejected_before_witness_mint() {
        let session_id = session(1);
        let operation = exact_operation("channel-a", "provider-turn-secret", 11);
        let stale_operation = exact_operation("channel-b", "provider-turn-secret", 11);
        assert_eq!(
            LiveHandoffReconciliationReceipt::from_generated_effect(
                &session_id,
                &operation,
                &provisional(&operation),
                LiveHandoffReconciliation::Confirmed,
                &reconciliation_effect(&stale_operation, LiveDelegationReconciliation::Confirmed,),
            ),
            Err(LiveExecutionAuthorityError::CorrelationMismatch)
        );
    }

    #[test]
    fn generated_reconciliation_cannot_override_derived_classification() {
        let session_id = session(1);
        let operation = exact_operation("channel-a", "provider-turn-secret", 11);
        assert_eq!(
            LiveHandoffReconciliationReceipt::from_generated_effect(
                &session_id,
                &operation,
                &provisional(&operation),
                LiveHandoffReconciliation::MaterialConflict,
                &reconciliation_effect(&operation, LiveDelegationReconciliation::Confirmed),
            ),
            Err(LiveExecutionAuthorityError::ReconciliationMismatch)
        );
    }

    #[test]
    fn exact_final_digest_is_the_only_confirmed_classification() {
        let provisional =
            NormalizedLiveUserInputDigest::derive("same normalized bytes").expect("digest");
        let same =
            NormalizedLiveUserInputDigest::derive("same normalized bytes").expect("same digest");
        let different =
            NormalizedLiveUserInputDigest::derive("different normalized bytes").expect("digest");

        assert_eq!(
            reconciliation_from_terminal_digest(
                &provisional,
                FinalLiveUserTranscriptDisposition::Committed,
                Some(&same),
            ),
            Ok(LiveHandoffReconciliation::Confirmed)
        );
        assert_eq!(
            reconciliation_from_terminal_digest(
                &provisional,
                FinalLiveUserTranscriptDisposition::Committed,
                Some(&different),
            ),
            Ok(LiveHandoffReconciliation::MaterialConflict)
        );
        assert_eq!(
            reconciliation_from_terminal_digest(
                &provisional,
                FinalLiveUserTranscriptDisposition::Missing,
                None,
            ),
            Ok(LiveHandoffReconciliation::Missing)
        );
        assert_eq!(
            reconciliation_from_terminal_digest(
                &provisional,
                FinalLiveUserTranscriptDisposition::Committed,
                None,
            ),
            Err(LiveExecutionAuthorityError::InvalidTranscriptEvidence)
        );
    }

    #[test]
    fn debug_output_redacts_provider_ids_and_executor_input() {
        let session_id = session(1);
        let operation = exact_operation("channel-a", "provider-turn-secret", 11);
        let provisional = provisional(&operation);
        let receipt = LiveHandoffReconciliationReceipt::from_generated_effect(
            &session_id,
            &operation,
            &provisional,
            LiveHandoffReconciliation::Confirmed,
            &reconciliation_effect(&operation, LiveDelegationReconciliation::Confirmed),
        )
        .expect("reconciliation")
        .expect("generated effect");
        let rendered = format!("{provisional:?} {receipt:?}");

        assert!(!rendered.contains("provider-turn-secret"));
        assert!(!rendered.contains("delegation-secret"));
        assert!(!rendered.contains("executor-input-secret"));
    }

    /// A slot-blocked delegation as a durable image row: its work completed
    /// and its result is eligible but not yet released, with `narration` as
    /// the last narration kind.
    fn slot_blocked_delegation_image(narration: &str) -> serde_json::Value {
        serde_json::json!({
            "operations": [],
            "delegations": [{
                "operation_id": "00000000-0000-0000-0000-000000001820",
                "channel_id": "finished-pending-channel",
                "channel_revoked": false,
                "interaction_id": "00000000-0000-0000-0000-000000001821",
                "provider_turn_ref": "finished-pending-turn",
                "worker_identity": "finished-pending-worker",
                "worker_ownership": "OwnedMember",
                "phase": "Terminal",
                "reconciliation": "Confirmed",
                "terminal": "Completed",
                "cancellation_reason": null,
                "abandoned": false,
                "late": false,
                "result_eligible": true,
                "schedule_state": "Completed",
                "last_narration": narration
            }]
        })
    }

    /// The durable image as 0.9.3 decodes it (#1820): the same strict rows,
    /// and only the narration kinds 0.9.3 knows.
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Image093 {
        operations: Vec<serde_json::Value>,
        #[serde(default)]
        delegations: Vec<DelegationRow093>,
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct DelegationRow093 {
        operation_id: String,
        channel_id: String,
        channel_revoked: bool,
        interaction_id: String,
        provider_turn_ref: String,
        worker_identity: String,
        worker_ownership: serde_json::Value,
        phase: serde_json::Value,
        reconciliation: serde_json::Value,
        terminal: Option<serde_json::Value>,
        cancellation_reason: Option<serde_json::Value>,
        abandoned: bool,
        late: bool,
        result_eligible: bool,
        #[serde(default)]
        schedule_state: Option<serde_json::Value>,
        #[serde(default)]
        last_narration: Option<Narration093>,
    }

    #[derive(Debug, PartialEq, Eq, serde::Deserialize)]
    #[allow(dead_code)]
    enum Narration093 {
        Queued,
        Claimed,
        Blocked,
        Completed,
        SourceBusy,
        Failed,
    }

    /// #1820: a slot-blocked delegation's FinishedPending narration never
    /// reaches the durable image. 0.9.3 decodes the image strictly and has no
    /// such kind, so a rolled-back runtime would read the session's lifecycle
    /// record as malformed and quarantine the session.
    #[test]
    fn a_finished_pending_narration_never_reaches_the_durable_image() {
        use crate::meerkat_machine::dsl::{
            LiveDelegationNarrationKind, MeerkatMachineState, OperationId,
        };
        let image: LiveBridgeRecoveryImage =
            serde_json::from_value(slot_blocked_delegation_image("FinishedPending"))
                .expect("decode a slot-blocked delegation row");
        let mut state = MeerkatMachineState::default();
        image.restore_into(&mut state).expect("restore the row");
        let operation = OperationId("00000000-0000-0000-0000-000000001820".to_string());
        assert_eq!(
            state
                .live_delegation_last_narration_by_operation
                .get(&operation),
            Some(&LiveDelegationNarrationKind::FinishedPending),
            "precondition: the session remembers the finished notice"
        );

        let captured = LiveBridgeRecoveryImage::capture(&state).expect("capture the image");
        let persisted = serde_json::to_value(&captured).expect("persist the image");
        let older: Image093 =
            serde_json::from_value(persisted).expect("0.9.3 decodes the persisted image");
        assert_eq!(older.delegations.len(), 1);
        assert!(older.delegations[0].last_narration.is_none());

        // Restored, the delegation has no narration memory and is otherwise
        // the same image.
        let mut restored = MeerkatMachineState::default();
        captured
            .restore_into(&mut restored)
            .expect("restore the persisted image");
        assert_eq!(
            restored
                .live_delegation_last_narration_by_operation
                .get(&operation),
            None
        );
        assert_eq!(
            LiveBridgeRecoveryImage::capture(&restored).expect("capture again"),
            captured
        );
    }

    /// A narration kind 0.9.3 knows is persisted as before.
    #[test]
    fn a_narration_older_runtimes_know_is_still_persisted() {
        let image: LiveBridgeRecoveryImage =
            serde_json::from_value(slot_blocked_delegation_image("Claimed"))
                .expect("decode a slot-blocked delegation row");
        let mut state = crate::meerkat_machine::dsl::MeerkatMachineState::default();
        image.restore_into(&mut state).expect("restore the row");
        let captured = LiveBridgeRecoveryImage::capture(&state).expect("capture the image");
        assert_eq!(captured, image);
        let older: Image093 =
            serde_json::from_value(serde_json::to_value(&captured).expect("persist the image"))
                .expect("0.9.3 decodes the persisted image");
        assert_eq!(
            older.delegations[0].last_narration,
            Some(Narration093::Claimed)
        );
    }

    #[test]
    fn legacy_v5_running_bridge_restores_execution_and_receipt_obligations() {
        let image: LiveBridgeRecoveryImage = serde_json::from_value(serde_json::json!({
            "operations": [{
                "operation_id": "00000000-0000-0000-0000-000000000101",
                "channel_id": "legacy-running-channel",
                "interaction_id": "00000000-0000-0000-0000-000000000102",
                "provider_turn_ref": "legacy-turn",
                "provider_delegation_ref": "legacy-delegation",
                "provider_call_ref": "legacy-call",
                "source_agent_identity": "legacy-source",
                "canonical_context_revision": "sha256:legacy-context",
                "request_digest": "sha256:legacy-request",
                "phase": "execution_running",
                "terminal": null,
                "result_digest": null,
                "cancellation_reason": "restart",
                "submission_output_kind": null,
                "submission_digest": null,
                "submission_state": null,
                "current_for_channel": false,
                "channel_revoked": true
            }]
        }))
        .expect("decode legacy V5 bridge row without new fact fields");
        let mut state = crate::meerkat_machine::dsl::MeerkatMachineState::default();
        image
            .restore_into(&mut state)
            .expect("restore legacy running bridge image");
        let operation_id = crate::meerkat_machine::dsl::OperationId(
            "00000000-0000-0000-0000-000000000101".to_string(),
        );
        assert!(
            state
                .live_bridge_execution_started_operations
                .contains(&operation_id)
        );
        assert!(
            state
                .live_bridge_outcome_receipt_required_operations
                .contains(&operation_id)
        );
        assert!(
            !state
                .live_bridge_outcome_receipt_operations
                .contains(&operation_id)
        );
        crate::meerkat_machine::dsl::MeerkatMachineAuthority::recover_from_state(state)
            .expect("legacy running bridge restores as valid generated authority");
    }

    #[test]
    fn legacy_v5_cancelled_terminal_retains_conservative_execution_debt() {
        let image: LiveBridgeRecoveryImage = serde_json::from_value(serde_json::json!({
            "operations": [{
                "operation_id": "00000000-0000-0000-0000-000000000201",
                "channel_id": "legacy-cancelled-channel",
                "interaction_id": "00000000-0000-0000-0000-000000000202",
                "provider_turn_ref": "legacy-turn",
                "provider_delegation_ref": "legacy-delegation",
                "provider_call_ref": "legacy-call",
                "source_agent_identity": "legacy-source",
                "canonical_context_revision": "sha256:legacy-context",
                "request_digest": "sha256:legacy-request",
                "phase": "execution_terminal",
                "terminal": "cancelled",
                "result_digest": null,
                "cancellation_reason": "channel_close",
                "submission_output_kind": null,
                "submission_digest": null,
                "submission_state": null,
                "current_for_channel": false,
                "channel_revoked": true
            }]
        }))
        .expect("decode legacy V5 cancelled terminal");
        let mut state = crate::meerkat_machine::dsl::MeerkatMachineState::default();
        image
            .restore_into(&mut state)
            .expect("restore legacy cancelled terminal");
        let operation_id = crate::meerkat_machine::dsl::OperationId(
            "00000000-0000-0000-0000-000000000201".to_string(),
        );
        assert!(
            state
                .live_bridge_execution_started_operations
                .contains(&operation_id)
        );
        assert!(
            state
                .live_bridge_outcome_receipt_required_operations
                .contains(&operation_id)
        );
        let mut authority =
            crate::meerkat_machine::dsl::MeerkatMachineAuthority::recover_from_state(state)
                .expect("legacy cancelled terminal is valid generated authority");
        crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
            &mut authority,
            crate::meerkat_machine::dsl::MeerkatMachineInput::RetireSettledLiveBridgeOperation {
                operation_id,
            },
        )
        .expect_err("legacy terminal cannot retire before its conservative receipt debt closes");
    }

    #[test]
    fn explicit_v5_preexecution_cancel_can_retire_without_outcome_receipt() {
        let image: LiveBridgeRecoveryImage = serde_json::from_value(serde_json::json!({
            "operations": [{
                "operation_id": "00000000-0000-0000-0000-000000000301",
                "channel_id": "explicit-cancelled-channel",
                "interaction_id": "00000000-0000-0000-0000-000000000302",
                "provider_turn_ref": "explicit-turn",
                "provider_delegation_ref": "explicit-delegation",
                "provider_call_ref": "explicit-call",
                "source_agent_identity": "explicit-source",
                "canonical_context_revision": "sha256:explicit-context",
                "request_digest": "sha256:explicit-request",
                "phase": "execution_terminal",
                "execution_started": false,
                "outcome_receipt_required": false,
                "outcome_receipt_recorded": false,
                "terminal": "cancelled",
                "result_digest": null,
                "cancellation_reason": "channel_close",
                "submission_output_kind": null,
                "submission_digest": null,
                "submission_state": null,
                "current_for_channel": false,
                "channel_revoked": true
            }]
        }))
        .expect("decode explicit pre-execution cancellation");
        let mut state = crate::meerkat_machine::dsl::MeerkatMachineState::default();
        image
            .restore_into(&mut state)
            .expect("restore explicit pre-execution cancellation");
        let operation_id = crate::meerkat_machine::dsl::OperationId(
            "00000000-0000-0000-0000-000000000301".to_string(),
        );
        assert!(
            !state
                .live_bridge_execution_started_operations
                .contains(&operation_id)
        );
        assert!(
            !state
                .live_bridge_outcome_receipt_required_operations
                .contains(&operation_id)
        );
        state.lifecycle_phase = crate::meerkat_machine::dsl::MeerkatPhase::Idle;
        let mut authority =
            crate::meerkat_machine::dsl::MeerkatMachineAuthority::recover_from_state(state)
                .expect("explicit pre-execution cancellation is valid generated authority");
        crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
            &mut authority,
            crate::meerkat_machine::dsl::MeerkatMachineInput::RetireSettledLiveBridgeOperation {
                operation_id,
            },
        )
        .expect("explicit pre-execution cancellation can retire without an outcome receipt");
        assert!(
            authority
                .state()
                .live_bridge_channel_by_operation
                .is_empty()
        );
    }
}
