//! Runtime driver entry point and lifecycle.

#[cfg(all(test, feature = "sqlite-store"))]
#[path = "checkpoint_completion_tests.rs"]
mod checkpoint_completion_tests;

#[cfg(all(test, feature = "sqlite-store"))]
#[path = "live_token_recovery_tests.rs"]
mod live_token_recovery_tests;

use std::sync::Arc;

use meerkat_core::lifecycle::{CoreApplyFailureCause, InputId, RunBoundaryReceipt, RunId};
use meerkat_core::types::SessionId;

use crate::accept::{AcceptOutcome, ResolvedAdmission};
pub(crate) use crate::driver::ephemeral::QueuedInputAbandon;
use crate::driver::ephemeral::{EphemeralDriverRollbackSnapshot, EphemeralRuntimeDriver};
use crate::driver::persistent::PersistentRuntimeDriver;
use crate::identifiers::LogicalRuntimeId;
use crate::ingress_types::ContentShape;
use crate::input::Input;
use crate::input_state::{
    InputLifecycleState, InputState, InputStateHistoryEntry, InputStateSeed, InputTerminalOutcome,
    StoredInputState,
};
use crate::meerkat_machine::dsl::command_capabilities as generated_command_capabilities;
use crate::runtime_state::RuntimeState;
use crate::tokio::sync::Mutex;
use crate::traits::{
    DestroyReport, RecoveryReport, ResetReport, RetireReport, RuntimeDriver, RuntimeDriverError,
};
use chrono::Utc;
use meerkat_machine_kernels::generated::meerkat::command_capabilities as generated_kernel_command_capabilities;

use super::DurabilityHealthHandle;

/// Shared driver handle used by both the adapter and the RuntimeLoop.
pub(crate) type SharedDriver = Arc<Mutex<DriverEntry>>;

/// Proof that generated MeerkatMachine runtime-completion authority selected
/// the public completion result class.
///
/// The completion registry accepts this token rather than a bare generated enum
/// so handwritten code cannot directly fabricate waiter public result truth.
#[must_use = "runtime completion authority must be consumed by waiter resolution"]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RuntimeCompletionResultAuthority {
    generated_plan: generated_kernel_command_capabilities::CommandPlanKind,
    session_id: SessionId,
    agent_runtime_id: Option<crate::meerkat_machine::dsl::AgentRuntimeId>,
    fence_token: Option<crate::meerkat_machine::dsl::FenceToken>,
    runtime_generation: Option<crate::meerkat_machine::dsl::Generation>,
    runtime_epoch_id: Option<crate::meerkat_machine::dsl::RuntimeEpochId>,
    run_id: Option<RunId>,
    finalization: crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation,
    result_class: crate::meerkat_machine::dsl::RuntimeCompletionResultClass,
    cleanup_observation: crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome,
    correlation: RuntimeCompletionAuthorityCorrelation,
    receipt_commit_input: Option<Box<crate::meerkat_machine::dsl::MeerkatMachineInput>>,
}

#[derive(Debug, PartialEq, Eq)]
enum RuntimeCompletionAuthorityCorrelation {
    Run,
    CheckpointInput {
        owner_input_id: InputId,
        recipient_input_ids: std::collections::HashSet<InputId>,
        candidate_digest: String,
        completion_input_ids_digest: String,
        requires_session_checkpoint: bool,
    },
    AbandonedInput {
        owner_input_id: InputId,
        recipient_input_ids: std::collections::HashSet<InputId>,
        candidate_digest: String,
        completion_input_ids_digest: String,
        requires_session_checkpoint: bool,
    },
}

/// Attempted local closure of a generated runtime-completion result effect.
///
/// This is the runtime-facing phase view for the
/// `Authorized -> Attempted -> Realized | Failed | Abandoned` closure declared
/// by the generated `AuthorizedRuntimeCompletionResultClosure` command plan.
#[must_use = "attempted runtime completion closure must be realized, failed, or abandoned"]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RuntimeCompletionResultAttempt {
    authority: RuntimeCompletionResultAuthority,
}

/// Realized local closure of a generated runtime-completion result effect.
///
/// Completion waiter delivery and cleanup observations are minted only from
/// this consumed phase, so payload alignment failures cannot still surface a
/// public waiter result.
#[must_use = "realized runtime completion closure must mint a completion cleanup observation"]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RuntimeCompletionResultRealized {
    authority: RuntimeCompletionResultAuthority,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct InteractionTerminalOwnerBinding {
    session_id: SessionId,
    agent_runtime_id: Option<String>,
    fence_token: Option<u64>,
    runtime_generation: Option<u64>,
    runtime_epoch_id: Option<String>,
}

impl InteractionTerminalOwnerBinding {
    fn from_outbox(outbox: &crate::input_state::InteractionTerminalOutbox) -> Self {
        Self {
            session_id: outbox.owner_session_id.clone(),
            agent_runtime_id: outbox.owner_agent_runtime_id.clone(),
            fence_token: outbox.owner_fence_token,
            runtime_generation: outbox.owner_runtime_generation,
            runtime_epoch_id: outbox.owner_runtime_epoch_id.clone(),
        }
    }

    fn write_to(&self, outbox: &mut crate::input_state::InteractionTerminalOutbox) {
        outbox.owner_session_id = self.session_id.clone();
        outbox.owner_agent_runtime_id = self.agent_runtime_id.clone();
        outbox.owner_fence_token = self.fence_token;
        outbox.owner_runtime_generation = self.runtime_generation;
        outbox.owner_runtime_epoch_id = self.runtime_epoch_id.clone();
    }
}

#[must_use = "authorized outbox adoption must be atomically realized"]
struct AuthorizedInteractionTerminalOutboxAdoption {
    generated_plan: generated_kernel_command_capabilities::CommandPlanKind,
    batch_key: crate::input_state::InteractionTerminalBatchKey,
    input_ids: Vec<InputId>,
    candidate_digest: String,
    previous: InteractionTerminalOwnerBinding,
    next: InteractionTerminalOwnerBinding,
}

pub(crate) enum InteractionTerminalRecoveryPhase {
    Candidate,
    Finalized {
        events: Vec<meerkat_core::event::AgentEvent>,
        finalization: crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation,
        finalization_error: Option<meerkat_core::TurnErrorMetadata>,
    },
}

pub(crate) struct InteractionTerminalRecoveryBatch {
    pub(crate) batch_key: crate::input_state::InteractionTerminalBatchKey,
    pub(crate) input_ids: Vec<InputId>,
    pub(crate) interaction_ids: Vec<meerkat_core::interaction::InteractionId>,
    pub(crate) terminal: Option<meerkat_core::lifecycle::core_executor::CoreApplyTerminal>,
    pub(crate) terminal_observation:
        crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation,
    pub(crate) runtime_termination_reason: Option<String>,
    pub(crate) completion_error_metadata: Option<meerkat_core::TurnErrorMetadata>,
    pub(crate) terminal_recovery: crate::input_state::RuntimeCompletionTerminalRecovery,
    pub(crate) phase: InteractionTerminalRecoveryPhase,
}

pub(crate) struct InputTerminalCompletionRecoveryBatch {
    pub(crate) batch_key: crate::input_state::InputTerminalCompletionBatchKey,
    pub(crate) input_ids: Vec<InputId>,
    pub(crate) terminal: Option<meerkat_core::lifecycle::core_executor::CoreApplyTerminal>,
    pub(crate) terminal_observation:
        crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation,
    pub(crate) runtime_termination_reason: Option<String>,
    pub(crate) completion_error_metadata: Option<meerkat_core::TurnErrorMetadata>,
    pub(crate) terminal_recovery: crate::input_state::RuntimeCompletionTerminalRecovery,
    pub(crate) requires_session_checkpoint: bool,
    pub(crate) has_interaction_terminal_outbox: bool,
    pub(crate) correlation: crate::meerkat_machine::dsl::TerminalCompletionCorrelation,
    pub(crate) witness: InputTerminalCompletionAuthorizationWitness,
}

/// Exact live witness that one generated completion authority is allowed to
/// close. The constructor is driver-owned and validates the complete pending
/// batch from keyed ledger rows; public-result projection must consume this
/// witness together with the generated authority before persistence can begin.
#[derive(Clone)]
struct InputTerminalCompletionWriteFence {
    guard: std::sync::Arc<dyn crate::store::RuntimeStoreWriteFence>,
}

impl std::fmt::Debug for InputTerminalCompletionWriteFence {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("InputTerminalCompletionWriteFence")
            .finish_non_exhaustive()
    }
}

impl PartialEq for InputTerminalCompletionWriteFence {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.guard, &other.guard)
    }
}

impl Eq for InputTerminalCompletionWriteFence {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InputTerminalCompletionAuthorizationWitness {
    runtime_id: LogicalRuntimeId,
    session_id: SessionId,
    agent_runtime_id: Option<String>,
    fence_token: Option<u64>,
    runtime_generation: Option<u64>,
    runtime_epoch_id: Option<String>,
    batch_key: crate::input_state::InputTerminalCompletionBatchKey,
    owner_input_id: InputId,
    requires_session_checkpoint: bool,
    has_interaction_terminal_outbox: bool,
    completion_boundary: Option<crate::meerkat_machine::dsl::RecoveredRunApplyBoundary>,
    candidate_digest: String,
    completion_input_ids_digest: String,
    recipients: indexmap::IndexMap<InputId, InputTerminalOutcome>,
    cas_profile: crate::store::InputStateBatchCasImplementationProfile,
    write_fence: Option<InputTerminalCompletionWriteFence>,
    /// The run an outcome-unknown batch's candidate names; `None` for every
    /// other candidate. Generated completion authority carries no payload, so
    /// the public answer takes the run from the exact batch it resolves.
    outcome_unknown_run: Option<RunId>,
}

impl InputTerminalCompletionAuthorizationWitness {
    pub(crate) fn runtime_id(&self) -> &LogicalRuntimeId {
        &self.runtime_id
    }

    /// The run an outcome-unknown batch's candidate names.
    pub(crate) fn outcome_unknown_run(&self) -> Option<&RunId> {
        self.outcome_unknown_run.as_ref()
    }

    pub(crate) fn candidate_digest(&self) -> &str {
        &self.candidate_digest
    }

    pub(crate) fn input_ids(&self) -> impl Iterator<Item = &InputId> {
        self.recipients.keys()
    }

    pub(crate) fn terminal_outcome(&self, input_id: &InputId) -> Option<&InputTerminalOutcome> {
        self.recipients.get(input_id)
    }
}

/// The scope of one terminal-completion batch: the run whose contributors it
/// answers, or a runless runtime termination.
pub(crate) enum InteractionTerminalBatchScope<'a> {
    Run(&'a RunId),
    RuntimeTermination,
}

/// Sealed identity of the single durable `InputTerminalCompletion` batch a
/// directed terminal outbox batch is derived from.
///
/// Every field is read back from the persisted completion rows, including the
/// exact [`crate::input_state::InputTerminalCompletionBatchKey`]. Directed
/// outbox scope is therefore never an independent caller parameter: it is
/// derived here, so an outbox row can never claim a run or a runless
/// termination that its completion authority did not record.
#[derive(Clone)]
struct StagedInputTerminalCompletionBatch {
    input_ids: Vec<InputId>,
    owner_input_id: InputId,
    batch_key: crate::input_state::InputTerminalCompletionBatchKey,
    candidate_digest: String,
    completion_input_ids_digest: String,
}

impl StagedInputTerminalCompletionBatch {
    /// Fail closed unless the witness is internally consistent: the recorded
    /// owner must be the canonical first recipient, and a runless
    /// runtime-termination key must name that same owner.
    fn validate_sealed_identity(&self) -> Result<(), String> {
        if self.input_ids.first() != Some(&self.owner_input_id) {
            return Err(
                "terminal completion batch owner is not its canonical first recipient".into(),
            );
        }
        if let crate::input_state::InputTerminalCompletionBatchKey::RuntimeTermination {
            owner_input_id,
        } = &self.batch_key
            && owner_input_id != &self.owner_input_id
        {
            return Err("runtime-termination completion batch key names a different owner".into());
        }
        Ok(())
    }

    /// Derive the directed outbox batch key for a run whose commit authority
    /// is independently known. The commit's run must be exactly the run the
    /// completion batch was sealed for; a runless witness can never key a
    /// run-scoped directed batch.
    fn run_scoped_outbox_batch_key(
        &self,
        run_id: &RunId,
    ) -> Result<crate::input_state::InteractionTerminalBatchKey, String> {
        self.validate_sealed_identity()?;
        match &self.batch_key {
            crate::input_state::InputTerminalCompletionBatchKey::Run { run_id: sealed_run_id }
                if sealed_run_id == run_id =>
            {
                Ok(crate::input_state::InteractionTerminalBatchKey::Run {
                    run_id: run_id.clone(),
                })
            }
            _ => Err(
                "directed terminal outbox run authority disagrees with its terminal completion batch key"
                    .into(),
            ),
        }
    }

    /// Derive the directed outbox batch key from the sealed witness alone.
    ///
    /// A run-scoped completion yields exactly its own run key. A
    /// runtime-termination completion yields the directed-owner key only after
    /// the witness proves it is runless and that its own owner is the owner
    /// its completion key names.
    fn directed_outbox_batch_key(
        &self,
        candidate_owner_input_id: &InputId,
    ) -> Result<crate::input_state::InteractionTerminalBatchKey, String> {
        self.validate_sealed_identity()?;
        match &self.batch_key {
            crate::input_state::InputTerminalCompletionBatchKey::Run { run_id } => {
                Ok(crate::input_state::InteractionTerminalBatchKey::Run {
                    run_id: run_id.clone(),
                })
            }
            crate::input_state::InputTerminalCompletionBatchKey::RuntimeTermination { .. } => Ok(
                crate::input_state::InteractionTerminalBatchKey::RuntimeTermination {
                    candidate_owner_input_id: candidate_owner_input_id.clone(),
                },
            ),
        }
    }
}

/// Exact projection of the single durable `InputTerminalCompletion` batch that
/// one directed terminal outbox batch links back to. The completion owner is
/// the sole candidate and recipient-set authority; the outbox keeps only its
/// digests.
#[derive(Clone)]
struct LinkedTerminalCompletionBatch {
    input_ids: Vec<InputId>,
    owner_input_id: InputId,
    batch_key: crate::input_state::InputTerminalCompletionBatchKey,
    candidate: Option<crate::input_state::InteractionTerminalCandidate>,
}

impl LinkedTerminalCompletionBatch {
    fn validate_outbox_link(
        &self,
        outbox: &crate::input_state::InteractionTerminalOutbox,
    ) -> Result<(), String> {
        if !self.input_ids.contains(&outbox.input_id) {
            return Err(format!(
                "directed terminal outbox {} is not a recipient of its linked terminal-completion batch",
                outbox.input_id
            ));
        }
        match (&outbox.batch_key, &self.batch_key) {
            (
                crate::input_state::InteractionTerminalBatchKey::Run {
                    run_id: outbox_run_id,
                },
                crate::input_state::InputTerminalCompletionBatchKey::Run {
                    run_id: completion_run_id,
                },
            ) if outbox_run_id == completion_run_id => Ok(()),
            (
                crate::input_state::InteractionTerminalBatchKey::RuntimeTermination { .. },
                crate::input_state::InputTerminalCompletionBatchKey::RuntimeTermination { .. },
            ) => Ok(()),
            _ => Err(
                "directed terminal outbox scope disagrees with its linked terminal-completion batch key"
                    .to_string(),
            ),
        }
    }
}

/// One exact released-0.8.31 normalization unit: every row a single legacy
/// directed outbox row must rewrite, paired with the exact successor image
/// that row must reach.
///
/// The image is derived purely from the current rows, so the repair CAS and
/// the durable reconciliation compute identical bytes. A repair whose durable
/// CAS committed but whose shell hydration was cancelled is then recognizable
/// as its own normalization successor across *every* row it touched,
/// including a completion owner that carries no outbox of its own.
struct Released0831NormalizationUnit {
    current: Vec<crate::input_state::StoredInputState>,
    normalized: Vec<crate::input_state::StoredInputState>,
}

impl RuntimeCompletionResultAuthority {
    // This is the mechanical typed projection of one generated effect. Keeping
    // every authority field explicit makes omissions visible at the seam.
    #[allow(clippy::too_many_arguments)]
    fn from_generated_effect(
        session_id: SessionId,
        agent_runtime_id: Option<crate::meerkat_machine::dsl::AgentRuntimeId>,
        fence_token: Option<crate::meerkat_machine::dsl::FenceToken>,
        runtime_generation: Option<crate::meerkat_machine::dsl::Generation>,
        runtime_epoch_id: Option<crate::meerkat_machine::dsl::RuntimeEpochId>,
        run_id: Option<RunId>,
        finalization: crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation,
        result_class: crate::meerkat_machine::dsl::RuntimeCompletionResultClass,
        cleanup_observation: crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome,
    ) -> Self {
        Self {
            generated_plan:
                generated_kernel_command_capabilities::CommandPlanKind::AuthorizedRuntimeCompletionResultClosure,
            session_id,
            agent_runtime_id,
            fence_token,
            runtime_generation,
            runtime_epoch_id,
            run_id,
            finalization,
            result_class,
            cleanup_observation,
            correlation: RuntimeCompletionAuthorityCorrelation::Run,
            receipt_commit_input: None,
        }
    }

    pub(crate) fn receipt_commit_input(
        &self,
    ) -> Option<&crate::meerkat_machine::dsl::MeerkatMachineInput> {
        self.receipt_commit_input.as_deref()
    }

    pub(crate) fn begin_surface_resolution(self) -> RuntimeCompletionResultAttempt {
        debug_assert_eq!(
            self.generated_plan,
            generated_kernel_command_capabilities::CommandPlanKind::AuthorizedRuntimeCompletionResultClosure
        );
        RuntimeCompletionResultAttempt { authority: self }
    }

    pub(crate) fn completion_batch_matches(
        &self,
        witness: &InputTerminalCompletionAuthorizationWitness,
    ) -> bool {
        self.session_id == witness.session_id
            && self.agent_runtime_id.as_ref().map(|value| value.0.as_str())
                == witness.agent_runtime_id.as_deref()
            && self.fence_token.map(|value| value.0) == witness.fence_token
            && self.runtime_generation.map(|value| value.0) == witness.runtime_generation
            && self.runtime_epoch_id.as_ref().map(|value| value.0.as_str())
                == witness.runtime_epoch_id.as_deref()
            && self.run_id.as_ref() == witness.batch_key.run_id()
            && match &self.correlation {
                RuntimeCompletionAuthorityCorrelation::Run => true,
                RuntimeCompletionAuthorityCorrelation::CheckpointInput {
                    owner_input_id,
                    recipient_input_ids,
                    candidate_digest,
                    completion_input_ids_digest,
                    requires_session_checkpoint,
                } => owner_input_id == &witness.owner_input_id
                    && candidate_digest == &witness.candidate_digest
                    && completion_input_ids_digest == &witness.completion_input_ids_digest
                    && requires_session_checkpoint == &witness.requires_session_checkpoint
                    && recipient_input_ids.len() == witness.recipients.len()
                    && witness.recipients.iter().all(|(input_id, outcome)| {
                        recipient_input_ids.contains(input_id)
                            && outcome == &InputTerminalOutcome::Consumed
                    })
                    && witness.completion_boundary
                        == Some(
                            crate::meerkat_machine::dsl::RecoveredRunApplyBoundary::RunCheckpoint,
                        )
                    && witness.recipients.get(owner_input_id)
                        == Some(&InputTerminalOutcome::Consumed),
                RuntimeCompletionAuthorityCorrelation::AbandonedInput {
                    owner_input_id,
                    recipient_input_ids,
                    candidate_digest,
                    completion_input_ids_digest,
                    requires_session_checkpoint,
                } => {
                    owner_input_id == &witness.owner_input_id
                        && candidate_digest == &witness.candidate_digest
                        && completion_input_ids_digest == &witness.completion_input_ids_digest
                        && requires_session_checkpoint == &witness.requires_session_checkpoint
                        && recipient_input_ids.len() == witness.recipients.len()
                        && witness.recipients.iter().all(|(input_id, outcome)| {
                            recipient_input_ids.contains(input_id)
                                && matches!(outcome, InputTerminalOutcome::Abandoned { .. })
                        })
                        && !witness.requires_session_checkpoint
                        && !witness.has_interaction_terminal_outbox
                        && matches!(
                            witness.recipients.get(owner_input_id),
                            Some(InputTerminalOutcome::Abandoned { .. })
                        )
                }
            }
    }

    pub(crate) fn result_class(&self) -> crate::meerkat_machine::dsl::RuntimeCompletionResultClass {
        self.result_class
    }

    pub(crate) fn finalization(
        &self,
    ) -> crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation {
        self.finalization
    }

    #[cfg(test)]
    pub(crate) fn test_completion_batch_witness(
        &self,
        input_ids: Vec<InputId>,
        candidate: crate::input_state::InteractionTerminalCandidate,
    ) -> InputTerminalCompletionAuthorizationWitness {
        use crate::input_state::{
            InputTerminalCompletionBatchKey, interaction_terminal_payload_digest,
        };
        let mut input_ids = input_ids;
        input_ids.sort_by_key(|input_id| input_id.0);
        let owner_input_id = input_ids[0].clone();
        let terminal_outcome = match &candidate {
            crate::input_state::InteractionTerminalCandidate::Cancelled => {
                InputTerminalOutcome::Abandoned {
                    reason: crate::input_state::InputAbandonReason::Cancelled,
                }
            }
            crate::input_state::InteractionTerminalCandidate::RuntimeTerminated { .. } => {
                InputTerminalOutcome::Abandoned {
                    reason: crate::input_state::InputAbandonReason::Destroyed,
                }
            }
            crate::input_state::InteractionTerminalCandidate::MachineTerminalFailure { .. } => {
                InputTerminalOutcome::Abandoned {
                    reason: crate::input_state::InputAbandonReason::NeverExecuted,
                }
            }
            _ => InputTerminalOutcome::Consumed,
        };
        let outcome_unknown_run = match &candidate {
            crate::input_state::InteractionTerminalCandidate::RecoveredBoundaryOutcomeUnknown {
                run_id,
            } => Some(run_id.clone()),
            _ => None,
        };
        InputTerminalCompletionAuthorizationWitness {
            outcome_unknown_run,
            runtime_id: LogicalRuntimeId::new("test-runtime"),
            session_id: self.session_id.clone(),
            agent_runtime_id: self.agent_runtime_id.as_ref().map(|value| value.0.clone()),
            fence_token: self.fence_token.map(|value| value.0),
            runtime_generation: self.runtime_generation.map(|value| value.0),
            runtime_epoch_id: self.runtime_epoch_id.as_ref().map(|value| value.0.clone()),
            owner_input_id: owner_input_id.clone(),
            requires_session_checkpoint: false,
            has_interaction_terminal_outbox: false,
            completion_boundary: None,
            batch_key: match self.run_id.as_ref() {
                Some(run_id) => InputTerminalCompletionBatchKey::Run {
                    run_id: run_id.clone(),
                },
                None => InputTerminalCompletionBatchKey::RuntimeTermination { owner_input_id },
            },
            candidate_digest: interaction_terminal_payload_digest(&candidate)
                .expect("test terminal candidate should serialize"),
            completion_input_ids_digest: interaction_terminal_payload_digest(&input_ids)
                .expect("test terminal recipients should serialize"),
            recipients: input_ids
                .into_iter()
                .map(|input_id| (input_id, terminal_outcome.clone()))
                .collect(),
            cas_profile: crate::store::InputStateBatchCasImplementationProfile::MultiWriter,
            write_fence: None,
        }
    }
}

impl RuntimeCompletionResultAttempt {
    pub(crate) fn class(&self) -> crate::meerkat_machine::dsl::RuntimeCompletionResultClass {
        self.authority.result_class
    }

    #[cfg(test)]
    pub(crate) fn allows(
        &self,
        expected: crate::meerkat_machine::dsl::RuntimeCompletionResultClass,
    ) -> bool {
        self.authority.result_class == expected
    }

    pub(crate) fn realize(self) -> RuntimeCompletionResultRealized {
        RuntimeCompletionResultRealized {
            authority: self.authority,
        }
    }

    pub(crate) fn fail(self) {
        drop(self);
    }

    pub(crate) fn abandon(self) {
        drop(self);
    }
}

impl RuntimeCompletionResultRealized {
    pub(crate) fn session_id(&self) -> &SessionId {
        &self.authority.session_id
    }

    pub(crate) fn agent_runtime_id(&self) -> Option<&crate::meerkat_machine::dsl::AgentRuntimeId> {
        self.authority.agent_runtime_id.as_ref()
    }

    pub(crate) fn fence_token(&self) -> Option<crate::meerkat_machine::dsl::FenceToken> {
        self.authority.fence_token
    }

    pub(crate) fn runtime_generation(&self) -> Option<crate::meerkat_machine::dsl::Generation> {
        self.authority.runtime_generation
    }

    pub(crate) fn runtime_epoch_id(&self) -> Option<&crate::meerkat_machine::dsl::RuntimeEpochId> {
        self.authority.runtime_epoch_id.as_ref()
    }

    pub(crate) fn cleanup_observation(
        &self,
    ) -> crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome {
        self.authority.cleanup_observation
    }
}

#[cfg(test)]
pub(crate) fn test_runtime_completion_authority(
    result_class: crate::meerkat_machine::dsl::RuntimeCompletionResultClass,
    cleanup_observation: crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome,
) -> RuntimeCompletionResultAuthority {
    let finalization = if matches!(
        result_class,
        crate::meerkat_machine::dsl::RuntimeCompletionResultClass::CompletedWithFinalizationFailure
    ) {
        crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Failed
    } else {
        crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded
    };
    RuntimeCompletionResultAuthority::from_generated_effect(
        SessionId::new(),
        Some(crate::meerkat_machine::dsl::AgentRuntimeId::from(
            "test-runtime",
        )),
        Some(crate::meerkat_machine::dsl::FenceToken::from(0)),
        Some(crate::meerkat_machine::dsl::Generation::from(0)),
        None,
        None,
        finalization,
        result_class,
        cleanup_observation,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuntimeLoopBatchSource {
    Queue,
    Steer,
}

impl From<generated_command_capabilities::RuntimeLoopBatchSource> for RuntimeLoopBatchSource {
    fn from(source: generated_command_capabilities::RuntimeLoopBatchSource) -> Self {
        match source {
            generated_command_capabilities::RuntimeLoopBatchSource::Queue => Self::Queue,
            generated_command_capabilities::RuntimeLoopBatchSource::Steer => Self::Steer,
        }
    }
}

impl From<RuntimeLoopBatchSource> for generated_command_capabilities::RuntimeLoopBatchSource {
    fn from(source: RuntimeLoopBatchSource) -> Self {
        match source {
            RuntimeLoopBatchSource::Queue => Self::Queue,
            RuntimeLoopBatchSource::Steer => Self::Steer,
        }
    }
}

#[must_use = "runtime loop batch authority must be consumed by stage authorization"]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AuthorizedRuntimeLoopBatch {
    input_ids: Vec<InputId>,
    source: RuntimeLoopBatchSource,
    generated: generated_command_capabilities::AuthorizedRuntimeLoopBatch,
}

impl AuthorizedRuntimeLoopBatch {
    fn from_generated_plan(
        plan: generated_command_capabilities::RuntimeLoopBatchPlan,
    ) -> Option<Self> {
        let (generated, raw_input_ids, generated_source) = plan.into_parts();
        let input_ids = raw_input_ids
            .into_iter()
            .map(|raw| raw.parse::<uuid::Uuid>().ok().map(InputId::from_uuid))
            .collect::<Option<Vec<_>>>()?;
        if input_ids.is_empty() {
            None
        } else {
            Some(Self {
                input_ids,
                source: generated_source.into(),
                generated,
            })
        }
    }

    pub(crate) fn input_ids(&self) -> &[InputId] {
        &self.input_ids
    }

    pub(crate) fn source(&self) -> RuntimeLoopBatchSource {
        self.source
    }
}

#[cfg(test)]
pub(crate) fn test_authorized_runtime_loop_batch(
    input_ids: Vec<InputId>,
) -> AuthorizedRuntimeLoopBatch {
    test_authorized_runtime_loop_batch_from_source(input_ids, RuntimeLoopBatchSource::Queue)
}

#[cfg(test)]
pub(crate) fn test_authorized_runtime_loop_batch_from_source(
    input_ids: Vec<InputId>,
    source: RuntimeLoopBatchSource,
) -> AuthorizedRuntimeLoopBatch {
    AuthorizedRuntimeLoopBatch {
        input_ids,
        source,
        generated:
            generated_command_capabilities::AuthorizedRuntimeLoopBatch::mint_from_generated_command_plan(),
    }
}

#[must_use = "stage-for-run authority must be consumed by machine_realize_stage_batch"]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AuthorizedStageForRun {
    input_ids: Vec<InputId>,
    run_id: RunId,
    source: RuntimeLoopBatchSource,
    generated: generated_command_capabilities::AuthorizedStageForRun,
}

impl AuthorizedStageForRun {
    fn from_generated_plan(
        run_id: RunId,
        plan: generated_command_capabilities::StageForRunPlan,
    ) -> Option<Self> {
        let (generated, raw_input_ids, generated_source) = plan.into_parts();
        let input_ids = raw_input_ids
            .into_iter()
            .map(|raw| raw.parse::<uuid::Uuid>().ok().map(InputId::from_uuid))
            .collect::<Option<Vec<_>>>()?;
        if input_ids.is_empty() {
            None
        } else {
            Some(Self {
                input_ids,
                run_id,
                source: generated_source.into(),
                generated,
            })
        }
    }

    pub(crate) fn into_parts(self) -> (Vec<InputId>, RunId, RuntimeLoopBatchSource) {
        let Self {
            input_ids,
            run_id,
            source,
            generated: _,
        } = self;
        (input_ids, run_id, source)
    }
}

#[cfg(test)]
pub(crate) fn test_authorized_stage_for_run(
    input_ids: Vec<InputId>,
    run_id: RunId,
) -> AuthorizedStageForRun {
    AuthorizedStageForRun {
        input_ids,
        run_id,
        source: RuntimeLoopBatchSource::Queue,
        generated:
            generated_command_capabilities::AuthorizedStageForRun::mint_from_generated_command_plan(
            ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RuntimeLifecycleProjection {
    pub(crate) phase: RuntimeState,
    pub(crate) current_run_id: Option<RunId>,
    pub(crate) pre_run_phase: Option<RuntimeState>,
}

impl RuntimeLifecycleProjection {
    fn from_authority(authority: &crate::meerkat_machine::dsl::MeerkatMachineAuthority) -> Self {
        Self {
            phase: crate::meerkat_machine::dsl_authority::runtime_phase_from_authority(authority),
            current_run_id: crate::meerkat_machine::dsl_authority::current_run_id_from_authority(
                authority,
            ),
            pre_run_phase: crate::meerkat_machine::dsl_authority::pre_run_phase_from_authority(
                authority,
            ),
        }
    }
}

/// Read-only view over driver-local ingress state. The driver itself owns
/// the DSL and shell metadata; this view just forwards the read accessors
/// needed by callers that used to inspect the deleted `RuntimeIngressAuthority`.
pub(crate) struct IngressView<'a> {
    driver: &'a EphemeralRuntimeDriver,
}

impl IngressView<'_> {
    pub(crate) fn queue(&self) -> Vec<InputId> {
        self.driver.queue_lane()
    }

    pub(crate) fn steer_queue(&self) -> Vec<InputId> {
        self.driver.steer_lane()
    }

    pub(crate) fn durable_steer_order(&self) -> Arc<crate::driver::ephemeral::DurableSteerOrder> {
        self.driver.durable_steer_order()
    }

    /// The steer lane's first input that the machine holds a durable
    /// live-boundary delivery for and that has no live-boundary work running.
    pub(crate) fn durable_steer_waiting_without_work(&self) -> Option<InputId> {
        self.driver.durable_steer_waiting_without_work()
    }

    /// Whether `input_id` may join the current run `run_id` at a live
    /// boundary: inputs of different requesters never share a run, and the
    /// Steer lane is first in, first out across requesters (see
    /// [`EphemeralRuntimeDriver::live_boundary_joins_run_batch`]).
    pub(crate) fn live_boundary_joins_run_batch(&self, input_id: &InputId, run_id: &RunId) -> bool {
        self.driver.live_boundary_joins_run_batch(input_id, run_id)
    }

    pub(crate) fn admission_order(&self) -> Vec<InputId> {
        self.driver.admission_order()
    }

    pub(crate) fn handling_mode(
        &self,
        input_id: &InputId,
    ) -> Option<meerkat_core::types::HandlingMode> {
        self.driver.admitted_handling_mode(input_id)
    }

    /// #338: machine-owned per-input live-interrupt verdict, read from the
    /// admission `RuntimeInputSemantics`. Defaults to `false` when no admission
    /// semantics were recorded for the input.
    pub(crate) fn live_interrupt_required(&self, input_id: &InputId) -> bool {
        self.driver
            .admitted_runtime_semantics(input_id)
            .is_some_and(|semantics| semantics.live_interrupt_required)
    }

    pub(crate) fn runtime_semantics(
        &self,
        input_id: &InputId,
    ) -> Option<crate::ingress_types::RuntimeInputSemantics> {
        self.driver.admitted_runtime_semantics(input_id)
    }

    pub(crate) fn primitive_projection(
        &self,
        input_id: &InputId,
    ) -> Option<crate::ingress_types::RuntimeInputProjection> {
        self.driver.admitted_primitive_projection(input_id)
    }

    pub(crate) fn is_prompt(&self, input_id: &InputId) -> bool {
        self.driver.admitted_is_prompt(input_id)
    }

    pub(crate) fn content_shape(&self, input_id: &InputId) -> Option<ContentShape> {
        self.driver.admitted_content_shape(input_id)
    }

    pub(crate) fn request_id(&self, input_id: &InputId) -> Option<crate::ingress_types::RequestId> {
        self.driver.admitted_request_id(input_id)
    }

    pub(crate) fn reservation_key(
        &self,
        input_id: &InputId,
    ) -> Option<crate::ingress_types::ReservationKey> {
        self.driver.admitted_reservation_key(input_id)
    }

    #[allow(dead_code)]
    pub(crate) fn lifecycle_state(&self, input_id: &InputId) -> Option<InputLifecycleState> {
        self.driver.ingress_lifecycle(input_id)
    }
}

/// Per-session runtime driver entry.
pub(crate) enum DriverEntry {
    Ephemeral(EphemeralRuntimeDriver),
    Persistent(PersistentRuntimeDriver),
}

pub(crate) enum PreparedDestroyLifecycle {
    Ephemeral(EphemeralDriverRollbackSnapshot),
    PersistentFailStop { changed_input_ids: Vec<InputId> },
}

/// Recovery carrier for a terminal transition that mutates the live driver
/// before its durable commit.
///
/// Ephemeral runtimes retain their exact rollback snapshot. Production
/// persistent runtimes deliberately do not: cloning the whole retained
/// ledger, queues, event history, and per-input maps at every turn boundary
/// makes ordinary persistence O(accumulated runtime state). Their shared
/// durability-health gate instead fails the session closed and requires a
/// registration-authorized cold reload from durable truth.
enum TerminalTransitionCheckpoint {
    Ephemeral(EphemeralDriverRollbackSnapshot),
    PersistentFailStop(PersistentTerminalTransitionCancellationGuard),
}

/// Cancellation containment for a persistent terminal transition.
///
/// Terminal paths mutate the live shell before awaiting their atomic durable
/// commit. Async cancellation drops the future without running ordinary error
/// handling, so the guard owns a clone of the shared durability gate and
/// degrades it synchronously unless the exact durable operation completed.
pub(crate) struct PersistentTerminalTransitionCancellationGuard {
    durability_health: Option<DurabilityHealthHandle>,
    operation: &'static str,
    armed: bool,
}

impl PersistentTerminalTransitionCancellationGuard {
    pub(crate) fn new(
        durability_health: Option<DurabilityHealthHandle>,
        operation: &'static str,
    ) -> Self {
        Self {
            durability_health,
            operation,
            armed: true,
        }
    }

    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PersistentTerminalTransitionCancellationGuard {
    fn drop(&mut self) {
        if self.armed
            && let Some(health) = self.durability_health.as_ref()
        {
            health.mark_reload_required(
                self.operation,
                "terminal transition future was dropped before durable completion",
            );
        }
    }
}

impl TerminalTransitionCheckpoint {
    fn complete(self) {
        if let Self::PersistentFailStop(mut guard) = self {
            guard.disarm();
        }
    }

    fn is_persistent(&self) -> bool {
        matches!(self, Self::PersistentFailStop(_))
    }
}

#[must_use = "prepared runless terminal outboxes must be committed or rolled back"]
pub(crate) struct PreparedRunlessInteractionTerminalOutboxes {
    checkpoint: Option<TerminalTransitionCheckpoint>,
    batches: Vec<RunlessTerminalBatch>,
}

/// One input's runless termination, prepared. A termination of one input
/// stages exactly one terminal-completion batch, so its directed owner is
/// that batch's, if any: [`DriverEntry::prepare_sole_runless_runtime_termination`]
/// checks the split before its checkpoint, and nothing else builds one. A
/// termination of several inputs may stage several batches, each with its
/// own directed owner, and publishes them all
/// ([`crate::control_plane::publish_and_resolve_runless_runtime_terminations`]).
#[must_use = "a prepared runless termination must be committed or rolled back"]
pub(crate) struct PreparedSoleRunlessTermination {
    prepared: PreparedRunlessInteractionTerminalOutboxes,
}

impl PreparedSoleRunlessTermination {
    /// Whether the input's terminal is a directed interaction terminal.
    pub(crate) fn is_directed(&self) -> bool {
        self.prepared
            .batches
            .iter()
            .any(RunlessTerminalBatch::is_directed)
    }
}

/// What settling a resumable run committed
/// ([`DriverEntry::settle_resumable_run_with_terminals`]), for the caller to
/// realize once it releases the driver.
#[derive(Debug)]
pub(crate) struct SettledResumableRun {
    /// The run's inputs the settlement abandoned.
    pub(crate) abandoned: Vec<InputId>,
    /// The runtime-termination carriers committed for them.
    pub(crate) batches: Vec<RunlessTerminalBatch>,
    /// The run's own terminal, owed on the session's event stream; none
    /// when the driver names no session.
    pub(crate) terminal: Option<meerkat_core::lifecycle::SettledRunTerminal>,
}

/// The settlement cause a run's terminal names for the reason its inputs
/// were abandoned with.
fn settled_run_cause(
    reason: &crate::input_state::InputAbandonReason,
) -> meerkat_core::lifecycle::SettledRunCause {
    use crate::input_state::InputAbandonReason;
    use meerkat_core::lifecycle::SettledRunCause;
    match reason {
        InputAbandonReason::RequeueExpired => SettledRunCause::RequeueExpired,
        InputAbandonReason::ResumeRefused => SettledRunCause::ResumeRefused,
        _ => SettledRunCause::Cancelled,
    }
}

/// One terminal-completion batch of a runless runtime termination: its
/// recipients, in canonical order, and the owner of its directed interaction
/// terminal outbox batch when any recipient is directed. A termination of
/// more inputs than one batch names
/// ([`crate::input_state::TERMINAL_COMPLETION_BATCH_MAX_INPUTS`]) commits
/// several, all in the one durable commit that terminalizes the inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunlessTerminalBatch {
    input_ids: Vec<InputId>,
    candidate_owner_input_id: Option<InputId>,
}

impl RunlessTerminalBatch {
    pub(crate) fn input_ids(&self) -> &[InputId] {
        &self.input_ids
    }

    pub(crate) fn candidate_owner_input_id(&self) -> Option<&InputId> {
        self.candidate_owner_input_id.as_ref()
    }

    pub(crate) fn is_directed(&self) -> bool {
        self.candidate_owner_input_id.is_some()
    }

    /// The directed owner of the one batch of a termination the test staged
    /// as one batch.
    #[cfg(test)]
    pub(crate) fn only_batch_owner_for_test(batches: Vec<Self>) -> Option<InputId> {
        let [batch]: [Self; 1] = batches.try_into().unwrap_or_else(|batches: Vec<Self>| {
            panic!(
                "expected one terminal-completion batch, got {}",
                batches.len()
            )
        });
        batch.candidate_owner_input_id
    }
}

/// Split one runless termination's recipients into terminal-completion
/// batches: canonical order, at most
/// [`crate::input_state::TERMINAL_COMPLETION_BATCH_MAX_INPUTS`] each. Pure,
/// so a recipient named twice is refused before any checkpoint.
fn runless_termination_batches(
    input_ids: &[InputId],
) -> Result<Vec<Vec<InputId>>, RuntimeDriverError> {
    let canonical = canonical_completion_input_ids(input_ids);
    if canonical.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: "runless runtime termination names an input twice".to_string(),
        });
    }
    Ok(canonical
        .chunks(crate::input_state::TERMINAL_COMPLETION_BATCH_MAX_INPUTS)
        .map(<[InputId]>::to_vec)
        .collect())
}

/// Refuse a terminal-completion recipient set the batch bound refuses before
/// the caller's terminal transition takes its checkpoint. Every failure after
/// a persistent checkpoint fails the session closed, so a set no batch may
/// carry must be refused here, typed, with nothing changed. `input_ids` is the
/// batch, or a set every batch the transition stages is drawn from.
fn validate_terminal_completion_bound(input_ids: &[InputId]) -> Result<(), RuntimeDriverError> {
    let bound = crate::input_state::TERMINAL_COMPLETION_BATCH_MAX_INPUTS;
    if input_ids.len() > bound {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: format!(
                "terminal completion recipient batch names {} inputs; a batch names at most {bound}",
                input_ids.len()
            ),
        });
    }
    if input_ids
        .iter()
        .collect::<std::collections::HashSet<_>>()
        .len()
        != input_ids.len()
    {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: "terminal completion recipient batch contains duplicate inputs".to_string(),
        });
    }
    Ok(())
}

pub(crate) struct PreparedDestroy {
    pub(crate) report: DestroyReport,
    pub(crate) lifecycle: PreparedDestroyLifecycle,
}

impl DriverEntry {
    /// How long a runtime loop over this driver waits for its boundary
    /// commits and run terminalizations: the store's declared commit outcome
    /// deadline, with the session durability health a missed deadline
    /// degrades. `None` for an ephemeral driver, a persistent driver without
    /// durability health, or a store whose commits cannot stall.
    pub(crate) fn runtime_loop_commit_deadline(
        &self,
    ) -> Option<crate::runtime_loop::RuntimeLoopCommitDeadline> {
        match self {
            DriverEntry::Ephemeral(_) => None,
            DriverEntry::Persistent(driver) => driver.runtime_loop_commit_deadline(),
        }
    }

    /// The shared durability health of this driver's session, which a failed
    /// or unreconciled durable write degrades. `None` for an ephemeral driver
    /// or a persistent driver without durability health.
    pub(crate) fn durability_health_handle(&self) -> Option<DurabilityHealthHandle> {
        match self {
            DriverEntry::Ephemeral(_) => None,
            DriverEntry::Persistent(driver) => driver.durability_health_handle(),
        }
    }

    pub(crate) fn shell_driver_mut(&mut self) -> &mut EphemeralRuntimeDriver {
        match self {
            DriverEntry::Ephemeral(driver) => driver,
            DriverEntry::Persistent(driver) => driver.inner_mut(),
        }
    }

    pub(crate) fn shell_driver(&self) -> &EphemeralRuntimeDriver {
        match self {
            DriverEntry::Ephemeral(driver) => driver,
            DriverEntry::Persistent(driver) => driver.inner_ref(),
        }
    }

    pub(crate) fn bind_scoped_context_within(
        &mut self,
        binding: String,
        scope: String,
        generation: u64,
        within: impl FnOnce(&mut dyn FnMut()) -> Result<(), RuntimeDriverError>,
    ) -> Result<(), RuntimeDriverError> {
        self.shell_driver_mut()
            .bind_scoped_context_within(binding, scope, generation, within)
    }

    /// Whether the session document is currently bound to exactly `binding`
    /// at `generation`.
    pub(crate) fn scoped_context_is(&mut self, binding: &str, generation: u64) -> bool {
        self.shell_driver_mut().with_dsl_state(|state| {
            state.scoped_context_binding.as_deref() == Some(binding)
                && state.scoped_context_generation == generation
        })
    }

    pub(crate) fn retire_scoped_context(
        &mut self,
        generation: u64,
    ) -> Result<(), RuntimeDriverError> {
        self.shell_driver_mut().retire_scoped_context(generation)
    }

    fn stage_interaction_terminal_outboxes(
        &mut self,
        outboxes: Vec<crate::input_state::InteractionTerminalOutbox>,
    ) -> Result<(), RuntimeDriverError> {
        let ledger = self.shell_driver_mut().ledger_mut();
        for outbox in outboxes {
            outbox.validate().map_err(RuntimeDriverError::Internal)?;
            let input_id = outbox.input_id.clone();
            let state = ledger.get_mut(&input_id).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "directed terminal outbox input {} disappeared before commit",
                    outbox.input_id
                ))
            })?;
            match state.interaction_terminal_outbox.as_ref() {
                Some(existing)
                    if existing.interaction_id == outbox.interaction_id
                        && existing.batch_ordinal == outbox.batch_ordinal
                        && existing.batch_key == outbox.batch_key
                        && existing.candidate_owner_input_id == outbox.candidate_owner_input_id
                        && existing.candidate_digest == outbox.candidate_digest
                        && existing.completion_input_ids_digest
                            == outbox.completion_input_ids_digest =>
                {
                    // Exact boundary-commit retry: preserve any later
                    // finalized/publication facts already attached.
                }
                Some(_) => {
                    return Err(RuntimeDriverError::ValidationFailed {
                        reason: format!(
                            "directed terminal outbox identity/payload conflict for input {}",
                            outbox.input_id
                        ),
                    });
                }
                None => state.interaction_terminal_outbox = Some(outbox),
            }
            ledger.refresh_pending_terminal_owner(&input_id);
        }
        Ok(())
    }

    fn stage_input_terminal_completion_batch(
        &mut self,
        scope: InteractionTerminalBatchScope<'_>,
        input_ids: &[InputId],
        candidate: crate::input_state::InteractionTerminalCandidate,
        requires_session_checkpoint: bool,
    ) -> Result<StagedInputTerminalCompletionBatch, RuntimeDriverError> {
        let completions = build_input_terminal_completion_rows(
            scope,
            input_ids,
            candidate,
            requires_session_checkpoint,
        )?;
        let completion_input_ids = completions
            .iter()
            .map(|completion| completion.input_id.clone())
            .collect::<Vec<_>>();
        let ledger = self.shell_driver_mut().ledger_mut();
        let mut missing = Vec::new();
        // Validate the entire batch before writing its first row. In
        // particular, a later 0.8.10 evidence hole must not leave an earlier
        // row staged in a persistent fail-stop driver.
        for completion in completions {
            let input_id = &completion.input_id;
            let state = ledger.get(input_id).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "terminal completion input {input_id} disappeared before commit"
                ))
            })?;
            if state.terminal_completion_unavailable {
                return Err(RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: format!(
                        "0.8.10 terminal input {input_id} has no exact completion evidence"
                    ),
                });
            }
            if let Some(existing) = state.terminal_completion.as_ref() {
                existing
                    .validate_row()
                    .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
                if existing.input_id == completion.input_id
                    && existing.batch_ordinal == completion.batch_ordinal
                    && existing.batch_key == completion.batch_key
                    && existing.owner_input_id == completion.owner_input_id
                    && existing.candidate_digest == completion.candidate_digest
                    && existing.completion_input_ids_digest
                        == completion.completion_input_ids_digest
                    && existing.requires_session_checkpoint
                        == completion.requires_session_checkpoint
                {
                    // Exact retry: preserve a later finalized receipt.
                    continue;
                }
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: format!(
                        "terminal completion identity/payload conflict for input {input_id}"
                    ),
                });
            }
            missing.push(completion);
        }
        for completion in missing {
            let input_id = completion.input_id.clone();
            let state = ledger.get_mut(&input_id).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "terminal completion input {input_id} disappeared before commit"
                ))
            })?;
            state.terminal_completion = Some(completion);
            ledger.refresh_pending_terminal_owner(&input_id);
        }
        self.input_terminal_completion_batch_witness(&completion_input_ids)
    }

    fn input_terminal_completion_batch_witness(
        &self,
        input_ids: &[InputId],
    ) -> Result<StagedInputTerminalCompletionBatch, RuntimeDriverError> {
        let mut rows = input_ids
            .iter()
            .map(|input_id| {
                self.as_driver()
                    .stored_input_state(input_id)
                    .and_then(|stored| stored.state.terminal_completion)
                    .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "terminal completion batch witness lost recipient row {input_id}"
                        ),
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        rows.sort_by_key(|row| row.batch_ordinal);
        let owner = crate::input_state::validate_input_terminal_completion_batch(&rows)
            .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
        let persisted_input_ids = owner.completion_input_ids.clone().ok_or_else(|| {
            RuntimeDriverError::RecoveryCorruption {
                reason: "terminal completion batch witness owner lost recipients".to_string(),
            }
        })?;
        if persisted_input_ids != canonical_completion_input_ids(input_ids) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason:
                    "terminal completion batch witness recipients differ from the requested batch"
                        .to_string(),
            });
        }
        Ok(StagedInputTerminalCompletionBatch {
            input_ids: persisted_input_ids,
            owner_input_id: owner.owner_input_id.clone(),
            batch_key: owner.batch_key.clone(),
            candidate_digest: owner.candidate_digest.clone(),
            completion_input_ids_digest: owner.completion_input_ids_digest.clone(),
        })
    }

    fn terminal_completion_recipients_for_outbox_owner(
        &self,
        outbox_owner_input_id: &InputId,
        candidate_digest: &str,
        completion_input_ids_digest: &str,
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        Ok(self
            .linked_terminal_completion_for_outbox_owner(
                outbox_owner_input_id,
                candidate_digest,
                completion_input_ids_digest,
            )?
            .input_ids)
    }

    /// Resolve the single [`crate::input_state::InputTerminalCompletion`]
    /// batch that owns the candidate and recipient set for one directed
    /// terminal outbox owner. This is the only read path for either payload;
    /// the outbox itself carries digests and receipt state only.
    fn linked_terminal_completion_for_outbox_owner(
        &self,
        outbox_owner_input_id: &InputId,
        candidate_digest: &str,
        completion_input_ids_digest: &str,
    ) -> Result<LinkedTerminalCompletionBatch, RuntimeDriverError> {
        let linked_completion = self
            .as_driver()
            .stored_input_state(outbox_owner_input_id)
            .and_then(|stored| stored.state.terminal_completion)
            .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "interaction terminal owner {outbox_owner_input_id} lost its terminal-completion link"
                ),
            })?;
        let completion_owner = self
            .as_driver()
            .stored_input_state(&linked_completion.owner_input_id)
            .and_then(|stored| stored.state.terminal_completion)
            .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "interaction terminal owner {outbox_owner_input_id} points to missing terminal-completion owner {}",
                    linked_completion.owner_input_id
                ),
            })?;
        let input_ids = completion_owner
            .completion_input_ids
            .clone()
            .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "interaction terminal owner {outbox_owner_input_id} cannot recover its completion recipients"
                ),
            })?;
        let witness = self.input_terminal_completion_batch_witness(&input_ids)?;
        if witness.owner_input_id != completion_owner.owner_input_id
            || witness.candidate_digest != candidate_digest
            || witness.completion_input_ids_digest != completion_input_ids_digest
        {
            return Err(RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "interaction terminal owner {outbox_owner_input_id} disagrees with its terminal-completion batch"
                ),
            });
        }
        Ok(LinkedTerminalCompletionBatch {
            input_ids: witness.input_ids,
            owner_input_id: completion_owner.owner_input_id,
            batch_key: completion_owner.batch_key,
            candidate: completion_owner.candidate,
        })
    }

    /// Same as [`Self::linked_terminal_completion_for_outbox_owner`], plus the
    /// fail-closed containment invariant for the whole directed batch: every
    /// directed outbox row must name an input that the linked completion batch
    /// actually addresses. Containment is a subset, not equality, because
    /// nondirected recipients are completion-only and own no outbox row.
    fn linked_terminal_completion_for_outbox_batch(
        &self,
        outboxes: &[crate::input_state::InteractionTerminalOutbox],
    ) -> Result<LinkedTerminalCompletionBatch, RuntimeDriverError> {
        let owner = outboxes.first().ok_or_else(|| {
            RuntimeDriverError::Internal(
                "interaction terminal batch lookup received no rows".to_string(),
            )
        })?;
        let linked = self.linked_terminal_completion_for_outbox_owner(
            &owner.candidate_owner_input_id,
            &owner.candidate_digest,
            &owner.completion_input_ids_digest,
        )?;
        for outbox in outboxes {
            linked
                .validate_outbox_link(outbox)
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
        }
        Ok(linked)
    }

    fn terminal_completion_recipients_for_outbox_batch(
        &self,
        outboxes: &[crate::input_state::InteractionTerminalOutbox],
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        Ok(self
            .linked_terminal_completion_for_outbox_batch(outboxes)?
            .input_ids)
    }

    /// Resolve the exact candidate for one directed batch, failing closed when
    /// the single completion owner no longer carries it.
    fn linked_terminal_candidate_for_outbox_batch(
        &self,
        outboxes: &[crate::input_state::InteractionTerminalOutbox],
    ) -> Result<
        (
            Vec<InputId>,
            crate::input_state::InteractionTerminalCandidate,
        ),
        RuntimeDriverError,
    > {
        let LinkedTerminalCompletionBatch {
            input_ids,
            owner_input_id,
            candidate,
            ..
        } = self.linked_terminal_completion_for_outbox_batch(outboxes)?;
        let candidate = candidate.ok_or_else(|| {
            RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "terminal-completion owner {owner_input_id} lost the single durable candidate its directed batch publishes"
                ),
            }
        })?;
        crate::input_state::validate_interaction_terminal_outbox_batch_against_candidate(
            outboxes, &candidate,
        )
        .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
        Ok((input_ids, candidate))
    }

    /// Stage one runless runtime termination into the same in-memory ledger
    /// snapshot that the caller will terminalize and persist. The recipients
    /// split into terminal-completion batches of at most
    /// [`crate::input_state::TERMINAL_COMPLETION_BATCH_MAX_INPUTS`], in
    /// canonical order, before the checkpoint; each batch's canonical owner
    /// input is its durable group key, and its directed recipients get their
    /// own outbox batch. No synthetic run identity is minted for
    /// queued/staged inputs that never ran. Every batch is staged under the
    /// one checkpoint, and the caller's one durable commit persists them all.
    pub(crate) fn prepare_runless_runtime_terminated_interaction_outboxes(
        &mut self,
        input_ids: &[InputId],
        reason: String,
    ) -> Result<PreparedRunlessInteractionTerminalOutboxes, RuntimeDriverError> {
        if input_ids.is_empty() {
            return Ok(PreparedRunlessInteractionTerminalOutboxes {
                checkpoint: None,
                batches: Vec::new(),
            });
        }
        let recipient_batches = runless_termination_batches(input_ids)?;
        let checkpoint = self.begin_terminal_transition("runless_terminal_preparation")?;
        let mut batches = Vec::with_capacity(recipient_batches.len());
        for batch_input_ids in recipient_batches {
            match self.stage_runless_terminal_batch(
                &batch_input_ids,
                crate::input_state::InteractionTerminalCandidate::RuntimeTerminated {
                    reason: reason.clone(),
                },
                None,
            ) {
                Ok(candidate_owner_input_id) => batches.push(RunlessTerminalBatch {
                    input_ids: batch_input_ids,
                    candidate_owner_input_id,
                }),
                Err((operation, error)) => {
                    return Err(self.fail_terminal_transition(checkpoint, operation, error));
                }
            }
        }
        Ok(PreparedRunlessInteractionTerminalOutboxes {
            checkpoint: Some(checkpoint),
            batches,
        })
    }

    /// Stage, under the caller's checkpoint, the runless batches of a
    /// predecessor settlement's sweep, which its one durable commit persists:
    /// the runtime termination of `ended` with `reason`, and, for each run
    /// of `answered`, the outcome-unknown answer to the inputs that run
    /// consumed at a recovered boundary that staged no receipt. Each set
    /// splits into batches of at most
    /// [`crate::input_state::TERMINAL_COMPLETION_BATCH_MAX_INPUTS`] in
    /// canonical order, and every directed recipient gets its outbox, placed
    /// by `unplaced_owner` while the driver's own authority is unplaced. An
    /// input never sits in two batches.
    pub(crate) fn prepare_predecessor_settlement_terminals(
        &mut self,
        ended: &[InputId],
        reason: String,
        answered: &[(RunId, Vec<InputId>)],
        unplaced_owner: Option<&crate::input_state::InteractionTerminalPlacement>,
    ) -> Result<PreparedRunlessInteractionTerminalOutboxes, RuntimeDriverError> {
        let mut groups = Vec::new();
        for batch_input_ids in runless_termination_batches(ended)? {
            groups.push((
                batch_input_ids,
                crate::input_state::InteractionTerminalCandidate::RuntimeTerminated {
                    reason: reason.clone(),
                },
            ));
        }
        for (run_id, input_ids) in answered {
            for batch_input_ids in runless_termination_batches(input_ids)? {
                groups.push((
                    batch_input_ids,
                    crate::input_state::InteractionTerminalCandidate::RecoveredBoundaryOutcomeUnknown {
                        run_id: run_id.clone(),
                    },
                ));
            }
        }
        let mut seen = std::collections::HashSet::new();
        if groups
            .iter()
            .flat_map(|(input_ids, _)| input_ids.iter())
            .any(|input_id| !seen.insert(input_id.clone()))
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "a predecessor settlement's terminals name an input twice".to_string(),
            });
        }
        if groups.is_empty() {
            return Ok(PreparedRunlessInteractionTerminalOutboxes {
                checkpoint: None,
                batches: Vec::new(),
            });
        }
        let checkpoint =
            self.begin_terminal_transition("predecessor_settlement_terminal_preparation")?;
        let mut batches = Vec::with_capacity(groups.len());
        for (batch_input_ids, candidate) in groups {
            match self.stage_runless_terminal_batch(&batch_input_ids, candidate, unplaced_owner) {
                Ok(candidate_owner_input_id) => batches.push(RunlessTerminalBatch {
                    input_ids: batch_input_ids,
                    candidate_owner_input_id,
                }),
                Err((operation, error)) => {
                    return Err(self.fail_terminal_transition(checkpoint, operation, error));
                }
            }
        }
        Ok(PreparedRunlessInteractionTerminalOutboxes {
            checkpoint: Some(checkpoint),
            batches,
        })
    }

    /// Stage one runless terminal-completion batch with `candidate` (a
    /// runtime termination or an outcome-unknown answer) and, for its
    /// directed recipients, its outbox batch. Returns the directed outbox
    /// owner, or the failed step with its error for the caller's checkpoint.
    fn stage_runless_terminal_batch(
        &mut self,
        input_ids: &[InputId],
        candidate: crate::input_state::InteractionTerminalCandidate,
        unplaced_owner: Option<&crate::input_state::InteractionTerminalPlacement>,
    ) -> Result<Option<InputId>, (&'static str, RuntimeDriverError)> {
        let completion_batch = self
            .stage_input_terminal_completion_batch(
                InteractionTerminalBatchScope::RuntimeTermination,
                input_ids,
                candidate.clone(),
                false,
            )
            .map_err(|error| ("runless_terminal_completion_batch_stage", error))?;
        if let Some(candidate_owner_input_id) = self
            .existing_exact_runless_terminal_batch(input_ids, &candidate)
            .map_err(|error| ("runless_terminal_batch_validation", error))?
        {
            return Ok(Some(candidate_owner_input_id));
        }
        let outboxes = authorized_staged_directed_terminal_outboxes_placed(
            self,
            input_ids,
            &completion_batch,
            unplaced_owner,
        )
        .map_err(|error| ("runless_terminal_outbox_authorization", error))?;
        let candidate_owner_input_id = outboxes
            .first()
            .map(|outbox| outbox.candidate_owner_input_id.clone());
        self.stage_interaction_terminal_outboxes(outboxes)
            .map_err(|error| ("runless_terminal_outbox_stage", error))?;
        Ok(candidate_owner_input_id)
    }

    /// Whether any currently non-terminal input requires an Interaction
    /// terminal publication capability before it may be abandoned.
    ///
    /// Unregister uses this as a pre-Draining guard. Once generated Draining
    /// is visible, attaching a missing executor publisher is forbidden, so
    /// discovering this requirement only during terminalization would create
    /// an unrecoverable teardown trap.
    pub(crate) fn active_inputs_require_terminal_publication(
        &self,
    ) -> Result<bool, RuntimeDriverError> {
        for input_id in self.as_driver().active_input_ids() {
            let stored = self
                .as_driver()
                .stored_input_state(&input_id)
                .ok_or_else(|| {
                    RuntimeDriverError::Internal(format!(
                        "active input {input_id} disappeared while checking terminal publication capability"
                    ))
                })?;
            if let Some(input) = stored.state.persisted_input.as_ref()
                && let Some(interaction_id) = crate::input::validated_directed_interaction_id(input)
                    .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?
            {
                if input_id.0 != interaction_id.0 {
                    return Err(RuntimeDriverError::ValidationFailed {
                        reason: "directed terminal input/interaction identity mismatch".to_string(),
                    });
                }
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn existing_exact_runless_terminal_batch(
        &self,
        input_ids: &[InputId],
        candidate: &crate::input_state::InteractionTerminalCandidate,
    ) -> Result<Option<InputId>, RuntimeDriverError> {
        use crate::input_state::{
            InteractionTerminalBatchKey, InteractionTerminalOutboxPhase,
            validate_interaction_terminal_outbox_batch_shape,
            validate_unpublished_interaction_terminal_outbox_batch,
        };

        let candidate_digest = crate::input_state::interaction_terminal_payload_digest(candidate)
            .map_err(RuntimeDriverError::Internal)?;

        let mut grouped = std::collections::HashMap::<
            InteractionTerminalBatchKey,
            Vec<crate::input_state::InteractionTerminalOutbox>,
        >::new();
        for input_id in input_ids {
            let Some(outbox) = self
                .as_driver()
                .stored_input_state(input_id)
                .and_then(|stored| stored.state.interaction_terminal_outbox)
            else {
                continue;
            };
            if matches!(
                outbox.batch_key,
                InteractionTerminalBatchKey::RuntimeTermination { .. }
            ) {
                grouped
                    .entry(outbox.batch_key.clone())
                    .or_default()
                    .push(outbox);
            }
        }

        let requested = input_ids.iter().collect::<std::collections::HashSet<_>>();
        let mut exact_owner = None;
        for mut outboxes in grouped.into_values() {
            outboxes.sort_by_key(|outbox| outbox.batch_ordinal);
            validate_interaction_terminal_outbox_batch_shape(&outboxes)
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
            let published = outboxes
                .iter()
                .filter(|outbox| {
                    matches!(
                        outbox.phase,
                        InteractionTerminalOutboxPhase::Published { .. }
                    )
                })
                .count();
            if published == outboxes.len() {
                continue;
            }
            if published != 0 {
                return Err(RuntimeDriverError::RecoveryCorruption {
                    reason: "pending runless terminal lookup found a partially published batch"
                        .to_string(),
                });
            }
            validate_unpublished_interaction_terminal_outbox_batch(&outboxes)
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
            let owner = &outboxes[0];
            let linked = self.linked_terminal_completion_for_outbox_batch(&outboxes)?;
            let persisted_completion_input_ids = linked.input_ids;
            let exact_candidate = linked.candidate.as_ref().is_some_and(|existing| {
                crate::input_state::interaction_terminal_payload_digest(existing)
                    .is_ok_and(|existing_digest| existing_digest == candidate_digest)
            });
            let exact_recipients = persisted_completion_input_ids == input_ids;
            let overlaps_requested = persisted_completion_input_ids
                .iter()
                .any(|input_id| requested.contains(input_id));

            if exact_recipients && exact_candidate {
                if exact_owner
                    .replace(owner.candidate_owner_input_id.clone())
                    .is_some()
                {
                    return Err(RuntimeDriverError::RecoveryCorruption {
                        reason: "multiple pending runless terminal batches matched one exact termination"
                            .to_string(),
                    });
                }
            } else if overlaps_requested {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: "pending runless terminal batch overlaps the requested termination without matching it exactly"
                        .to_string(),
                });
            }
        }
        Ok(exact_owner)
    }

    fn stored_interaction_terminal_batch_for_owner(
        &self,
        candidate_owner_input_id: &InputId,
    ) -> Result<Vec<crate::input_state::StoredInputState>, RuntimeDriverError> {
        let owner = self
            .as_driver()
            .stored_input_state(candidate_owner_input_id)
            .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "interaction terminal owner {candidate_owner_input_id} lost its input row"
                ),
            })?;
        let owner_outbox = owner
            .state
            .interaction_terminal_outbox
            .as_ref()
            .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "interaction terminal owner {candidate_owner_input_id} lost its outbox"
                ),
            })?;
        if owner_outbox.candidate_owner_input_id != *candidate_owner_input_id
            || owner_outbox.input_id != *candidate_owner_input_id
        {
            return Err(RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "interaction terminal owner {candidate_owner_input_id} is not its batch's canonical candidate owner"
                ),
            });
        }
        let completion_input_ids = self.terminal_completion_recipients_for_outbox_owner(
            candidate_owner_input_id,
            &owner_outbox.candidate_digest,
            &owner_outbox.completion_input_ids_digest,
        )?;
        if completion_input_ids.is_empty()
            || completion_input_ids.len() > crate::input_state::TERMINAL_COMPLETION_BATCH_MAX_INPUTS
        {
            return Err(RuntimeDriverError::RecoveryCorruption {
                reason: "interaction terminal owner carries an invalid recipient batch size"
                    .to_string(),
            });
        }
        let mut directed = Vec::new();
        for input_id in &completion_input_ids {
            let stored = self
                .as_driver()
                .stored_input_state(input_id)
                .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "interaction terminal batch lost recipient input row {input_id}"
                    ),
                })?;
            if stored
                .state
                .interaction_terminal_outbox
                .as_ref()
                .is_some_and(|outbox| outbox.candidate_owner_input_id == *candidate_owner_input_id)
            {
                directed.push(stored);
            }
        }
        if directed.is_empty()
            || directed.len() > crate::input_state::TERMINAL_COMPLETION_BATCH_MAX_INPUTS
        {
            return Err(RuntimeDriverError::RecoveryCorruption {
                reason: "interaction terminal batch has an invalid directed recipient count"
                    .to_string(),
            });
        }
        directed.sort_by_key(|stored| {
            stored
                .state
                .interaction_terminal_outbox
                .as_ref()
                .map(|outbox| outbox.batch_ordinal)
                .unwrap_or(u16::MAX)
        });
        Ok(directed)
    }

    /// Prepare the runless termination of one input: its one
    /// terminal-completion batch and, when the input is directed, that
    /// batch's interaction terminal outbox. A split into any other number of
    /// batches is refused, typed, before the checkpoint.
    pub(crate) fn prepare_sole_runless_runtime_termination(
        &mut self,
        input_id: &InputId,
        reason: String,
    ) -> Result<PreparedSoleRunlessTermination, RuntimeDriverError> {
        let input_ids = std::slice::from_ref(input_id);
        let batches = runless_termination_batches(input_ids)?.len();
        if batches != 1 {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "the runless termination of input {input_id} split into {batches} terminal-completion batches"
                ),
            });
        }
        let prepared =
            self.prepare_runless_runtime_terminated_interaction_outboxes(input_ids, reason)?;
        Ok(PreparedSoleRunlessTermination { prepared })
    }

    /// Commit one input's prepared termination; its directed owner, when the
    /// input is directed.
    pub(crate) fn commit_prepared_sole_runless_termination(
        prepared: PreparedSoleRunlessTermination,
    ) -> Option<InputId> {
        Self::commit_prepared_runless_interaction_terminal_outboxes(prepared.prepared)
            .into_iter()
            .find_map(|batch| batch.candidate_owner_input_id)
    }

    pub(crate) fn rollback_prepared_sole_runless_termination(
        &mut self,
        prepared: PreparedSoleRunlessTermination,
    ) {
        self.rollback_prepared_runless_interaction_terminal_outboxes(prepared.prepared);
    }

    /// Complete a preparation whose durable commit landed, and hand back
    /// every batch it staged for publication.
    pub(crate) fn commit_prepared_runless_interaction_terminal_outboxes(
        prepared: PreparedRunlessInteractionTerminalOutboxes,
    ) -> Vec<RunlessTerminalBatch> {
        let PreparedRunlessInteractionTerminalOutboxes {
            checkpoint,
            batches,
        } = prepared;
        if let Some(checkpoint) = checkpoint {
            checkpoint.complete();
        }
        batches
    }

    pub(crate) fn rollback_prepared_runless_interaction_terminal_outboxes(
        &mut self,
        prepared: PreparedRunlessInteractionTerminalOutboxes,
    ) {
        if let Some(checkpoint) = prepared.checkpoint {
            let persistent_fail_stop = checkpoint.is_persistent();
            let error = self.fail_terminal_transition(
                checkpoint,
                "runless_terminal_preparation_rollback",
                RuntimeDriverError::Internal(
                    "prepared runless terminal outboxes were rolled back before durable commit"
                        .to_string(),
                ),
            );
            if persistent_fail_stop {
                tracing::warn!(
                    error = %error,
                    "persistent runless terminal preparation rolled back; cold reload required"
                );
            }
        }
    }

    pub(crate) fn interaction_terminal_batch_for_owner(
        &self,
        candidate_owner_input_id: &InputId,
    ) -> Result<(Vec<InputId>, Vec<meerkat_core::interaction::InteractionId>), RuntimeDriverError>
    {
        let mut outboxes = self
            .stored_interaction_terminal_batch_for_owner(candidate_owner_input_id)?
            .into_iter()
            .filter_map(|stored| stored.state.interaction_terminal_outbox)
            .filter(|outbox| &outbox.candidate_owner_input_id == candidate_owner_input_id)
            .collect::<Vec<_>>();
        if outboxes.is_empty()
            || outboxes.len() > crate::input_state::TERMINAL_COMPLETION_BATCH_MAX_INPUTS
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "interaction terminal owner {candidate_owner_input_id} names invalid batch size {}",
                    outboxes.len()
                ),
            });
        }
        outboxes.sort_by_key(|outbox| outbox.batch_ordinal);
        crate::input_state::validate_unpublished_interaction_terminal_outbox_batch(&outboxes)
            .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
        let completion_input_ids =
            self.terminal_completion_recipients_for_outbox_batch(&outboxes)?;
        let mut interaction_ids = std::collections::BTreeSet::new();
        for outbox in &outboxes {
            self.validate_interaction_outbox_owner_binding(outbox)?;
            if outbox.candidate_owner_input_id != *candidate_owner_input_id
                || !matches!(
                    outbox.phase,
                    crate::input_state::InteractionTerminalOutboxPhase::Candidate
                        | crate::input_state::InteractionTerminalOutboxPhase::Finalized { .. }
                )
            {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: format!(
                        "interaction terminal owner {candidate_owner_input_id} does not name an unpublished runtime-termination batch"
                    ),
                });
            }
            if !interaction_ids.insert(outbox.interaction_id.0) {
                return Err(RuntimeDriverError::RecoveryCorruption {
                    reason: "interaction terminal batch repeats input/interaction identity"
                        .to_string(),
                });
            }
        }
        Ok((
            completion_input_ids,
            outboxes
                .iter()
                .map(|outbox| outbox.interaction_id)
                .collect(),
        ))
    }

    /// Rebind one exact unpublished terminal batch to the driver's current
    /// generated runtime owner before an immediate control-plane publication.
    /// The realization is exact-CAS fenced, so a concurrent higher owner wins
    /// without allowing this driver to overwrite it.
    pub(crate) async fn adopt_interaction_terminal_batch_for_owner(
        &mut self,
        candidate_owner_input_id: &InputId,
    ) -> Result<(), RuntimeDriverError> {
        // Normalize any released-0.8.31 duplication first: the adoption CAS
        // rewrites these rows, and a rewrite that dropped the legacy candidate
        // before it reached the single completion owner would lose the only
        // remaining copy.
        self.repair_released_0831_terminal_carriers_for_owner(candidate_owner_input_id)
            .await?;
        let mut outboxes = self
            .stored_interaction_terminal_batch_for_owner(candidate_owner_input_id)?
            .into_iter()
            .filter_map(|stored| stored.state.interaction_terminal_outbox)
            .filter(|outbox| &outbox.candidate_owner_input_id == candidate_owner_input_id)
            .collect::<Vec<_>>();
        outboxes.sort_by_key(|outbox| outbox.batch_ordinal);
        crate::input_state::validate_unpublished_interaction_terminal_outbox_batch(&outboxes)
            .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
        self.linked_terminal_completion_for_outbox_batch(&outboxes)?;
        let adoption = self.authorize_interaction_terminal_outbox_adoption(&outboxes)?;
        self.realize_interaction_terminal_outbox_adoption(adoption)
            .await
    }

    /// One-way normalization of the exact released-0.8.31 durable shape for
    /// one directed batch.
    ///
    /// 0.8.31 wrote both the shared candidate and the completion recipient
    /// vector onto `InteractionTerminalOutbox` in addition to
    /// `InputTerminalCompletion`, including the crash window where the
    /// completion was already `Finalized` with `candidate: None` while the
    /// outbox still held the legacy candidate. This binary keeps exactly one
    /// live authority, so the legacy copies are moved into the completion
    /// owner (when it lost its candidate) and then dropped, atomically, by the
    /// same exact input-state CAS that every other terminal transition uses.
    ///
    /// This runs only from the existing adoption entry points, so it does not
    /// change how often startup/teardown repair is triggered.
    async fn repair_released_0831_terminal_carriers_for_owner(
        &mut self,
        candidate_owner_input_id: &InputId,
    ) -> Result<(), RuntimeDriverError> {
        let batch = self.stored_interaction_terminal_batch_for_owner(candidate_owner_input_id)?;
        self.repair_released_0831_terminal_carriers(&batch).await
    }

    async fn repair_released_0831_terminal_carriers(
        &mut self,
        rows: &[crate::input_state::StoredInputState],
    ) -> Result<(), RuntimeDriverError> {
        // Only the ordinal-zero candidate owner could ever carry the released
        // duplicates, so each repair unit is at most two rows (the outbox row
        // plus its completion owner). Committing one unit per CAS keeps every
        // batch far under the exact input-state CAS bound while preserving the
        // atomicity that matters: the candidate reaches its new single owner
        // in the same transaction that drops the old copy.
        let legacy_input_ids: Vec<InputId> = rows
            .iter()
            .filter(|stored| {
                stored
                    .state
                    .interaction_terminal_outbox
                    .as_ref()
                    .is_some_and(
                        crate::input_state::InteractionTerminalOutbox::has_released_0831_carriers,
                    )
            })
            .map(|stored| stored.state.input_id.clone())
            .collect();
        for input_id in legacy_input_ids {
            // Re-derive from the live shell: an earlier unit in this loop may
            // already have rewritten a shared completion owner.
            let Some(unit) = self.released_0831_normalization_unit(&input_id)? else {
                continue;
            };
            let replacements = unit
                .normalized
                .into_iter()
                .map(|replacement| {
                    crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(
                        replacement,
                    )
                    .map_err(RuntimeDriverError::Internal)
                })
                .collect::<Result<Vec<_>, _>>()?;
            self.commit_interaction_terminal_outbox_replacements(
                &unit.current,
                replacements,
                "released 0.8.31 terminal carrier normalization lost the exact durable CAS",
            )
            .await?;
        }
        Ok(())
    }

    /// Derive every normalization unit implied by the released-0.8.31 carriers
    /// in `rows`, without mutating or persisting anything.
    fn released_0831_normalization_units(
        &self,
        rows: &[crate::input_state::StoredInputState],
    ) -> Result<Vec<Released0831NormalizationUnit>, RuntimeDriverError> {
        let mut units = Vec::new();
        for stored in rows {
            if !stored
                .state
                .interaction_terminal_outbox
                .as_ref()
                .is_some_and(
                    crate::input_state::InteractionTerminalOutbox::has_released_0831_carriers,
                )
            {
                continue;
            }
            if let Some(unit) = self.released_0831_normalization_unit(&stored.state.input_id)? {
                units.push(unit);
            }
        }
        Ok(units)
    }

    /// The exact successor image one legacy directed outbox row and its linked
    /// completion owner must reach.
    ///
    /// This derivation is pure: it reads the live shell and returns images, so
    /// the repair CAS and [`Self::reconcile_durable_interaction_terminal_phase`]
    /// agree byte for byte on what "already normalized" means. `None` means
    /// the row carries no released duplicate and needs no successor.
    fn released_0831_normalization_unit(
        &self,
        input_id: &InputId,
    ) -> Result<Option<Released0831NormalizationUnit>, RuntimeDriverError> {
        let current = self
            .as_driver()
            .stored_input_state(input_id)
            .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: format!("released 0.8.31 terminal repair lost input row {input_id}"),
            })?;
        let mut replacement = current.clone();
        let Some(outbox) = replacement.state.interaction_terminal_outbox.as_mut() else {
            return Ok(None);
        };
        if !outbox.has_released_0831_carriers() {
            return Ok(None);
        }
        let legacy_candidate = outbox.released_0831_candidate.take();
        outbox.released_0831_completion_input_ids = None;
        outbox
            .validate()
            .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;

        let Some(candidate) = legacy_candidate else {
            return Ok(Some(Released0831NormalizationUnit {
                current: vec![current],
                normalized: vec![replacement],
            }));
        };
        let completion_owner_input_id = current
            .state
            .terminal_completion
            .as_ref()
            .map(|completion| completion.owner_input_id.clone())
            .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "released 0.8.31 terminal repair found no completion link on candidate owner {input_id}"
                ),
            })?;
        if completion_owner_input_id == *input_id {
            let mut owner_replacement = replacement;
            Self::adopt_released_0831_candidate(
                &mut owner_replacement,
                &completion_owner_input_id,
                candidate,
            )?;
            return Ok(Some(Released0831NormalizationUnit {
                current: vec![current],
                normalized: vec![owner_replacement],
            }));
        }
        let owner_current = self
            .as_driver()
            .stored_input_state(&completion_owner_input_id)
            .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "released 0.8.31 terminal repair lost completion owner {completion_owner_input_id}"
                ),
            })?;
        let mut owner_replacement = owner_current.clone();
        Self::adopt_released_0831_candidate(
            &mut owner_replacement,
            &completion_owner_input_id,
            candidate,
        )?;
        Ok(Some(Released0831NormalizationUnit {
            current: vec![current, owner_current],
            normalized: vec![replacement, owner_replacement],
        }))
    }

    /// Move one released-0.8.31 duplicate candidate into the single live
    /// completion authority, refusing any row that is not that authority and
    /// any duplicate that disagrees with a candidate already held there.
    fn adopt_released_0831_candidate(
        owner: &mut crate::input_state::StoredInputState,
        completion_owner_input_id: &InputId,
        candidate: crate::input_state::InteractionTerminalCandidate,
    ) -> Result<(), RuntimeDriverError> {
        let completion = owner
            .state
            .terminal_completion
            .as_mut()
            .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "released 0.8.31 terminal repair found no completion row on owner {completion_owner_input_id}"
                ),
            })?;
        if completion.owner_input_id != *completion_owner_input_id
            || completion.input_id != *completion_owner_input_id
        {
            return Err(RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "released 0.8.31 terminal repair addressed a non-owner completion row {completion_owner_input_id}"
                ),
            });
        }
        match completion.candidate.as_ref() {
            // The live authority already has it; the legacy duplicate must
            // agree byte for byte before it is dropped.
            Some(live)
                if crate::input_state::interaction_terminal_payload_digest(live)
                    != crate::input_state::interaction_terminal_payload_digest(&candidate) =>
            {
                return Err(RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "released 0.8.31 terminal repair found a divergent duplicate candidate for {completion_owner_input_id}"
                    ),
                });
            }
            Some(_) => {}
            None => completion.candidate = Some(candidate),
        }
        completion
            .validate_row()
            .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })
    }

    fn interaction_outbox_owner_binding_matches_current(
        &self,
        outbox: &crate::input_state::InteractionTerminalOutbox,
    ) -> bool {
        let authority = self.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = authority.state();
        let owner_session_id = outbox.owner_session_id.to_string();
        let session_matches = state.session_id.as_ref().map(|value| value.0.as_str())
            == Some(owner_session_id.as_str());
        // Placement-only, matching the generated adoption guard
        // `current_runtime_binding_consistent`: a registered-unplaced shell
        // (entry epoch present, no placement) is the ordinary recovery shape,
        // so the retained entry epoch must not disqualify it.
        let unbound_recovery_shell = matches!(
            state.lifecycle_phase,
            crate::meerkat_machine::dsl::MeerkatPhase::Idle
                | crate::meerkat_machine::dsl::MeerkatPhase::Retired
                | crate::meerkat_machine::dsl::MeerkatPhase::Stopped
        ) && state.active_runtime_id.is_none()
            && state.active_fence_token.is_none()
            && state.active_runtime_generation.is_none();
        session_matches
            && (unbound_recovery_shell
                || (state
                    .active_runtime_id
                    .as_ref()
                    .map(|value| value.0.as_str())
                    == outbox.owner_agent_runtime_id.as_deref()
                    && state.active_fence_token.map(|value| value.0) == outbox.owner_fence_token
                    && state.active_runtime_generation.map(|value| value.0)
                        == outbox.owner_runtime_generation
                    && state
                        .active_runtime_epoch_id
                        .as_ref()
                        .map(|value| value.0.as_str())
                        == outbox.owner_runtime_epoch_id.as_deref()))
    }

    fn validate_interaction_outbox_owner_binding(
        &self,
        outbox: &crate::input_state::InteractionTerminalOutbox,
    ) -> Result<(), RuntimeDriverError> {
        if !self.interaction_outbox_owner_binding_matches_current(outbox) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "interaction terminal outbox owner binding no longer matches runtime authority for input {}",
                    outbox.input_id
                ),
            });
        }
        Ok(())
    }

    fn authorize_interaction_terminal_outbox_adoption(
        &self,
        outboxes: &[crate::input_state::InteractionTerminalOutbox],
    ) -> Result<AuthorizedInteractionTerminalOutboxAdoption, RuntimeDriverError> {
        let first = outboxes.first().ok_or_else(|| {
            RuntimeDriverError::Internal(
                "cannot authorize an empty interaction terminal outbox adoption".to_string(),
            )
        })?;
        let previous = InteractionTerminalOwnerBinding::from_outbox(first);
        if outboxes.iter().any(|outbox| {
            outbox.batch_key != first.batch_key
                || outbox.candidate_digest != first.candidate_digest
                || InteractionTerminalOwnerBinding::from_outbox(outbox) != previous
        }) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "interaction terminal recovery batch has split owner lineage or candidate digest"
                    .to_string(),
            });
        }
        let previous_agent_runtime_id = previous.agent_runtime_id.as_ref().ok_or_else(|| {
            RuntimeDriverError::ValidationFailed {
                reason: "interaction terminal recovery prior runtime id is missing".to_string(),
            }
        })?;
        let previous_fence_token =
            previous
                .fence_token
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "interaction terminal recovery prior fence is missing".to_string(),
                })?;
        let previous_runtime_generation =
            previous
                .runtime_generation
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "interaction terminal recovery prior generation is missing".to_string(),
                })?;
        let batch_key = serde_json::to_string(&first.batch_key).map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "interaction terminal batch key failed to encode: {error}"
            ))
        })?;
        let input = crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeInteractionTerminalOutboxAdoption {
            batch_key: batch_key.clone(),
            candidate_digest: first.candidate_digest.clone(),
            session_id: crate::meerkat_machine::dsl::SessionId::from_domain(&previous.session_id),
            previous_agent_runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from(previous_agent_runtime_id.clone()),
            previous_fence_token: crate::meerkat_machine::dsl::FenceToken::from(previous_fence_token),
            previous_runtime_generation: crate::meerkat_machine::dsl::Generation::from(previous_runtime_generation),
            previous_runtime_epoch_id: previous.runtime_epoch_id.clone().map(crate::meerkat_machine::dsl::RuntimeEpochId::from),
        };
        let authority = self.shared_dsl_authority();
        let state = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .state()
            .clone();
        let mut preview =
            crate::meerkat_machine::dsl::MeerkatMachineAuthority::recover_from_state(state)
                .map_err(|error| {
                    RuntimeDriverError::Internal(crate::meerkat_machine::dsl_authority::map_error(
                        error,
                        "AuthorizeInteractionTerminalOutboxAdoption",
                    ))
                })?;
        let effects =
            crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(&mut preview, input)
                .map(|transition| transition.into_effects())
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: crate::meerkat_machine::dsl_authority::map_error(
                        error,
                        "AuthorizeInteractionTerminalOutboxAdoption",
                    ),
                })?;
        let mut next = None;
        for effect in effects {
            let crate::meerkat_machine::dsl::MeerkatMachineEffect::InteractionTerminalOutboxAdoptionAuthorized {
                batch_key: emitted_batch_key,
                candidate_digest,
                session_id,
                previous_agent_runtime_id: emitted_previous_runtime_id,
                previous_fence_token: emitted_previous_fence,
                previous_runtime_generation: emitted_previous_generation,
                previous_runtime_epoch_id: emitted_previous_epoch,
                next_agent_runtime_id,
                next_fence_token,
                next_runtime_generation,
                next_runtime_epoch_id,
            } = effect
            else {
                continue;
            };
            if emitted_batch_key != batch_key
                || candidate_digest != first.candidate_digest
                || session_id.0 != previous.session_id.to_string()
                || emitted_previous_runtime_id.0 != *previous_agent_runtime_id
                || emitted_previous_fence.0 != previous_fence_token
                || emitted_previous_generation.0 != previous_runtime_generation
                || emitted_previous_epoch
                    .as_ref()
                    .map(|value| value.0.as_str())
                    != previous.runtime_epoch_id.as_deref()
            {
                return Err(RuntimeDriverError::Internal(
                    "generated interaction terminal adoption effect changed prior witnesses"
                        .to_string(),
                ));
            }
            let emitted_next = InteractionTerminalOwnerBinding {
                session_id: previous.session_id.clone(),
                agent_runtime_id: Some(next_agent_runtime_id.0),
                fence_token: Some(next_fence_token.0),
                runtime_generation: Some(next_runtime_generation.0),
                runtime_epoch_id: next_runtime_epoch_id.map(|value| value.0),
            };
            if next.replace(emitted_next).is_some() {
                return Err(RuntimeDriverError::Internal(
                    "generated interaction terminal adoption emitted multiple authorities"
                        .to_string(),
                ));
            }
        }
        let next = next.ok_or_else(|| {
            RuntimeDriverError::Internal(
                "generated interaction terminal adoption emitted no authority".to_string(),
            )
        })?;
        Ok(AuthorizedInteractionTerminalOutboxAdoption {
            generated_plan: generated_kernel_command_capabilities::CommandPlanKind::AuthorizedInteractionTerminalOutboxAdoption,
            batch_key: first.batch_key.clone(),
            input_ids: outboxes
                .iter()
                .map(|outbox| outbox.input_id.clone())
                .collect(),
            candidate_digest: first.candidate_digest.clone(),
            previous,
            next,
        })
    }

    async fn realize_interaction_terminal_outbox_adoption(
        &mut self,
        adoption: AuthorizedInteractionTerminalOutboxAdoption,
    ) -> Result<(), RuntimeDriverError> {
        debug_assert_eq!(
            adoption.generated_plan,
            generated_kernel_command_capabilities::CommandPlanKind::AuthorizedInteractionTerminalOutboxAdoption,
        );
        let expected = adoption
            .input_ids
            .iter()
            .map(|input_id| {
                self.as_driver().stored_input_state(input_id).ok_or_else(|| {
                    RuntimeDriverError::Internal(format!(
                        "interaction terminal adoption input {input_id} disappeared before CAS expectation"
                    ))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let replacements = expected
            .iter()
            .cloned()
            .map(|mut replacement| {
                let input_id = replacement.state.input_id.clone();
                let outbox = replacement
                    .state
                    .interaction_terminal_outbox
                    .as_mut()
                    .ok_or_else(|| {
                        RuntimeDriverError::Internal(format!(
                            "interaction terminal adoption input {input_id} lost its outbox"
                        ))
                    })?;
                if outbox.batch_key != adoption.batch_key
                    || outbox.candidate_digest != adoption.candidate_digest
                    || InteractionTerminalOwnerBinding::from_outbox(outbox) != adoption.previous
                {
                    return Err(RuntimeDriverError::ValidationFailed {
                        reason: format!(
                            "interaction terminal adoption authority became stale for input {input_id}"
                        ),
                    });
                }
                adoption.next.write_to(outbox);
                outbox.validate().map_err(RuntimeDriverError::Internal)?;
                crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(replacement)
                    .map_err(RuntimeDriverError::Internal)
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.commit_interaction_terminal_outbox_replacements(
            &expected,
            replacements,
            "interaction terminal outbox adoption lost the exact durable CAS",
        )
        .await
    }

    fn interaction_terminal_outbox_phase_rank(
        outbox: &crate::input_state::InteractionTerminalOutbox,
    ) -> u8 {
        match &outbox.phase {
            crate::input_state::InteractionTerminalOutboxPhase::Candidate => 0,
            crate::input_state::InteractionTerminalOutboxPhase::Finalized { .. } => 1,
            crate::input_state::InteractionTerminalOutboxPhase::Published { .. } => 2,
        }
    }

    fn interaction_terminal_outbox_identity_matches(
        left: &crate::input_state::InteractionTerminalOutbox,
        right: &crate::input_state::InteractionTerminalOutbox,
    ) -> bool {
        left.interaction_id == right.interaction_id
            && left.input_id == right.input_id
            && left.batch_ordinal == right.batch_ordinal
            && left.batch_key == right.batch_key
            && InteractionTerminalOwnerBinding::from_outbox(left)
                == InteractionTerminalOwnerBinding::from_outbox(right)
            && left.candidate_owner_input_id == right.candidate_owner_input_id
            && left.candidate_digest == right.candidate_digest
            && left.completion_input_ids_digest == right.completion_input_ids_digest
    }

    fn interaction_terminal_outbox_is_exact_phase_successor(
        shell: &crate::input_state::InteractionTerminalOutbox,
        durable: &crate::input_state::InteractionTerminalOutbox,
    ) -> Result<bool, RuntimeDriverError> {
        use crate::input_state::InteractionTerminalOutboxPhase;

        let valid_transition = match (&shell.phase, &durable.phase) {
            (
                InteractionTerminalOutboxPhase::Candidate,
                InteractionTerminalOutboxPhase::Finalized { .. },
            ) => true,
            (
                InteractionTerminalOutboxPhase::Finalized {
                    finalization_failed: shell_failed,
                    finalized_payload_digest,
                    ..
                },
                InteractionTerminalOutboxPhase::Published {
                    finalization_failed: durable_failed,
                    publication,
                },
            ) => {
                shell_failed == durable_failed
                    && finalized_payload_digest == &publication.payload_digest
            }
            _ => false,
        };
        if !valid_transition {
            return Ok(false);
        }

        // Reconstruct the only image the corresponding store-first operation
        // is allowed to write. Candidate -> Finalized changes only the phase;
        // Finalized -> Published additionally compacts the released-0.8.31
        // duplicates that a legacy row may still carry. Exact JSON equality
        // then rejects every other field mutation, including a forged
        // receipt/class or torn compaction.
        let mut expected = shell.clone();
        if matches!(
            &durable.phase,
            InteractionTerminalOutboxPhase::Published { .. }
        ) {
            expected.released_0831_candidate = None;
            expected.released_0831_completion_input_ids = None;
        }
        expected.phase = durable.phase.clone();
        Ok(serde_json::to_vec(&expected)
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            == serde_json::to_vec(durable)
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?)
    }

    pub(crate) async fn pending_terminal_owner_ids(
        &self,
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(driver) => Ok(driver.pending_terminal_owner_ids()),
            DriverEntry::Persistent(driver) => driver.pending_terminal_owner_ids().await,
        }
    }

    fn shell_pending_terminal_input_states_for_owners(
        &self,
        owner_input_ids: &[InputId],
    ) -> Result<Vec<StoredInputState>, RuntimeDriverError> {
        let mut rows = std::collections::HashMap::<InputId, StoredInputState>::new();
        for owner_input_id in owner_input_ids {
            let owner = self
                .as_driver()
                .stored_input_state(owner_input_id)
                .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "pending terminal owner {owner_input_id} is absent from the live shell"
                    ),
                })?;
            if !crate::store::input_state_is_pending_terminal_owner(&owner.state) {
                return Err(RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "pending terminal owner index points to non-owner live input {owner_input_id}"
                    ),
                });
            }
            let mut recipient_ids = Vec::new();
            if let Some(completion) = owner.state.terminal_completion.as_ref() {
                let completion_owner = self
                    .as_driver()
                    .stored_input_state(&completion.owner_input_id)
                    .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "pending terminal owner {owner_input_id} points to missing live completion owner {}",
                            completion.owner_input_id
                        ),
                    })?;
                recipient_ids.extend(
                    completion_owner
                        .state
                        .terminal_completion
                        .as_ref()
                        .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                            reason: format!(
                                "pending live completion owner {} lost its completion row",
                                completion.owner_input_id
                            ),
                        })?
                        .completion_input_ids
                        .as_ref()
                        .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                            reason: format!(
                                "pending terminal completion owner {owner_input_id} lost recipients"
                            ),
                        })?
                        .iter()
                        .cloned(),
                );
            }
            recipient_ids.sort_by_key(|input_id| input_id.0);
            recipient_ids.dedup();
            if recipient_ids.is_empty()
                || recipient_ids.len() > crate::store::MAX_INPUT_STATE_BATCH_CAS
            {
                return Err(RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "pending terminal owner {owner_input_id} declares an invalid recipient set"
                    ),
                });
            }
            for input_id in recipient_ids {
                let row = self
                    .as_driver()
                    .stored_input_state(&input_id)
                    .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "pending terminal owner {owner_input_id} points to missing live recipient {input_id}"
                        ),
                    })?;
                rows.insert(input_id, row);
            }
        }
        let mut rows = rows.into_values().collect::<Vec<_>>();
        rows.sort_by_key(|row| row.state.input_id.0);
        Ok(rows)
    }

    pub(crate) async fn pending_terminal_input_states(
        &self,
    ) -> Result<Vec<StoredInputState>, RuntimeDriverError> {
        let owners = self.pending_terminal_owner_ids().await?;
        self.shell_pending_terminal_input_states_for_owners(&owners)
    }

    fn validate_finalized_interaction_terminal_batch(
        outboxes: &[crate::input_state::InteractionTerminalOutbox],
    ) -> Result<(bool, Vec<meerkat_core::event::AgentEvent>), String> {
        use crate::input_state::InteractionTerminalOutboxPhase;

        let owner = outboxes
            .first()
            .ok_or_else(|| "finalized interaction terminal batch is empty".to_string())?;
        let InteractionTerminalOutboxPhase::Finalized {
            finalization_failed,
            finalized_event: Some(owner_event),
            ..
        } = &owner.phase
        else {
            return Err("finalized interaction terminal owner lost its event".to_string());
        };
        let mut events = Vec::with_capacity(outboxes.len());
        for outbox in outboxes {
            let InteractionTerminalOutboxPhase::Finalized {
                finalization_failed: row_failed,
                finalized_payload_digest,
                ..
            } = &outbox.phase
            else {
                return Err("interaction terminal batch has mixed finalization phases".to_string());
            };
            if row_failed != finalization_failed {
                return Err("interaction terminal finalization class split".to_string());
            }
            let event = crate::input_state::interaction_terminal_event_for_id(
                owner_event,
                outbox.interaction_id,
            )
            .ok_or_else(|| {
                "interaction terminal finalized owner event was not terminal".to_string()
            })?;
            let digest = crate::input_state::interaction_terminal_payload_digest(&event)?;
            if &digest != finalized_payload_digest {
                return Err(format!(
                    "interaction terminal finalized digest mismatch for input {}",
                    outbox.input_id
                ));
            }
            events.push(event);
        }
        Ok((*finalization_failed, events))
    }

    /// Reconcile only a durable, uniform one-phase advance that committed
    /// before its caller lost the store acknowledgement. The store is the
    /// canonical side of a store-first terminal transition, but it may hydrate
    /// the shell only when every non-outbox byte and the exact prior owner
    /// witness still match. A machine-owner replacement may then use the
    /// ordinary generated adoption CAS; owner-only adoption acknowledgement
    /// loss is likewise left to that idempotent retry below.
    ///
    /// The one other durable successor accepted here is the exact
    /// released-0.8.31 normalization image derived by
    /// [`Self::released_0831_normalization_unit`]. That repair is store-first
    /// too, so its durable rows can commit while shell hydration is cancelled;
    /// they are acknowledged only when *every* row of the unit is byte-equal
    /// to the derived successor.
    async fn reconcile_durable_interaction_terminal_phase(
        &mut self,
    ) -> Result<(), RuntimeDriverError> {
        let durable = match self {
            DriverEntry::Ephemeral(_) => return Ok(()),
            DriverEntry::Persistent(driver) => {
                driver.durable_pending_terminal_input_states().await?
            }
        };
        let shell = durable
            .iter()
            .map(|stored| {
                self.as_driver()
                    .stored_input_state(&stored.state.input_id)
                    .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "durable pending terminal input {} is absent from the live shell",
                            stored.state.input_id
                        ),
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let durable_by_id = durable
            .into_iter()
            .map(|stored| (stored.state.input_id.clone(), stored))
            .collect::<std::collections::HashMap<_, _>>();
        let shell_outbox_ids = shell
            .iter()
            .filter(|stored| stored.state.interaction_terminal_outbox.is_some())
            .map(|stored| stored.state.input_id.clone())
            .collect::<std::collections::HashSet<_>>();
        for (input_id, stored) in &durable_by_id {
            if stored.state.interaction_terminal_outbox.is_some()
                && !shell_outbox_ids.contains(input_id)
            {
                return Err(RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "durable interaction terminal carrier {input_id} is absent from the live shell"
                    ),
                });
            }
        }

        let mut prospective = shell
            .iter()
            .cloned()
            .map(|stored| (stored.state.input_id.clone(), stored))
            .collect::<std::collections::HashMap<_, _>>();
        let mut replacements = Vec::new();

        // A released-0.8.31 normalization repair is store-first like every
        // other terminal transition, so its durable image can commit while the
        // shell hydration is lost to cancellation. Acknowledge that exact
        // successor here, across *every* row the unit rewrites - including a
        // completion owner that carries no outbox of its own, which the loop
        // below never visits. Without this, the next reconciliation would
        // reject the normalized durable rows as same-phase divergence and the
        // batch could only converge through a cold reload.
        let mut normalized_successors =
            std::collections::HashMap::<InputId, StoredInputState>::new();
        for unit in self.released_0831_normalization_units(&shell)? {
            let mut acknowledged = Vec::new();
            for (current, normalized) in unit.current.iter().zip(&unit.normalized) {
                let input_id = &current.state.input_id;
                let Some(durable_stored) = durable_by_id.get(input_id) else {
                    acknowledged.clear();
                    break;
                };
                if serde_json::to_vec(durable_stored)
                    .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
                    != serde_json::to_vec(normalized)
                        .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
                {
                    acknowledged.clear();
                    break;
                }
                acknowledged.push((input_id.clone(), durable_stored.clone()));
            }
            for (input_id, durable_stored) in acknowledged {
                normalized_successors.insert(input_id, durable_stored);
            }
        }
        for (input_id, durable_stored) in &normalized_successors {
            prospective.insert(input_id.clone(), durable_stored.clone());
            replacements.push(durable_stored.clone());
        }

        for shell_stored in &shell {
            let Some(shell_outbox) = shell_stored.state.interaction_terminal_outbox.as_ref() else {
                continue;
            };
            let input_id = &shell_stored.state.input_id;
            if normalized_successors.contains_key(input_id) {
                continue;
            }
            let durable_stored = durable_by_id.get(input_id).ok_or_else(|| {
                RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "live interaction terminal carrier {input_id} is absent from durable state"
                    ),
                }
            })?;
            let durable_outbox = durable_stored
                .state
                .interaction_terminal_outbox
                .as_ref()
                .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "live interaction terminal carrier {input_id} lost its durable outbox"
                    ),
                })?;
            shell_outbox
                .validate()
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
            durable_outbox
                .validate()
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;

            let shell_json = serde_json::to_vec(shell_stored)
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;
            let durable_json = serde_json::to_vec(durable_stored)
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;
            if shell_json == durable_json {
                continue;
            }

            let mut shell_without_outbox = shell_stored.clone();
            shell_without_outbox.state.interaction_terminal_outbox = None;
            let mut durable_without_outbox = durable_stored.clone();
            durable_without_outbox.state.interaction_terminal_outbox = None;
            // Observations can append while the existing row transaction is
            // pending. Only prefix-compatible audit data may differ; all
            // authority/outbox bytes remain subject to the exact checks below.
            shell_stored
                .state
                .authorization_audit
                .verify_committed_prefix_compatible(&durable_stored.state.authorization_audit)
                .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                    reason: error.to_string(),
                })?;
            shell_without_outbox.state.authorization_audit = Default::default();
            durable_without_outbox.state.authorization_audit = Default::default();
            // Finalized -> Published is also the exact point where a terminal
            // directed input's original ingress bytes become unnecessary.
            // Normalize only that one authorized omission before comparing
            // the non-outbox image; every other byte must remain identical.
            if matches!(
                &durable_outbox.phase,
                crate::input_state::InteractionTerminalOutboxPhase::Published { .. }
            ) && shell_without_outbox.state.persisted_input.is_some()
                && durable_without_outbox.state.persisted_input.is_none()
                && crate::store::input_state_payload_is_retirable(durable_stored)
            {
                shell_without_outbox.state.persisted_input = None;
            }
            if serde_json::to_vec(&shell_without_outbox)
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
                != serde_json::to_vec(&durable_without_outbox)
                    .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: format!(
                        "interaction terminal recovery found unrelated durable divergence for input {input_id}"
                    ),
                });
            }

            // Exact same outbox with a compatible observation prefix is not a
            // semantic phase transition. Keep its committed row available for
            // audit prefix reconciliation without inventing an outbox advance.
            if serde_json::to_vec(shell_outbox)
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
                == serde_json::to_vec(durable_outbox)
                    .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                prospective.insert(input_id.clone(), durable_stored.clone());
                replacements.push(durable_stored.clone());
                continue;
            }

            let shell_rank = Self::interaction_terminal_outbox_phase_rank(shell_outbox);
            let durable_rank = Self::interaction_terminal_outbox_phase_rank(durable_outbox);
            if shell_rank == durable_rank {
                let mut owner_normalized = durable_outbox.clone();
                InteractionTerminalOwnerBinding::from_outbox(shell_outbox)
                    .write_to(&mut owner_normalized);
                let owner_only_difference = serde_json::to_vec(shell_outbox)
                    .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
                    == serde_json::to_vec(&owner_normalized)
                        .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;
                if owner_only_difference
                    && !self.interaction_outbox_owner_binding_matches_current(shell_outbox)
                    && self.interaction_outbox_owner_binding_matches_current(durable_outbox)
                {
                    // Adoption committed durably and lost its acknowledgement.
                    // Keep the old shell expectation so the exact idempotent
                    // adoption CAS can acknowledge and hydrate it below.
                    continue;
                }
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: format!(
                        "interaction terminal recovery found same-phase noncanonical divergence for input {input_id}"
                    ),
                });
            }

            if durable_rank != shell_rank + 1
                || !Self::interaction_terminal_outbox_identity_matches(shell_outbox, durable_outbox)
                || !Self::interaction_terminal_outbox_is_exact_phase_successor(
                    shell_outbox,
                    durable_outbox,
                )?
            {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: format!(
                        "interaction terminal recovery rejected a noncanonical durable phase successor for input {input_id}"
                    ),
                });
            }
            prospective.insert(input_id.clone(), durable_stored.clone());
            replacements.push(durable_stored.clone());
        }

        // Validate the complete prospective image before publishing any row
        // into the shell. An atomic backend should never expose a mixed batch;
        // treating one as corruption prevents row-order-dependent hydration.
        let mut grouped = std::collections::HashMap::<
            crate::input_state::InteractionTerminalBatchKey,
            Vec<crate::input_state::InteractionTerminalOutbox>,
        >::new();
        for outbox in prospective
            .into_values()
            .filter_map(|stored| stored.state.interaction_terminal_outbox)
        {
            grouped
                .entry(outbox.batch_key.clone())
                .or_default()
                .push(outbox);
        }
        for mut outboxes in grouped.into_values() {
            outboxes.sort_by_key(|outbox| outbox.batch_ordinal);
            crate::input_state::validate_interaction_terminal_outbox_batch_shape(&outboxes)
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
            let phase_rank = Self::interaction_terminal_outbox_phase_rank(&outboxes[0]);
            if outboxes
                .iter()
                .any(|outbox| Self::interaction_terminal_outbox_phase_rank(outbox) != phase_rank)
            {
                return Err(RuntimeDriverError::RecoveryCorruption {
                    reason: "durable interaction terminal reconciliation found a mixed-phase batch"
                        .to_string(),
                });
            }
            if phase_rank != 2 {
                crate::input_state::validate_unpublished_interaction_terminal_outbox_batch(
                    &outboxes,
                )
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
            }
            if phase_rank == 1 {
                Self::validate_finalized_interaction_terminal_batch(&outboxes)
                    .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
            }
        }

        let ledger = self.shell_driver_mut().ledger_mut();
        let mut retained = Vec::with_capacity(replacements.len());
        for mut replacement in replacements {
            let live = ledger.get(&replacement.state.input_id).ok_or_else(|| {
                RuntimeDriverError::RecoveryCorruption {
                    reason: "committed input replacement has no retained native row".into(),
                }
            })?;
            replacement.state.authorization_audit = live
                .authorization_audit
                .retain_live_with_committed(&replacement.state.authorization_audit)
                .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                    reason: error.to_string(),
                })?;
            replacement.state.controller_client = live.controller_client.clone();
            retained.push(replacement.state);
        }
        for state in retained {
            ledger.recover(state);
        }
        Ok(())
    }

    pub(crate) async fn interaction_terminal_recovery_batches(
        &mut self,
    ) -> Result<Vec<InteractionTerminalRecoveryBatch>, RuntimeDriverError> {
        use crate::input_state::InteractionTerminalOutboxPhase;
        struct ValidatedRecoveryBatch {
            adoption: AuthorizedInteractionTerminalOutboxAdoption,
            batch: InteractionTerminalRecoveryBatch,
        }

        self.reconcile_durable_interaction_terminal_phase().await?;
        // Same trigger point as the reconciliation above, so recovery keeps its
        // exact existing frequency. This moves any released-0.8.31 duplicated
        // candidate into the single completion owner before any adoption write
        // can drop the legacy copy.
        let pending = self.pending_terminal_input_states().await?;
        self.repair_released_0831_terminal_carriers(&pending)
            .await?;

        let mut grouped = std::collections::HashMap::<
            crate::input_state::InteractionTerminalBatchKey,
            Vec<crate::input_state::InteractionTerminalOutbox>,
        >::new();
        for stored in self.pending_terminal_input_states().await? {
            if let Some(outbox) = stored.state.interaction_terminal_outbox {
                outbox
                    .validate()
                    .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
                grouped
                    .entry(outbox.batch_key.clone())
                    .or_default()
                    .push(outbox);
            }
        }

        // Validate the complete durable recovery image before mutating any
        // owner binding. Runtime-completion correlation is single-valued, so
        // two unpublished run-scoped batches for different runs are durable
        // corruption, not an iteration-order choice. Runtime-termination
        // batches are runless and remain independent.
        let mut recovered_run: Option<(
            RunId,
            crate::input_state::RuntimeCompletionTerminalRecovery,
        )> = None;
        let mut validated_batches = Vec::new();
        for (batch_key, mut outboxes) in grouped {
            outboxes.sort_by_key(|outbox| outbox.batch_ordinal);
            crate::input_state::validate_interaction_terminal_outbox_batch_shape(&outboxes)
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
            let published = outboxes
                .iter()
                .filter(|outbox| {
                    matches!(
                        outbox.phase,
                        InteractionTerminalOutboxPhase::Published { .. }
                    )
                })
                .count();
            if published == outboxes.len() {
                continue;
            }
            if published != 0 {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: "interaction terminal recovery found a partially published batch"
                        .to_string(),
                });
            }
            crate::input_state::validate_unpublished_interaction_terminal_outbox_batch(&outboxes)
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
            let first = outboxes.first().ok_or_else(|| {
                RuntimeDriverError::Internal(
                    "interaction terminal recovery produced an empty batch".to_string(),
                )
            })?;
            let candidate_owner_input_id = first.candidate_owner_input_id.clone();
            let (completion_input_ids, candidate) =
                self.linked_terminal_candidate_for_outbox_batch(&outboxes)?;
            if outboxes.iter().any(|outbox| {
                outbox.candidate_owner_input_id != candidate_owner_input_id
                    || outbox.candidate_digest != first.candidate_digest
                    || outbox.batch_key != batch_key
            }) {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: "interaction terminal recovery found split batch identity".to_string(),
                });
            }
            let owner_rows: Vec<_> = outboxes
                .iter()
                .filter(|outbox| outbox.input_id == candidate_owner_input_id)
                .collect();
            if owner_rows.len() != 1 {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: "interaction terminal recovery batch has no unique candidate owner"
                        .to_string(),
                });
            }
            let adoption = self.authorize_interaction_terminal_outbox_adoption(&outboxes)?;
            let terminal_recovery = candidate
                .runtime_completion_terminal_recovery()
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
            if let Some(run_id) = batch_key.run_id() {
                if let Some((recovered_run_id, recovered_terminal)) = recovered_run.as_ref() {
                    if recovered_run_id != run_id {
                        return Err(RuntimeDriverError::RecoveryCorruption {
                            reason: format!(
                                "interaction terminal recovery found unpublished batches for distinct runs {recovered_run_id} and {run_id}"
                            ),
                        });
                    }
                    if recovered_terminal != &terminal_recovery {
                        return Err(RuntimeDriverError::RecoveryCorruption {
                            reason: format!(
                                "interaction terminal recovery found divergent terminal facts for run {run_id}"
                            ),
                        });
                    }
                } else {
                    recovered_run = Some((run_id.clone(), terminal_recovery));
                }
            }

            let input_ids = completion_input_ids;
            let interaction_ids: Vec<_> = outboxes
                .iter()
                .map(|outbox| outbox.interaction_id)
                .collect();
            let phase = if outboxes
                .iter()
                .all(|outbox| matches!(outbox.phase, InteractionTerminalOutboxPhase::Candidate))
            {
                InteractionTerminalRecoveryPhase::Candidate
            } else if outboxes.iter().all(|outbox| {
                matches!(
                    outbox.phase,
                    InteractionTerminalOutboxPhase::Finalized { .. }
                )
            }) {
                let (finalization_failed, events) =
                    Self::validate_finalized_interaction_terminal_batch(&outboxes)
                        .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
                let finalization_error = if finalization_failed {
                    let detail = match events.first() {
                        Some(meerkat_core::event::AgentEvent::InteractionFailed {
                            reason:
                                meerkat_core::event::InteractionFailureReason::FinalizationFailed {
                                    detail,
                                }
                                | meerkat_core::event::InteractionFailureReason::Abandoned { detail },
                            ..
                        }) => detail.clone(),
                        _ => {
                            return Err(RuntimeDriverError::ValidationFailed {
                                reason: "failed terminal recovery carried no typed failure detail"
                                    .to_string(),
                            });
                        }
                    };
                    Some(meerkat_core::TurnErrorMetadata::runtime_apply_failure(
                        detail,
                    ))
                } else {
                    None
                };
                InteractionTerminalRecoveryPhase::Finalized {
                    events,
                    finalization: if finalization_failed {
                        crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Failed
                    } else {
                        crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded
                    },
                    finalization_error,
                }
            } else {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: "interaction terminal recovery found a candidate/finalized split batch"
                        .to_string(),
                });
            };
            validated_batches.push(ValidatedRecoveryBatch {
                adoption,
                batch: InteractionTerminalRecoveryBatch {
                    batch_key,
                    input_ids,
                    interaction_ids,
                    terminal: candidate.core_apply_terminal(),
                    terminal_observation: candidate.terminal_observation(),
                    runtime_termination_reason: match &candidate {
                        crate::input_state::InteractionTerminalCandidate::RuntimeTerminated {
                            reason,
                        } => Some(reason.clone()),
                        _ => None,
                    },
                    completion_error_metadata: candidate.completion_error_metadata(),
                    terminal_recovery,
                    phase,
                },
            });
        }

        if let Some((run_id, terminal_recovery)) = recovered_run.as_ref() {
            machine_validate_runtime_completion_result_correlation_recovery(
                self,
                run_id,
                *terminal_recovery,
            )?;
        }

        let mut batches = Vec::with_capacity(validated_batches.len());
        for validated in validated_batches {
            self.realize_interaction_terminal_outbox_adoption(validated.adoption)
                .await?;
            batches.push(validated.batch);
        }
        Ok(batches)
    }

    async fn recover_checkpoint_completion_boundaries(
        &self,
        rows: &[StoredInputState],
    ) -> Result<(), RuntimeDriverError> {
        use crate::meerkat_machine::dsl as mm;
        for stored in rows {
            let Some(completion) = stored.state.terminal_completion.as_ref() else {
                continue;
            };
            if completion.owner_input_id != stored.state.input_id
                || stored.seed.terminal_outcome != Some(InputTerminalOutcome::Consumed)
            {
                continue;
            }
            let Some(run_id) = completion.batch_key.run_id() else {
                continue;
            };
            let Some(semantics) = stored.state.runtime_semantics else {
                continue;
            };
            if semantics.boundary
                != meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunCheckpoint
                || semantics.execution_kind
                    != meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn
            {
                continue;
            }
            if stored.seed.last_run_id.as_ref() != Some(run_id) {
                return Err(RuntimeDriverError::RecoveryCorruption {
                    reason: "checkpoint completion run differs from its consumed input".to_string(),
                });
            }
            let input_id = completion.owner_input_id.to_string();
            let shared = self.shared_dsl_authority();
            if shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .state()
                .input_completion_boundaries
                .contains_key(&input_id)
            {
                continue;
            }
            let sequence = stored.seed.last_boundary_sequence.ok_or_else(|| {
                RuntimeDriverError::RecoveryCorruption {
                    reason: "checkpoint completion has no input boundary sequence".to_string(),
                }
            })?;
            let receipt = match self {
                DriverEntry::Persistent(driver) => {
                    driver.completion_boundary_receipt(run_id, sequence).await?
                }
                DriverEntry::Ephemeral(_) => {
                    return Err(RuntimeDriverError::RecoveryRepairBlocked {
                        evidence_digest: None,
                        reason: "checkpoint completion lost its generated boundary evidence"
                            .to_string(),
                    });
                }
            };
            let boundary = match receipt {
                Some(receipt) => {
                    if &receipt.run_id != run_id
                        || receipt.sequence != sequence
                        || !receipt
                            .contributing_input_ids
                            .contains(&completion.owner_input_id)
                    {
                        return Err(RuntimeDriverError::RecoveryCorruption {
                            reason:
                                "checkpoint completion receipt changed its exact input/run/sequence"
                                    .to_string(),
                        });
                    }
                    if receipt.boundary
                        == meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunCheckpoint
                        && completion.completion_input_ids.as_ref()
                            != Some(&canonical_completion_input_ids(
                                &receipt.contributing_input_ids,
                            ))
                    {
                        return Err(RuntimeDriverError::RecoveryCorruption {
                            reason: "checkpoint completion recipients differ from their committed receipt".to_string(),
                        });
                    }
                    Some(
                        mm::RecoveredRunApplyBoundary::try_from(receipt.boundary).map_err(
                            |reason| RuntimeDriverError::RecoveryCorruption {
                                reason: reason.to_string(),
                            },
                        )?,
                    )
                }
                None if sequence == 0 => None,
                None => {
                    return Err(RuntimeDriverError::RecoveryCorruption {
                        reason: "checkpoint completion references a missing committed receipt"
                            .to_string(),
                    });
                }
            };
            let mut authority = shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            mm::MeerkatMachineMutator::apply(
                &mut *authority,
                mm::MeerkatMachineInput::RecoverInputCompletionBoundary {
                    input_id,
                    run_id: mm::RunId::from_domain(run_id),
                    sequence,
                    boundary,
                    execution_kind: mm::RecoveredRuntimeExecutionKind::ContentTurn,
                },
            )
            .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                reason: crate::meerkat_machine::dsl_authority::map_error(
                    error,
                    "RecoverInputCompletionBoundary",
                ),
            })?;
        }
        Ok(())
    }

    pub(crate) async fn input_terminal_completion_recovery_batches(
        &self,
    ) -> Result<Vec<InputTerminalCompletionRecoveryBatch>, RuntimeDriverError> {
        use crate::input_state::{
            InputTerminalCompletionBatchKey, InputTerminalCompletionPhase,
            validate_input_terminal_completion_batch,
        };
        let snapshot = self.pending_terminal_input_states().await?;
        self.recover_checkpoint_completion_boundaries(&snapshot)
            .await?;
        let mut interaction_terminal_batch_identities = std::collections::HashSet::new();
        for stored in &snapshot {
            let Some(outbox) = stored.state.interaction_terminal_outbox.as_ref() else {
                continue;
            };
            let linked = self.linked_terminal_completion_for_outbox_owner(
                &outbox.candidate_owner_input_id,
                &outbox.candidate_digest,
                &outbox.completion_input_ids_digest,
            )?;
            linked
                .validate_outbox_link(outbox)
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
            interaction_terminal_batch_identities.insert((
                linked.batch_key,
                outbox.candidate_digest.clone(),
                outbox.completion_input_ids_digest.clone(),
                matches!(
                    &outbox.phase,
                    crate::input_state::InteractionTerminalOutboxPhase::Published { .. }
                ),
            ));
        }
        // Whether the batch has a directed outbox at all drives the existing
        // recovery plumbing. Whether that outbox is still UNPUBLISHED is a
        // different question, and it is the one that decides whether dropping
        // the batch would swallow a user-visible terminal event.
        let unpublished_interaction_terminal_batch_identities =
            interaction_terminal_batch_identities
                .iter()
                .filter(|(_, _, _, published)| !*published)
                .map(|(batch_key, candidate_digest, input_ids_digest, _)| {
                    (
                        batch_key.clone(),
                        candidate_digest.clone(),
                        input_ids_digest.clone(),
                    )
                })
                .collect::<std::collections::HashSet<_>>();
        let interaction_terminal_batch_identities = interaction_terminal_batch_identities
            .into_iter()
            .map(|(batch_key, candidate_digest, input_ids_digest, _)| {
                (batch_key, candidate_digest, input_ids_digest)
            })
            .collect::<std::collections::HashSet<_>>();
        let mut grouped = std::collections::HashMap::<
            (InputTerminalCompletionBatchKey, InputId),
            Vec<crate::input_state::InputTerminalCompletion>,
        >::new();
        for stored in snapshot {
            if let Some(completion) = stored.state.terminal_completion {
                if completion.input_id != stored.state.input_id
                    || stored.seed.terminal_outcome.is_none()
                {
                    return Err(RuntimeDriverError::RecoveryCorruption {
                        reason:
                            "terminal completion row is not bound to the same terminal input state"
                                .to_string(),
                    });
                }
                completion
                    .validate_row()
                    .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
                grouped
                    .entry((
                        completion.batch_key.clone(),
                        completion.owner_input_id.clone(),
                    ))
                    .or_default()
                    .push(completion);
            }
        }
        // Validate every group and drop the finalized ones BEFORE any
        // disposition is taken, and iterate in a deterministic order: the
        // correlatable choice below must not depend on hash-map iteration.
        let mut grouped_batches = grouped.into_iter().collect::<Vec<_>>();
        grouped_batches.sort_by_key(|((batch_key, owner_input_id), _)| {
            (batch_key.audit_key(), owner_input_id.0)
        });
        let mut pending_batches = Vec::with_capacity(grouped_batches.len());
        for ((batch_key, _owner_input_id), mut rows) in grouped_batches {
            rows.sort_by_key(|row| row.batch_ordinal);
            let owner_finalized = {
                let owner = validate_input_terminal_completion_batch(&rows)
                    .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
                matches!(&owner.phase, InputTerminalCompletionPhase::Finalized { .. })
            };
            if owner_finalized {
                continue;
            }
            let owner = validate_input_terminal_completion_batch(&rows)
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
            let correlation = machine_classify_terminal_completion_correlation(
                self,
                owner,
                owner
                    .candidate
                    .as_ref()
                    .map(crate::input_state::InteractionTerminalCandidate::terminal_observation),
            )?;
            pending_batches.push((batch_key, rows, correlation));
        }

        // Checkpoint inputs retain their own generated input/run correlation;
        // they do not compete for the single ordinary run-result slot. Group
        // by canonical owner as well as run: one run may have several exact
        // independently committed checkpoint batches.
        //
        // The ordinary run completion correlation is a single slot, and its rows carry no
        // runtime-binding identity (unlike InteractionTerminalOutbox, which
        // carries owner_fence_token / owner_runtime_generation /
        // owner_runtime_epoch_id), so two pending run-scoped batches cannot be
        // ordered against each other. One is the ordinary case and re-binds
        // exactly as before. Two or more means the machine cannot know which
        // run its recovered terminal facts belong to, so none is offered for
        // re-binding and each is classified on its own merits. Runless
        // (RuntimeTermination) batches never contend for the slot -
        // ResolveRuntimeCompletionResultRuntimeTerminated carries no run
        // correlation guard - so they are always re-bindable.
        //
        // Before this, the loop below simply refused: two distinct pending runs
        // raised RecoveryCorruption and the runtime could not recover at all.
        // That is the failure an adopter member hit in production.
        let run_scoped_pending = pending_batches
            .iter()
            .filter(|(batch_key, _, correlation)| {
                batch_key.run_id().is_some()
                    && *correlation
                        == crate::meerkat_machine::dsl::TerminalCompletionCorrelation::Run
            })
            .count();

        let mut batches = Vec::new();
        for (batch_key, rows, correlation) in pending_batches {
            let owner = validate_input_terminal_completion_batch(&rows)
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
            let batch_audit_key = batch_key.audit_key();
            let directed_publication_pending = unpublished_interaction_terminal_batch_identities
                .contains(&(
                    batch_key.clone(),
                    owner.candidate_digest.clone(),
                    owner.completion_input_ids_digest.clone(),
                ));
            let disposition = machine_classify_recovered_terminal_completion_batch(
                &batch_audit_key,
                correlation != crate::meerkat_machine::dsl::TerminalCompletionCorrelation::Run
                    || batch_key.run_id().is_none()
                    || run_scoped_pending == 1,
                owner.candidate.is_some(),
                directed_publication_pending,
            )?;
            match disposition {
                crate::meerkat_machine::dsl::RecoveredTerminalCompletionDisposition::Recover => {}
                crate::meerkat_machine::dsl::RecoveredTerminalCompletionDisposition::DiscardUnrecoverable => {
                    let reason = machine_declare_recovered_terminal_completion_unrecoverable(
                        &batch_audit_key,
                        if owner.candidate.is_some() {
                            crate::meerkat_machine::dsl::RecoveredTerminalCompletionUnrecoverableReasonKind::UncorrelatableRun
                        } else {
                            crate::meerkat_machine::dsl::RecoveredTerminalCompletionUnrecoverableReasonKind::OwnerCandidatePayloadLost
                        },
                    )?;
                    tracing::warn!(
                        batch = %batch_audit_key,
                        reason = %reason,
                        "recovery discarded an unrecoverable terminal completion batch"
                    );
                    continue;
                }
                crate::meerkat_machine::dsl::RecoveredTerminalCompletionDisposition::Blocked => {
                    let reason = machine_declare_recovered_terminal_completion_unrecoverable(
                        &batch_audit_key,
                        crate::meerkat_machine::dsl::RecoveredTerminalCompletionUnrecoverableReasonKind::DirectedPublicationUnresolved,
                    )?;
                    return Err(RuntimeDriverError::RecoveryRepairBlocked {
                        evidence_digest: None,
                        reason: format!(
                            "terminal completion batch {batch_audit_key} cannot be recovered: {reason}"
                        ),
                    });
                }
            }
            let candidate =
                owner
                    .candidate
                    .as_ref()
                    .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                        reason: "pending terminal completion owner lost its candidate".to_string(),
                    })?;
            let runtime_termination_reason = match candidate {
                crate::input_state::InteractionTerminalCandidate::RuntimeTerminated { reason } => {
                    Some(reason.clone())
                }
                _ => None,
            };
            let terminal = candidate.core_apply_terminal();
            let terminal_recovery = candidate
                .runtime_completion_terminal_recovery()
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
            let has_interaction_terminal_outbox =
                interaction_terminal_batch_identities.contains(&(
                    batch_key.clone(),
                    owner.candidate_digest.clone(),
                    owner.completion_input_ids_digest.clone(),
                ));
            batches.push(InputTerminalCompletionRecoveryBatch {
                witness: self.input_terminal_completion_authorization_witness(
                    owner.completion_input_ids.as_deref().ok_or_else(|| {
                        RuntimeDriverError::RecoveryCorruption {
                            reason: "pending terminal completion owner lost recipients".to_string(),
                        }
                    })?,
                )?,
                batch_key,
                input_ids: owner.completion_input_ids.clone().ok_or_else(|| {
                    RuntimeDriverError::RecoveryCorruption {
                        reason: "pending terminal completion owner lost recipients".to_string(),
                    }
                })?,
                terminal,
                terminal_observation: candidate.terminal_observation(),
                runtime_termination_reason,
                completion_error_metadata: candidate.completion_error_metadata(),
                terminal_recovery,
                requires_session_checkpoint: owner.requires_session_checkpoint,
                has_interaction_terminal_outbox,
                correlation,
            });
        }
        batches.sort_by_key(|batch| {
            batch
                .input_ids
                .first()
                .map(|input_id| input_id.0)
                .unwrap_or_default()
        });
        Ok(batches)
    }

    pub(crate) fn input_terminal_completion_authorization_witness(
        &self,
        input_ids: &[InputId],
    ) -> Result<InputTerminalCompletionAuthorizationWitness, RuntimeDriverError> {
        use crate::input_state::validate_input_terminal_completion_batch;
        let requested = input_ids.iter().collect::<std::collections::HashSet<_>>();
        if requested.is_empty() || requested.len() != input_ids.len() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "terminal completion authority requested an invalid recipient set"
                    .to_string(),
            });
        }
        let mut rows = input_ids
            .iter()
            .map(|input_id| {
                let stored = self
                    .as_driver()
                    .stored_input_state(input_id)
                    .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "terminal completion authority lost recipient row {input_id}"
                        ),
                    })?;
                if stored.seed.terminal_outcome.is_none() {
                    return Err(RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "terminal completion authority recipient {input_id} is not terminal"
                        ),
                    });
                }
                stored.state.terminal_completion.ok_or_else(|| {
                    RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "terminal completion authority recipient {input_id} lost its pending receipt"
                        ),
                    }
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        rows.sort_by_key(|row| row.batch_ordinal);
        let owner = validate_input_terminal_completion_batch(&rows)
            .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
        let persisted_input_ids = owner.completion_input_ids.as_ref().ok_or_else(|| {
            RuntimeDriverError::RecoveryCorruption {
                reason: "terminal completion authority owner lost recipients".to_string(),
            }
        })?;
        if persisted_input_ids.len() != requested.len()
            || persisted_input_ids
                .iter()
                .any(|input_id| !requested.contains(input_id))
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason:
                    "terminal completion authority recipients differ from the durable exact batch"
                        .to_string(),
            });
        }
        let recipients = persisted_input_ids
            .iter()
            .map(|input_id| {
                let terminal_outcome = self
                    .as_driver()
                    .stored_input_state(input_id)
                    .and_then(|stored| stored.seed.terminal_outcome)
                    .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "terminal completion witness lost terminal outcome for recipient {input_id}"
                        ),
                    })?;
                Ok::<_, RuntimeDriverError>((input_id.clone(), terminal_outcome))
            })
            .collect::<Result<indexmap::IndexMap<_, _>, _>>()?;
        // Reading a stored input also reads its DSL-owned seed. Finish these
        // reads before taking the shared authority lock below.
        let has_interaction_terminal_outbox = persisted_input_ids.iter().any(|input_id| {
            self.as_driver()
                .stored_input_state(input_id)
                .is_some_and(|stored| stored.state.interaction_terminal_outbox.is_some())
        });
        let authority = self.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = authority.state();
        let session_id = state
            .session_id
            .as_ref()
            .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: "terminal completion authority has no owner session".to_string(),
            })
            .and_then(|session_id| {
                SessionId::parse(&session_id.0).map_err(|error| {
                    RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "terminal completion authority owner session is invalid: {error}"
                        ),
                    }
                })
            })?;
        let (cas_profile, write_fence) = match self {
            DriverEntry::Ephemeral(_) => (
                crate::store::InputStateBatchCasImplementationProfile::MultiWriter,
                None,
            ),
            DriverEntry::Persistent(driver) => {
                let profile = driver.input_state_batch_cas_implementation_profile();
                let write_fence = match profile {
                    crate::store::InputStateBatchCasImplementationProfile::Unsupported => {
                        return Err(RuntimeDriverError::RecoveryRepairBlocked {
                            evidence_digest: None,
                            reason:
                                "runtime store does not implement exact input-state batch CAS"
                                    .to_string(),
                        });
                    }
                    crate::store::InputStateBatchCasImplementationProfile::MultiWriter => None,
                    crate::store::InputStateBatchCasImplementationProfile::ExclusiveWriterFenced => {
                        Some(InputTerminalCompletionWriteFence {
                            guard: driver.input_state_write_fence().ok_or_else(|| {
                                RuntimeDriverError::RecoveryRepairBlocked {
                                    evidence_digest: None,
                                    reason:
                                        "exclusive-writer input-state CAS has no durable registration fence"
                                            .to_string(),
                                }
                            })?,
                        })
                    }
                };
                (profile, write_fence)
            }
        };
        Ok(InputTerminalCompletionAuthorizationWitness {
            runtime_id: self.runtime_id().clone(),
            session_id,
            agent_runtime_id: state
                .active_runtime_id
                .as_ref()
                .map(|value| value.0.clone()),
            fence_token: state.active_fence_token.map(|value| value.0),
            runtime_generation: state.active_runtime_generation.map(|value| value.0),
            runtime_epoch_id: state
                .active_runtime_epoch_id
                .as_ref()
                .map(|value| value.0.clone()),
            batch_key: owner.batch_key.clone(),
            owner_input_id: owner.owner_input_id.clone(),
            requires_session_checkpoint: owner.requires_session_checkpoint,
            has_interaction_terminal_outbox,
            completion_boundary: state
                .input_completion_boundaries
                .get(&owner.owner_input_id.to_string())
                .copied()
                .flatten(),
            candidate_digest: owner.candidate_digest.clone(),
            completion_input_ids_digest: owner.completion_input_ids_digest.clone(),
            recipients,
            cas_profile,
            write_fence,
            outcome_unknown_run: match owner.candidate.as_ref() {
                Some(
                    crate::input_state::InteractionTerminalCandidate::RecoveredBoundaryOutcomeUnknown {
                        run_id,
                    },
                ) => Some(run_id.clone()),
                _ => None,
            },
        })
    }

    pub(crate) fn input_terminal_completion_batch_for_run(
        &self,
        run_id: &RunId,
        candidate_input_ids: &[InputId],
    ) -> Result<Option<(Vec<InputId>, bool)>, RuntimeDriverError> {
        use crate::input_state::{
            InputTerminalCompletionBatchKey, InputTerminalCompletionPhase,
            validate_input_terminal_completion_batch,
        };
        if let DriverEntry::Persistent(driver) = self {
            driver.require_durability_ready()?;
        }
        let target = candidate_input_ids.iter().find_map(|input_id| {
            self.as_driver()
                .stored_input_state(input_id)
                .and_then(|stored| stored.state.terminal_completion)
                .filter(|completion| {
                    matches!(
                        &completion.batch_key,
                        InputTerminalCompletionBatchKey::Run {
                            run_id: completion_run_id
                        } if completion_run_id == run_id
                    )
                })
        });
        let Some(target) = target else {
            return Ok(None);
        };
        let owner = self
            .as_driver()
            .stored_input_state(&target.owner_input_id)
            .and_then(|stored| stored.state.terminal_completion)
            .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: "terminal completion batch lost its canonical owner".to_string(),
            })?;
        let recipient_ids = owner.completion_input_ids.as_ref().ok_or_else(|| {
            RuntimeDriverError::RecoveryCorruption {
                reason: "terminal completion batch owner lost recipients".to_string(),
            }
        })?;
        let mut rows = recipient_ids
            .iter()
            .map(|input_id| {
                self.as_driver()
                    .stored_input_state(input_id)
                    .and_then(|stored| stored.state.terminal_completion)
                    .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                        reason: format!("terminal completion batch lost recipient {input_id}"),
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        rows.sort_by_key(|row| row.batch_ordinal);
        let owner = validate_input_terminal_completion_batch(&rows)
            .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
        Ok(Some((
            owner.completion_input_ids.clone().ok_or_else(|| {
                RuntimeDriverError::RecoveryCorruption {
                    reason: "terminal completion batch owner lost recipients".to_string(),
                }
            })?,
            matches!(&owner.phase, InputTerminalCompletionPhase::Finalized { .. }),
        )))
    }

    pub(crate) fn input_terminal_completion_finalization_state(
        &self,
        input_id: &InputId,
    ) -> Result<
        Option<(
            bool,
            Option<(
                crate::completion::CompletionOutcome,
                crate::input_state::InputTerminalCompletionFinalizationVerdict,
            )>,
        )>,
        RuntimeDriverError,
    > {
        use crate::input_state::InputTerminalCompletionPhase;
        let Some(stored) = self.as_driver().stored_input_state(input_id) else {
            return Ok(None);
        };
        let Some(completion) = stored.state.terminal_completion.as_ref() else {
            return Ok(None);
        };
        let requires_session_checkpoint = completion.requires_session_checkpoint;
        let receipt = match &completion.phase {
            InputTerminalCompletionPhase::Pending => None,
            InputTerminalCompletionPhase::Finalized { finalization, .. } => {
                let outcome = self
                    .exact_input_terminal_completion_outcome(input_id)?
                    .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                        reason: "finalized terminal completion receipt lost its public outcome"
                            .to_string(),
                    })?;
                Some((outcome, *finalization))
            }
        };
        Ok(Some((requires_session_checkpoint, receipt)))
    }

    pub(crate) async fn committed_session_snapshot_for_terminal_recovery(
        &self,
    ) -> Result<Option<Arc<Vec<u8>>>, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(_) => Ok(None),
            DriverEntry::Persistent(driver) => {
                driver
                    .committed_session_snapshot_for_terminal_recovery()
                    .await
            }
        }
    }

    async fn commit_interaction_terminal_outbox_replacements(
        &mut self,
        expected: &[crate::input_state::StoredInputState],
        replacements: Vec<crate::input_state::InputStatePersistenceRecord>,
        stale_reason: &'static str,
    ) -> Result<(), RuntimeDriverError> {
        let outcome = match self {
            DriverEntry::Ephemeral(_) => crate::store::InputStateBatchCasOutcome::Swapped,
            DriverEntry::Persistent(driver) => {
                driver
                    .compare_and_swap_interaction_terminal_outbox_replacements(
                        expected,
                        &replacements,
                    )
                    .await?
            }
        };
        if outcome == crate::store::InputStateBatchCasOutcome::Stale {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: stale_reason.to_string(),
            });
        }

        // The durable image is committed (or was already byte-identical) now.
        // Publish it into the shell without another await. If the caller was
        // cancelled while a store implementation completed the CAS after its
        // future was dropped, the idempotent retry reaches this same point.
        let ledger = self.shell_driver_mut().ledger_mut();
        let mut retained = Vec::with_capacity(replacements.len());
        for replacement in replacements {
            let mut state = replacement.into_stored().state;
            let live = ledger.get(&state.input_id).ok_or_else(|| {
                RuntimeDriverError::RecoveryCorruption {
                    reason: "committed input replacement has no retained native row".into(),
                }
            })?;
            state.authorization_audit = live
                .authorization_audit
                .retain_live_with_committed(&state.authorization_audit)
                .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                    reason: error.to_string(),
                })?;
            state.controller_client = live.controller_client.clone();
            retained.push(state);
        }
        for state in retained {
            ledger.recover(state);
        }
        Ok(())
    }

    fn realize_terminal_receipt_resolution(
        &self,
        authorized: &crate::completion::AuthorizedInputTerminalCompletion,
    ) -> Result<(), RuntimeDriverError> {
        let Some(input) = authorized.receipt_commit_input() else {
            return Ok(());
        };
        let shared = self.shared_dsl_authority();
        let quiescence = self.quiescence_counter();
        let result = {
            let mut authority = shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            crate::session_quiescence::doors::counted_apply(
                &mut authority,
                &quiescence,
                input.clone(),
            )
            .map(|_| ())
        };
        result.map_err(|error| {
            let reason = crate::meerkat_machine::dsl_authority::map_error(
                error,
                "ResolveAbandonedCompletionResult after durable receipt commit",
            );
            match self {
                DriverEntry::Persistent(driver) => driver.mark_durability_reload_required(
                    "terminal completion receipt realization",
                    reason,
                ),
                DriverEntry::Ephemeral(_) => RuntimeDriverError::RecoveryCorruption { reason },
            }
        })
    }

    pub(crate) async fn finalize_input_terminal_completion_batch(
        &mut self,
        authorized: crate::completion::AuthorizedInputTerminalCompletion,
    ) -> Result<(), RuntimeDriverError> {
        use crate::input_state::{
            InputTerminalCompletionPhase, interaction_terminal_payload_digest,
            validate_input_terminal_completion_batch,
        };
        if let DriverEntry::Persistent(driver) = self {
            driver.require_durability_ready()?;
        }
        let authorized_witness = authorized.witness().clone();
        if authorized_witness.runtime_id() != self.runtime_id() {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: "terminal completion authority belongs to a different logical runtime"
                    .to_string(),
            });
        }
        let input_ids = authorized_witness.input_ids().cloned().collect::<Vec<_>>();
        let current_witness = self.input_terminal_completion_authorization_witness(&input_ids)?;
        if current_witness != authorized_witness {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: "terminal completion authority no longer matches the exact owner, run, candidate, or recipient batch"
                    .to_string(),
            });
        }
        let requested = input_ids.iter().collect::<std::collections::HashSet<_>>();
        let expected = input_ids
            .iter()
            .map(|input_id| {
                self.as_driver()
                    .stored_input_state(input_id)
                    .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "terminal completion finalization lost recipient row {input_id}"
                        ),
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let has_interaction_terminal_outbox = expected
            .iter()
            .any(|stored| stored.state.interaction_terminal_outbox.is_some());
        if expected.iter().any(|stored| {
            stored
                .state
                .terminal_completion
                .as_ref()
                .is_some_and(|completion| {
                    completion.input_id != stored.state.input_id
                        || stored.seed.terminal_outcome.is_none()
                })
        }) {
            return Err(RuntimeDriverError::RecoveryCorruption {
                reason: "terminal completion row is not bound to the same terminal input state"
                    .to_string(),
            });
        }
        let mut rows = expected
            .iter()
            .map(|stored| {
                stored.state.terminal_completion.clone().ok_or_else(|| {
                    RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "terminal input {} lost its durable completion candidate",
                            stored.state.input_id
                        ),
                    }
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        rows.sort_by_key(|row| row.batch_ordinal);
        let owner = validate_input_terminal_completion_batch(&rows)
            .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
        let persisted_recipients = owner.completion_input_ids.as_ref().ok_or_else(|| {
            RuntimeDriverError::RecoveryCorruption {
                reason: "terminal completion owner lost its recipient set".to_string(),
            }
        })?;
        if persisted_recipients.len() != requested.len()
            || persisted_recipients
                .iter()
                .any(|input_id| !requested.contains(input_id))
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "terminal completion finalization did not match its durable recipient set"
                    .to_string(),
            });
        }
        let finalization = crate::input_state::InputTerminalCompletionFinalizationVerdict::
            from_runtime_observation(authorized.finalization());
        let receipt_digest =
            interaction_terminal_payload_digest(&(authorized.outcome(), finalization))
                .map_err(RuntimeDriverError::Internal)?;
        if let InputTerminalCompletionPhase::Finalized {
            receipt_digest: existing_digest,
            finalization: existing_finalization,
        } = &owner.phase
        {
            if crate::input_state::interaction_terminal_payload_digest_matches(
                &(authorized.outcome(), finalization),
                existing_digest,
            )
            .is_ok_and(|same| same)
                && existing_finalization == &finalization
                && owner.outcome.as_ref().is_some_and(|outcome| {
                    interaction_terminal_payload_digest(&(outcome, finalization))
                        .is_ok_and(|digest| digest == receipt_digest)
                })
            {
                let replacements = expected
                    .iter()
                    .filter(|replacement| {
                        (replacement.state.persisted_input.is_some()
                            && crate::store::input_state_payload_is_retirable(replacement))
                            || (!has_interaction_terminal_outbox
                                && replacement
                                    .state
                                    .terminal_completion
                                    .as_ref()
                                    .is_some_and(|completion| completion.candidate.is_some()))
                    })
                    .cloned()
                    .map(|mut replacement| {
                        if crate::store::input_state_payload_is_retirable(&replacement) {
                            replacement.state.persisted_input = None;
                        }
                        if !has_interaction_terminal_outbox
                            && let Some(completion) = replacement.state.terminal_completion.as_mut()
                        {
                            completion.candidate = None;
                            completion
                                .validate_row()
                                .map_err(RuntimeDriverError::Internal)?;
                        }
                        crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(
                            replacement,
                        )
                        .map_err(RuntimeDriverError::Internal)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if !replacements.is_empty() {
                    let compacted_ids = replacements
                        .iter()
                        .map(|replacement| replacement.as_stored().state.input_id.clone())
                        .collect::<std::collections::HashSet<_>>();
                    let compacted_expected = expected
                        .iter()
                        .filter(|replacement| compacted_ids.contains(&replacement.state.input_id))
                        .cloned()
                        .collect::<Vec<_>>();
                    self.commit_interaction_terminal_outbox_replacements(
                        &compacted_expected,
                        replacements,
                        "terminal completion payload retirement lost the exact durable CAS",
                    )
                    .await?;
                }
                self.realize_terminal_receipt_resolution(&authorized)?;
                if !has_interaction_terminal_outbox && let DriverEntry::Persistent(driver) = self {
                    driver
                        .archive_terminal_inputs_after_durable_receipt(&input_ids)
                        .await;
                }
                return Ok(());
            }
            return Err(RuntimeDriverError::RecoveryCorruption {
                reason:
                    "terminal completion was finalized with a different public outcome or finalization verdict"
                        .to_string(),
            });
        }

        let replacements = expected
            .iter()
            .cloned()
            .map(|mut replacement| {
                let completion =
                    replacement
                        .state
                        .terminal_completion
                        .as_mut()
                        .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                            reason: "terminal completion disappeared during finalization"
                                .to_string(),
                        })?;
                if !has_interaction_terminal_outbox {
                    completion.candidate = None;
                }
                completion.outcome = (completion.input_id == completion.owner_input_id)
                    .then(|| authorized.outcome().clone());
                completion.phase = InputTerminalCompletionPhase::Finalized {
                    receipt_digest: receipt_digest.clone(),
                    finalization,
                };
                completion
                    .validate_row()
                    .map_err(RuntimeDriverError::Internal)?;
                if crate::store::input_state_payload_is_retirable(&replacement) {
                    replacement.state.persisted_input = None;
                }
                crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(replacement)
                    .map_err(RuntimeDriverError::Internal)
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.commit_interaction_terminal_outbox_replacements(
            &expected,
            replacements,
            "terminal completion finalization lost the exact durable CAS",
        )
        .await?;
        // The exact receipt is durable now. Settle its generated result before
        // archiving removes the input facts, with no intervening await. A CAS
        // failure never mutates the live result slot; a retry reevaluates the
        // matching-run guard without replacing a newer run's correlation.
        self.realize_terminal_receipt_resolution(&authorized)?;
        if !has_interaction_terminal_outbox && let DriverEntry::Persistent(driver) = self {
            driver
                .archive_terminal_inputs_after_durable_receipt(&input_ids)
                .await;
        }
        Ok(())
    }

    pub(crate) async fn finalize_interaction_terminal_outboxes(
        &mut self,
        candidate_owner_input_id: &InputId,
        events: &[meerkat_core::event::AgentEvent],
        finalization: crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation,
    ) -> Result<(), RuntimeDriverError> {
        let mut by_id = std::collections::BTreeMap::new();
        for event in events {
            let interaction_id = crate::input_state::interaction_terminal_event_id(event)
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "runtime completion authority emitted a non-interaction terminal"
                        .to_string(),
                })?;
            if by_id.insert(interaction_id.0, event).is_some() {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: format!(
                        "runtime completion authority emitted duplicate interaction terminal {interaction_id}"
                    ),
                });
            }
        }

        let expected =
            self.stored_interaction_terminal_batch_for_owner(candidate_owner_input_id)?;
        let outboxes: Vec<_> = expected
            .iter()
            .filter_map(|stored| stored.state.interaction_terminal_outbox.clone())
            .collect();
        if outboxes.is_empty() {
            return Err(RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "interaction terminal owner {candidate_owner_input_id} lost its outbox before publication"
                ),
            });
        }
        let (completion_input_ids, candidate) =
            self.linked_terminal_candidate_for_outbox_batch(&outboxes)?;
        let persisted_input_ids: std::collections::BTreeSet<_> = completion_input_ids
            .iter()
            .map(ToString::to_string)
            .collect();
        // Completion receipts cover the whole runtime batch, while public
        // interaction terminals cover only inputs admitted with directed
        // interaction custody. Bind the outbox set to that stamped subset;
        // comparing it to every completion recipient rejects valid mixed
        // directed/nondirected batches before publication.
        let mut expected_directed_input_ids = std::collections::BTreeSet::new();
        for input_id in &completion_input_ids {
            let stored = self
                .as_driver()
                .stored_input_state(input_id)
                .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "interaction terminal completion lost recipient input {input_id}"
                    ),
                })?;
            if stored.state.directed_run_started_attribution.is_some() {
                expected_directed_input_ids.insert(input_id.to_string());
            }
        }
        let outbox_input_ids: std::collections::BTreeSet<_> = outboxes
            .iter()
            .map(|outbox| outbox.input_id.to_string())
            .collect();
        if !outbox_input_ids.is_subset(&persisted_input_ids)
            || expected_directed_input_ids != outbox_input_ids
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "directed terminal completion subset did not exactly match outbox rows: \
                     recipients={persisted_input_ids:?}, expected_directed={expected_directed_input_ids:?}, \
                     actual={outbox_input_ids:?}"
                ),
            });
        }
        let expected_ids: std::collections::BTreeSet<_> = outboxes
            .iter()
            .map(|outbox| outbox.interaction_id.0)
            .collect();
        let actual_ids: std::collections::BTreeSet<_> = by_id.keys().copied().collect();
        if expected_ids != actual_ids {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "generated completion batch did not exactly match directed outboxes: expected={expected_ids:?}, actual={actual_ids:?}"
                ),
            });
        }
        let candidate_owner_input_id = outboxes
            .first()
            .map(|outbox| outbox.candidate_owner_input_id.clone())
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason:
                    "generated completion emitted directed terminals without committed outboxes"
                        .to_string(),
            })?;
        let candidate_owner_count = outboxes
            .iter()
            .filter(|outbox| outbox.input_id == candidate_owner_input_id)
            .count();
        if candidate_owner_count != 1 {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "directed terminal outbox batch has {candidate_owner_count} rows for shared candidate owner {candidate_owner_input_id}"
                ),
            });
        }
        let candidate_owner = outboxes
            .iter()
            .find(|outbox| outbox.input_id == candidate_owner_input_id)
            .ok_or_else(|| {
                RuntimeDriverError::Internal(
                    "directed terminal outbox shared candidate owner disappeared".to_string(),
                )
            })?;
        let candidate = &candidate;
        let candidate_digest = candidate_owner.candidate_digest.as_str();
        let finalization_failed = finalization
            == crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Failed;
        for outbox in &outboxes {
            self.validate_interaction_outbox_owner_binding(outbox)?;
            if outbox.candidate_owner_input_id != candidate_owner_input_id
                || outbox.candidate_digest != candidate_digest
            {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: format!(
                        "directed terminal outbox batch shared-candidate reference mismatch for input {}",
                        outbox.input_id
                    ),
                });
            }
            let event = by_id.get(&outbox.interaction_id.0).ok_or_else(|| {
                RuntimeDriverError::Internal(
                    "exact directed terminal set changed during validation".to_string(),
                )
            })?;
            if !crate::input_state::interaction_terminal_candidate_matches_event(
                candidate,
                outbox.interaction_id,
                event,
                finalization_failed,
            ) {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: format!(
                        "generated terminal payload did not match committed candidate for interaction {}",
                        outbox.interaction_id
                    ),
                });
            }
        }

        let replacements = expected
            .iter()
            .cloned()
            .map(|mut replacement| {
                let replacement_input_id = replacement.state.input_id.clone();
                let live = replacement
                    .state
                    .interaction_terminal_outbox
                    .as_mut()
                    .ok_or_else(|| {
                        RuntimeDriverError::Internal(format!(
                            "interaction terminal outbox input {replacement_input_id} lost its retry carrier"
                        ))
                    })?;
                let event = (*by_id.get(&live.interaction_id.0).ok_or_else(|| {
                    RuntimeDriverError::Internal(
                        "exact directed terminal set changed during finalization".to_string(),
                    )
                })?)
                .clone();
                let digest = crate::input_state::interaction_terminal_payload_digest(&event)
                    .map_err(RuntimeDriverError::Internal)?;
                let owns_candidate = live.input_id == live.candidate_owner_input_id;
                match &live.phase {
                    crate::input_state::InteractionTerminalOutboxPhase::Candidate => {
                        live.phase =
                            crate::input_state::InteractionTerminalOutboxPhase::Finalized {
                                finalization_failed,
                                finalized_event: owns_candidate.then_some(event),
                                finalized_payload_digest: digest,
                            };
                    }
                    crate::input_state::InteractionTerminalOutboxPhase::Finalized {
                        finalization_failed: existing_failed,
                        finalized_event: Some(existing_event),
                        finalized_payload_digest: existing_digest,
                    } if owns_candidate
                        && crate::input_state::interaction_terminal_payload_digest(
                            existing_event,
                        )
                        .is_ok_and(|existing_event_digest| existing_event_digest == digest)
                        && existing_digest == &digest
                        && *existing_failed == finalization_failed => {}
                    crate::input_state::InteractionTerminalOutboxPhase::Finalized {
                        finalization_failed: existing_failed,
                        finalized_event: None,
                        finalized_payload_digest: existing_digest,
                    } if !owns_candidate
                        && existing_digest == &digest
                        && *existing_failed == finalization_failed => {}
                    _ => {
                        return Err(RuntimeDriverError::ValidationFailed {
                            reason: format!(
                                "interaction terminal finalization conflict for input {}",
                                live.input_id
                            ),
                        });
                    }
                }
                live.validate().map_err(RuntimeDriverError::Internal)?;
                if crate::store::input_state_payload_is_retirable(&replacement) {
                    replacement.state.persisted_input = None;
                }
                crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(replacement)
                    .map_err(RuntimeDriverError::Internal)
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.commit_interaction_terminal_outbox_replacements(
            &expected,
            replacements,
            "interaction terminal finalization lost the exact durable CAS",
        )
        .await
    }

    pub(crate) async fn mark_interaction_terminal_outboxes_published(
        &mut self,
        candidate_owner_input_id: &InputId,
        receipts: &[meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt],
    ) -> Result<(), RuntimeDriverError> {
        let mut by_id = std::collections::BTreeMap::new();
        for receipt in receipts {
            if by_id.insert(receipt.interaction_id().0, receipt).is_some() {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: "duplicate interaction terminal publication receipt".to_string(),
                });
            }
        }
        let directed_expected =
            self.stored_interaction_terminal_batch_for_owner(candidate_owner_input_id)?;
        let outboxes: Vec<_> = directed_expected
            .iter()
            .filter_map(|stored| stored.state.interaction_terminal_outbox.clone())
            .collect();
        crate::input_state::validate_interaction_terminal_outbox_batch_shape(&outboxes)
            .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
        let expected_ids: std::collections::BTreeSet<_> = outboxes
            .iter()
            .map(|outbox| outbox.interaction_id.0)
            .collect();
        if expected_ids != by_id.keys().copied().collect() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "publication receipts did not exactly match finalized outbox batch"
                    .to_string(),
            });
        }
        for outbox in &outboxes {
            self.validate_interaction_outbox_owner_binding(outbox)?;
        }
        let completion_owner_input_id = directed_expected
            .first()
            .and_then(|stored| stored.state.terminal_completion.as_ref())
            .map(|completion| completion.owner_input_id.clone())
            .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "interaction terminal owner {candidate_owner_input_id} lost its terminal-completion identity"
                ),
            })?;
        let completion_owner_stored = self
            .as_driver()
            .stored_input_state(&completion_owner_input_id)
            .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "interaction terminal batch points to missing terminal-completion owner {completion_owner_input_id}"
                ),
            })?;
        let completion_input_ids = completion_owner_stored
            .state
            .terminal_completion
            .as_ref()
            .and_then(|completion| completion.completion_input_ids.clone())
            .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "terminal-completion owner {completion_owner_input_id} lost its canonical recipients"
                ),
            })?;
        let mut terminal_completions = completion_input_ids
            .iter()
            .map(|input_id| {
                self.as_driver()
                    .stored_input_state(input_id)
                    .and_then(|stored| stored.state.terminal_completion)
                    .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "interaction terminal publication lost terminal-completion recipient {input_id}"
                        ),
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        terminal_completions.sort_by_key(|completion| completion.batch_ordinal);
        let completion_batch_owner =
            crate::input_state::validate_input_terminal_completion_batch(&terminal_completions)
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
        if !matches!(
            completion_batch_owner.phase,
            crate::input_state::InputTerminalCompletionPhase::Finalized { .. }
        ) || outboxes.iter().any(|outbox| {
            outbox.candidate_digest != completion_batch_owner.candidate_digest
                || outbox.completion_input_ids_digest
                    != completion_batch_owner.completion_input_ids_digest
        }) {
            return Err(RuntimeDriverError::RecoveryCorruption {
                reason:
                    "interaction terminal publication is not bound to one exact finalized terminal-completion batch"
                        .to_string(),
            });
        }
        let all_finalized = outboxes.iter().all(|outbox| {
            matches!(
                outbox.phase,
                crate::input_state::InteractionTerminalOutboxPhase::Finalized { .. }
            )
        });
        let all_published = outboxes.iter().all(|outbox| {
            matches!(
                outbox.phase,
                crate::input_state::InteractionTerminalOutboxPhase::Published { .. }
            )
        });
        if !all_finalized && !all_published {
            return Err(RuntimeDriverError::RecoveryCorruption {
                reason: "interaction terminal publication batch has split durable phase"
                    .to_string(),
            });
        }

        let mut expected_by_input = directed_expected
            .into_iter()
            .map(|stored| (stored.state.input_id.clone(), stored))
            .collect::<std::collections::HashMap<_, _>>();
        expected_by_input
            .entry(completion_owner_input_id.clone())
            .or_insert(completion_owner_stored);
        let mut expected = expected_by_input.into_values().collect::<Vec<_>>();
        expected.sort_by_key(|stored| stored.state.input_id.0);
        let replacements = expected
            .iter()
            .cloned()
            .map(|mut replacement| {
                let replacement_input_id = replacement.state.input_id.clone();
                if let Some(live) = replacement.state.interaction_terminal_outbox.as_mut() {
                    let receipt = by_id.get(&live.interaction_id.0).ok_or_else(|| {
                        RuntimeDriverError::Internal(
                            "exact publication receipt set changed during persistence".to_string(),
                        )
                    })?;
                    let publication = crate::input_state::InteractionTerminalPublication {
                        terminal_seq: receipt.terminal_seq(),
                        payload_digest: receipt.payload_digest().to_string(),
                    };
                    match &live.phase {
                        crate::input_state::InteractionTerminalOutboxPhase::Finalized {
                            finalization_failed,
                            finalized_payload_digest,
                            ..
                        } if finalized_payload_digest == &publication.payload_digest => {
                            let finalization_failed = *finalization_failed;
                            live.released_0831_candidate = None;
                            live.released_0831_completion_input_ids = None;
                            live.phase =
                                crate::input_state::InteractionTerminalOutboxPhase::Published {
                                    finalization_failed,
                                    publication,
                                };
                        }
                        crate::input_state::InteractionTerminalOutboxPhase::Published {
                            publication: existing,
                            ..
                        } if existing.terminal_seq == publication.terminal_seq
                            && existing.payload_digest == publication.payload_digest => {}
                        _ => {
                            return Err(RuntimeDriverError::ValidationFailed {
                                reason: format!(
                                    "interaction terminal publication receipt conflict for input {}",
                                    live.input_id
                                ),
                            });
                        }
                    }
                    live.validate().map_err(RuntimeDriverError::Internal)?;
                }
                if replacement_input_id == completion_owner_input_id {
                    let completion = replacement
                        .state
                        .terminal_completion
                        .as_mut()
                        .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                            reason:
                                "terminal-completion owner disappeared before publication compaction"
                                    .to_string(),
                        })?;
                    completion.candidate = None;
                    completion
                        .validate_row()
                        .map_err(RuntimeDriverError::Internal)?;
                }
                if crate::store::input_state_payload_is_retirable(&replacement) {
                    replacement.state.persisted_input = None;
                }
                crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(replacement)
                    .map_err(RuntimeDriverError::Internal)
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.commit_interaction_terminal_outbox_replacements(
            &expected,
            replacements,
            "interaction terminal publication receipt lost the exact durable CAS",
        )
        .await?;
        if let DriverEntry::Persistent(driver) = self {
            driver
                .archive_terminal_inputs_after_durable_receipt(&completion_input_ids)
                .await;
        }
        Ok(())
    }

    pub(crate) fn runtime_id(&self) -> &LogicalRuntimeId {
        match self {
            DriverEntry::Ephemeral(d) => d.runtime_id(),
            DriverEntry::Persistent(d) => d.runtime_id(),
        }
    }

    pub(crate) fn session_persistence_profile(
        &self,
    ) -> Option<crate::store::RuntimeSessionPersistenceProfile> {
        match self {
            DriverEntry::Ephemeral(_) => None,
            DriverEntry::Persistent(driver) => Some(driver.session_persistence_profile()),
        }
    }

    pub(crate) async fn load_pending_compaction_projections(
        &self,
    ) -> Result<Vec<meerkat_core::CompactionProjectionIntent>, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(_) => Ok(Vec::new()),
            DriverEntry::Persistent(driver) => driver.load_pending_compaction_projections().await,
        }
    }

    pub(crate) async fn mark_compaction_projection_finalized(
        &self,
        projection: &meerkat_core::CompactionProjectionId,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(_) => Err(RuntimeDriverError::Internal(
                "ephemeral runtime cannot finalize a durable compaction outbox".to_string(),
            )),
            DriverEntry::Persistent(driver) => {
                driver
                    .mark_compaction_projection_finalized(projection)
                    .await
            }
        }
    }

    /// Discard `run_id`'s provisional tail by its exact authority, if the
    /// store holds it; see `PersistentRuntimeDriver::discard_run_provisional_tail`.
    /// An ephemeral runtime keeps no tail.
    pub(crate) async fn discard_run_provisional_tail(
        &self,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> Result<bool, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(_) => Ok(true),
            DriverEntry::Persistent(driver) => driver.discard_run_provisional_tail(run_id).await,
        }
    }

    /// Whether `run_id`'s provisional tail records that the run re-based; see
    /// `PersistentRuntimeDriver::run_tail_records_rebase`. An ephemeral
    /// runtime keeps no tail.
    pub(crate) async fn run_tail_records_rebase(
        &self,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> Result<bool, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(_) => Ok(false),
            DriverEntry::Persistent(driver) => driver.run_tail_records_rebase(run_id).await,
        }
    }

    /// The run whose provisional tail the store holds for this runtime, if
    /// any. An ephemeral runtime keeps none.
    pub(crate) async fn provisional_tail_run(
        &self,
    ) -> Result<Option<meerkat_core::lifecycle::RunId>, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(_) => Ok(None),
            DriverEntry::Persistent(driver) => driver.provisional_tail_run().await,
        }
    }

    pub(crate) async fn load_compaction_checkpoint_snapshot(
        &self,
    ) -> Result<Option<Arc<Vec<u8>>>, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(_) => Ok(None),
            DriverEntry::Persistent(driver) => driver.load_compaction_checkpoint_snapshot().await,
        }
    }

    /// The committed HeadCanonical head authority; see
    /// `PersistentRuntimeDriver::committed_head_canonical_authority`.
    pub(crate) async fn committed_head_canonical_authority(
        &self,
    ) -> Result<meerkat_core::CommittedSessionBoundaryAuthority, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(_) => Err(RuntimeDriverError::Internal(
                "ephemeral runtime holds no committed HeadCanonical authority".to_string(),
            )),
            DriverEntry::Persistent(driver) => driver.committed_head_canonical_authority().await,
        }
    }

    pub(crate) async fn commit_compaction_checkpoint_snapshot(
        &self,
        session_snapshot: Arc<Vec<u8>>,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(_) => Err(RuntimeDriverError::Internal(
                "ephemeral runtime cannot prepare a durable compaction checkpoint".to_string(),
            )),
            DriverEntry::Persistent(driver) => {
                driver
                    .commit_compaction_checkpoint_snapshot(session_snapshot)
                    .await
            }
        }
    }

    pub(crate) fn as_driver(&self) -> &dyn RuntimeDriver {
        match self {
            DriverEntry::Ephemeral(d) => d,
            DriverEntry::Persistent(d) => d,
        }
    }

    /// The inputs among `input_ids` that the generated stop classifier
    /// retains now; see [`EphemeralRuntimeDriver::stop_retained_input_ids`].
    pub(crate) fn stop_retained_input_ids(
        &mut self,
        input_ids: &[InputId],
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d.stop_retained_input_ids(input_ids),
            DriverEntry::Persistent(d) => d.inner_mut().stop_retained_input_ids(input_ids),
        }
    }

    /// The inputs a committed stop kept queued for the next start, with the
    /// time the stop kept them: non-terminal, and carrying the stop's mark.
    pub(crate) fn stop_requeued_inputs(&self) -> Vec<(InputId, chrono::DateTime<chrono::Utc>)> {
        let driver = self.as_driver();
        driver
            .active_input_ids()
            .into_iter()
            .filter_map(|input_id| {
                let stopped_at = driver.input_state(&input_id)?.stop_requeue?.stopped_at;
                Some((input_id, stopped_at))
            })
            .collect()
    }

    /// Input admissions of this driver; see
    /// [`EphemeralRuntimeDriver::subscribe_admissions`].
    pub(crate) fn subscribe_admissions(&self) -> crate::tokio::sync::watch::Receiver<u64> {
        match self {
            DriverEntry::Ephemeral(d) => d.subscribe_admissions(),
            DriverEntry::Persistent(d) => d.inner_ref().subscribe_admissions(),
        }
    }

    /// Committed input lifecycle steps of this driver; see
    /// [`EphemeralRuntimeDriver::subscribe_input_transitions`]. A persistent
    /// driver commits every input step through its inner driver.
    pub(crate) fn subscribe_input_transitions(&self) -> crate::tokio::sync::watch::Receiver<u64> {
        match self {
            DriverEntry::Ephemeral(d) => d.subscribe_input_transitions(),
            DriverEntry::Persistent(d) => d.inner_ref().subscribe_input_transitions(),
        }
    }

    /// See [`EphemeralRuntimeDriver::apply_without_run_for_test`].
    #[cfg(test)]
    pub(crate) fn apply_without_run_for_test(
        &mut self,
        input_id: &InputId,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d.apply_without_run_for_test(input_id),
            DriverEntry::Persistent(d) => d.inner_mut().apply_without_run_for_test(input_id),
        }
    }

    /// Consume inputs at `AppliedPendingConsumption` through the generated
    /// lifecycle, as a completed run's boundary does.
    #[cfg(test)]
    pub(crate) fn consume_inputs_for_test(
        &mut self,
        input_ids: &[InputId],
        run_id: &RunId,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d.consume_inputs(input_ids, run_id),
            DriverEntry::Persistent(d) => d.inner_mut().consume_inputs(input_ids, run_id),
        }
    }

    /// Machine-owned per-run boundary counter — the single producer of the
    /// run-boundary receipt sequence (dogma K10).
    pub(crate) fn run_boundary_sequence(&self, run_id: &RunId) -> u64 {
        match self {
            DriverEntry::Ephemeral(d) => d.run_boundary_sequence(run_id),
            DriverEntry::Persistent(d) => d.inner_ref().run_boundary_sequence(run_id),
        }
    }

    pub(crate) fn terminal_boundary_sequence(
        &self,
        run_id: &RunId,
    ) -> Result<u64, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d.terminal_boundary_sequence(run_id),
            DriverEntry::Persistent(d) => d.inner_ref().terminal_boundary_sequence(run_id),
        }
    }

    pub(crate) fn machine_commit_terminal_boundary_sequence(
        &mut self,
        run_id: &RunId,
        boundary_sequence: u64,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => {
                d.machine_commit_terminal_boundary_sequence(run_id, boundary_sequence)
            }
            DriverEntry::Persistent(d) => d
                .inner_mut()
                .machine_commit_terminal_boundary_sequence(run_id, boundary_sequence),
        }
    }

    pub(crate) fn as_driver_mut(&mut self) -> &mut dyn RuntimeDriver {
        match self {
            DriverEntry::Ephemeral(d) => d,
            DriverEntry::Persistent(d) => d,
        }
    }

    pub(crate) fn resolve_admission_with_active_turn_boundary(
        &self,
        input: &Input,
        active_turn_boundary_available: bool,
    ) -> Result<ResolvedAdmission, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => {
                d.resolve_admission_with_active_turn_boundary(input, active_turn_boundary_available)
            }
            DriverEntry::Persistent(d) => {
                d.resolve_admission_with_active_turn_boundary(input, active_turn_boundary_available)
            }
        }
    }

    pub(crate) fn resolve_admission_without_wake_with_active_turn_boundary(
        &self,
        input: &Input,
        active_turn_boundary_available: bool,
    ) -> Result<ResolvedAdmission, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d
                .resolve_admission_without_wake_with_active_turn_boundary(
                    input,
                    active_turn_boundary_available,
                ),
            DriverEntry::Persistent(d) => d
                .resolve_admission_without_wake_with_active_turn_boundary(
                    input,
                    active_turn_boundary_available,
                ),
        }
    }

    /// Reuse the current admission owner before cold credential maintenance.
    /// The caller holds the actual current session mutation gate and lease.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn authenticate_work(&self, input: &Input) -> Result<(), RuntimeDriverError> {
        match self {
            Self::Ephemeral(driver) => driver.authenticate_work(input),
            Self::Persistent(driver) => {
                driver.require_durability_ready()?;
                driver.inner_ref().authenticate_work(input)
            }
        }
    }

    pub(crate) fn authenticate_work_with_credential(
        &self,
        input: &Input,
        custody: &super::credential_custody::NativeCredentialCustody,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            Self::Ephemeral(driver) => driver.authenticate_work_with_credential(input, custody),
            Self::Persistent(driver) => {
                driver.require_durability_ready()?;
                driver
                    .inner_ref()
                    .authenticate_work_with_credential(input, custody)
            }
        }
    }

    pub(crate) async fn accept_resolved_input_with_credential(
        &mut self,
        input: Input,
        resolved: ResolvedAdmission,
        custody: &super::credential_custody::NativeCredentialCustody,
    ) -> Result<AcceptOutcome, RuntimeDriverError> {
        self.authenticate_work_with_credential(&input, custody)?;
        match self {
            Self::Ephemeral(driver) => {
                driver.accept_resolved_input_with_credential(input, resolved, custody)
            }
            Self::Persistent(driver) => {
                driver
                    .accept_resolved_input_with_credential(input, resolved, custody)
                    .await
            }
        }
    }

    #[cfg(test)]
    pub(crate) async fn accept_resolved_input(
        &mut self,
        input: Input,
        resolved: ResolvedAdmission,
    ) -> Result<AcceptOutcome, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d.accept_resolved_input(input, resolved).await,
            DriverEntry::Persistent(d) => d.accept_resolved_input(input, resolved).await,
        }
    }

    pub(crate) async fn preview_accept_resolved_input(
        &self,
        input: Input,
        resolved: &ResolvedAdmission,
    ) -> Result<AcceptOutcome, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d.preview_accept_resolved_input(input, resolved).await,
            DriverEntry::Persistent(d) => d.preview_accept_resolved_input(input, resolved).await,
        }
    }

    pub(crate) async fn machine_normalize_live_boundary_unavailable(
        &mut self,
        input_id: &InputId,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(driver) => {
                driver.machine_normalize_live_boundary_unavailable(input_id)
            }
            DriverEntry::Persistent(driver) => {
                driver
                    .machine_normalize_live_boundary_unavailable(input_id)
                    .await
            }
        }
    }

    pub(crate) fn input_phase(&self, input_id: &InputId) -> Option<InputLifecycleState> {
        self.as_driver().input_phase(input_id)
    }

    pub(crate) fn input_last_run_id(&self, input_id: &InputId) -> Option<RunId> {
        self.as_driver().input_last_run_id(input_id)
    }

    pub(crate) fn input_last_boundary_sequence(&self, input_id: &InputId) -> Option<u64> {
        self.as_driver().input_last_boundary_sequence(input_id)
    }

    #[cfg(test)]
    pub(crate) fn input_runtime_boundary(
        &self,
        input_id: &InputId,
    ) -> Option<crate::meerkat_machine::dsl::RecoveredRunApplyBoundary> {
        match self {
            DriverEntry::Ephemeral(d) => d.input_runtime_boundary(input_id),
            DriverEntry::Persistent(d) => d.inner_ref().input_runtime_boundary(input_id),
        }
    }

    #[cfg(test)]
    pub(crate) fn input_runtime_execution_kind(
        &self,
        input_id: &InputId,
    ) -> Option<crate::meerkat_machine::dsl::RecoveredRuntimeExecutionKind> {
        match self {
            DriverEntry::Ephemeral(d) => d.input_runtime_execution_kind(input_id),
            DriverEntry::Persistent(d) => d.inner_ref().input_runtime_execution_kind(input_id),
        }
    }

    #[cfg(test)]
    pub(crate) fn input_peer_response_terminal_apply_intent(
        &self,
        input_id: &InputId,
    ) -> Option<crate::meerkat_machine::dsl::RecoveredPeerResponseTerminalApplyIntent> {
        match self {
            DriverEntry::Ephemeral(d) => d.input_peer_response_terminal_apply_intent(input_id),
            DriverEntry::Persistent(d) => d
                .inner_ref()
                .input_peer_response_terminal_apply_intent(input_id),
        }
    }

    #[cfg(test)]
    pub(crate) fn input_is_prompt_for_batch(&self, input_id: &InputId) -> Option<bool> {
        match self {
            DriverEntry::Ephemeral(d) => d.input_is_prompt_for_batch(input_id),
            DriverEntry::Persistent(d) => d.inner_ref().input_is_prompt_for_batch(input_id),
        }
    }

    pub(crate) fn input_terminal_outcome(
        &self,
        input_id: &InputId,
    ) -> Option<crate::input_state::InputTerminalOutcome> {
        match self {
            DriverEntry::Ephemeral(d) => d.input_terminal_outcome(input_id),
            DriverEntry::Persistent(d) => d.inner_ref().input_terminal_outcome(input_id),
        }
    }

    /// Load the live rows the exact completion projection needs for
    /// `input_id`: the target alone when it carries no receipt, otherwise
    /// every recipient row of its batch in canonical order. `None` means the
    /// target is not held in memory (never admitted here, or archived after
    /// its durable obligations closed).
    pub(crate) fn exact_input_terminal_completion_rows(
        &self,
        input_id: &InputId,
    ) -> Result<Option<Vec<crate::input_state::StoredInputState>>, RuntimeDriverError> {
        let Some(target) = self.as_driver().stored_input_state(input_id) else {
            return Ok(None);
        };
        let Some(target_completion) = target.state.terminal_completion.as_ref() else {
            return Ok(Some(vec![target]));
        };
        let owner_input_id = target_completion.owner_input_id.clone();
        let owner = if owner_input_id == *input_id {
            target
        } else {
            self.as_driver()
                .stored_input_state(&owner_input_id)
                .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                    reason: "terminal completion target lost its canonical owner row".to_string(),
                })?
        };
        let recipient_ids = owner
            .state
            .terminal_completion
            .as_ref()
            .and_then(|completion| completion.completion_input_ids.as_ref())
            .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: "terminal completion owner lost its recipient set".to_string(),
            })?;
        recipient_ids
            .iter()
            .map(|recipient_id| {
                self.as_driver()
                    .stored_input_state(recipient_id)
                    .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                        reason: format!(
                            "terminal completion batch lost recipient row {recipient_id}"
                        ),
                    })
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }

    pub(crate) fn exact_input_terminal_completion_outcome(
        &self,
        input_id: &InputId,
    ) -> Result<Option<crate::completion::CompletionOutcome>, RuntimeDriverError> {
        let Some(rows) = self.exact_input_terminal_completion_rows(input_id)? else {
            return Ok(None);
        };
        crate::input_state::input_terminal_completion_outcome(&rows, input_id)
            .map_err(crate::input_state::InputTerminalCompletionReadError::into_driver_error)
    }

    pub(crate) fn silent_comms_intents(&self) -> Vec<String> {
        match self {
            DriverEntry::Ephemeral(d) => d.silent_comms_intents(),
            DriverEntry::Persistent(d) => d.silent_comms_intents(),
        }
    }

    /// Reserve a job-end turn that the retained-work carrier delivers; see
    /// [`EphemeralRuntimeDriver::reserve_starter_job_ended_turn`].
    pub(crate) fn reserve_starter_job_ended_turn(
        &mut self,
    ) -> Result<Option<u64>, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d.reserve_starter_job_ended_turn(),
            DriverEntry::Persistent(d) => d.inner_mut().reserve_starter_job_ended_turn(),
        }
    }

    /// Settle the open reservation of a job-end turn; see
    /// [`EphemeralRuntimeDriver::settle_starter_job_ended_turn_reservation`].
    pub(crate) fn settle_starter_job_ended_turn_reservation(
        &mut self,
        reservation: u64,
        committed: bool,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => {
                d.settle_starter_job_ended_turn_reservation(reservation, committed)
            }
            DriverEntry::Persistent(d) => d
                .inner_mut()
                .settle_starter_job_ended_turn_reservation(reservation, committed),
        }
    }

    pub(crate) fn runtime_lifecycle_facts(
        &self,
    ) -> Result<crate::meerkat_machine::RuntimeLifecycleFacts, RuntimeDriverError> {
        let state = self.runtime_state();
        crate::meerkat_machine::classify_runtime_lifecycle_state(state).map_err(|reason| {
            RuntimeDriverError::Internal(format!(
                "generated runtime lifecycle classification failed for {state}: {reason}"
            ))
        })
    }

    /// Whether this session is quiescent for detached-wake purposes.
    ///
    /// A session is quiescent when it is idle/attached (not running) AND has
    /// no non-terminal inputs in its ledger. Queued-only inputs intentionally
    /// block quiescence — `accept_input_without_wake` stages work without
    /// waking, so detached-wake must not race with pending queue processing.
    pub(crate) fn is_quiescent_for_detached_wake(&self) -> bool {
        match self.runtime_lifecycle_facts() {
            Ok(facts) => facts.can_prepare_run() && self.as_driver().active_input_ids().is_empty(),
            Err(error) => {
                tracing::error!(
                    error = %error,
                    "failed closed while classifying runtime quiescence"
                );
                false
            }
        }
    }

    pub(crate) fn runtime_loop_queue_admission(
        &self,
        current_run_bound: bool,
    ) -> Result<crate::meerkat_machine::RuntimeLoopQueueAdmissionPlan, RuntimeDriverError> {
        let state = self.runtime_state();
        crate::meerkat_machine::classify_runtime_loop_queue_admission(state, current_run_bound)
            .map_err(|reason| {
                RuntimeDriverError::Internal(format!(
                    "generated runtime-loop queue admission failed for {state}: {reason}"
                ))
            })
    }

    /// Inspect the current typed post-admission signal without draining it.
    pub(crate) fn post_admission_signal(&self) -> crate::driver::ephemeral::PostAdmissionSignal {
        match self {
            DriverEntry::Ephemeral(d) => d.post_admission_signal(),
            DriverEntry::Persistent(d) => d.post_admission_signal(),
        }
    }

    pub(crate) fn set_executor_work_authorization_support(&mut self, supported: bool) {
        match self {
            DriverEntry::Ephemeral(d) => d.set_executor_work_authorization_support(supported),
            DriverEntry::Persistent(d) => d
                .inner_mut()
                .set_executor_work_authorization_support(supported),
        }
    }

    /// Give the driver a lineage clone of the registration's hosting claim,
    /// for the work contexts it stages with a consent scope.
    pub(crate) fn set_consent_hosting(
        &mut self,
        claim: meerkat_core::session_hosting::HostingClaim,
    ) {
        match self {
            DriverEntry::Ephemeral(d) => d.set_consent_hosting(Some(claim)),
            DriverEntry::Persistent(d) => d.inner_mut().set_consent_hosting(Some(claim)),
        }
    }

    /// Give the driver the blob store of its session
    /// ([`PersistentRuntimeDriver::bind_blob_store`]). A storeless driver
    /// keeps no durable copy of an input, so it has no store to be given.
    pub(crate) fn bind_blob_store(&mut self, blob_store: Arc<dyn meerkat_core::BlobStore>) {
        match self {
            DriverEntry::Ephemeral(_) => {}
            DriverEntry::Persistent(d) => d.bind_blob_store(blob_store),
        }
    }

    pub(crate) fn batch_work_authorization(
        &self,
        run_id: &RunId,
        input_ids: &[InputId],
    ) -> Result<Option<meerkat_core::WorkAuthorizationContext>, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d.batch_work_authorization(run_id, input_ids),
            DriverEntry::Persistent(d) => d.inner_ref().batch_work_authorization(run_id, input_ids),
        }
    }

    /// The request-only contexts the rows of `input_ids` hold from their
    /// admissions, for the turn that takes them.
    pub(crate) fn batch_admitted_turn_contexts(
        &self,
        input_ids: &[InputId],
    ) -> Vec<meerkat_core::lifecycle::run_primitive::TurnRequestContext> {
        match self {
            DriverEntry::Ephemeral(d) => d.batch_admitted_turn_contexts(input_ids),
            DriverEntry::Persistent(d) => d.inner_ref().batch_admitted_turn_contexts(input_ids),
        }
    }

    pub(crate) fn shared_dsl_authority(
        &self,
    ) -> crate::driver::ephemeral::SharedIngressDslAuthority {
        match self {
            DriverEntry::Ephemeral(d) => d.shared_dsl_authority(),
            DriverEntry::Persistent(d) => d.inner_ref().shared_dsl_authority(),
        }
    }

    /// The quiescence counter that belongs to [`Self::shared_dsl_authority`].
    pub(crate) fn quiescence_counter(&self) -> crate::session_quiescence::SessionQuiescenceCounter {
        self.shell_driver().quiescence_counter()
    }

    pub(crate) fn absorb_post_admission_effects(
        &mut self,
        effects: &[crate::meerkat_machine::dsl::MeerkatMachineEffect],
    ) {
        match self {
            DriverEntry::Ephemeral(d) => d.absorb_post_admission_effects(effects),
            DriverEntry::Persistent(d) => d.absorb_post_admission_effects(effects),
        }
    }

    pub(crate) fn hydrate_authorized_batch(
        &mut self,
        batch: &AuthorizedRuntimeLoopBatch,
    ) -> Result<Vec<(InputId, crate::input::Input)>, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d.hydrate_authorized_batch(batch),
            DriverEntry::Persistent(d) => d.hydrate_authorized_batch(batch),
        }
    }

    /// Get access to the driver's ingress state (queue lanes, admission
    /// metadata) through the concrete driver shell. This is a thin passthrough
    /// facade — the driver itself owns the DSL and the shell metadata maps.
    pub(crate) fn driver_ingress(&self) -> IngressView<'_> {
        match self {
            DriverEntry::Ephemeral(d) => IngressView { driver: d },
            DriverEntry::Persistent(d) => IngressView {
                driver: d.inner_ref(),
            },
        }
    }

    pub(crate) fn runtime_state(&self) -> crate::runtime_state::RuntimeState {
        let authority = self.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::meerkat_machine::dsl_authority::runtime_phase_from_authority(&authority)
    }

    pub(crate) fn current_run_id(&self) -> Option<RunId> {
        let authority = self.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::meerkat_machine::dsl_authority::current_run_id_from_authority(&authority)
    }

    /// The run this live authority keeps resumable after a restart, if any.
    /// A live fact: it is never persisted and every registration derives it
    /// again from the stored run cursor.
    pub(crate) fn resumable_run_id(&self) -> Option<RunId> {
        let authority = self.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::meerkat_machine::dsl_authority::resumable_run_id_from_authority(&authority)
    }

    /// The inputs of the stored run cursor that this registration's input
    /// recovery discarded while it marked the cursor's run resumable. A live
    /// fact: it is never persisted, and a new registration holds none.
    pub(crate) fn recovery_discarded_cursor_inputs(&self) -> std::collections::HashSet<InputId> {
        let authority = self.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::meerkat_machine::dsl_authority::recovery_discarded_cursor_inputs_from_authority(
            &authority,
        )
    }

    /// Release the resumable run `run_id` to ordinary requeue: its kept
    /// inputs return to Queued, committed durably on the persistent driver.
    /// Returns the requeued inputs; the caller wakes the loop.
    pub(crate) async fn release_resumable_run(
        &mut self,
        run_id: &RunId,
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(driver) => {
                let checkpoint = driver.rollback_snapshot();
                match driver.release_resumable_run_inputs(run_id) {
                    Ok(requeued) => Ok(requeued),
                    Err(error) => {
                        driver.restore_rollback_snapshot(checkpoint);
                        Err(error)
                    }
                }
            }
            DriverEntry::Persistent(driver) => driver.release_resumable_run(run_id).await,
        }
    }

    /// Settle the resumable run `run_id` and abandon its kept inputs with
    /// `reason`, committed durably on the persistent driver. Only
    /// `ResumeRefused`, `Cancelled` and `RequeueExpired` are accepted.
    /// Returns the abandoned inputs; the caller fails their completion
    /// waiters and owes the runless-terminal announcement.
    pub(crate) async fn settle_resumable_run(
        &mut self,
        run_id: &RunId,
        reason: crate::input_state::InputAbandonReason,
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(driver) => {
                let checkpoint = driver.rollback_snapshot();
                match driver.settle_resumable_run_inputs(run_id, reason) {
                    Ok(abandoned) => Ok(abandoned),
                    Err(error) => {
                        driver.restore_rollback_snapshot(checkpoint);
                        Err(error)
                    }
                }
            }
            DriverEntry::Persistent(driver) => driver.settle_resumable_run(run_id, reason).await,
        }
    }

    /// Settle the resumable run `run_id` as [`Self::settle_resumable_run`]
    /// does, and stage, in the same durable commit, the runless
    /// runtime-termination carrier its kept inputs are owed
    /// (`termination_reason`), as a stop or an archive stages for the queued
    /// inputs it ends. A directed kept input then gets its interaction
    /// terminal (an `InteractionFailed`) from the committed outbox, exactly
    /// once, whoever drains it; a nondirected one gets its terminal
    /// completion batch. Every settle site goes through here: settling a
    /// kept run used to stage nothing, so a directed caller of the run never
    /// learned that it ended.
    ///
    /// The run's own terminal is read here too, before the settlement
    /// retires the inputs' payloads: the transcript identity its rounds
    /// carry, merged from its bound inputs as its resume would have
    /// dispatched them. Its execution ended in an earlier process, which
    /// published no terminal, so the caller publishes this one on the
    /// session's event stream once it releases the driver. It is not part of
    /// the durable commit: a crash after the commit and before the
    /// publication loses it, and no later start publishes it.
    pub(crate) async fn settle_resumable_run_with_terminals(
        &mut self,
        run_id: &RunId,
        reason: crate::input_state::InputAbandonReason,
        termination_reason: &str,
    ) -> Result<SettledResumableRun, RuntimeDriverError> {
        let kept = self.ended_resumable_run_kept_inputs(run_id);
        let terminal = self.session_id().map(|session_id| {
            meerkat_core::lifecycle::SettledRunTerminal::new(
                session_id,
                run_id.clone(),
                self.settled_run_transcript_identity(run_id, &kept),
                settled_run_cause(&reason),
            )
        });
        let prepared = self.prepare_runless_runtime_terminated_interaction_outboxes(
            &kept,
            termination_reason.to_string(),
        )?;
        match self.settle_resumable_run(run_id, reason).await {
            Ok(abandoned) => Ok(SettledResumableRun {
                abandoned,
                batches: Self::commit_prepared_runless_interaction_terminal_outboxes(prepared),
                terminal,
            }),
            Err(error) => {
                self.rollback_prepared_runless_interaction_terminal_outboxes(prepared);
                Err(error)
            }
        }
    }

    /// The transcript identity the rounds of the open run `run_id` carry:
    /// its bound inputs, hydrated and merged as its resume would merge them,
    /// under the run's id. Only the run id when the inputs cannot be
    /// hydrated or merged.
    fn settled_run_transcript_identity(
        &self,
        run_id: &RunId,
        input_ids: &[InputId],
    ) -> meerkat_core::types::TranscriptMessageIdentity {
        let merged = self
            .hydrate_resumed_run_inputs(run_id, input_ids)
            .ok()
            .and_then(|staged| {
                let staged_ids: Vec<InputId> = staged.iter().map(|(id, _)| id.clone()).collect();
                let semantics = machine_batch_runtime_semantics(self, &staged_ids)?;
                crate::runtime_loop::merge_batch_turn_metadata(&staged, &semantics)
                    .ok()
                    .flatten()
            });
        match merged {
            Some(metadata) => metadata.transcript_identity.with_run_id(run_id.clone()),
            None => {
                tracing::warn!(
                    %run_id,
                    "the settled run's inputs did not merge; its terminal names the run only"
                );
                meerkat_core::types::TranscriptMessageIdentity::default()
                    .with_run_id(run_id.clone())
            }
        }
    }

    /// End the resumable run `run_id` without touching its inputs: for
    /// retire, destroy and reset, whose own sweeps terminalize them.
    pub(crate) fn end_resumable_run(
        &mut self,
        run_id: &RunId,
        reason: &crate::input_state::InputAbandonReason,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(driver) => driver.end_resumable_run(run_id, reason),
            DriverEntry::Persistent(driver) => driver.inner_mut().end_resumable_run(run_id, reason),
        }
    }

    pub(crate) fn pre_run_phase(&self) -> Option<crate::runtime_state::RuntimeState> {
        let authority = self.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::meerkat_machine::dsl_authority::pre_run_phase_from_authority(&authority)
    }

    pub(crate) fn set_control_projection(
        &mut self,
        next_phase: crate::runtime_state::RuntimeState,
        current_run_id: Option<RunId>,
        pre_run_phase: Option<crate::runtime_state::RuntimeState>,
    ) {
        match self {
            DriverEntry::Ephemeral(d) => {
                d.set_control_projection(next_phase, current_run_id, pre_run_phase);
            }
            DriverEntry::Persistent(d) => {
                d.set_control_projection(next_phase, current_run_id, pre_run_phase);
            }
        }
    }

    /// End the session, for the records its machine holds marked, ahead of
    /// its retire (see the ephemeral driver's method of the same name). The
    /// records are the machine's in memory and no store row holds them, so
    /// a driver that commits to a store commits nothing for this.
    pub(crate) fn end_session_for_marked_peer_inputs_ahead_of_retire(&mut self) {
        match self {
            DriverEntry::Ephemeral(d) => d.end_session_for_marked_peer_inputs_ahead_of_retire(),
            DriverEntry::Persistent(d) => d
                .inner_mut()
                .end_session_for_marked_peer_inputs_ahead_of_retire(),
        }
    }

    pub(crate) fn sync_control_projection_from_dsl_authority(&mut self) {
        match self {
            DriverEntry::Ephemeral(d) => d.sync_control_projection_from_dsl_authority(),
            DriverEntry::Persistent(d) => d.sync_control_projection_from_dsl_authority(),
        }
    }

    pub(crate) async fn persist_current_machine_lifecycle(
        &mut self,
        context: &str,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(_) => Ok(()),
            DriverEntry::Persistent(d) => d.persist_current_machine_lifecycle(context).await,
        }
    }

    /// Persist an exact recovery/teardown image while the ordinary durability
    /// gate is already fail-stopped.
    ///
    /// This bypass is intentionally narrower than
    /// [`Self::persist_current_machine_lifecycle`]: only a caller that is
    /// rolling unregister back to its pre-transition generated authority may
    /// use it. Ordinary lifecycle writes must continue through the ready gate.
    pub(crate) async fn persist_recovery_machine_lifecycle(
        &mut self,
        context: &str,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(_) => Ok(()),
            DriverEntry::Persistent(driver) => {
                driver.persist_recovery_machine_lifecycle(context).await
            }
        }
    }

    pub(crate) async fn commit_unregister_finalization(
        &mut self,
        context: &str,
        retired_ops_epoch: &meerkat_core::RuntimeEpochId,
        authority: super::DeleteOpsFinalizationAuthority,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(_) => Ok(()),
            DriverEntry::Persistent(driver) => {
                driver
                    .commit_unregister_finalization(context, retired_ops_epoch, authority)
                    .await
            }
        }
    }

    pub(crate) async fn persist_completed_unregister_machine_lifecycle(
        &mut self,
        context: &str,
        authority: super::RetainOpsFinalizationAuthority,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(_) => Ok(()),
            DriverEntry::Persistent(driver) => {
                driver
                    .persist_completed_unregister_machine_lifecycle(context, authority)
                    .await
            }
        }
    }

    pub(crate) async fn persist_current_machine_lifecycle_with_supervisor_authority(
        &mut self,
        context: &str,
        supervisor_authority: crate::store::SupervisorAuthoritySnapshot,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(_) => Ok(()),
            DriverEntry::Persistent(d) => {
                d.persist_current_machine_lifecycle_with_supervisor_authority(
                    context,
                    supervisor_authority,
                )
                .await
            }
        }
    }

    pub(crate) fn control_projection_handle(
        &self,
    ) -> Arc<std::sync::RwLock<crate::driver::ephemeral::RuntimeControlProjection>> {
        match self {
            DriverEntry::Ephemeral(d) => d.control_handle(),
            DriverEntry::Persistent(d) => d.inner_ref().control_handle(),
        }
    }

    pub(crate) fn run_start_window_handle(&self) -> crate::run_progress::SharedRunStartWindowCell {
        match self {
            DriverEntry::Ephemeral(d) => d.run_start_window_handle(),
            DriverEntry::Persistent(d) => d.inner_ref().run_start_window_handle(),
        }
    }

    #[cfg(test)]
    pub(crate) fn insert_input_state_for_test(&mut self, state: crate::input_state::InputState) {
        match self {
            DriverEntry::Ephemeral(d) => d.insert_input_state_for_test(state),
            DriverEntry::Persistent(d) => d.inner_mut().insert_input_state_for_test(state),
        }
    }

    pub(crate) fn ledger(&self) -> &crate::input_ledger::InputLedger {
        match self {
            DriverEntry::Ephemeral(d) => d.ledger(),
            DriverEntry::Persistent(d) => d.inner_ref().ledger(),
        }
    }

    fn begin_terminal_transition(
        &self,
        operation: &'static str,
    ) -> Result<TerminalTransitionCheckpoint, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(driver) => Ok(TerminalTransitionCheckpoint::Ephemeral(
                driver.rollback_snapshot(),
            )),
            DriverEntry::Persistent(driver) => {
                driver.require_durability_ready()?;
                Ok(TerminalTransitionCheckpoint::PersistentFailStop(
                    PersistentTerminalTransitionCancellationGuard::new(
                        driver.durability_health_handle(),
                        operation,
                    ),
                ))
            }
        }
    }

    fn fail_terminal_transition(
        &mut self,
        checkpoint: TerminalTransitionCheckpoint,
        operation: &'static str,
        error: RuntimeDriverError,
    ) -> RuntimeDriverError {
        match (self, checkpoint) {
            (DriverEntry::Ephemeral(driver), TerminalTransitionCheckpoint::Ephemeral(snapshot)) => {
                driver.restore_rollback_snapshot(snapshot);
                error
            }
            (
                DriverEntry::Persistent(driver),
                TerminalTransitionCheckpoint::PersistentFailStop(mut guard),
            ) => {
                // Once a persistent terminal checkpoint has been acquired,
                // callers may already have mutated the in-memory shell before
                // discovering a typed recovery-evidence hole. Error class
                // alone therefore cannot prove that the shell is unchanged.
                // Fail closed and require a durable reload for every
                // post-checkpoint failure.
                let error = driver.mark_durability_reload_required(operation, error.to_string());
                guard.disarm();
                error
            }
            (DriverEntry::Ephemeral(_), TerminalTransitionCheckpoint::PersistentFailStop(_))
            | (DriverEntry::Persistent(_), TerminalTransitionCheckpoint::Ephemeral(_)) => {
                RuntimeDriverError::Internal(format!(
                    "{operation} terminal transition recovery carrier changed driver kind: {error}"
                ))
            }
        }
    }

    pub(crate) fn has_queued_input_outside(&self, excluded: &[InputId]) -> bool {
        match self {
            DriverEntry::Ephemeral(d) => d.has_queued_input_outside(excluded),
            DriverEntry::Persistent(d) => d.has_queued_input_outside(excluded),
        }
    }

    /// Whether a run input awaits its boundary commit on this driver (see
    /// [`crate::driver::ephemeral::EphemeralRuntimeDriver::run_input_awaits_boundary`]).
    /// A persistent driver answers only under healthy durability: after a
    /// failed commit its hot state may already show the inputs consumed while
    /// durable history does not, so degraded durability is an error.
    pub(crate) fn run_input_awaits_boundary(&self) -> Result<bool, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d.run_input_awaits_boundary(),
            DriverEntry::Persistent(d) => {
                d.require_durability_ready()?;
                d.inner_ref().run_input_awaits_boundary()
            }
        }
    }

    pub(crate) fn has_queued_input_in_any_lane(&self) -> bool {
        match self {
            DriverEntry::Ephemeral(d) => d.has_queued_input_in_any_lane(),
            DriverEntry::Persistent(d) => d.has_queued_input_in_any_lane(),
        }
    }

    pub(crate) fn defer_queued_inputs_behind_backlog(
        &mut self,
        input_ids: &[InputId],
        cancelled_run_id: Option<&RunId>,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => {
                d.defer_queued_inputs_behind_backlog(input_ids, cancelled_run_id)
            }
            DriverEntry::Persistent(d) => {
                d.defer_queued_inputs_behind_backlog(input_ids, cancelled_run_id)
            }
        }
    }

    pub(crate) fn machine_realize_boundary_applied_in_memory(
        &mut self,
        run_id: &RunId,
        receipt: &meerkat_core::lifecycle::RunBoundaryReceipt,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d.machine_realize_boundary_applied(run_id, receipt),
            DriverEntry::Persistent(d) => {
                d.machine_realize_boundary_applied_in_memory(run_id, receipt)
            }
        }
    }

    pub(crate) fn machine_realize_run_completed_in_memory(
        &mut self,
        run_id: &RunId,
        consumed_input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => {
                d.machine_realize_run_completed(run_id, consumed_input_ids)
            }
            DriverEntry::Persistent(d) => {
                d.machine_realize_run_completed_in_memory(run_id, consumed_input_ids)
            }
        }
    }

    pub(crate) async fn machine_commit_completed_boundary_snapshot(
        &mut self,
        receipt: &meerkat_core::lifecycle::RunBoundaryReceipt,
        session: Option<meerkat_core::lifecycle::core_executor::BoundSessionCommit>,
        owner_session_id: &SessionId,
    ) -> Result<Option<crate::store::PreparedRuntimeSessionCommitResult>, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(_) => Ok(None),
            DriverEntry::Persistent(d) => d
                .machine_commit_completed_boundary_snapshot(receipt, session, owner_session_id)
                .await
                .map(Some),
        }
    }

    pub(crate) async fn machine_realize_run_failed(
        &mut self,
        realization: MachineRunFailureRealization,
    ) -> Result<Option<crate::store::PreparedRuntimeSessionCommitResult>, RuntimeDriverError> {
        let MachineRunFailureRealization {
            run_id,
            contributing_input_ids,
            replay_plan,
            terminal_error,
            runtime_apply_failure,
            contributor_disposition,
            applied_commit,
        } = realization;
        validate_terminal_completion_bound(&contributing_input_ids)?;
        let checkpoint = self.begin_terminal_transition("failed_run_terminal_realization")?;

        if let Err(error) = self.shell_driver_mut().machine_realize_run_failed(
            &run_id,
            &contributing_input_ids,
            &replay_plan,
            contributor_disposition,
        ) {
            return Err(self.fail_terminal_transition(checkpoint, "failed_run_realization", error));
        }
        let terminal_input_ids = contributing_input_ids
            .iter()
            .filter(|input_id| {
                self.as_driver()
                    .stored_input_state(input_id)
                    .is_some_and(|stored| stored.seed.terminal_outcome.is_some())
            })
            .cloned()
            .collect::<Vec<_>>();
        let existing_completion_rows = terminal_input_ids
            .iter()
            .filter(|input_id| {
                self.as_driver()
                    .stored_input_state(input_id)
                    .is_some_and(|stored| stored.state.terminal_completion.is_some())
            })
            .count();
        if existing_completion_rows != 0 && existing_completion_rows != terminal_input_ids.len() {
            let error = RuntimeDriverError::RecoveryCorruption {
                reason: "failed-run terminal completion batch was only partially staged"
                    .to_string(),
            };
            return Err(self.fail_terminal_transition(
                checkpoint,
                "failed_run_completion_batch_validation",
                error,
            ));
        }
        // The apply failure's typed reason (a refused scoped tool grant gate)
        // rides on the staged error, as the live completion paths give it.
        let mut terminal_error_metadata =
            meerkat_core::TurnErrorMetadata::runtime_apply_failure(terminal_error.clone());
        terminal_error_metadata.reason = runtime_apply_failure
            .as_ref()
            .and_then(CoreApplyFailureCause::reason)
            .cloned();
        let terminal_candidate =
            crate::input_state::InteractionTerminalCandidate::MachineTerminalFailure {
                error: terminal_error_metadata,
            };
        let completion_batch = if terminal_input_ids.is_empty() {
            None
        } else if existing_completion_rows == 0 {
            match self.stage_input_terminal_completion_batch(
                InteractionTerminalBatchScope::Run(&run_id),
                &terminal_input_ids,
                terminal_candidate.clone(),
                applied_commit.is_some(),
            ) {
                Ok(batch) => Some(batch),
                Err(error) => {
                    return Err(self.fail_terminal_transition(
                        checkpoint,
                        "failed_run_completion_batch_stage",
                        error,
                    ));
                }
            }
        } else {
            match self.input_terminal_completion_batch_witness(&terminal_input_ids) {
                Ok(batch) => Some(batch),
                Err(error) => {
                    return Err(self.fail_terminal_transition(
                        checkpoint,
                        "failed_run_completion_batch_witness",
                        error,
                    ));
                }
            }
        };

        // A replayed failed run normally requeues its contributors, but the
        // generated rollback transition can terminalize the exact inputs whose
        // stage-attempt budget was exhausted, and a never-started run
        // terminalizes all of them. Only directed members own Interaction rows,
        // but the owner row retains the complete terminal recipient set so one
        // generated completion finalizes directed and non-directed inputs
        // together.
        if contributor_disposition.owes_terminal_outboxes() && !terminal_input_ids.is_empty() {
            let Some(completion_batch) = completion_batch.as_ref() else {
                return Err(self.fail_terminal_transition(
                    checkpoint,
                    "failed_run_completion_batch_missing",
                    RuntimeDriverError::RecoveryCorruption {
                        reason: "failed run lost its staged terminal completion batch".to_string(),
                    },
                ));
            };
            let outboxes = match authorized_staged_directed_terminal_outboxes(
                self,
                &terminal_input_ids,
                completion_batch,
            ) {
                Ok(outboxes) => outboxes,
                Err(error) => {
                    return Err(self.fail_terminal_transition(
                        checkpoint,
                        "failed_run_terminal_outbox_authorization",
                        error,
                    ));
                }
            };
            if let Err(error) = self.stage_interaction_terminal_outboxes(outboxes) {
                return Err(self.fail_terminal_transition(
                    checkpoint,
                    "failed_run_terminal_outbox_stage",
                    error,
                ));
            }
        }

        let persist_result = match self {
            DriverEntry::Ephemeral(_) => Ok(None),
            DriverEntry::Persistent(driver) => {
                driver
                    .persist_machine_realized_run_failed(MachineRunFailureRealization {
                        run_id,
                        contributing_input_ids,
                        replay_plan,
                        terminal_error,
                        runtime_apply_failure,
                        contributor_disposition,
                        applied_commit,
                    })
                    .await
            }
        };
        match persist_result {
            Ok(persistence) => {
                checkpoint.complete();
                Ok(persistence)
            }
            Err(error) => {
                Err(self.fail_terminal_transition(checkpoint, "failed_run_terminal_persist", error))
            }
        }
    }

    fn machine_realize_terminal_failure_applied_in_memory(
        &mut self,
        run_id: &RunId,
        contributing_input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(driver) => {
                driver.machine_realize_terminal_failure_applied(run_id, contributing_input_ids)?;
            }
            DriverEntry::Persistent(driver) => {
                driver.machine_realize_terminal_failure_applied(run_id, contributing_input_ids)?;
            }
        }
        Ok(())
    }

    pub(crate) async fn machine_realize_run_cancelled(
        &mut self,
        run_id: RunId,
        contributing_input_ids: Vec<InputId>,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => {
                d.machine_realize_run_cancelled(&run_id, &contributing_input_ids)
            }
            DriverEntry::Persistent(d) => {
                d.machine_realize_run_cancelled(&run_id, &contributing_input_ids)
                    .await
            }
        }
    }

    /// Join one durable-class Steer input to the current run at its parked
    /// boundary, before the caller publishes the payload to the runner.
    pub(crate) async fn machine_realize_live_boundary_durable_append_joined(
        &mut self,
        run_id: &RunId,
        input_id: &InputId,
        witness: meerkat_core::CoreBoundaryDeliveryWitness,
    ) -> Result<LiveBoundaryJoinOutcome, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(driver) => {
                match driver.machine_join_live_boundary_durable_append(run_id, input_id, witness) {
                    Ok(()) => Ok(LiveBoundaryJoinOutcome::Joined),
                    Err(error) => Ok(LiveBoundaryJoinOutcome::Refused {
                        reason: error.to_string(),
                    }),
                }
            }
            DriverEntry::Persistent(driver) => {
                driver
                    .machine_join_live_boundary_durable_append(run_id, input_id, witness)
                    .await
            }
        }
    }

    /// Resolve every durable join of `run_id` from its core delivery witness
    /// before the run's terminal realization.
    pub(crate) async fn machine_resolve_live_boundary_joins_for_terminal(
        &mut self,
        run_id: &RunId,
    ) -> Result<LiveBoundaryJoinResolution, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(driver) => driver.machine_resolve_live_boundary_joins(run_id),
            DriverEntry::Persistent(driver) => {
                driver.machine_resolve_live_boundary_joins(run_id).await
            }
        }
    }

    /// Consume one Retained durable join of a run that ends without a
    /// committed boundary, staging its own completion batch.
    pub(crate) async fn machine_realize_retained_live_boundary_join_consumed(
        &mut self,
        run_id: &RunId,
        input_id: &InputId,
        owner_session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        let terminal_checkpoint =
            self.begin_terminal_transition("live_boundary_join_terminal_realization")?;
        if let Err(error) = self.stage_input_terminal_completion_batch(
            InteractionTerminalBatchScope::Run(run_id),
            std::slice::from_ref(input_id),
            crate::input_state::InteractionTerminalCandidate::CompletedWithoutResult,
            false,
        ) {
            return Err(self.fail_terminal_transition(
                terminal_checkpoint,
                "live_boundary_join_completion_batch_stage",
                error,
            ));
        }
        let result = match self {
            DriverEntry::Ephemeral(driver) => driver
                .machine_consume_retained_live_boundary_join(run_id, input_id)
                .map(|_| ()),
            DriverEntry::Persistent(driver) => driver
                .machine_consume_retained_live_boundary_join(run_id, input_id, owner_session_id)
                .await
                .map(|_| ()),
        };
        match result {
            Ok(()) => {
                terminal_checkpoint.complete();
                Ok(())
            }
            Err(error) => Err(self.fail_terminal_transition(
                terminal_checkpoint,
                "live_boundary_join_terminal_persist",
                error,
            )),
        }
    }

    /// Cancel one unretained durable join of a run stopped by
    /// `StopCurrentRunForRun` before the run's terminal realization. The
    /// caller prepares and commits the runless terminal carrier around this
    /// step, exactly as for an exact queued-input cancellation.
    pub(crate) async fn machine_realize_stopped_live_boundary_join_cancelled(
        &mut self,
        run_id: &RunId,
        input_id: &InputId,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(driver) => {
                driver.machine_cancel_stopped_live_boundary_join(run_id, input_id)
            }
            DriverEntry::Persistent(driver) => {
                driver
                    .machine_cancel_stopped_live_boundary_join(run_id, input_id)
                    .await
            }
        }
    }

    pub(crate) async fn machine_realize_live_boundary_context_injected(
        &mut self,
        run_id: &RunId,
        input_ids: &[InputId],
        session: Option<meerkat_core::lifecycle::core_executor::BoundSessionCommit>,
        owner_session_id: &SessionId,
    ) -> Result<Option<crate::store::PreparedRuntimeSessionCommitResult>, RuntimeDriverError> {
        validate_terminal_completion_bound(input_ids)?;
        let terminal_checkpoint =
            self.begin_terminal_transition("live_boundary_terminal_realization")?;
        if let Err(error) = self.stage_input_terminal_completion_batch(
            InteractionTerminalBatchScope::Run(run_id),
            input_ids,
            crate::input_state::InteractionTerminalCandidate::CompletedWithoutResult,
            session.is_some(),
        ) {
            return Err(self.fail_terminal_transition(
                terminal_checkpoint,
                "live_boundary_completion_batch_stage",
                error,
            ));
        }
        let stage_authority = match machine_authorize_stage_for_run(
            self,
            run_id,
            input_ids,
            RuntimeLoopBatchSource::Steer,
        ) {
            Some(authority) => authority,
            None => {
                let error = RuntimeDriverError::Internal(format!(
                    "generated machine did not authorize live-boundary StageForRun for run {run_id:?} and inputs {input_ids:?}"
                ));
                return Err(self.fail_terminal_transition(
                    terminal_checkpoint,
                    "live_boundary_stage_authorization",
                    error,
                ));
            }
        };
        let result = match self {
            DriverEntry::Ephemeral(d) => {
                let _ = (session, owner_session_id);
                d.machine_realize_live_boundary_context_injected(run_id, input_ids, stage_authority)
                    .map(|_| None)
            }
            DriverEntry::Persistent(d) => d
                .machine_realize_live_boundary_context_injected(
                    run_id,
                    input_ids,
                    stage_authority,
                    session,
                    owner_session_id,
                )
                .await
                .map(Some),
        };
        match result {
            Ok(persistence) => {
                terminal_checkpoint.complete();
                Ok(persistence)
            }
            Err(error) => Err(self.fail_terminal_transition(
                terminal_checkpoint,
                "live_boundary_terminal_persist",
                error,
            )),
        }
    }

    /// Stamp and (for a persistent driver) durably commit one owner
    /// request-only boundary receipt for the current run.
    pub(crate) async fn machine_realize_live_boundary_owner_context(
        &mut self,
        run_id: &RunId,
        contribution_id: &str,
        owner_session_id: &SessionId,
    ) -> Result<meerkat_core::lifecycle::RunBoundaryReceipt, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => {
                d.machine_resolve_live_boundary_owner_context_receipt(run_id, contribution_id)
            }
            DriverEntry::Persistent(d) => {
                d.machine_realize_live_boundary_owner_context(
                    run_id,
                    contribution_id,
                    owner_session_id,
                )
                .await
            }
        }
    }

    /// Stage a batch of inputs atomically in a single `StageDrainSnapshot`.
    pub(crate) fn machine_realize_authorized_stage_batch(
        &mut self,
        authority: AuthorizedStageForRun,
    ) -> Result<(), crate::traits::RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d.machine_realize_authorized_stage_batch(authority),
            DriverEntry::Persistent(d) => d.machine_realize_authorized_stage_batch(authority),
        }
    }

    /// Roll back staged inputs after a failed staging attempt.
    pub(crate) fn rollback_staged(
        &mut self,
        input_ids: &[InputId],
    ) -> Result<(), crate::traits::RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d.rollback_staged(input_ids),
            DriverEntry::Persistent(d) => d.rollback_staged(input_ids),
        }
    }

    /// Resolve queued inputs the generated staging authority refused, returning
    /// the inputs the machine terminalized. The persistent arm commits the
    /// machine's disposition durably before returning it.
    pub(crate) async fn resolve_unstageable_queued_inputs(
        &mut self,
        run_id: &RunId,
        input_ids: &[InputId],
        refusal_reason: &str,
    ) -> Result<Vec<InputId>, crate::traits::RuntimeDriverError> {
        // The inputs the machine terminalizes here, a subset of this batch,
        // take one terminal-completion batch.
        if let Err(error) = validate_terminal_completion_bound(input_ids) {
            return Err(self.rollback_refused_run_after_error(run_id, error));
        }
        match self {
            DriverEntry::Ephemeral(d) => {
                let checkpoint = d.rollback_snapshot();
                let abandoned = match d.resolve_unstageable_queued_inputs(input_ids) {
                    Ok(abandoned) => abandoned,
                    Err(error) => {
                        d.restore_rollback_snapshot(checkpoint);
                        return Err(self.rollback_refused_run_after_error(run_id, error));
                    }
                };
                if !abandoned.is_empty()
                    && let Err(error) = self.stage_stage_refusal_terminal_carriers(
                        run_id,
                        &abandoned,
                        refusal_reason,
                    )
                {
                    let DriverEntry::Ephemeral(d) = self else {
                        unreachable!("driver kind cannot change while staging a terminal")
                    };
                    d.restore_rollback_snapshot(checkpoint);
                    return Err(self.rollback_refused_run_after_error(run_id, error));
                }
                if let Err(error) = machine_apply_run_return_projection(
                    self,
                    run_id,
                    RunReturnDisposition::Rollback,
                ) {
                    let DriverEntry::Ephemeral(d) = self else {
                        unreachable!("driver kind cannot change while returning a refused run")
                    };
                    d.restore_rollback_snapshot(checkpoint);
                    return Err(RuntimeDriverError::Internal(format!(
                        "failed to return refused runtime run: {error}"
                    )));
                }
                Ok(abandoned)
            }
            DriverEntry::Persistent(d) => {
                let prepared = match d.prepare_unstageable_queued_inputs(input_ids) {
                    Ok(prepared) => prepared,
                    Err(error) => return Err(self.rollback_refused_run_after_error(run_id, error)),
                };
                if !prepared.abandoned_input_ids().is_empty()
                    && let Err(error) = self.stage_stage_refusal_terminal_carriers(
                        run_id,
                        prepared.abandoned_input_ids(),
                        refusal_reason,
                    )
                {
                    let DriverEntry::Persistent(d) = self else {
                        unreachable!("driver kind cannot change while staging a terminal")
                    };
                    let error = d.abort_prepared_unstageable_queued_inputs(
                        prepared,
                        "stage_refusal_terminal_carriers",
                        error,
                    );
                    return Err(self.rollback_refused_run_after_error(run_id, error));
                }
                if let Err(error) = machine_apply_run_return_projection(
                    self,
                    run_id,
                    RunReturnDisposition::Rollback,
                ) {
                    let DriverEntry::Persistent(d) = self else {
                        unreachable!("driver kind cannot change while returning a refused run")
                    };
                    return Err(d.abort_prepared_unstageable_queued_inputs(
                        prepared,
                        "stage_refusal_run_return",
                        RuntimeDriverError::Internal(format!(
                            "failed to return refused runtime run: {error}"
                        )),
                    ));
                }
                let DriverEntry::Persistent(d) = self else {
                    unreachable!("driver kind cannot change while staging a terminal")
                };
                match d.commit_prepared_unstageable_queued_inputs(prepared).await {
                    Ok(abandoned) => Ok(abandoned),
                    Err(error) => Err(self.rollback_refused_run_after_error(run_id, error)),
                }
            }
        }
    }

    fn rollback_refused_run_after_error(
        &mut self,
        run_id: &RunId,
        error: RuntimeDriverError,
    ) -> RuntimeDriverError {
        if self.current_run_id().as_ref() != Some(run_id) {
            return error;
        }
        match machine_apply_run_return_projection(self, run_id, RunReturnDisposition::Rollback) {
            Ok(_) => error,
            Err(rollback_error) => RuntimeDriverError::Internal(format!(
                "failed to return refused run after terminal handling error: {rollback_error}; \
                 terminal handling failure: {error}"
            )),
        }
    }

    fn stage_stage_refusal_terminal_carriers(
        &mut self,
        run_id: &RunId,
        abandoned_input_ids: &[InputId],
        refusal_reason: &str,
    ) -> Result<(), RuntimeDriverError> {
        let error = meerkat_core::TurnErrorMetadata::runtime_apply_failure(format!(
            "input abandoned before execution: {refusal_reason}"
        ));
        let candidate =
            crate::input_state::InteractionTerminalCandidate::MachineTerminalFailure { error };
        let completion_batch = self.stage_input_terminal_completion_batch(
            InteractionTerminalBatchScope::Run(run_id),
            abandoned_input_ids,
            candidate,
            false,
        )?;
        let outboxes = authorized_staged_directed_terminal_outboxes(
            self,
            abandoned_input_ids,
            &completion_batch,
        )?;
        self.stage_interaction_terminal_outboxes(outboxes)
    }

    pub(crate) async fn abandon_pending_inputs(
        &mut self,
        reason: crate::input_state::InputAbandonReason,
    ) -> Result<usize, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d.abandon_pending_inputs(reason),
            DriverEntry::Persistent(d) => d.abandon_pending_inputs(reason).await,
        }
    }

    /// [`Self::abandon_pending_inputs`] for an end that owes a pass for the
    /// answers its sweep makes owed: `peer_end_answers` is owed where the
    /// abandonment is committed, at the durable commit of a store-backed
    /// driver, whatever the archival after it does, and at the abandonment
    /// itself for an ephemeral one. An abandonment that ends no input owes
    /// it too: the sweep is the session's end for the peer records the
    /// machine holds marked.
    pub(crate) async fn abandon_pending_inputs_owing_peer_end_answers(
        &mut self,
        reason: crate::input_state::InputAbandonReason,
        peer_end_answers: &mut super::OwedPeerEndAnswerPass,
    ) -> Result<usize, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => {
                let abandoned = d.abandon_pending_inputs(reason)?;
                peer_end_answers.owe();
                Ok(abandoned)
            }
            DriverEntry::Persistent(d) => {
                d.abandon_pending_inputs_owing_peer_end_answers(reason, peer_end_answers)
                    .await
            }
        }
    }

    /// [`Self::abandon_pending_inputs`] whose one durable commit also writes
    /// the rows of `terminal_rows`, the terminal inputs whose batches the
    /// caller staged under the same checkpoint. An ephemeral driver has
    /// nothing to write.
    pub(crate) async fn abandon_pending_inputs_with_terminal_rows(
        &mut self,
        reason: crate::input_state::InputAbandonReason,
        terminal_rows: &[InputId],
    ) -> Result<usize, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => d.abandon_pending_inputs(reason),
            DriverEntry::Persistent(d) => {
                d.abandon_pending_inputs_with_terminal_rows(reason, terminal_rows)
                    .await
            }
        }
    }

    /// The inputs the ended resumable run `run_id` still holds; see
    /// [`crate::driver::EphemeralRuntimeDriver::ended_resumable_run_kept_inputs`].
    pub(crate) fn ended_resumable_run_kept_inputs(&self, run_id: &RunId) -> Vec<InputId> {
        match self {
            DriverEntry::Ephemeral(driver) => driver.ended_resumable_run_kept_inputs(run_id),
            DriverEntry::Persistent(driver) => {
                driver.inner_ref().ended_resumable_run_kept_inputs(run_id)
            }
        }
    }

    /// Abandon exactly `input_ids` with `reason`, committed durably on the
    /// persistent driver; the caller stages the receipt the reason needs.
    pub(crate) async fn abandon_inputs(
        &mut self,
        input_ids: &[InputId],
        reason: crate::input_state::InputAbandonReason,
    ) -> Result<usize, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(driver) => driver.abandon_inputs(input_ids, reason),
            DriverEntry::Persistent(driver) => driver.abandon_inputs(input_ids, reason).await,
        }
    }

    /// Acknowledge `input_id` for the session's member
    /// ([`EphemeralRuntimeDriver::acknowledge_input`]); a persistent driver
    /// commits the row that now carries the time.
    pub(crate) async fn acknowledge_input(
        &mut self,
        input_id: &InputId,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Option<crate::input_acknowledgement::InputAcknowledgement>, RuntimeDriverError>
    {
        match self {
            DriverEntry::Ephemeral(driver) => driver.acknowledge_input(input_id, now),
            DriverEntry::Persistent(driver) => driver.acknowledge_input(input_id, now).await,
        }
    }

    pub(crate) async fn abandon_queued_input(
        &mut self,
        input_id: &InputId,
        reason: crate::input_state::InputAbandonReason,
    ) -> Result<bool, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(driver) => driver.abandon_queued_input(input_id, reason),
            DriverEntry::Persistent(driver) => driver.abandon_queued_input(input_id, reason).await,
        }
    }

    /// The error of a cancel point that read `input_id` as queued and was
    /// then answered `false` by [`Self::abandon_queued_input`], under one
    /// hold of this driver.
    ///
    /// The read (`stored_input_state(..).seed.phase`) and the machine's
    /// `input_queued` guard are the same fact, `input_phases`, and every
    /// input-lifecycle transition is applied under this driver's lock, so
    /// the machine cannot contradict the read. If it ever does, the machine
    /// decides: the cancel point undoes the termination it prepared, cancels
    /// nothing on the word of its own read, and returns this.
    pub(crate) fn queued_read_contradicted(input_id: &InputId) -> RuntimeDriverError {
        RuntimeDriverError::Internal(format!(
            "input {input_id} was read as queued and the machine answered that it is not \
             queued; nothing was cancelled"
        ))
    }

    /// What the machine's `AbandonQueuedInput` would answer for `input_id`,
    /// without changing anything
    /// ([`EphemeralRuntimeDriver::preview_queued_input_abandon`]). The answer
    /// holds for [`Self::abandon_queued_input`] while this driver stays
    /// locked.
    pub(crate) fn preview_queued_input_abandon(
        &self,
        input_id: &InputId,
        reason: crate::input_state::InputAbandonReason,
    ) -> Result<QueuedInputAbandon, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(driver) => driver.preview_queued_input_abandon(input_id, reason),
            DriverEntry::Persistent(driver) => driver
                .inner_ref()
                .preview_queued_input_abandon(input_id, reason),
        }
    }

    /// Reload the terminals a store-owned durable-tail recovery committed for
    /// inputs this driver still holds as non-terminal
    /// (`PersistentRuntimeDriver::adopt_durable_consumed_inputs`). Every sweep
    /// of the pending inputs (retire, reset, destroy, stop, the queued-input
    /// cancel point, a replaced attachment's predecessor work) runs it before
    /// it names the inputs it ends. An adopted input leaves the active set, so
    /// no sweep answers its process-local waiters any more: they fail here
    /// with `AuthorityUnavailable`, which names the terminal the input was
    /// adopted with ([`Self::fail_outside_terminal_waiters`]), because the
    /// input ended outside this runtime and no result of it reaches them.
    /// An ephemeral runtime keeps no durable rows, so nothing is reloaded.
    pub(crate) async fn adopt_durable_consumed_inputs(
        &mut self,
        completions: Option<&SharedCompletionRegistry>,
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        let adopted = match self {
            DriverEntry::Ephemeral(_) => return Ok(Vec::new()),
            DriverEntry::Persistent(driver) => driver.adopt_durable_consumed_inputs().await?,
        };
        if !adopted.is_empty()
            && let Some(completions) = completions
        {
            let mut completions = completions.lock().await;
            self.fail_outside_terminal_waiters(&adopted, &mut completions);
        }
        Ok(adopted)
    }

    /// [`Self::adopt_durable_consumed_inputs`] for exactly `input_ids`, the
    /// inputs a run start is about to stage
    /// (`PersistentRuntimeDriver::adopt_durable_terminals_of`): an input the
    /// store already ended outside this runtime is adopted, never staged again
    /// from this driver's row. The adopted inputs' waiters fail as that
    /// adoption fails them.
    pub(crate) async fn adopt_durable_terminals_of(
        &mut self,
        input_ids: &[InputId],
        completions: Option<&SharedCompletionRegistry>,
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        let adopted = match self {
            DriverEntry::Ephemeral(_) => return Ok(Vec::new()),
            DriverEntry::Persistent(driver) => driver.adopt_durable_terminals_of(input_ids).await?,
        };
        if !adopted.is_empty()
            && let Some(completions) = completions
        {
            let mut completions = completions.lock().await;
            self.fail_outside_terminal_waiters(&adopted, &mut completions);
        }
        Ok(adopted)
    }

    /// The wait failure of an input a store-owned durable-tail recovery
    /// consumed outside this runtime.
    fn consumed_by_outside_recovery() -> crate::completion::CompletionWaitError {
        crate::completion::CompletionWaitError::AuthorityUnavailable(
            "a durable-tail recovery outside this runtime consumed the input with the run it \
             committed; read the session's committed history for its result"
                .to_string(),
        )
    }

    /// The wait failure of an input a store-owned durable-tail recovery
    /// abandoned outside this runtime, with the reason its row holds.
    fn abandoned_by_outside_recovery(
        reason: &crate::input_state::InputAbandonReason,
    ) -> crate::completion::CompletionWaitError {
        crate::completion::CompletionWaitError::AuthorityUnavailable(format!(
            "a durable-tail recovery outside this runtime abandoned the input ({reason:?}), so \
             it does not run; read the session's committed history for what it left"
        ))
    }

    /// Fail the waiters of `adopted`, inputs this driver adopted with a
    /// terminal a store-owned durable-tail recovery wrote outside this
    /// runtime, each with the terminal it was adopted with: a consumed input's
    /// waiter is told that a recovery consumed it, an abandoned input's that
    /// one abandoned it and why, never that it was consumed.
    fn fail_outside_terminal_waiters(
        &self,
        adopted: &[InputId],
        completions: &mut crate::completion::CompletionRegistry,
    ) {
        for input_id in adopted {
            let error = match self.input_terminal_outcome(input_id) {
                Some(InputTerminalOutcome::Abandoned { reason }) => {
                    Self::abandoned_by_outside_recovery(&reason)
                }
                // Consumed, the store-owned recovery's own terminal. The
                // adoption refuses a Superseded or Coalesced row before any
                // waiter fails, and an adopted input holds its terminal.
                _ => Self::consumed_by_outside_recovery(),
            };
            completions.fail_inputs([input_id.clone()], error);
        }
    }

    /// After the settle of cancelled run `run_id` committed its provisional
    /// tail as an interrupted run, adopt the `Consumed` terminals that
    /// recovery wrote for inputs this driver still holds as non-terminal
    /// (`PersistentRuntimeDriver::adopt_durable_consumed_inputs`).
    ///
    /// Those are the inputs the tail's run cursor lists that the cancel
    /// requeued: a join the run's round commit took into the tail, whose
    /// live image the cancel dropped, and which keeps the run as its run.
    /// Adopted, the loop never runs their content again. The waiter of each
    /// one adopted as consumed fails with
    /// [`CompletionWaitError::ConsumedWithInterruptedRun`]: the input was
    /// consumed with the run, not lost to a vanished authority. Any other
    /// input adopted here (another run's, or one adopted with another
    /// terminal) ended through a recovery outside this runtime, and its waiter
    /// fails as [`Self::adopt_durable_consumed_inputs`] fails it, with the
    /// terminal it was adopted with. A settle that did not commit consumed
    /// nothing of the run.
    ///
    /// [`CompletionWaitError::ConsumedWithInterruptedRun`]: crate::completion::CompletionWaitError::ConsumedWithInterruptedRun
    pub(crate) async fn adopt_settled_cancelled_run_inputs(
        &mut self,
        run_id: &RunId,
        completions: Option<&SharedCompletionRegistry>,
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        // The run association is read before the adoption consumes them.
        let of_the_run = self
            .as_driver()
            .active_input_ids()
            .into_iter()
            .filter(|input_id| {
                self.as_driver().input_last_run_id(input_id).as_ref() == Some(run_id)
            })
            .collect::<std::collections::HashSet<_>>();
        let adopted = match self {
            DriverEntry::Ephemeral(_) => return Ok(Vec::new()),
            DriverEntry::Persistent(driver) => driver.adopt_durable_consumed_inputs().await?,
        };
        if !adopted.is_empty()
            && let Some(completions) = completions
        {
            let (with_the_run, other): (Vec<_>, Vec<_>) =
                adopted.iter().cloned().partition(|input_id| {
                    of_the_run.contains(input_id)
                        && self.input_terminal_outcome(input_id)
                            == Some(InputTerminalOutcome::Consumed)
                });
            let mut completions = completions.lock().await;
            completions.fail_inputs(
                with_the_run,
                crate::completion::CompletionWaitError::ConsumedWithInterruptedRun {
                    run_id: run_id.clone(),
                },
            );
            self.fail_outside_terminal_waiters(&other, &mut completions);
        }
        Ok(adopted)
    }

    pub(crate) fn prepare_destroy_lifecycle(
        &mut self,
    ) -> Result<PreparedDestroy, RuntimeDriverError> {
        match self {
            DriverEntry::Ephemeral(d) => {
                let checkpoint = d.rollback_snapshot();
                let abandoned = d.destroy_cleanup()?;
                Ok(PreparedDestroy {
                    report: DestroyReport {
                        inputs_abandoned: abandoned,
                    },
                    lifecycle: PreparedDestroyLifecycle::Ephemeral(checkpoint),
                })
            }
            DriverEntry::Persistent(d) => {
                let (changed_input_ids, report) = d.prepare_destroy_lifecycle()?;
                Ok(PreparedDestroy {
                    report,
                    lifecycle: PreparedDestroyLifecycle::PersistentFailStop { changed_input_ids },
                })
            }
        }
    }

    /// Commit a prepared destroy. `peer_end_answers` is owed where the
    /// destroy is committed: at the durable commit of a store-backed driver,
    /// whatever the archival after it does, and at once for an ephemeral
    /// one, whose prepared destroy is its commit.
    pub(crate) async fn commit_prepared_destroy_lifecycle(
        &mut self,
        lifecycle: PreparedDestroyLifecycle,
        runless_terminal: &mut super::RunlessTerminalAnnouncement,
        peer_end_answers: &mut super::OwedPeerEndAnswerPass,
    ) -> Result<(), RuntimeDriverError> {
        match (self, lifecycle) {
            (DriverEntry::Ephemeral(_), PreparedDestroyLifecycle::Ephemeral(_)) => {
                peer_end_answers.owe();
                Ok(())
            }
            (
                DriverEntry::Persistent(driver),
                PreparedDestroyLifecycle::PersistentFailStop { changed_input_ids },
            ) => {
                driver
                    .commit_prepared_destroy_lifecycle(
                        changed_input_ids,
                        runless_terminal,
                        peer_end_answers,
                    )
                    .await
            }
            _ => Err(RuntimeDriverError::Internal(
                "destroy lifecycle prepared for a different driver kind".to_string(),
            )),
        }
    }

    pub(crate) fn rollback_prepared_destroy_lifecycle(
        &mut self,
        lifecycle: PreparedDestroyLifecycle,
    ) {
        match (self, lifecycle) {
            (DriverEntry::Ephemeral(d), PreparedDestroyLifecycle::Ephemeral(checkpoint)) => {
                d.restore_rollback_snapshot(checkpoint);
            }
            (
                DriverEntry::Persistent(driver),
                PreparedDestroyLifecycle::PersistentFailStop { .. },
            ) => {
                let error = driver.rollback_prepared_destroy_lifecycle();
                tracing::warn!(
                    error = %error,
                    "persistent destroy preparation rolled back; cold reload required"
                );
            }
            _ => {}
        }
    }
}

fn authorized_directed_terminal_outboxes(
    driver: &DriverEntry,
    authority: &AuthorizedRuntimeLoopRunCommit,
    directed_interaction_ids: &[meerkat_core::interaction::InteractionId],
    completion_batch: &StagedInputTerminalCompletionBatch,
) -> Result<Vec<crate::input_state::InteractionTerminalOutbox>, RuntimeDriverError> {
    use crate::input_state::InteractionTerminalOutbox;

    let mut directed_interaction_ids = directed_interaction_ids.to_vec();
    directed_interaction_ids.sort_by_key(|interaction_id| interaction_id.0);
    let mut declared = std::collections::BTreeSet::new();
    if directed_interaction_ids.len() > crate::input_state::TERMINAL_COMPLETION_BATCH_MAX_INPUTS {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: "directed interaction terminal batch exceeds the 256-input pending bound"
                .to_string(),
        });
    }
    for interaction_id in &directed_interaction_ids {
        if !declared.insert(interaction_id.0) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "duplicate directed interaction id {interaction_id} in runtime turn metadata"
                ),
            });
        }
    }

    let consumed: std::collections::BTreeSet<_> = authority
        .consumed_input_ids()
        .iter()
        .map(|input_id| input_id.0)
        .collect();
    let mut persisted_directed = std::collections::BTreeSet::new();
    for input_id in authority.consumed_input_ids() {
        let stored = driver
            .as_driver()
            .stored_input_state(input_id)
            .ok_or_else(|| RuntimeDriverError::Internal(format!(
                "consumed input {input_id} has no persisted shell for directed terminal validation"
            )))?;
        if let Some(input) = stored.state.persisted_input.as_ref()
            && let Some(interaction_id) = crate::input::validated_directed_interaction_id(input)
                .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?
        {
            persisted_directed.insert(interaction_id.0);
        }
    }
    if declared != persisted_directed {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: format!(
                "directed interaction metadata did not exactly match persisted tracked inputs: declared={declared:?}, persisted={persisted_directed:?}"
            ),
        });
    }
    if !declared.is_subset(&consumed) {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: "directed interaction metadata named a non-contributing input".to_string(),
        });
    }
    if declared.is_empty() {
        return Ok(Vec::new());
    }

    if completion_batch.input_ids != canonical_completion_input_ids(authority.consumed_input_ids())
    {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: "directed terminal outbox recipients differ from the staged completion batch"
                .to_string(),
        });
    }

    let owner_session_id = authority.owner_session_id().clone();
    // The directed batch key is derived from the sealed completion witness and
    // must be exactly this commit's run. Scope is never an independent
    // parameter, so an outbox row cannot claim a run its completion authority
    // did not record.
    let batch_key = completion_batch
        .run_scoped_outbox_batch_key(authority.run_id())
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

    let candidate_owner_input_id = InputId::from_uuid(
        directed_interaction_ids
            .first()
            .ok_or_else(|| RuntimeDriverError::Internal("directed batch lost owner".into()))?
            .0,
    );
    directed_interaction_ids
        .iter()
        .enumerate()
        .map(|(ordinal, interaction_id)| {
            let input_id = InputId::from_uuid(interaction_id.0);
            let outbox = InteractionTerminalOutbox {
                interaction_id: *interaction_id,
                input_id,
                batch_ordinal: ordinal as u16,
                batch_key: batch_key.clone(),
                owner_session_id: owner_session_id.clone(),
                owner_agent_runtime_id: authority
                    .owner_agent_runtime_id()
                    .map(|value| value.0.clone()),
                owner_fence_token: authority.owner_fence_token().map(|value| value.0),
                owner_runtime_generation: authority.owner_runtime_generation().map(|value| value.0),
                owner_runtime_epoch_id: authority
                    .owner_runtime_epoch_id()
                    .map(|value| value.0.clone()),
                candidate_owner_input_id: candidate_owner_input_id.clone(),
                released_0831_candidate: None,
                candidate_digest: completion_batch.candidate_digest.clone(),
                released_0831_completion_input_ids: None,
                completion_input_ids_digest: completion_batch.completion_input_ids_digest.clone(),
                phase: crate::input_state::InteractionTerminalOutboxPhase::Candidate,
            };
            outbox.validate().map_err(RuntimeDriverError::Internal)?;
            Ok(outbox)
        })
        .collect()
}

fn authorized_staged_directed_terminal_outboxes(
    driver: &DriverEntry,
    input_ids: &[InputId],
    completion_batch: &StagedInputTerminalCompletionBatch,
) -> Result<Vec<crate::input_state::InteractionTerminalOutbox>, RuntimeDriverError> {
    authorized_staged_directed_terminal_outboxes_placed(driver, input_ids, completion_batch, None)
}

/// [`authorized_staged_directed_terminal_outboxes`]; while the driver's
/// authority holds no runtime placement, the outboxes name `unplaced_owner`
/// when one is given.
fn authorized_staged_directed_terminal_outboxes_placed(
    driver: &DriverEntry,
    input_ids: &[InputId],
    completion_batch: &StagedInputTerminalCompletionBatch,
    unplaced_owner: Option<&crate::input_state::InteractionTerminalPlacement>,
) -> Result<Vec<crate::input_state::InteractionTerminalOutbox>, RuntimeDriverError> {
    use crate::input_state::InteractionTerminalOutbox;
    let mut directed = Vec::new();
    for input_id in input_ids {
        let stored = driver
            .as_driver()
            .stored_input_state(input_id)
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "staged input {input_id} disappeared before terminal outbox authorization"
                ))
            })?;
        if let Some(input) = stored.state.persisted_input.as_ref()
            && let Some(interaction_id) = crate::input::validated_directed_interaction_id(input)
                .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?
        {
            if input_id.0 != interaction_id.0 {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: "directed terminal input/interaction identity mismatch".to_string(),
                });
            }
            directed.push((input_id.clone(), interaction_id));
        }
    }
    if directed.len() > crate::input_state::TERMINAL_COMPLETION_BATCH_MAX_INPUTS {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: "directed interaction terminal batch exceeds the 256-input pending bound"
                .to_string(),
        });
    }
    if directed.is_empty() {
        return Ok(Vec::new());
    }
    if input_ids.len() > crate::input_state::TERMINAL_COMPLETION_BATCH_MAX_INPUTS {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: "staged completion recipient batch exceeds the 256-input pending bound"
                .to_string(),
        });
    }
    if input_ids
        .iter()
        .collect::<std::collections::HashSet<_>>()
        .len()
        != input_ids.len()
    {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: "staged completion recipient batch contains duplicate inputs".to_string(),
        });
    }
    if completion_batch.input_ids != canonical_completion_input_ids(input_ids) {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: "staged directed outbox recipients differ from the terminal completion batch"
                .to_string(),
        });
    }
    directed.sort_by_key(|(input_id, _)| input_id.0);
    let binding = {
        let authority = driver.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = authority.state();
        (
            state.session_id.clone(),
            state.active_runtime_id.clone(),
            state.active_fence_token,
            state.active_runtime_generation,
            state.active_runtime_epoch_id.clone(),
        )
    };
    let owner_session = binding.0.ok_or_else(|| {
        RuntimeDriverError::Internal(
            "directed terminal outbox authority carried no owner session".to_string(),
        )
    })?;
    let owner_session_id = SessionId::parse(&owner_session.0).map_err(|error| {
        RuntimeDriverError::Internal(format!(
            "directed terminal outbox owner session was not a UUID: {error}"
        ))
    })?;
    let candidate_owner_input_id = directed
        .first()
        .map(|(input_id, _)| input_id.clone())
        .ok_or_else(|| RuntimeDriverError::Internal("directed batch lost owner".into()))?;
    let batch_key = completion_batch
        .directed_outbox_batch_key(&candidate_owner_input_id)
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
    let unplaced = binding.1.is_none() && binding.2.is_none() && binding.3.is_none();
    let (
        owner_agent_runtime_id,
        owner_fence_token,
        owner_runtime_generation,
        owner_runtime_epoch_id,
    ) = match (unplaced, unplaced_owner) {
        (true, Some(placement)) => (
            Some(placement.agent_runtime_id.clone()),
            Some(placement.fence_token),
            Some(placement.runtime_generation),
            placement.runtime_epoch_id.clone(),
        ),
        _ => (
            binding.1.as_ref().map(|value| value.0.clone()),
            binding.2.map(|value| value.0),
            binding.3.map(|value| value.0),
            binding.4.as_ref().map(|value| value.0.clone()),
        ),
    };
    directed
        .into_iter()
        .enumerate()
        .map(|(ordinal, (input_id, interaction_id))| {
            let outbox = InteractionTerminalOutbox {
                interaction_id,
                input_id,
                batch_ordinal: ordinal as u16,
                batch_key: batch_key.clone(),
                owner_session_id: owner_session_id.clone(),
                owner_agent_runtime_id: owner_agent_runtime_id.clone(),
                owner_fence_token,
                owner_runtime_generation,
                owner_runtime_epoch_id: owner_runtime_epoch_id.clone(),
                candidate_owner_input_id: candidate_owner_input_id.clone(),
                released_0831_candidate: None,
                candidate_digest: completion_batch.candidate_digest.clone(),
                released_0831_completion_input_ids: None,
                completion_input_ids_digest: completion_batch.completion_input_ids_digest.clone(),
                phase: crate::input_state::InteractionTerminalOutboxPhase::Candidate,
            };
            outbox.validate().map_err(RuntimeDriverError::Internal)?;
            Ok(outbox)
        })
        .collect()
}

/// Shared completion registry (accessed by adapter for registration and loop for resolution).
pub(crate) type SharedCompletionRegistry = Arc<Mutex<crate::completion::CompletionRegistry>>;

fn canonical_completion_input_ids(input_ids: &[InputId]) -> Vec<InputId> {
    let mut canonical = input_ids.to_vec();
    canonical.sort_by_key(|input_id| input_id.0);
    canonical
}

/// Build, without writing anything, the rows of one terminal-completion
/// batch: one `Pending` row per recipient in canonical order, the canonical
/// owner (the first recipient) holding the batch's single candidate and its
/// recipient set, every row validated.
///
/// The live terminal paths stage these rows into the driver's ledger
/// (`DriverEntry::stage_input_terminal_completion_batch`); a recovered
/// boundary's commit writes them in its own fenced transaction
/// (`crate::recovery`). Both build them here, so a recovered batch is
/// byte-for-byte the batch a live run with the same recipients and candidate
/// stages.
pub(crate) fn build_input_terminal_completion_rows(
    scope: InteractionTerminalBatchScope<'_>,
    input_ids: &[InputId],
    candidate: crate::input_state::InteractionTerminalCandidate,
    requires_session_checkpoint: bool,
) -> Result<Vec<crate::input_state::InputTerminalCompletion>, RuntimeDriverError> {
    use crate::input_state::{
        InputTerminalCompletion, InputTerminalCompletionBatchKey, InputTerminalCompletionPhase,
        interaction_terminal_payload_digest,
    };
    if input_ids.is_empty()
        || input_ids.len() > crate::input_state::TERMINAL_COMPLETION_BATCH_MAX_INPUTS
    {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: "terminal completion recipient batch has invalid size".to_string(),
        });
    }
    let completion_input_ids = canonical_completion_input_ids(input_ids);
    if completion_input_ids
        .iter()
        .collect::<std::collections::HashSet<_>>()
        .len()
        != completion_input_ids.len()
    {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: "terminal completion recipient batch contains duplicate inputs".to_string(),
        });
    }
    let owner_input_id = completion_input_ids[0].clone();
    let batch_key = match scope {
        InteractionTerminalBatchScope::Run(run_id) => InputTerminalCompletionBatchKey::Run {
            run_id: run_id.clone(),
        },
        InteractionTerminalBatchScope::RuntimeTermination => {
            InputTerminalCompletionBatchKey::RuntimeTermination {
                owner_input_id: owner_input_id.clone(),
            }
        }
    };
    let candidate_digest =
        interaction_terminal_payload_digest(&candidate).map_err(RuntimeDriverError::Internal)?;
    let completion_input_ids_digest = interaction_terminal_payload_digest(&completion_input_ids)
        .map_err(RuntimeDriverError::Internal)?;
    completion_input_ids
        .iter()
        .enumerate()
        .map(|(ordinal, input_id)| {
            let owns_payload = input_id == &owner_input_id;
            let batch_ordinal =
                u16::try_from(ordinal).map_err(|_| RuntimeDriverError::ValidationFailed {
                    reason: "terminal completion recipient batch has invalid size".to_string(),
                })?;
            let completion = InputTerminalCompletion {
                input_id: input_id.clone(),
                batch_ordinal,
                batch_key: batch_key.clone(),
                owner_input_id: owner_input_id.clone(),
                candidate_digest: candidate_digest.clone(),
                completion_input_ids_digest: completion_input_ids_digest.clone(),
                requires_session_checkpoint,
                candidate: owns_payload.then(|| candidate.clone()),
                completion_input_ids: owns_payload.then(|| completion_input_ids.clone()),
                outcome: None,
                phase: InputTerminalCompletionPhase::Pending,
            };
            completion
                .validate_row()
                .map_err(RuntimeDriverError::Internal)?;
            Ok(completion)
        })
        .collect()
}

/// Whether [`machine_begin_run`] established the run or found run starts held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BeginRunOutcome {
    Started,
    /// The member's run starts are held (#1500): nothing changed, and the
    /// selected input is still queued.
    RunStartsHeld,
}

fn effects_hold_run_start(effects: &[crate::meerkat_machine::dsl::MeerkatMachineEffect]) -> bool {
    effects.iter().any(|effect| {
        matches!(
            effect,
            crate::meerkat_machine::dsl::MeerkatMachineEffect::RunStartHeld
        )
    })
}

pub(crate) fn machine_begin_run(
    driver: &mut DriverEntry,
    run_id: RunId,
) -> Result<BeginRunOutcome, crate::runtime_state::RuntimeStateTransitionError> {
    let from = driver.runtime_state();
    if from == RuntimeState::Running && driver.current_run_id().as_ref() == Some(&run_id) {
        return Ok(BeginRunOutcome::Started);
    }

    // DSL is authoritative for `lifecycle_phase` + `current_run_id`
    // post-#32 W6-J (dogma #1 split). Fire the typed `Prepare { session_id,
    // run_id }` DSL input; the `PrepareIdle` / `PrepareAttached` transitions
    // flip `lifecycle_phase` to Running and set `current_run_id` atomically.
    // The runtime-loop path reaches this code directly (via
    // `prepare_runtime_loop_batch_start`); previously the Attached→Running
    // hinge was shell-only via `set_control_projection`, leaving DSL's
    // `current_run_id` unbound / mismatched and the `CommitRunningTo*`
    // guards on the return path rejecting the Commit input. Both sides now
    // go through DSL uniformly. Shell `control_projection` remains only as
    // mechanical projection/event plumbing; DriverEntry reads the DSL
    // authority directly.
    let projection = {
        let authority = driver.shared_dsl_authority();
        let quiescence = driver.quiescence_counter();
        let mut auth = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Idempotent fast-path: if DSL is already at Running with a
        // matching run_id, the caller (e.g. `dispatch_ingress::Prepare`
        // command handler) has already staged Prepare; nothing to do.
        let already_prepared = auth.state().lifecycle_phase
            == crate::meerkat_machine::dsl::MeerkatPhase::Running
            && auth.state().current_run_id.as_ref().map(|id| id.0.as_str())
                == Some(run_id.to_string().as_str());
        let is_retired_drain =
            auth.state().lifecycle_phase == crate::meerkat_machine::dsl::MeerkatPhase::Retired;
        if !already_prepared {
            let apply_result = if is_retired_drain {
                crate::session_quiescence::doors::counted_apply_signal(
                    &mut auth,
                    &quiescence,
                    crate::meerkat_machine::dsl::MeerkatMachineSignal::DrainQueuedRun {
                        run_id: crate::meerkat_machine::dsl::RunId::from_domain(&run_id),
                    },
                )
                .map(|transition| effects_hold_run_start(transition.effects()))
            } else {
                let Some(dsl_session_id) = auth.state().session_id.clone() else {
                    return Err(crate::runtime_state::RuntimeStateTransitionError {
                        from,
                        to: RuntimeState::Running,
                    });
                };
                crate::session_quiescence::doors::counted_apply(
                    &mut auth,
                    &quiescence,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::Prepare {
                        session_id: dsl_session_id,
                        run_id: crate::meerkat_machine::dsl::RunId::from_domain(&run_id),
                    },
                )
                .map(|transition| effects_hold_run_start(transition.effects()))
            };
            match apply_result {
                Ok(true) => return Ok(BeginRunOutcome::RunStartsHeld),
                Ok(false) => {}
                Err(_) => {
                    return Err(crate::runtime_state::RuntimeStateTransitionError {
                        from,
                        to: RuntimeState::Running,
                    });
                }
            }
        }
        RuntimeLifecycleProjection::from_authority(&auth)
    };

    driver.set_control_projection(
        projection.phase,
        projection.current_run_id,
        projection.pre_run_phase,
    );
    Ok(BeginRunOutcome::Started)
}

/// What [`machine_begin_resumed_run`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResumedRunStart {
    /// The marked run is current again under its own id, with exactly these
    /// bound inputs in admission order. Nothing was staged again: each is
    /// Staged or Applied already.
    Started { input_ids: Vec<InputId> },
    /// Run starts are held (#1500): nothing changed and the run stays marked.
    RunStartsHeld,
    /// No run with this id is marked resumable, a run is current, or no
    /// input is bound to it: nothing changed. The plan also refuses a run
    /// with an input held for its controller, or a governed run whose
    /// destination is not attached; the runtime loop's resumed-run
    /// admission waits for both before it begins the run, so a lap that
    /// meets this goes round to that wait.
    NotResumable,
}

/// Start the marked resumable run `run_id`, the exclusive resume step that
/// goes ahead of every queued batch.
///
/// Under one hold of the authority lock: the generated plan names the run's
/// bound inputs, the ordinary `Prepare` starts the run under its own id (with
/// the same run-start holds and completion correlation as any run), and
/// `ResumeRun` clears the mark. The caller dispatches the run with
/// `RuntimeExecutionKind::ResumeRun` and does not stage or re-persist its
/// inputs' bindings, which are durable already.
pub(crate) fn machine_begin_resumed_run(
    driver: &mut DriverEntry,
    run_id: &RunId,
) -> Result<ResumedRunStart, RuntimeDriverError> {
    let dsl_run_id = crate::meerkat_machine::dsl::RunId::from_domain(run_id);
    let started = {
        let authority = driver.shared_dsl_authority();
        let quiescence = driver.quiescence_counter();
        let mut auth = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(plan) =
            generated_command_capabilities::AuthorizedResumedRun::authorize_resumed_run_from_state(
                auth.state(),
                &dsl_run_id,
            )
        else {
            return Ok(ResumedRunStart::NotResumable);
        };
        let Some(dsl_session_id) = auth.state().session_id.clone() else {
            return Ok(ResumedRunStart::NotResumable);
        };
        let (capability, raw_input_ids) = plan.into_parts();
        let prepared = crate::session_quiescence::doors::counted_apply(
            &mut auth,
            &quiescence,
            crate::meerkat_machine::dsl::MeerkatMachineInput::Prepare {
                session_id: dsl_session_id,
                run_id: dsl_run_id.clone(),
            },
        )
        .map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "generated machine refused to start resumable run {run_id}: {error:?}"
            ))
        })?;
        if effects_hold_run_start(prepared.effects()) {
            return Ok(ResumedRunStart::RunStartsHeld);
        }
        let resumed = apply_authorized_resume_run(&mut auth, capability, &dsl_run_id);
        let projection = RuntimeLifecycleProjection::from_authority(&auth);
        (resumed, raw_input_ids, projection)
    };
    let (resumed, raw_input_ids, projection) = started;
    driver.set_control_projection(
        projection.phase,
        projection.current_run_id,
        projection.pre_run_phase,
    );
    if let Err(error) = resumed {
        // Prepare established the run but ResumeRun refused it: return the
        // run so the mark stays and a later wake retries the resume.
        if let Err(rollback_error) =
            machine_apply_run_return_projection(driver, run_id, RunReturnDisposition::Rollback)
        {
            return Err(RuntimeDriverError::Internal(format!(
                "failed to roll back resumed run {run_id} after ResumeRun refused it: \
                 {rollback_error}; refusal: {error}"
            )));
        }
        return Err(error);
    }
    let input_ids = raw_input_ids
        .iter()
        .map(|raw| {
            uuid::Uuid::parse_str(raw).map(InputId).map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "resumed run {run_id} names input key {raw:?} that is not an input id: {error}"
                ))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ResumedRunStart::Started { input_ids })
}

/// Suspend the current run: the run stops being current and is marked
/// resumable, with no turn terminal and no input change, so its bound inputs
/// keep their run and their stage attempts, and the run resumes from its last
/// committed round. `cause` is why: a graceful requeue stop, whose bound
/// inputs the stop keeps and whose run the next start resumes, or a store
/// fence gap, whose run this registration resumes once the store's fence is
/// restored (its turn returns to `Ready`, so that resume starts it again).
/// The caller has already stopped the turn without a closing save or a
/// boundary. `durable_session` is the caller's observation that the session
/// commits every round.
///
/// `Ok(false)`, with nothing changed, when the machine refuses: a requeue
/// stop's suspension outside a stop that requeues, a fence gap's while the
/// registration drains for an unregister, a session that is not durable, a
/// live-boundary join still published, a retiring runtime, a `run_id` that is
/// not the current run, another run marked resumable, or a run whose turn
/// terminal is already published. The caller then ends the run as before.
pub(crate) fn machine_suspend_run_for_stop(
    driver: &mut DriverEntry,
    run_id: &RunId,
    durable_session: bool,
    cause: crate::meerkat_machine::dsl::RunSuspensionCause,
) -> Result<bool, RuntimeDriverError> {
    let projection = {
        let authority = driver.shared_dsl_authority();
        let quiescence = driver.quiescence_counter();
        let mut auth = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let suspended = crate::session_quiescence::doors::counted_apply(
            &mut auth,
            &quiescence,
            crate::meerkat_machine::dsl::MeerkatMachineInput::SuspendRunForStop {
                run_id: crate::meerkat_machine::dsl::RunId::from_domain(run_id),
                durable_session,
                cause,
            },
        );
        if suspended.is_err() {
            return Ok(false);
        }
        RuntimeLifecycleProjection::from_authority(&auth)
    };
    driver.set_control_projection(
        projection.phase,
        projection.current_run_id,
        projection.pre_run_phase,
    );
    // The suspension marked the run resumable: it waits from now.
    driver.shell_driver_mut().restamp_resumable_mark(run_id);
    Ok(true)
}

/// Apply `ResumeRun`, consuming the generated capability that authorized it.
fn apply_authorized_resume_run(
    authority: &mut crate::meerkat_machine::dsl::MeerkatMachineAuthority,
    _capability: generated_command_capabilities::AuthorizedResumedRun,
    run_id: &crate::meerkat_machine::dsl::RunId,
) -> Result<(), RuntimeDriverError> {
    crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
        authority,
        crate::meerkat_machine::dsl::MeerkatMachineInput::ResumeRun {
            run_id: run_id.clone(),
        },
    )
    .map(|_| ())
    .map_err(|error| {
        RuntimeDriverError::Internal(format!(
            "generated machine refused ResumeRun for run {}: {error:?}",
            run_id.0
        ))
    })
}

/// Disposition the runtime-loop apply produced. `Failed` is only used after the
/// turn-state authority has recorded a typed failed terminal cause; `Rollback`
/// is non-semantic cleanup for prepare/stage failures before turn failure
/// exists.
/// Result of joining one durable-class Steer input to the current run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LiveBoundaryJoinOutcome {
    /// `JoinLiveBoundaryDurableAppend` applied (and, on the persistent driver,
    /// the Staged binding is durable). The caller may publish the payload.
    Joined,
    /// Generated authority refused the join; nothing changed. The caller must
    /// withdraw the preparation and take the queued fallback.
    Refused { reason: String },
}

/// Run-terminal resolution of the durable joins of one run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LiveBoundaryJoinResolution {
    /// Applied appends in the surviving image: consumed with the run (or, for
    /// a run without a committed boundary, at a checkpoint), in admission
    /// order.
    pub(crate) retained: Vec<InputId>,
    /// Unapplied or discarded appends: back at the head of their lane for
    /// exactly one follow-up turn.
    pub(crate) requeued: Vec<InputId>,
    /// Exact AppliedDiscarded subset of requeued, in original join order.
    /// This is a projection of the existing owner observation, not new state.
    pub(crate) discarded: Vec<InputId>,
    /// Unretained joins of a run stopped by `StopCurrentRunForRun`, in
    /// admission order. They are still Published: the caller terminalizes
    /// each one as `Cancelled` with its own completion batch before the run's
    /// terminal realization, and none of them re-enters a lane.
    pub(crate) stopped: Vec<InputId>,
}

#[derive(Clone, Copy)]
pub(crate) enum RunReturnDisposition<'a> {
    Commit { input_id: &'a InputId },
    Failed,
    Cancelled,
    Rollback,
}

#[derive(Debug)]
pub(crate) enum RuntimeLoopRunCommitError {
    Rejected(RuntimeDriverError),
    BoundaryCommit(RuntimeDriverError),
    PostBoundaryValidation(RuntimeDriverError),
    TerminalSnapshot(RuntimeDriverError),
}

pub(crate) struct MachineTerminalAppliedDraft {
    pub(crate) receipt: meerkat_core::lifecycle::RunBoundaryReceiptDraft,
    pub(crate) session: meerkat_core::lifecycle::core_executor::BoundSessionCommit,
}

pub(crate) struct MachineTerminalAppliedCommit {
    pub(crate) receipt: meerkat_core::lifecycle::RunBoundaryReceipt,
    pub(crate) session: meerkat_core::lifecycle::core_executor::BoundSessionCommit,
    pub(crate) owner_session_id: SessionId,
}

/// What becomes of a failed run's staged contributors.
///
/// A failed run does not imply one answer for its inputs, and the answer is a
/// semantic fact about the failure rather than something to reconstruct from a
/// bool at the persistence boundary. It travels with the realization so the
/// contributor transition lands inside the same machine realization - and, on
/// the persistent driver, the same store commit - as the run terminal itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailedRunContributorDisposition {
    /// The run reached a machine-owned terminal after mutating the session, so
    /// its contributors were applied and are consumed.
    Consumed,
    /// The executor gave a received answer and nothing is in flight, so
    /// replaying repeats nothing. The machine's staged-rollback resolution
    /// decides per input whether that means the work lane or the retry cap.
    Replayed,
    /// The run never began executing and the loop dropped an `apply` whose
    /// in-flight fate it cannot observe. A contributor returned to its lane
    /// here could be executed a second time by a consumer that drains late,
    /// and for a user instruction that means an action taken twice. The
    /// machine terminalizes the contributors instead: refuse the release
    /// rather than risk it.
    Terminalized,
    /// The executor refused the request and applied nothing. The refusal is
    /// the request's own answer, so a replay would be refused the same way
    /// up to the retry cap. The machine ends the contributors once, with the
    /// stored reason of a run that never executed, and the run's failure is
    /// their answer. It is realized exactly as [`Self::Terminalized`]; it is
    /// a variant of its own only to keep that class's error line out of the
    /// log for a refused request.
    Refused,
    /// The run is never run again, and it failed in a way a fresh run's
    /// failure replays: it was dispatched as a resumed run, or it is an
    /// ordinary run whose provisional tail holds committed work of the run
    /// (the variant keeps its name for both). A call of its committed rounds
    /// may already have run, so none of its contributors returns to a lane:
    /// the machine ends them with the run, in the commit of the run's
    /// terminal, each with the stored reason `ResumedRunFailed` (the staged
    /// ones and the ones a committed round already applied), and the loop
    /// then closes the run's provisional tail in the process. The reason
    /// tells a reader that the run may have carried the input out; the
    /// receipt stays the failed run's.
    EndedWithResumedRun,
}

impl FailedRunContributorDisposition {
    /// Whether the failed-run realization still owes its contributors a staged
    /// terminal outbox. The machine-terminal path staged one before this point;
    /// the others did not.
    pub(crate) fn owes_terminal_outboxes(self) -> bool {
        matches!(
            self,
            Self::Replayed | Self::Terminalized | Self::Refused | Self::EndedWithResumedRun
        )
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Consumed => "Consumed",
            Self::Replayed => "Replayed",
            Self::Terminalized => "Terminalized",
            Self::Refused => "Refused",
            Self::EndedWithResumedRun => "EndedWithResumedRun",
        }
    }
}

/// Complete mechanical payload for realizing a machine-authorized failed run.
///
/// The runtime-loop owner assembles this only after the generated authority has
/// classified the failure and validated any failed-but-applied commit. Driver
/// variants then consume the same payload without reconstructing semantic
/// failure facts at the persistence boundary.
pub(crate) struct MachineRunFailureRealization {
    pub(crate) run_id: RunId,
    pub(crate) contributing_input_ids: Vec<InputId>,
    pub(crate) replay_plan: crate::driver::ephemeral::ReplayQueuedContributorsPlan,
    pub(crate) terminal_error: String,
    pub(crate) runtime_apply_failure: Option<CoreApplyFailureCause>,
    pub(crate) contributor_disposition: FailedRunContributorDisposition,
    pub(crate) applied_commit: Option<MachineTerminalAppliedCommit>,
}

impl std::fmt::Display for RuntimeLoopRunCommitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(err)
            | Self::BoundaryCommit(err)
            | Self::PostBoundaryValidation(err)
            | Self::TerminalSnapshot(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for RuntimeLoopRunCommitError {}

#[must_use = "runtime-loop run commit authority must be consumed by commit realization"]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AuthorizedRuntimeLoopRunCommit {
    generated_plan: generated_kernel_command_capabilities::CommandPlanKind,
    run_id: RunId,
    consumed_input_ids: Vec<InputId>,
    commit_input_id: InputId,
    receipt: meerkat_core::lifecycle::RunBoundaryReceipt,
    owner_session_id: SessionId,
    owner_agent_runtime_id: Option<crate::meerkat_machine::dsl::AgentRuntimeId>,
    owner_fence_token: Option<crate::meerkat_machine::dsl::FenceToken>,
    owner_runtime_generation: Option<crate::meerkat_machine::dsl::Generation>,
    owner_runtime_epoch_id: Option<crate::meerkat_machine::dsl::RuntimeEpochId>,
    commit_outcome: AuthorizedRuntimeLoopRunCommitOutcome,
    effect_closure_obligations: Vec<RuntimeLoopRunCommitEffectObligation>,
    return_projection: RuntimeLifecycleProjection,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AuthorizedRuntimeLoopRunCommitOutcome {
    run_id: RunId,
    outcome: crate::meerkat_machine::dsl::TurnTerminalOutcome,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RuntimeLoopRunCommitEffectObligation {
    run_id: RunId,
    effect: RuntimeLoopRunCommitEffect,
    closure_policy: &'static str,
    lifecycle: &'static [&'static str],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuntimeLoopRunCommitEffect {
    Completed,
    /// An orderly budget stop: the turn is `Failed / BudgetExhausted /
    /// BudgetExhausted` for exactly this run, and the run still commits its
    /// inputs and delivers its typed result.
    BudgetExhausted,
    Failed,
    Cancelled,
}

impl AuthorizedRuntimeLoopRunCommit {
    fn authorize(
        driver: &DriverEntry,
        run_id: RunId,
        consumed_input_ids: Vec<InputId>,
        receipt: meerkat_core::lifecycle::RunBoundaryReceiptDraft,
    ) -> Result<Self, RuntimeDriverError> {
        // A terminal receipt is the dense successor of every checkpoint that
        // preceded it in this run. The generated machine commits this exact
        // candidate before terminal realization; executor drafts remain
        // unable to fabricate durable receipt sequences.
        let receipt = receipt.into_sequenced(driver.terminal_boundary_sequence(&run_id)?);
        machine_validate_run_commit_receipt(driver, &run_id, &consumed_input_ids, &receipt)?;
        let commit_input_id = consumed_input_ids.first().cloned().ok_or_else(|| {
            RuntimeDriverError::Internal(
                "runtime-loop run commit authority requires at least one terminal input"
                    .to_string(),
            )
        })?;
        let preview =
            preview_authorized_runtime_loop_run_commit(driver, &run_id, &commit_input_id)?;
        let owner_session_id = preview
            .owner_session_id
            .as_ref()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "runtime-loop run commit authority carried no owner session".to_string(),
            })
            .and_then(|session_id| {
                SessionId::parse(&session_id.0).map_err(|error| {
                    RuntimeDriverError::ValidationFailed {
                        reason: format!(
                            "runtime-loop run commit owner session was invalid: {error}"
                        ),
                    }
                })
            })?;
        Ok(Self {
            generated_plan:
                generated_kernel_command_capabilities::CommandPlanKind::AuthorizedRuntimeLoopRunCommit,
            run_id,
            consumed_input_ids,
            commit_input_id,
            receipt,
            owner_session_id,
            owner_agent_runtime_id: preview.owner_agent_runtime_id,
            owner_fence_token: preview.owner_fence_token,
            owner_runtime_generation: preview.owner_runtime_generation,
            owner_runtime_epoch_id: preview.owner_runtime_epoch_id,
            commit_outcome: preview.commit_outcome,
            effect_closure_obligations: preview.effect_closure_obligations,
            return_projection: preview.return_projection,
        })
    }

    fn run_id(&self) -> &RunId {
        &self.run_id
    }

    fn consumed_input_ids(&self) -> &[InputId] {
        &self.consumed_input_ids
    }

    fn commit_input_id(&self) -> &InputId {
        &self.commit_input_id
    }

    fn receipt(&self) -> &meerkat_core::lifecycle::RunBoundaryReceipt {
        &self.receipt
    }

    fn commit_outcome(&self) -> &AuthorizedRuntimeLoopRunCommitOutcome {
        &self.commit_outcome
    }

    fn return_projection(&self) -> &RuntimeLifecycleProjection {
        &self.return_projection
    }

    fn effect_closure_obligations(&self) -> &[RuntimeLoopRunCommitEffectObligation] {
        &self.effect_closure_obligations
    }

    fn generated_plan(&self) -> generated_kernel_command_capabilities::CommandPlanKind {
        self.generated_plan
    }

    fn owner_session_id(&self) -> &SessionId {
        &self.owner_session_id
    }

    fn owner_agent_runtime_id(&self) -> Option<&crate::meerkat_machine::dsl::AgentRuntimeId> {
        self.owner_agent_runtime_id.as_ref()
    }

    fn owner_fence_token(&self) -> Option<crate::meerkat_machine::dsl::FenceToken> {
        self.owner_fence_token
    }

    fn owner_runtime_generation(&self) -> Option<crate::meerkat_machine::dsl::Generation> {
        self.owner_runtime_generation
    }

    fn owner_runtime_epoch_id(&self) -> Option<&crate::meerkat_machine::dsl::RuntimeEpochId> {
        self.owner_runtime_epoch_id.as_ref()
    }

    fn into_receipt(self) -> meerkat_core::lifecycle::RunBoundaryReceipt {
        self.receipt
    }
}

impl AuthorizedRuntimeLoopRunCommitOutcome {
    fn run_id(&self) -> &RunId {
        &self.run_id
    }

    fn outcome(&self) -> crate::meerkat_machine::dsl::TurnTerminalOutcome {
        self.outcome
    }
}

struct RuntimeLoopRunCommitPreview {
    owner_session_id: Option<crate::meerkat_machine::dsl::SessionId>,
    owner_agent_runtime_id: Option<crate::meerkat_machine::dsl::AgentRuntimeId>,
    owner_fence_token: Option<crate::meerkat_machine::dsl::FenceToken>,
    owner_runtime_generation: Option<crate::meerkat_machine::dsl::Generation>,
    owner_runtime_epoch_id: Option<crate::meerkat_machine::dsl::RuntimeEpochId>,
    commit_outcome: AuthorizedRuntimeLoopRunCommitOutcome,
    effect_closure_obligations: Vec<RuntimeLoopRunCommitEffectObligation>,
    return_projection: RuntimeLifecycleProjection,
}

fn preview_authorized_runtime_loop_run_commit(
    driver: &DriverEntry,
    run_id: &RunId,
    commit_input_id: &InputId,
) -> Result<RuntimeLoopRunCommitPreview, RuntimeDriverError> {
    let authority = driver.shared_dsl_authority();
    let state = {
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        authority.state().clone()
    };
    let owner_session_id = state.session_id.clone();
    let owner_agent_runtime_id = state.active_runtime_id.clone();
    let owner_fence_token = state.active_fence_token;
    let owner_runtime_generation = state.active_runtime_generation;
    let owner_runtime_epoch_id = state.active_runtime_epoch_id.clone();
    // RunCompleted assigns `turn_terminal_run_id`, so the terminal this run
    // already owns is read before it is applied.
    let terminal_before_completion = TurnTerminalWitness::of(&state);
    let mut preview = crate::meerkat_machine::dsl::MeerkatMachineAuthority::recover_from_state(
        state,
    )
    .map_err(|err| {
        RuntimeDriverError::Internal(crate::meerkat_machine::dsl_authority::map_error(
            err,
            "AuthorizedRuntimeLoopRunCommit",
        ))
    })?;
    let dsl_run_id = crate::meerkat_machine::dsl::RunId::from_domain(run_id);
    crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
        &mut preview,
        crate::meerkat_machine::dsl::MeerkatMachineInput::RunCompleted {
            run_id: dsl_run_id.clone(),
        },
    )
    .map_err(|err| RuntimeDriverError::ValidationFailed {
        reason: crate::meerkat_machine::dsl_authority::map_error(err, "RunCompleted"),
    })?;
    if preview.state().runtime_completion_result_run_id.as_ref() != Some(&dsl_run_id) {
        return Err(RuntimeDriverError::Internal(format!(
            "RunCompleted did not bind runtime completion result to run {run_id}"
        )));
    }
    let commit_outcome = match runtime_loop_commit_outcome(
        &terminal_before_completion,
        preview.state().terminal_outcome,
        &dsl_run_id,
    ) {
        Some(outcome) => AuthorizedRuntimeLoopRunCommitOutcome {
            run_id: run_id.clone(),
            outcome,
        },
        None => {
            return Err(RuntimeDriverError::Internal(format!(
                "RunCompleted produced unexpected terminal outcome {:?} for run {run_id}",
                preview.state().terminal_outcome
            )));
        }
    };
    let effect_closure_obligations =
        RuntimeLoopRunCommitEffectObligation::for_outcome(run_id, commit_outcome.outcome());

    crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
        &mut preview,
        crate::meerkat_machine::dsl::MeerkatMachineInput::Commit {
            input_id: crate::meerkat_machine::dsl::InputId::from_domain(commit_input_id),
            run_id: dsl_run_id,
        },
    )
    .map_err(|err| RuntimeDriverError::ValidationFailed {
        reason: crate::meerkat_machine::dsl_authority::map_error(err, "Commit"),
    })?;

    Ok(RuntimeLoopRunCommitPreview {
        owner_session_id,
        owner_agent_runtime_id,
        owner_fence_token,
        owner_runtime_generation,
        owner_runtime_epoch_id,
        commit_outcome,
        effect_closure_obligations,
        return_projection: RuntimeLifecycleProjection::from_authority(&preview),
    })
}

/// The generated turn terminal as one snapshot: phase, outcome, cause and
/// the run that owns it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TurnTerminalWitness {
    turn_phase: crate::meerkat_machine::dsl::TurnPhase,
    terminal_outcome: Option<crate::meerkat_machine::dsl::TurnTerminalOutcome>,
    terminal_cause_kind: Option<crate::meerkat_machine::dsl::TurnTerminalCauseKind>,
    turn_terminal_run_id: Option<crate::meerkat_machine::dsl::RunId>,
}

impl TurnTerminalWitness {
    fn of(state: &crate::meerkat_machine::dsl::MeerkatMachineState) -> Self {
        Self {
            turn_phase: state.turn_phase,
            terminal_outcome: state.terminal_outcome,
            terminal_cause_kind: state.terminal_cause_kind,
            turn_terminal_run_id: state.turn_terminal_run_id.clone(),
        }
    }

    /// The coherent budget terminal owned by exactly `run_id`.
    fn is_budget_terminal_of(&self, run_id: &crate::meerkat_machine::dsl::RunId) -> bool {
        use crate::meerkat_machine::dsl::{TurnPhase, TurnTerminalCauseKind, TurnTerminalOutcome};

        self.turn_phase == TurnPhase::Failed
            && self.terminal_outcome == Some(TurnTerminalOutcome::BudgetExhausted)
            && self.terminal_cause_kind == Some(TurnTerminalCauseKind::BudgetExhausted)
            && self.turn_terminal_run_id.as_ref() == Some(run_id)
    }
}

/// The outcome a runtime-loop run commit may carry. RunCompleted yields
/// `Completed` for an ordinary run; it preserves an existing terminal, and
/// only the coherent budget terminal that `run_id` already owned before
/// RunCompleted is committed this way. Every other outcome is refused.
fn runtime_loop_commit_outcome(
    before_completion: &TurnTerminalWitness,
    after_completion: Option<crate::meerkat_machine::dsl::TurnTerminalOutcome>,
    run_id: &crate::meerkat_machine::dsl::RunId,
) -> Option<crate::meerkat_machine::dsl::TurnTerminalOutcome> {
    use crate::meerkat_machine::dsl::TurnTerminalOutcome;

    match after_completion {
        Some(TurnTerminalOutcome::Completed) => Some(TurnTerminalOutcome::Completed),
        Some(TurnTerminalOutcome::BudgetExhausted)
            if before_completion.is_budget_terminal_of(run_id) =>
        {
            Some(TurnTerminalOutcome::BudgetExhausted)
        }
        _ => None,
    }
}

impl RuntimeLoopRunCommitEffectObligation {
    const LIFECYCLE: &'static [&'static str] = &[
        "Authorized",
        "Attempted",
        "Realized",
        "Failed",
        "Cancelled",
        "Abandoned",
    ];

    fn for_outcome(
        run_id: &RunId,
        outcome: crate::meerkat_machine::dsl::TurnTerminalOutcome,
    ) -> Vec<Self> {
        let effect = match outcome {
            crate::meerkat_machine::dsl::TurnTerminalOutcome::Completed => {
                RuntimeLoopRunCommitEffect::Completed
            }
            crate::meerkat_machine::dsl::TurnTerminalOutcome::BudgetExhausted => {
                RuntimeLoopRunCommitEffect::BudgetExhausted
            }
            crate::meerkat_machine::dsl::TurnTerminalOutcome::Cancelled => {
                RuntimeLoopRunCommitEffect::Cancelled
            }
            _ => RuntimeLoopRunCommitEffect::Failed,
        };
        vec![Self {
            run_id: run_id.clone(),
            effect,
            closure_policy: "RuntimeLoopRunCommitEffect",
            lifecycle: Self::LIFECYCLE,
        }]
    }

    fn is_satisfied_by(&self, run_id: &RunId, effect: RuntimeLoopRunCommitEffect) -> bool {
        self.run_id == *run_id
            && self.effect == effect
            && self.closure_policy == "RuntimeLoopRunCommitEffect"
            && self.lifecycle == Self::LIFECYCLE
    }
}

#[derive(Debug)]
pub(crate) enum RuntimeLoopRunFailError {
    Rejected(RuntimeDriverError),
    TerminalSnapshot(RuntimeDriverError),
}

impl std::fmt::Display for RuntimeLoopRunFailError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(err) | Self::TerminalSnapshot(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for RuntimeLoopRunFailError {}

pub(crate) fn machine_apply_run_return_projection(
    driver: &mut DriverEntry,
    run_id: &RunId,
    disposition: RunReturnDisposition<'_>,
) -> Result<RuntimeLifecycleProjection, crate::runtime_state::RuntimeStateTransitionError> {
    let current_phase = driver.runtime_state();
    if !matches!(current_phase, RuntimeState::Running) {
        return Ok(RuntimeLifecycleProjection {
            phase: driver.runtime_state(),
            current_run_id: driver.current_run_id(),
            pre_run_phase: driver.pre_run_phase(),
        });
    }

    // DSL is authoritative for `lifecycle_phase` post-#32 W6-J (dogma #1
    // split). Fire the typed `Commit {input_id, run_id}` or `Fail {run_id}`
    // DSL input; the DSL's `CommitRunningTo{Idle,Attached,Retired}` /
    // `FailRunningTo{Idle,Attached,Retired}` transitions dispatch on
    // `pre_run_phase` (set by `Prepare` during `machine_begin_run`) and
    // flip `lifecycle_phase` accordingly. The runtime-loop path owns this
    // DSL transition uniformly; dispatch-ingress no longer snapshots or
    // pre-stages the return input.
    let publish_control_immediately = matches!(driver, DriverEntry::Ephemeral(_))
        || matches!(disposition, RunReturnDisposition::Rollback);
    let authority = driver.shared_dsl_authority();
    let quiescence = driver.quiescence_counter();
    let projection = {
        let mut auth = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let input = match disposition {
            RunReturnDisposition::Commit { input_id } => {
                crate::meerkat_machine::dsl::MeerkatMachineInput::Commit {
                    input_id: crate::meerkat_machine::dsl::InputId::from_domain(input_id),
                    run_id: crate::meerkat_machine::dsl::RunId::from_domain(run_id),
                }
            }
            RunReturnDisposition::Failed => {
                crate::meerkat_machine::dsl::MeerkatMachineInput::Fail {
                    run_id: crate::meerkat_machine::dsl::RunId::from_domain(run_id),
                }
            }
            RunReturnDisposition::Cancelled => {
                crate::meerkat_machine::dsl::MeerkatMachineInput::CancelRun {
                    run_id: crate::meerkat_machine::dsl::RunId::from_domain(run_id),
                }
            }
            RunReturnDisposition::Rollback => {
                crate::meerkat_machine::dsl::MeerkatMachineInput::RollbackRun {
                    run_id: crate::meerkat_machine::dsl::RunId::from_domain(run_id),
                }
            }
        };
        if crate::session_quiescence::doors::counted_apply(&mut auth, &quiescence, input).is_err() {
            return Err(crate::runtime_state::RuntimeStateTransitionError {
                from: current_phase,
                to: RuntimeState::Running,
            });
        }
        RuntimeLifecycleProjection::from_authority(&auth)
    };

    // Persistent terminal paths publish the user-visible control projection
    // only after the durable receipt succeeds. Rollback is non-terminal
    // cleanup, and ephemeral drivers have no durable receipt to await.
    if publish_control_immediately {
        driver.set_control_projection(
            projection.phase,
            projection.current_run_id.clone(),
            projection.pre_run_phase,
        );
    }
    Ok(projection)
}

fn service_turn_terminal_is_coherent(
    turn_phase: crate::meerkat_machine::dsl::TurnPhase,
    terminal_outcome: Option<crate::meerkat_machine::dsl::TurnTerminalOutcome>,
    terminal_cause_kind: Option<crate::meerkat_machine::dsl::TurnTerminalCauseKind>,
) -> bool {
    use crate::meerkat_machine::dsl::{TurnPhase, TurnTerminalCauseKind, TurnTerminalOutcome};

    match (turn_phase, terminal_outcome, terminal_cause_kind) {
        (TurnPhase::Completed, Some(TurnTerminalOutcome::Completed), None) => true,
        (TurnPhase::Failed, Some(outcome), Some(cause))
            if cause != TurnTerminalCauseKind::Unknown =>
        {
            outcome
                == match cause {
                    TurnTerminalCauseKind::BudgetExhausted => TurnTerminalOutcome::BudgetExhausted,
                    TurnTerminalCauseKind::TimeBudgetExceeded => {
                        TurnTerminalOutcome::TimeBudgetExceeded
                    }
                    TurnTerminalCauseKind::StructuredOutputValidationFailed => {
                        TurnTerminalOutcome::StructuredOutputValidationFailed
                    }
                    _ => TurnTerminalOutcome::Failed,
                }
        }
        _ => false,
    }
}

/// Whether the terminal a direct service turn of `run_id` is about to
/// commit is the terminal of a completed run, as the runtime-loop run commit
/// carries one ([`runtime_loop_commit_outcome`]): `Completed`, or the
/// coherent budget terminal the run owns. The service-turn commit also
/// commits a hard-failure terminal, which is a failed run. Read under the
/// commit's lease, before the commit clears the run.
pub(crate) fn service_turn_terminal_is_a_completed_run(
    driver: &DriverEntry,
    run_id: &RunId,
) -> bool {
    use crate::meerkat_machine::dsl::{TurnPhase, TurnTerminalOutcome};

    let authority = driver.shared_dsl_authority();
    let auth = authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let witness = TurnTerminalWitness::of(auth.state());
    let run = crate::meerkat_machine::dsl::RunId::from_domain(run_id);
    let completed = witness.turn_phase == TurnPhase::Completed
        && witness.terminal_outcome == Some(TurnTerminalOutcome::Completed)
        && witness.terminal_cause_kind.is_none()
        && witness.turn_terminal_run_id.as_ref() == Some(&run);
    completed || witness.is_budget_terminal_of(&run)
}

pub(crate) async fn machine_commit_service_turn_terminal_receipt(
    driver: &mut DriverEntry,
    session_commit: meerkat_core::lifecycle::core_executor::BoundSessionCommit,
) -> Result<Option<crate::store::PreparedRuntimeSessionCommitResult>, RuntimeDriverError> {
    let current_phase = driver.runtime_state();
    if current_phase != RuntimeState::Running {
        return Err(RuntimeDriverError::Internal(format!(
            "service-turn terminal receipt requires a running machine-owned lifecycle; found {current_phase:?}"
        )));
    }
    let active_inputs = driver.as_driver().active_input_ids();
    if !active_inputs.is_empty() {
        return Err(RuntimeDriverError::Internal(format!(
            "direct service turn returned while runtime inputs are still active: {}",
            active_inputs
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let Some(run_id) = driver.current_run_id() else {
        return Err(RuntimeDriverError::Internal(
            "service-turn terminal receipt requires a machine-owned current_run_id".to_string(),
        ));
    };
    let (
        owner_session_id,
        generated_run_id,
        turn_phase,
        turn_terminal_run_id,
        terminal_outcome,
        terminal_cause_kind,
        primitive_kind,
    ) = {
        let authority = driver.shared_dsl_authority();
        let auth = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (
            auth.state().session_id.clone(),
            auth.state().current_run_id.clone(),
            auth.state().turn_phase,
            auth.state().turn_terminal_run_id.clone(),
            auth.state().terminal_outcome,
            auth.state().terminal_cause_kind,
            auth.state().primitive_kind,
        )
    };
    if generated_run_id.as_ref() != Some(&crate::meerkat_machine::dsl::RunId::from_domain(&run_id))
    {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: "service-turn terminal snapshot did not match the generated current run"
                .to_string(),
        });
    }
    if turn_terminal_run_id.as_ref()
        != Some(&crate::meerkat_machine::dsl::RunId::from_domain(&run_id))
    {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: "service-turn commit lacked an exact generated terminal-run witness"
                .to_string(),
        });
    }
    if !service_turn_terminal_is_coherent(turn_phase, terminal_outcome, terminal_cause_kind) {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: format!(
                "service-turn commit requires an exact coherent generated Completed or Failed terminal; phase={turn_phase:?}, outcome={terminal_outcome:?}, cause={terminal_cause_kind:?}"
            ),
        });
    }
    let owner_session_id = owner_session_id
        .ok_or_else(|| RuntimeDriverError::ValidationFailed {
            reason: "service-turn terminal snapshot lacked generated session ownership".to_string(),
        })
        .and_then(|session_id| {
            SessionId::parse(&session_id.0).map_err(|error| RuntimeDriverError::ValidationFailed {
                reason: format!("generated service-turn session identity was invalid: {error}"),
            })
        })?;
    let (committed_session_id, committed_message_count, terminal_digest) =
        sealed_session_boundary_facts(&session_commit).map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: format!("service-turn terminal {reason}"),
            }
        })?;
    if committed_session_id != owner_session_id {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: format!(
                "service-turn terminal session owner mismatch: generated {owner_session_id}, boundary {committed_session_id}",
            ),
        });
    }
    let boundary = match primitive_kind {
        Some(crate::meerkat_machine::dsl::TurnPrimitiveKind::ConversationTurn) => {
            meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunStart
        }
        Some(crate::meerkat_machine::dsl::TurnPrimitiveKind::ImmediateAppend) => {
            meerkat_core::lifecycle::run_primitive::RunApplyBoundary::Immediate
        }
        other => {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "service-turn terminal snapshot had no supported generated primitive kind: {other:?}"
                ),
            });
        }
    };
    let receipt = RunBoundaryReceipt {
        run_id: run_id.clone(),
        boundary,
        contributing_input_ids: Vec::new(),
        conversation_digest: Some(terminal_digest),
        message_count: committed_message_count,
        sequence: driver.terminal_boundary_sequence(&run_id)?,
        owner_contributions: Vec::new(),
    };
    let terminal_checkpoint = driver.begin_terminal_transition("service_turn_terminal_commit")?;
    if let Err(error) = driver.machine_commit_terminal_boundary_sequence(&run_id, receipt.sequence)
    {
        return Err(driver.fail_terminal_transition(
            terminal_checkpoint,
            "service_turn_terminal_boundary_sequence",
            error,
        ));
    }
    let authority = driver.shared_dsl_authority();
    let quiescence = driver.quiescence_counter();
    let service_turn_commit_result = {
        let mut auth = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let applied = crate::session_quiescence::doors::counted_apply(
            &mut auth,
            &quiescence,
            crate::meerkat_machine::dsl::MeerkatMachineInput::ServiceTurnCommitted {
                run_id: crate::meerkat_machine::dsl::RunId::from_domain(&run_id),
            },
        );
        match applied {
            Ok(_) => Ok(RuntimeLifecycleProjection::from_authority(&auth)),
            Err(_) => Err(RuntimeDriverError::Internal(
                crate::runtime_state::RuntimeStateTransitionError {
                    from: current_phase,
                    to: RuntimeState::Running,
                }
                .to_string(),
            )),
        }
    };
    let projection = match service_turn_commit_result {
        Ok(projection) => projection,
        Err(err) => {
            return Err(driver.fail_terminal_transition(
                terminal_checkpoint,
                "service_turn_terminal_transition",
                err,
            ));
        }
    };
    let persistence_result = match driver {
        DriverEntry::Persistent(persistent)
            if matches!(
                &terminal_checkpoint,
                TerminalTransitionCheckpoint::PersistentFailStop(_)
            ) =>
        {
            persistent
                .publish_service_turn_terminal(
                    None,
                    projection.phase,
                    session_commit,
                    receipt,
                    owner_session_id,
                )
                .await
                .map(Some)
        }
        DriverEntry::Ephemeral(ephemeral)
            if matches!(
                &terminal_checkpoint,
                TerminalTransitionCheckpoint::Ephemeral(_)
            ) =>
        {
            ephemeral.set_control_projection(
                projection.phase,
                projection.current_run_id,
                projection.pre_run_phase,
            );
            Ok(None)
        }
        _ => Err(RuntimeDriverError::Internal(
            "service-turn terminal recovery carrier changed driver kind".to_string(),
        )),
    };
    let persistence = match persistence_result {
        Ok(persistence) => persistence,
        Err(error) => {
            return Err(driver.fail_terminal_transition(
                terminal_checkpoint,
                "service_turn_terminal_persist",
                error,
            ));
        }
    };
    terminal_checkpoint.complete();
    Ok(persistence)
}

fn machine_apply_turn_run_completed(
    driver: &mut DriverEntry,
    run_id: &RunId,
) -> Result<(), RuntimeDriverError> {
    let authority = driver.shared_dsl_authority();
    let mut auth = authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if auth.state().lifecycle_phase != crate::meerkat_machine::dsl::MeerkatPhase::Running
        || auth.state().current_run_id.as_ref().map(|id| id.0.as_str())
            != Some(run_id.to_string().as_str())
    {
        return Ok(());
    }
    crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
        &mut *auth,
        crate::meerkat_machine::dsl::MeerkatMachineInput::RunCompleted {
            run_id: crate::meerkat_machine::dsl::RunId::from_domain(run_id),
        },
    )
    .map(|_| ())
    .map_err(|err| {
        RuntimeDriverError::Internal(format!(
            "failed to apply runtime turn completion for run {run_id}: {err}"
        ))
    })
}

fn machine_apply_turn_run_failed(
    driver: &mut DriverEntry,
    run_id: &RunId,
    terminal_error: &str,
    runtime_apply_failure: Option<&CoreApplyFailureCause>,
    machine_terminal_failure_observed: bool,
    terminal_failure_source: Option<crate::meerkat_machine::dsl::RunFailureSourceKind>,
) -> Result<Vec<crate::meerkat_machine::dsl::MeerkatMachineEffect>, RuntimeDriverError> {
    let authority = driver.shared_dsl_authority();
    let mut auth = authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if auth.state().lifecycle_phase != crate::meerkat_machine::dsl::MeerkatPhase::Running
        || auth.state().current_run_id.as_ref().map(|id| id.0.as_str())
            != Some(run_id.to_string().as_str())
    {
        return Err(RuntimeDriverError::Internal(format!(
            "generated RunFailed authority absent for run {run_id}: lifecycle={:?}, current_run_id={:?}",
            auth.state().lifecycle_phase,
            auth.state().current_run_id
        )));
    }
    crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
        &mut *auth,
        crate::meerkat_machine::dsl::MeerkatMachineInput::RunFailed {
            run_id: crate::meerkat_machine::dsl::RunId::from_domain(run_id),
            runtime_apply_failure_cause: runtime_apply_failure
                .map(crate::meerkat_machine::dsl::RuntimeApplyFailureCause::from),
            runtime_apply_failure_message: runtime_apply_failure
                .map(|failure| failure.message().to_owned()),
            machine_terminal_failure_observed,
            terminal_failure_source,
            error: terminal_error.to_owned(),
        },
    )
    .map(|transition| transition.into_effects())
    .map_err(|err| {
        RuntimeDriverError::Internal(format!(
            "failed to apply runtime turn failure for run {run_id}: {err}"
        ))
    })
}

/// Whether the apply failure cause the machine holds is a refused request.
/// Read right after `RunFailed`, it is the failed run's own cause.
fn machine_recorded_refused_request(driver: &DriverEntry) -> bool {
    let authority = driver.shared_dsl_authority();
    let auth = authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    auth.state().last_runtime_apply_failure_cause
        == Some(crate::meerkat_machine::dsl::RuntimeApplyFailureCause::RequestRefused)
}

fn machine_apply_turn_run_cancelled(
    driver: &mut DriverEntry,
    run_id: &RunId,
) -> Result<(), RuntimeDriverError> {
    let authority = driver.shared_dsl_authority();
    let mut auth = authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if auth.state().lifecycle_phase != crate::meerkat_machine::dsl::MeerkatPhase::Running
        || auth.state().current_run_id.as_ref().map(|id| id.0.as_str())
            != Some(run_id.to_string().as_str())
    {
        return Err(RuntimeDriverError::Internal(format!(
            "generated RunCancelled authority absent for run {run_id}: lifecycle={:?}, current_run_id={:?}",
            auth.state().lifecycle_phase,
            auth.state().current_run_id
        )));
    }
    crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
        &mut *auth,
        crate::meerkat_machine::dsl::MeerkatMachineInput::RunCancelled {
            run_id: crate::meerkat_machine::dsl::RunId::from_domain(run_id),
        },
    )
    .map(|_| ())
    .map_err(|err| {
        RuntimeDriverError::Internal(format!(
            "failed to apply runtime turn cancellation for run {run_id}: {err}"
        ))
    })
}

#[cfg(test)]
pub(crate) fn machine_input_boundary(
    driver: &DriverEntry,
    work_id: &InputId,
) -> Option<crate::meerkat_machine::dsl::RecoveredRunApplyBoundary> {
    driver.input_runtime_boundary(work_id)
}

#[cfg(test)]
pub(crate) fn machine_input_execution_kind(
    driver: &DriverEntry,
    work_id: &InputId,
) -> Option<crate::meerkat_machine::dsl::RecoveredRuntimeExecutionKind> {
    driver.input_runtime_execution_kind(work_id)
}

#[cfg(test)]
pub(crate) fn machine_input_peer_response_terminal_apply_intent(
    driver: &DriverEntry,
    work_id: &InputId,
) -> Option<crate::meerkat_machine::dsl::RecoveredPeerResponseTerminalApplyIntent> {
    driver.input_peer_response_terminal_apply_intent(work_id)
}

#[cfg(test)]
pub(crate) fn machine_batch_execution_kind(
    driver: &DriverEntry,
    work_ids: &[InputId],
) -> Option<crate::meerkat_machine::dsl::RecoveredRuntimeExecutionKind> {
    let mut semantics = work_ids
        .iter()
        .map(|id| machine_input_execution_kind(driver, id))
        .collect::<Option<Vec<_>>>()?
        .into_iter();
    let first = semantics.next()?;

    if semantics.all(|execution_kind| execution_kind == first) {
        Some(first)
    } else {
        None
    }
}

pub(crate) fn machine_batch_runtime_semantics(
    driver: &DriverEntry,
    work_ids: &[InputId],
) -> Option<Vec<crate::ingress_types::RuntimeInputSemantics>> {
    work_ids
        .iter()
        .map(|id| driver.driver_ingress().runtime_semantics(id))
        .collect()
}

pub(crate) fn machine_batch_primitive_projections(
    driver: &DriverEntry,
    inputs: &[(InputId, Input)],
) -> Option<Vec<crate::ingress_types::RuntimeInputProjection>> {
    let ingress = driver.driver_ingress();
    inputs
        .iter()
        .map(|(id, input)| {
            if matches!(
                input,
                Input::Peer(crate::input::PeerInput {
                    convention: Some(crate::input::PeerConvention::ResponseTerminal { .. }),
                    ..
                })
            ) {
                // ResponseTerminal projections are derived from the input itself,
                // not from the admitted ingress projection.
                Some(crate::input::runtime_input_projection_for_machine_batch(
                    input,
                ))
            } else {
                // Fail closed: the admitted primitive projection is co-recorded
                // with runtime semantics (`record_admission_metadata`), so a
                // missing projection here is a real gap, not a defaultable
                // absence. Returning `None` rejects the whole batch — mirroring
                // `machine_batch_runtime_semantics` — rather than silently
                // feeding a default projection into run-primitive construction.
                ingress.primitive_projection(id)
            }
        })
        .collect()
}

pub(crate) fn machine_authorize_runtime_loop_batch(
    driver: &DriverEntry,
) -> Option<AuthorizedRuntimeLoopBatch> {
    let authority = driver.shared_dsl_authority();
    let plan = {
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        generated_command_capabilities::AuthorizedRuntimeLoopBatch::authorize_runtime_loop_batch_from_state(
            authority.state(),
        )
    }?;
    AuthorizedRuntimeLoopBatch::from_generated_plan(plan)
}

pub(crate) fn machine_authorize_stage_for_run(
    driver: &DriverEntry,
    run_id: &RunId,
    input_ids: &[InputId],
    source: RuntimeLoopBatchSource,
) -> Option<AuthorizedStageForRun> {
    let raw_input_ids = input_ids
        .iter()
        .map(std::string::ToString::to_string)
        .collect::<Vec<_>>();
    let dsl_run_id = crate::meerkat_machine::dsl::RunId(run_id.to_string());
    let authority = driver.shared_dsl_authority();
    let plan = {
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        generated_command_capabilities::AuthorizedStageForRun::authorize_stage_for_run_from_state(
            authority.state(),
            &raw_input_ids,
            &dsl_run_id,
            source.into(),
        )
    }?;
    AuthorizedStageForRun::from_generated_plan(run_id.clone(), plan)
}

pub(crate) fn machine_validate_boundary_applied(
    driver: &DriverEntry,
    run_id: &RunId,
    contributing_work_ids: &[InputId],
) -> Result<(), RuntimeDriverError> {
    if contributing_work_ids.is_empty() {
        return Err(RuntimeDriverError::Internal(
            "boundary applied requires at least one contributor".to_string(),
        ));
    }

    for work_id in contributing_work_ids {
        let lifecycle = driver.as_driver().input_phase(work_id);
        // A resumed run's contributor can already be applied by one of the
        // run's committed rounds; it still belongs to this run.
        if lifecycle != Some(InputLifecycleState::Staged)
            && !driver.input_bound_to_open_run(work_id, run_id)
        {
            return Err(RuntimeDriverError::Internal(format!(
                "boundary applied requires staged contributors, but {work_id:?} is {lifecycle:?}"
            )));
        }
    }

    Ok(())
}

pub(crate) fn machine_validate_run_completed(
    driver: &DriverEntry,
    contributing_work_ids: &[InputId],
) -> Result<(), RuntimeDriverError> {
    if contributing_work_ids.is_empty() {
        return Err(RuntimeDriverError::Internal(
            "run completed requires at least one contributor".to_string(),
        ));
    }

    for work_id in contributing_work_ids {
        let lifecycle = driver.as_driver().input_phase(work_id);
        if lifecycle != Some(InputLifecycleState::AppliedPendingConsumption) {
            return Err(RuntimeDriverError::Internal(format!(
                "run completed requires contributors pending consumption, but {work_id:?} is {lifecycle:?}"
            )));
        }
    }

    Ok(())
}

pub(crate) fn machine_validate_run_commit_receipt(
    driver: &DriverEntry,
    run_id: &RunId,
    consumed_input_ids: &[InputId],
    receipt: &meerkat_core::lifecycle::RunBoundaryReceipt,
) -> Result<(), RuntimeDriverError> {
    if &receipt.run_id != run_id {
        return Err(RuntimeDriverError::Internal(format!(
            "run commit receipt run_id {:?} does not match active run {:?}",
            receipt.run_id, run_id
        )));
    }

    if consumed_input_ids != receipt.contributing_input_ids.as_slice() {
        return Err(RuntimeDriverError::Internal(format!(
            "run commit consumed inputs {:?} do not exactly match receipt contributors {:?}",
            consumed_input_ids, receipt.contributing_input_ids
        )));
    }

    machine_validate_boundary_applied(driver, run_id, &receipt.contributing_input_ids)
}

pub(crate) fn machine_staged_contributors(driver: &DriverEntry) -> Vec<InputId> {
    driver
        .as_driver()
        .active_input_ids()
        .into_iter()
        .filter(|work_id| {
            driver.as_driver().input_phase(work_id) == Some(InputLifecycleState::Staged)
        })
        .collect()
}

/// Pure observation of the exact validated directed interactions among the
/// current generated Staged contributor set.
///
/// Runtime-loop failure paths use this before realizing `RunFailed` so they can
/// distinguish a genuinely non-directed batch from directed contributors whose
/// rollback may either requeue them or terminalize them at max attempts. The
/// caller must already own the normal B -> M -> driver read order; this helper
/// acquires no locks and mutates no authority.
pub(crate) fn machine_staged_directed_interaction_ids(
    driver: &DriverEntry,
) -> Result<Vec<meerkat_core::interaction::InteractionId>, RuntimeDriverError> {
    let staged_input_ids = machine_staged_contributors(driver);
    let mut directed = Vec::new();
    for input_id in staged_input_ids {
        let stored = driver
            .as_driver()
            .stored_input_state(&input_id)
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "staged contributor {input_id} disappeared during directed-interaction observation"
                ))
            })?;
        let input = stored.state.persisted_input.as_ref().ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "staged contributor {input_id} lost its admitted input payload"
            ))
        })?;
        let Some(interaction_id) = crate::input::validated_directed_interaction_id(input)
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?
        else {
            continue;
        };
        if input_id.0 != interaction_id.0 {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "staged directed input/interaction identity mismatch".to_string(),
            });
        }
        directed.push(interaction_id);
    }
    directed.sort_by_key(|interaction_id| interaction_id.0);
    if directed.len() > crate::input_state::TERMINAL_COMPLETION_BATCH_MAX_INPUTS {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: "staged directed interaction batch exceeds the 256-input pending bound"
                .to_string(),
        });
    }
    if directed
        .iter()
        .collect::<std::collections::HashSet<_>>()
        .len()
        != directed.len()
    {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: "staged directed interaction batch contains duplicate interactions".to_string(),
        });
    }
    Ok(directed)
}

pub(crate) fn machine_validate_run_failed(
    driver: &DriverEntry,
    run_id: &RunId,
    contributing_work_ids: &[InputId],
) -> Result<(), RuntimeDriverError> {
    if contributing_work_ids.is_empty() {
        return Err(RuntimeDriverError::Internal(
            "run failed requires at least one contributor".to_string(),
        ));
    }

    for work_id in contributing_work_ids {
        let lifecycle = driver.as_driver().input_phase(work_id);
        // A resumed run's contributor can already be applied by one of the
        // run's committed rounds; it still belongs to this run.
        if lifecycle != Some(InputLifecycleState::Staged)
            && !driver.input_bound_to_open_run(work_id, run_id)
        {
            return Err(RuntimeDriverError::Internal(format!(
                "run failed requires staged contributors, but {work_id:?} is {lifecycle:?}"
            )));
        }
    }

    Ok(())
}

/// The contributors an ended run (failed or cancelled) disposes of: its staged
/// contributors and, for a resumed run, each input one of `run_id`'s committed
/// rounds already applied that is still bound to the run.
///
/// Only a resumed run holds applied contributors. None of them may stay bound
/// to the run once it ends: left applied, a later registration would find the
/// run open and resumable again. The run's realization disposes of them with
/// the staged ones: a replayed failure returns them to their lanes
/// (`ReplayAppliedRunContributor`), a machine-terminal failure consumes them,
/// a run that never began executing consumes them too (they did execute, so
/// they are never reported as never executed), and a cancellation abandons
/// them as cancelled.
///
/// A resumed run's set lists its bound inputs in admission order, the order
/// the generated resume plan dispatched them in and so the order of a receipt
/// the run carries, then any staged input not bound to it. An ordinary run's
/// set is its staged contributors, unchanged.
fn machine_ended_run_contributors(
    driver: &DriverEntry,
    run_id: &RunId,
    staged_input_ids: &[InputId],
) -> Vec<InputId> {
    let bound = driver.resumed_run_bound_input_ids(run_id);
    let holds_applied = bound.iter().any(|input_id| {
        driver.as_driver().input_phase(input_id) != Some(InputLifecycleState::Staged)
    });
    if !holds_applied {
        return staged_input_ids.to_vec();
    }
    let mut contributors = bound;
    for input_id in staged_input_ids {
        if !contributors.contains(input_id) {
            contributors.push(input_id.clone());
        }
    }
    contributors
}

pub(crate) fn machine_validate_run_cancelled(
    driver: &DriverEntry,
    run_id: &RunId,
    contributing_work_ids: &[InputId],
) -> Result<(), RuntimeDriverError> {
    if contributing_work_ids.is_empty() {
        return Err(RuntimeDriverError::Internal(
            "run cancelled requires at least one contributor".to_string(),
        ));
    }

    for work_id in contributing_work_ids {
        let lifecycle = driver.as_driver().input_phase(work_id);
        // A resumed run's contributor can already be applied by one of the
        // run's committed rounds; it still belongs to this run.
        if lifecycle != Some(InputLifecycleState::Staged)
            && !driver.input_bound_to_open_run(work_id, run_id)
        {
            return Err(RuntimeDriverError::Internal(format!(
                "run cancelled requires staged contributors, but {work_id:?} is {lifecycle:?}"
            )));
        }
    }

    Ok(())
}

pub(crate) async fn machine_normalize_recovered_input_state(
    store: &dyn crate::store::RuntimeStore,
    runtime_id: &LogicalRuntimeId,
    mut bundle: StoredInputState,
    resumable_run: Option<&crate::recovery::ResumableRunObservation>,
) -> Result<
    (
        StoredInputState,
        Option<crate::meerkat_machine::dsl::RecoveredInputNormalizationReasonKind>,
    ),
    RuntimeDriverError,
> {
    let applied_boundary_committed = if matches!(
        bundle.seed.phase,
        InputLifecycleState::Applied | InputLifecycleState::AppliedPendingConsumption
    ) {
        Some(
            match (
                bundle.seed.last_run_id.clone(),
                bundle.seed.last_boundary_sequence,
            ) {
                (Some(run_id), Some(sequence)) => {
                    load_boundary_receipt_for_runtime(store, runtime_id, &run_id, sequence)
                        .await
                        .map_err(|e| RuntimeDriverError::Internal(e.to_string()))?
                        .is_some()
                }
                _ => false,
            },
        )
    } else {
        None
    };

    let bound_run_resumable = bound_to_resumable_run(&bundle, resumable_run);
    let delta = machine_apply_recovered_input_normalization(
        &mut bundle,
        applied_boundary_committed,
        bound_run_resumable,
    )?;

    Ok((bundle, delta.admission_sequence_recovery))
}

pub(super) async fn load_boundary_receipt_for_runtime(
    store: &dyn crate::store::RuntimeStore,
    runtime_id: &LogicalRuntimeId,
    run_id: &RunId,
    sequence: u64,
) -> Result<Option<RunBoundaryReceipt>, crate::store::RuntimeStoreError> {
    let receipt = store
        .load_boundary_receipt(runtime_id, run_id, sequence)
        .await?;
    // A foreign payload is neither an observed commit nor proof of absence.
    // Check the physical key before normalization can consume or requeue.
    if receipt
        .as_ref()
        .is_some_and(|row| &row.run_id != run_id || row.sequence != sequence)
    {
        return Err(crate::store::RuntimeStoreError::Corrupt(format!(
            "boundary receipt disagrees with its key for {runtime_id}, run {run_id}, sequence {sequence}"
        )));
    }
    Ok(receipt)
}

#[cfg(test)]
async fn load_input_states_for_runtime(
    store: &dyn crate::store::RuntimeStore,
    runtime_id: &LogicalRuntimeId,
) -> Result<Vec<StoredInputState>, crate::store::RuntimeStoreError> {
    crate::store::load_input_states_for_recovery(store, runtime_id).await
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct MachineRecoveryDelta {
    pub recovered: usize,
    pub abandoned: usize,
    pub requeued: usize,
    pub admission_sequence_recovery:
        Option<crate::meerkat_machine::dsl::RecoveredInputNormalizationReasonKind>,
}

/// Mechanical, total, identity-preserving projection of the durable runtime
/// `InputLifecycleState` seed phase onto the generated DSL's
/// `RecoveredInputObservedPhase` input type. This is a boundary type-translation
/// only — NOT an authority step: every runtime variant maps 1:1 onto its
/// same-named DSL variant and no phase is collapsed, inferred, or normalized
/// here. All recovery normalization authority lives in the generated
/// `NormalizeRecoveredInputLifecycle` transition, which receives this raw
/// observed phase and decides the normalized lifecycle. The `match` is
/// exhaustive over `InputLifecycleState`, so a new runtime phase fails closed at
/// compile time rather than silently defaulting. Mirrors the reverse
/// DSL→runtime translation in `lifecycle_from_normalized_phase`.
fn recovered_observed_phase(
    phase: InputLifecycleState,
) -> crate::meerkat_machine::dsl::RecoveredInputObservedPhase {
    match phase {
        InputLifecycleState::Accepted => {
            crate::meerkat_machine::dsl::RecoveredInputObservedPhase::Accepted
        }
        InputLifecycleState::Queued => {
            crate::meerkat_machine::dsl::RecoveredInputObservedPhase::Queued
        }
        InputLifecycleState::Staged => {
            crate::meerkat_machine::dsl::RecoveredInputObservedPhase::Staged
        }
        InputLifecycleState::Applied => {
            crate::meerkat_machine::dsl::RecoveredInputObservedPhase::Applied
        }
        InputLifecycleState::AppliedPendingConsumption => {
            crate::meerkat_machine::dsl::RecoveredInputObservedPhase::AppliedPendingConsumption
        }
        InputLifecycleState::Consumed => {
            crate::meerkat_machine::dsl::RecoveredInputObservedPhase::Consumed
        }
        InputLifecycleState::Superseded => {
            crate::meerkat_machine::dsl::RecoveredInputObservedPhase::Superseded
        }
        InputLifecycleState::Coalesced => {
            crate::meerkat_machine::dsl::RecoveredInputObservedPhase::Coalesced
        }
        InputLifecycleState::Abandoned => {
            crate::meerkat_machine::dsl::RecoveredInputObservedPhase::Abandoned
        }
    }
}

fn lifecycle_from_normalized_phase(
    phase: crate::meerkat_machine::dsl::InputPhase,
) -> InputLifecycleState {
    match phase {
        crate::meerkat_machine::dsl::InputPhase::Queued => InputLifecycleState::Queued,
        crate::meerkat_machine::dsl::InputPhase::Staged => InputLifecycleState::Staged,
        crate::meerkat_machine::dsl::InputPhase::Applied => InputLifecycleState::Applied,
        crate::meerkat_machine::dsl::InputPhase::AppliedPendingConsumption => {
            InputLifecycleState::AppliedPendingConsumption
        }
        crate::meerkat_machine::dsl::InputPhase::Consumed => InputLifecycleState::Consumed,
        crate::meerkat_machine::dsl::InputPhase::Superseded => InputLifecycleState::Superseded,
        crate::meerkat_machine::dsl::InputPhase::Coalesced => InputLifecycleState::Coalesced,
        crate::meerkat_machine::dsl::InputPhase::Abandoned => InputLifecycleState::Abandoned,
    }
}

fn terminal_from_normalized_kind(
    kind: Option<crate::meerkat_machine::dsl::InputTerminalKind>,
) -> Result<Option<InputTerminalOutcome>, RuntimeDriverError> {
    match kind {
        None => Ok(None),
        Some(crate::meerkat_machine::dsl::InputTerminalKind::Consumed) => {
            Ok(Some(InputTerminalOutcome::Consumed))
        }
        Some(other) => Err(RuntimeDriverError::Internal(format!(
            "NormalizeRecoveredInputLifecycle emitted terminal kind {other:?} without required payload"
        ))),
    }
}

fn recovery_normalization_reason(
    reason: crate::meerkat_machine::dsl::RecoveredInputNormalizationReasonKind,
) -> &'static str {
    match reason {
        crate::meerkat_machine::dsl::RecoveredInputNormalizationReasonKind::QueueAccepted => {
            "recovery: QueueAccepted"
        }
        crate::meerkat_machine::dsl::RecoveredInputNormalizationReasonKind::RollbackStaged => {
            "recovery: RollbackStaged"
        }
        crate::meerkat_machine::dsl::RecoveredInputNormalizationReasonKind::BoundaryReceiptCommitted => {
            "recovery: boundary receipt already committed"
        }
        crate::meerkat_machine::dsl::RecoveredInputNormalizationReasonKind::MissingBoundaryReceipt => {
            "recovery: missing boundary receipt"
        }
        crate::meerkat_machine::dsl::RecoveredInputNormalizationReasonKind::ResumableRun => {
            "recovery: kept bound to the resumable run"
        }
    }
}

/// Whether `bundle` is an input the stored run cursor keeps bound to the run
/// this registration resumes: listed in the cursor's bound inputs, last
/// staged for that run, and Staged, Applied or AppliedPendingConsumption. The
/// recovery classifier holds the same predicate for the whole bound set.
fn bound_to_resumable_run(
    bundle: &StoredInputState,
    resumable_run: Option<&crate::recovery::ResumableRunObservation>,
) -> bool {
    let Some(resumable_run) = resumable_run else {
        return false;
    };
    matches!(
        bundle.seed.phase,
        InputLifecycleState::Staged
            | InputLifecycleState::Applied
            | InputLifecycleState::AppliedPendingConsumption
    ) && bundle.seed.last_run_id.as_ref() == Some(&resumable_run.run_id)
        && resumable_run
            .bound_input_ids
            .contains(&bundle.state.input_id)
}

pub(crate) fn machine_apply_recovered_input_normalization(
    bundle: &mut StoredInputState,
    applied_boundary_committed: Option<bool>,
    bound_run_resumable: bool,
) -> Result<MachineRecoveryDelta, RuntimeDriverError> {
    let mut delta = MachineRecoveryDelta::default();
    let StoredInputState { state, seed } = bundle;

    if crate::meerkat_machine::input_seed_behavioral_terminality_via_authority(
        &state.input_id,
        seed,
    )
    .map_err(RuntimeDriverError::Internal)?
    {
        return Ok(delta);
    }

    let input_id = state.input_id.to_string();
    let mut authority = crate::meerkat_machine::dsl::MeerkatMachineAuthority::new();
    let transition = crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
        &mut authority,
        crate::meerkat_machine::dsl::MeerkatMachineInput::NormalizeRecoveredInputLifecycle {
            input_id: input_id.clone(),
            phase: recovered_observed_phase(seed.phase),
            applied_boundary_committed,
            bound_run_resumable,
        },
    )
    .map_err(|err| {
        RuntimeDriverError::Internal(format!(
            "NormalizeRecoveredInputLifecycle rejected recovered input '{input_id}': {err:?}"
        ))
    })?;

    let Some((
        effect_input_id,
        normalized_phase,
        terminal_kind,
        recovered,
        abandoned,
        requeued,
        history_reason,
    )) =
        transition.into_effects().into_iter().find_map(|effect| {
            match effect {
        crate::meerkat_machine::dsl::MeerkatMachineEffect::RecoveredInputLifecycleNormalized {
            input_id,
            phase,
            terminal_kind,
            recovered,
            abandoned,
            requeued,
            history_reason,
        } => Some((
            input_id,
            phase,
            terminal_kind,
            recovered,
            abandoned,
            requeued,
            history_reason,
        )),
        _ => None,
    }
        })
    else {
        return Err(RuntimeDriverError::Internal(format!(
            "NormalizeRecoveredInputLifecycle emitted no normalized lifecycle effect for '{input_id}'"
        )));
    };

    if effect_input_id != input_id {
        return Err(RuntimeDriverError::Internal(format!(
            "NormalizeRecoveredInputLifecycle returned input id '{effect_input_id}' for '{input_id}'"
        )));
    }

    let next_phase = lifecycle_from_normalized_phase(normalized_phase);
    let next_terminal = terminal_from_normalized_kind(terminal_kind)?;
    crate::meerkat_machine::input_phase_behavioral_terminality_via_authority(
        &state.input_id,
        next_phase,
        next_terminal.clone(),
    )
    .map_err(RuntimeDriverError::Internal)?;

    let from = seed.phase;
    if history_reason.is_none()
        && (next_phase != seed.phase || next_terminal != seed.terminal_outcome)
    {
        return Err(RuntimeDriverError::Internal(format!(
            "NormalizeRecoveredInputLifecycle changed '{input_id}' without a history reason"
        )));
    }

    if next_phase == InputLifecycleState::Queued && seed.admission_sequence.is_none() {
        delta.admission_sequence_recovery = history_reason;
    }

    if let Some(reason) = history_reason {
        let now = Utc::now();
        state.history.push(InputStateHistoryEntry {
            timestamp: now,
            from,
            to: next_phase,
            reason: Some(recovery_normalization_reason(reason).into()),
        });
        state.updated_at = now;
    }

    seed.phase = next_phase;
    if next_terminal.is_some() {
        seed.recovery_lane = None;
    }
    seed.terminal_outcome = next_terminal;

    if recovered {
        delta.recovered += 1;
    }
    if abandoned {
        delta.abandoned += 1;
    }
    if requeued {
        delta.requeued += 1;
    }

    Ok(delta)
}

/// Generated disposition authority for one recovered pending terminal-completion
/// batch. Recovery may not retain, drop, or refuse a batch on its own reading of
/// the durable evidence; it presents the facts and consumes the verdict.
pub(crate) fn machine_classify_recovered_terminal_completion_batch(
    batch_audit_key: &str,
    correlatable: bool,
    owner_candidate_present: bool,
    directed_publication_pending: bool,
) -> Result<crate::meerkat_machine::dsl::RecoveredTerminalCompletionDisposition, RuntimeDriverError>
{
    let mut authority = crate::meerkat_machine::dsl::MeerkatMachineAuthority::new();
    let transition = crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
        &mut authority,
        crate::meerkat_machine::dsl::MeerkatMachineInput::ClassifyRecoveredTerminalCompletionBatch {
            batch_key: batch_audit_key.to_string(),
            correlatable,
            owner_candidate_present,
            directed_publication_pending,
        },
    )
    .map_err(|err| {
        RuntimeDriverError::Internal(format!(
            "ClassifyRecoveredTerminalCompletionBatch rejected batch '{batch_audit_key}': {err:?}"
        ))
    })?;

    let Some((effect_batch_key, disposition)) =
        transition.into_effects().into_iter().find_map(|effect| match effect {
            crate::meerkat_machine::dsl::MeerkatMachineEffect::RecoveredTerminalCompletionBatchClassified {
                batch_key,
                disposition,
            } => Some((batch_key, disposition)),
            _ => None,
        })
    else {
        return Err(RuntimeDriverError::Internal(format!(
            "ClassifyRecoveredTerminalCompletionBatch emitted no disposition for '{batch_audit_key}'"
        )));
    };

    if effect_batch_key != batch_audit_key {
        return Err(RuntimeDriverError::Internal(format!(
            "ClassifyRecoveredTerminalCompletionBatch returned batch '{effect_batch_key}' for \
             '{batch_audit_key}'"
        )));
    }

    Ok(disposition)
}

/// Machine-owned terminal for a recovered batch that will not be carried
/// forward. Both non-`Recover` dispositions pass through here, so the reason a
/// batch was dropped or refused is generated authority rather than shell prose
/// (Rule 8: a discard with no named outcome is a warning, not a terminal).
pub(crate) fn machine_declare_recovered_terminal_completion_unrecoverable(
    batch_audit_key: &str,
    reason: crate::meerkat_machine::dsl::RecoveredTerminalCompletionUnrecoverableReasonKind,
) -> Result<
    crate::meerkat_machine::dsl::RecoveredTerminalCompletionUnrecoverableReasonKind,
    RuntimeDriverError,
> {
    let mut authority = crate::meerkat_machine::dsl::MeerkatMachineAuthority::new();
    let transition = crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
        &mut authority,
        crate::meerkat_machine::dsl::MeerkatMachineInput::DeclareRecoveredTerminalCompletionUnrecoverable {
            batch_key: batch_audit_key.to_string(),
            reason,
        },
    )
    .map_err(|err| {
        RuntimeDriverError::Internal(format!(
            "DeclareRecoveredTerminalCompletionUnrecoverable rejected batch \
             '{batch_audit_key}': {err:?}"
        ))
    })?;

    let Some((effect_batch_key, declared)) =
        transition.into_effects().into_iter().find_map(|effect| match effect {
            crate::meerkat_machine::dsl::MeerkatMachineEffect::RecoveredTerminalCompletionDeclaredUnrecoverable {
                batch_key,
                reason,
            } => Some((batch_key, reason)),
            _ => None,
        })
    else {
        return Err(RuntimeDriverError::Internal(format!(
            "DeclareRecoveredTerminalCompletionUnrecoverable emitted no terminal for \
             '{batch_audit_key}'"
        )));
    };

    if effect_batch_key != batch_audit_key {
        return Err(RuntimeDriverError::Internal(format!(
            "DeclareRecoveredTerminalCompletionUnrecoverable returned batch \
             '{effect_batch_key}' for '{batch_audit_key}'"
        )));
    }

    Ok(declared)
}

/// Ask the generated authority whether cold recovery keeps a stored input
/// row.
///
/// `pending_terminal_carrier` is the recovery's own observation of where the
/// row came from: true only for a terminal row the store names as still
/// carrying an unfinished completion or publication of a committed run (an
/// owner of the pending terminal index, or a recipient of such an owner's
/// batch). The machine keeps such a row whatever its durability; durability
/// decides only whether unfinished work survives.
pub(crate) fn machine_classify_recovered_input_durability(
    state: &InputState,
    pending_terminal_carrier: bool,
) -> Result<crate::meerkat_machine::dsl::RecoveredInputRecoveryDisposition, RuntimeDriverError> {
    let input_id = state.input_id.to_string();
    let mut authority = crate::meerkat_machine::dsl::MeerkatMachineAuthority::new();
    let transition = crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
        &mut authority,
        crate::meerkat_machine::dsl::MeerkatMachineInput::ClassifyRecoveredInputDurability {
            input_id: input_id.clone(),
            durability: crate::meerkat_machine::dsl::InputDurabilityKind::from(state.durability),
            pending_terminal_carrier,
        },
    )
    .map_err(|err| {
        RuntimeDriverError::Internal(format!(
            "ClassifyRecoveredInputDurability rejected recovered input '{input_id}': {err:?}"
        ))
    })?;

    let Some((effect_input_id, disposition)) =
        transition.into_effects().into_iter().find_map(|effect| {
            match effect {
            crate::meerkat_machine::dsl::MeerkatMachineEffect::RecoveredInputDurabilityClassified {
                input_id,
                disposition,
            } => Some((input_id, disposition)),
            _ => None,
        }
        })
    else {
        return Err(RuntimeDriverError::Internal(format!(
            "ClassifyRecoveredInputDurability emitted no retention effect for '{input_id}'"
        )));
    };

    if effect_input_id != input_id {
        return Err(RuntimeDriverError::Internal(format!(
            "ClassifyRecoveredInputDurability returned input id '{effect_input_id}' for '{input_id}'"
        )));
    }

    Ok(disposition)
}

pub(crate) struct RecoveredIngressEntry {
    pub runtime_semantics: crate::ingress_types::RuntimeInputSemantics,
}

pub(crate) fn machine_build_recovered_ingress_entry(
    state: &InputState,
    seed: &InputStateSeed,
) -> Option<RecoveredIngressEntry> {
    state.persisted_input.as_ref()?;
    let runtime_semantics = state.runtime_semantics?;
    seed.recovery_lane?;

    Some(RecoveredIngressEntry { runtime_semantics })
}

fn missing_recovered_ingress_entry_reason(state: &InputState, seed: &InputStateSeed) -> String {
    if state.persisted_input.is_none() {
        return format!(
            "store corruption: recovered input '{}' has no persisted input; cannot derive admitted-input content shape",
            state.input_id
        );
    }
    if state.runtime_semantics.is_none() {
        return format!(
            "store corruption: recovered input '{}' missing runtime execution semantics stamp; cannot recover without runtime-stamped execution kind",
            state.input_id
        );
    }
    if seed.recovery_lane.is_none() {
        return format!(
            "store corruption: recovered input '{}' missing generated recovery lane witness; cannot recover without machine-owned lane metadata",
            state.input_id
        );
    }
    format!(
        "store corruption: recovered input '{}' is missing required admitted-input metadata",
        state.input_id
    )
}

pub(crate) fn machine_recover_ephemeral_driver(
    driver: &mut crate::driver::ephemeral::EphemeralRuntimeDriver,
) -> Result<RecoveryReport, RuntimeDriverError> {
    machine_recover_ephemeral_driver_keeping(driver, None)
}

/// [`machine_recover_ephemeral_driver`], keeping the inputs of the run this
/// registration resumes bound to it.
fn machine_recover_ephemeral_driver_keeping(
    driver: &mut crate::driver::ephemeral::EphemeralRuntimeDriver,
    resumable_run: Option<&crate::recovery::ResumableRunObservation>,
) -> Result<RecoveryReport, RuntimeDriverError> {
    let mut recovered = 0;
    let mut abandoned = 0;
    let mut requeued = 0;

    // Normalize every active input. Build a bundle from the live driver
    // (ledger + DSL) so the normalization can read/rewrite the seed, then
    // push the normalized bundle back through `admit_recovered_to_ingress`
    // so recovery facts re-enter via typed DSL input.
    let active_ids: Vec<InputId> = driver.active_input_ids();

    let mut normalized: Vec<(InputId, StoredInputState, MachineRecoveryDelta)> =
        Vec::with_capacity(active_ids.len());
    for input_id in &active_ids {
        let Some(mut bundle) = driver.stored_input_state(input_id) else {
            continue;
        };
        let bound_run_resumable = bound_to_resumable_run(&bundle, resumable_run);
        let delta =
            machine_apply_recovered_input_normalization(&mut bundle, None, bound_run_resumable)?;
        recovered += delta.recovered;
        abandoned += delta.abandoned;
        requeued += delta.requeued;
        normalized.push((input_id.clone(), bundle, delta));
    }

    // Replay recovered lifecycle facts through the driver's DSL authority.
    // No rebuilt authority — the DSL is the only owner of recovered phase,
    // run/boundary associations, typed terminal metadata, attempt count, and
    // lane membership.
    let mut recovered_entries: Vec<(
        InputId,
        RecoveredIngressEntry,
        InputState,
        InputStateSeed,
        Option<crate::meerkat_machine::dsl::RecoveredInputNormalizationReasonKind>,
    )> = Vec::with_capacity(normalized.len());
    for (input_id, bundle, delta) in normalized {
        let Some(entry) = machine_build_recovered_ingress_entry(&bundle.state, &bundle.seed) else {
            return Err(RuntimeDriverError::Internal(
                missing_recovered_ingress_entry_reason(&bundle.state, &bundle.seed),
            ));
        };
        recovered_entries.push((
            input_id,
            entry,
            bundle.state,
            bundle.seed,
            delta.admission_sequence_recovery,
        ));
    }

    for (input_id, entry, state, seed, admission_sequence_recovery) in recovered_entries {
        driver.admit_recovered_to_ingress(
            input_id.clone(),
            entry.runtime_semantics,
            &state,
            &seed,
            None,
            None,
            admission_sequence_recovery,
        )?;
        // Persist the normalized shell back into the ledger only after
        // generated recovered-admission authority accepts the witness.
        if let Some(ledger_slot) = driver.ledger_mut().get_mut(&input_id) {
            *ledger_slot = state.clone();
        }
    }

    driver.validate_queue_payloads("after ephemeral recovery")?;

    Ok(RecoveryReport {
        inputs_recovered: recovered,
        inputs_abandoned: abandoned,
        inputs_requeued: requeued,
        details: Vec::new(),
    })
}

pub(crate) struct ReconciledRuntimeAuthority {
    pub(crate) authority: crate::meerkat_machine::dsl::MeerkatMachineAuthority,
    pub(crate) unregister_progress: Option<crate::store::MachineUnregisterProgressSnapshot>,
}

fn runtime_authority_reconcile_decision(
    observation_kind: crate::meerkat_machine::dsl::RuntimeAuthorityObservationKind,
    observation: Option<&crate::store::DecodedMachineLifecycleObservation>,
) -> Result<crate::meerkat_machine::dsl::RuntimeAuthorityReconcileDecision, RuntimeDriverError> {
    let state = observation
        .and_then(crate::store::DecodedMachineLifecycleObservation::runtime_state)
        .map(crate::meerkat_machine::dsl_authority::observed_runtime_lifecycle_state);
    let binding = observation.map(crate::store::DecodedMachineLifecycleObservation::binding);
    let run = observation.map(crate::store::DecodedMachineLifecycleObservation::run);
    let pre_run_phase = run
        .and_then(crate::store::MachineLifecycleRunFacts::pre_run_phase)
        .map(|phase| match phase {
            crate::store::MachineLifecyclePreRunPhase::Idle => {
                crate::meerkat_machine::dsl::PreRunPhase::Idle
            }
            crate::store::MachineLifecyclePreRunPhase::Attached => {
                crate::meerkat_machine::dsl::PreRunPhase::Attached
            }
            crate::store::MachineLifecyclePreRunPhase::Retired => {
                crate::meerkat_machine::dsl::PreRunPhase::Retired
            }
        });
    let mut authority = crate::meerkat_machine::dsl::MeerkatMachineAuthority::new();
    let transition = crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
        &mut authority,
        crate::meerkat_machine::dsl::MeerkatMachineInput::ClassifyRuntimeAuthorityReconciliation {
            observation_kind,
            state,
            agent_runtime_id: binding
                .and_then(crate::store::MachineLifecycleBindingFacts::agent_runtime_id)
                .map(crate::meerkat_machine::dsl::AgentRuntimeId::from),
            fence_token: binding
                .and_then(crate::store::MachineLifecycleBindingFacts::fence_token)
                .map(crate::meerkat_machine::dsl::FenceToken::from),
            runtime_generation: binding
                .and_then(crate::store::MachineLifecycleBindingFacts::runtime_generation)
                .map(crate::meerkat_machine::dsl::Generation::from),
            runtime_epoch_id: binding
                .and_then(crate::store::MachineLifecycleBindingFacts::runtime_epoch_id)
                .map(crate::meerkat_machine::dsl::RuntimeEpochId::from),
            current_run_id: run
                .and_then(crate::store::MachineLifecycleRunFacts::current_run_id)
                .map(crate::meerkat_machine::dsl::RunId::from_domain),
            pre_run_phase,
            malformed_reclaim_safe: false,
        },
    )
    .map_err(|error| {
        RuntimeDriverError::Internal(format!(
            "generated runtime-authority classifier rejected a typed observation: {error}"
        ))
    })?;
    transition
        .into_effects()
        .into_iter()
        .find_map(|effect| match effect {
            crate::meerkat_machine::dsl::MeerkatMachineEffect::RuntimeAuthorityReconciliationClassified { decision } => Some(decision),
            _ => None,
        })
        .ok_or_else(|| RuntimeDriverError::Internal(
            "generated runtime-authority classifier emitted no decision".to_string(),
        ))
}

pub(crate) fn runtime_authority_reconcile_decision_for_observation(
    observed: &crate::store::MachineLifecycleObservation,
) -> Result<crate::meerkat_machine::dsl::RuntimeAuthorityReconcileDecision, RuntimeDriverError> {
    let (kind, decoded) = match observed {
        crate::store::MachineLifecycleObservation::Missing => (
            crate::meerkat_machine::dsl::RuntimeAuthorityObservationKind::Missing,
            None,
        ),
        crate::store::MachineLifecycleObservation::Decoded { record, .. } => (
            crate::meerkat_machine::dsl::RuntimeAuthorityObservationKind::Decoded,
            Some(record),
        ),
        crate::store::MachineLifecycleObservation::Unsupported { .. } => (
            crate::meerkat_machine::dsl::RuntimeAuthorityObservationKind::Unsupported,
            None,
        ),
        crate::store::MachineLifecycleObservation::Malformed { .. } => (
            crate::meerkat_machine::dsl::RuntimeAuthorityObservationKind::Malformed,
            None,
        ),
    };
    runtime_authority_reconcile_decision(kind, decoded)
}

/// Re-register a converged durable row as a fresh in-process authority.
///
/// The recovered row's own epoch (if any) belonged to the dead process; this
/// registration installs the epoch of the entry being built, which is why the
/// caller must supply it.
pub(crate) fn registered_runtime_authority_from_converged_record(
    session_id: &SessionId,
    runtime_epoch_id: &meerkat_core::RuntimeEpochId,
    record: &crate::store::DecodedMachineLifecycleObservation,
) -> Result<ReconciledRuntimeAuthority, RuntimeDriverError> {
    registered_runtime_authority_from_converged_record_id(
        &crate::meerkat_machine::dsl::SessionId::from_domain(session_id),
        &crate::meerkat_machine::dsl::RuntimeEpochId::from_domain(runtime_epoch_id),
        record,
    )
}

fn registered_runtime_authority_from_converged_record_id(
    session_id: &crate::meerkat_machine::dsl::SessionId,
    runtime_epoch_id: &crate::meerkat_machine::dsl::RuntimeEpochId,
    record: &crate::store::DecodedMachineLifecycleObservation,
) -> Result<ReconciledRuntimeAuthority, RuntimeDriverError> {
    let mut authority = crate::meerkat_machine::dsl_authority::new_registered_authority_id(
        session_id.clone(),
        runtime_epoch_id.clone(),
    )
    .map_err(|error| {
        RuntimeDriverError::Internal(crate::meerkat_machine::dsl_authority::map_error(
            error,
            "fresh cold runtime registration",
        ))
    })?;
    crate::meerkat_machine::dsl_authority::recover_supervisor_authority_snapshot(
        &mut authority,
        // The authority is still being recovered: no entry holds it and no
        // reader can sample it, so its doors count on a counter of their
        // own. The entry's counter is created where the entry is built.
        &crate::session_quiescence::SessionQuiescenceCounter::new(),
        record.supervisor_authority().clone(),
    )
    .map_err(|error| RuntimeDriverError::RecoveryCorruption {
        reason: crate::meerkat_machine::dsl_authority::map_error(
            error,
            "independent supervisor custody recovery",
        ),
    })?;
    let mut recovered_state = authority.state().clone();
    record
        .live_bridge_recovery()
        .restore_into(&mut recovered_state)
        .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?;
    #[cfg(any(test, feature = "test-support"))]
    super::recovery_candidate_test_support::transform_candidate(session_id, &mut recovered_state);
    authority =
        crate::meerkat_machine::dsl::MeerkatMachineAuthority::recover_from_state(recovered_state)
            .map_err(|error| RuntimeDriverError::RecoveryCorruption {
            reason: format!(
                "generated live bridge recovery image violates machine invariants: {error}"
            ),
        })?;
    Ok(ReconciledRuntimeAuthority {
        authority,
        unregister_progress: record.unregister_progress().cloned(),
    })
}

/// [`reconcile_runtime_authority_for_cold_recovery_with_placement_witness`]
/// with no placement witness, the form the tests drive.
#[cfg(test)]
pub(crate) async fn reconcile_runtime_authority_for_cold_recovery(
    store: &dyn crate::store::RuntimeStore,
    runtime_id: &LogicalRuntimeId,
    session_id: &SessionId,
    runtime_epoch_id: &meerkat_core::RuntimeEpochId,
) -> Result<ReconciledRuntimeAuthority, RuntimeDriverError> {
    reconcile_runtime_authority_for_cold_recovery_with_placement_witness(
        store,
        runtime_id,
        session_id,
        runtime_epoch_id,
        None,
    )
    .await
}

/// Level-triggered cold convergence for the one runtime-lifecycle row.
///
/// The observed phase is never adopted. Every non-fixed decoded shape is
/// replaced with a clean unbound Idle projection using the exact raw row
/// version, conflicts restart from observation, and only then is a fresh
/// Initialize/RegisterSession authority constructed. Supervisor and unregister
/// custody are recovered independently from the converged row.
///
/// With `placement_witness` (a predecessor settlement whose directed work
/// still needs a terminal outbox), the converged row also carries the
/// session's last runtime placement as a placement witness (record version
/// 7), so a crash before the settlement's sweep commit keeps the only
/// durable copy of it. The classifier never reads the witness, so a row that
/// carries it is converged as it is and written once; every later writer
/// that builds its row from its own authority drops it.
pub(crate) async fn reconcile_runtime_authority_for_cold_recovery_with_placement_witness(
    store: &dyn crate::store::RuntimeStore,
    runtime_id: &LogicalRuntimeId,
    session_id: &SessionId,
    runtime_epoch_id: &meerkat_core::RuntimeEpochId,
    placement_witness: Option<&crate::input_state::InteractionTerminalPlacement>,
) -> Result<ReconciledRuntimeAuthority, RuntimeDriverError> {
    reconcile_runtime_authority_for_cold_recovery_id(
        store,
        runtime_id,
        &crate::meerkat_machine::dsl::SessionId::from_domain(session_id),
        &crate::meerkat_machine::dsl::RuntimeEpochId::from_domain(runtime_epoch_id),
        placement_witness
            .map(crate::input_state::InteractionTerminalPlacement::lifecycle_binding)
            .as_ref(),
    )
    .await
}

async fn reconcile_runtime_authority_for_cold_recovery_id(
    store: &dyn crate::store::RuntimeStore,
    runtime_id: &LogicalRuntimeId,
    session_id: &crate::meerkat_machine::dsl::SessionId,
    runtime_epoch_id: &crate::meerkat_machine::dsl::RuntimeEpochId,
    placement_witness: Option<&crate::store::MachineLifecycleBindingFacts>,
) -> Result<ReconciledRuntimeAuthority, RuntimeDriverError> {
    loop {
        let observed = match store.observe_machine_lifecycle(runtime_id).await {
            Ok(observed) => observed,
            Err(crate::store::RuntimeStoreError::Unsupported(reason)) => {
                let decision = runtime_authority_reconcile_decision(
                    crate::meerkat_machine::dsl::RuntimeAuthorityObservationKind::Unsupported,
                    None,
                )?;
                debug_assert_eq!(
                    decision,
                    crate::meerkat_machine::dsl::RuntimeAuthorityReconcileDecision::RepairBlocked
                );
                return Err(RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: format!("runtime lifecycle observation is unsupported: {reason}"),
                });
            }
            Err(error) => {
                let decision = runtime_authority_reconcile_decision(
                    crate::meerkat_machine::dsl::RuntimeAuthorityObservationKind::Unavailable,
                    None,
                )?;
                debug_assert_eq!(
                    decision,
                    crate::meerkat_machine::dsl::RuntimeAuthorityReconcileDecision::Backoff
                );
                return Err(RuntimeDriverError::RecoveryBackoff {
                    reason: error.to_string(),
                });
            }
        };
        match runtime_authority_reconcile_decision_for_observation(&observed)? {
            crate::meerkat_machine::dsl::RuntimeAuthorityReconcileDecision::Converged => {
                let crate::store::MachineLifecycleObservation::Decoded { record, version } =
                    observed
                else {
                    return Err(RuntimeDriverError::Internal(
                        "runtime-authority classifier converged a non-decoded row".to_string(),
                    ));
                };
                if let Some(witness) = placement_witness
                    && record.placement_witness() != Some(witness)
                {
                    // The converged row keeps its shape and gains the
                    // witness, written once, fenced on the row just read.
                    let replacement =
                        converged_lifecycle_commit_with_placement_witness(&record, witness)?;
                    compare_and_swap_reconciled_lifecycle(
                        store,
                        runtime_id,
                        crate::store::MachineLifecycleExpectedVersion::Version(version),
                        replacement,
                    )
                    .await?;
                    continue;
                }
                return registered_runtime_authority_from_converged_record_id(
                    session_id,
                    runtime_epoch_id,
                    &record,
                );
            }
            crate::meerkat_machine::dsl::RuntimeAuthorityReconcileDecision::NormalizeOrReplace => {
                let expected = match observed.version() {
                    Some(version) => {
                        crate::store::MachineLifecycleExpectedVersion::Version(version.clone())
                    }
                    None => crate::store::MachineLifecycleExpectedVersion::Missing,
                };
                let (supervisor_authority, unregister_progress, live_bridge_recovery) =
                    match &observed {
                        crate::store::MachineLifecycleObservation::Decoded { record, .. } => (
                            record.supervisor_authority().clone(),
                            record.unregister_progress().cloned(),
                            record.live_bridge_recovery().clone(),
                        ),
                        crate::store::MachineLifecycleObservation::Missing => (
                            crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                            None,
                            crate::live_execution::LiveBridgeRecoveryImage::default(),
                        ),
                        crate::store::MachineLifecycleObservation::Unsupported { .. }
                        | crate::store::MachineLifecycleObservation::Malformed { .. } => {
                            return Err(RuntimeDriverError::Internal(
                            "runtime-authority classifier selected normalization for unsafe opaque evidence"
                                .to_string(),
                        ));
                        }
                    };
                let replacement =
                    crate::store::MachineLifecycleCommit::new_with_binding_run_unregister_progress_and_live_bridge(
                        RuntimeState::Idle,
                        crate::store::MachineLifecycleBindingFacts::default(),
                        crate::store::MachineLifecycleRunFacts::default(),
                        supervisor_authority,
                        unregister_progress,
                        live_bridge_recovery,
                    )
                    .with_placement_witness(placement_witness.cloned());
                compare_and_swap_reconciled_lifecycle(store, runtime_id, expected, replacement)
                    .await?;
            }
            crate::meerkat_machine::dsl::RuntimeAuthorityReconcileDecision::RepairBlocked
            | crate::meerkat_machine::dsl::RuntimeAuthorityReconcileDecision::Quarantine => {
                return Err(RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: observed.evidence_digest().map(ToOwned::to_owned),
                    reason: "runtime lifecycle evidence cannot be normalized safely".to_string(),
                });
            }
            crate::meerkat_machine::dsl::RuntimeAuthorityReconcileDecision::Backoff => {
                return Err(RuntimeDriverError::RecoveryBackoff {
                    reason: "runtime lifecycle observation is temporarily unavailable".to_string(),
                });
            }
        }
    }
}

/// Apply one reconcile replacement of the lifecycle row, fenced on the row
/// the pass observed. `Ok` means the replacement landed and the caller
/// observes again; a lost race answers a typed requeue rather than spinning
/// inside one recovery invocation.
async fn compare_and_swap_reconciled_lifecycle(
    store: &dyn crate::store::RuntimeStore,
    runtime_id: &LogicalRuntimeId,
    expected: crate::store::MachineLifecycleExpectedVersion,
    replacement: crate::store::MachineLifecycleCommit,
) -> Result<(), RuntimeDriverError> {
    match store
        .compare_and_swap_machine_lifecycle(runtime_id, expected, replacement)
        .await
    {
        Ok(crate::store::MachineLifecycleCasOutcome::Applied { .. }) => Ok(()),
        Ok(crate::store::MachineLifecycleCasOutcome::Conflict { .. }) => {
            // A concurrent writer won the target-local CAS. The caller owns
            // scheduling: return a typed requeue rather than spinning inside
            // one recovery invocation.
            Err(RuntimeDriverError::RecoveryBackoff {
                reason:
                    "runtime lifecycle CAS conflicted; re-observe on the next reconciliation pass"
                        .to_string(),
            })
        }
        Err(crate::store::RuntimeStoreError::MachineLifecycleRepairBlocked {
            evidence_digest,
            detail,
        }) => Err(RuntimeDriverError::RecoveryRepairBlocked {
            evidence_digest,
            reason: detail,
        }),
        Err(error) => Err(RuntimeDriverError::RecoveryBackoff {
            reason: error.to_string(),
        }),
    }
}

/// The converged row `record` exactly as it is, carrying `witness`.
fn converged_lifecycle_commit_with_placement_witness(
    record: &crate::store::DecodedMachineLifecycleObservation,
    witness: &crate::store::MachineLifecycleBindingFacts,
) -> Result<crate::store::MachineLifecycleCommit, RuntimeDriverError> {
    let runtime_state = record.runtime_state().ok_or_else(|| {
        RuntimeDriverError::Internal(
            "runtime-authority classifier converged a row without a lifecycle phase".to_string(),
        )
    })?;
    Ok(
        crate::store::MachineLifecycleCommit::new_with_binding_run_unregister_progress_and_live_bridge(
            runtime_state,
            record.binding().clone(),
            record.run().clone(),
            record.supervisor_authority().clone(),
            record.unregister_progress().cloned(),
            record.live_bridge_recovery().clone(),
        )
        .with_placement_witness(Some(witness.clone())),
    )
}

#[cfg(test)]
pub(crate) async fn machine_recover_persistent_driver(
    store: &dyn crate::store::RuntimeStore,
    runtime_id: &LogicalRuntimeId,
    driver: &mut crate::driver::ephemeral::EphemeralRuntimeDriver,
) -> Result<RecoveryReport, RuntimeDriverError> {
    let session_id = driver.session_authority_id_for_recovery();
    let reconciled = reconcile_runtime_authority_for_cold_recovery_id(
        store,
        runtime_id,
        &session_id,
        &crate::meerkat_machine::dsl::RuntimeEpochId::from_domain(
            &meerkat_core::RuntimeEpochId::new(),
        ),
        None,
    )
    .await?;
    let recovered_unregister_progress = reconciled.unregister_progress;
    driver.replace_runtime_authority(reconciled.authority);

    machine_recover_persistent_inputs(
        store,
        runtime_id,
        driver,
        recovered_unregister_progress.as_ref(),
    )
    .await
}

/// Recover durable input work after the caller has already converged and
/// installed fresh runtime lifecycle authority.
///
/// Cold registration uses this path so the lifecycle row has exactly one
/// observe/classify/CAS owner. Direct `PersistentRuntimeDriver::recover`
/// retains the wrapper above for compatibility with callers that have not
/// established runtime authority yet.
#[cfg(test)]
pub(crate) async fn machine_recover_persistent_inputs(
    store: &dyn crate::store::RuntimeStore,
    runtime_id: &LogicalRuntimeId,
    driver: &mut crate::driver::ephemeral::EphemeralRuntimeDriver,
    recovered_unregister_progress: Option<&crate::store::MachineUnregisterProgressSnapshot>,
) -> Result<RecoveryReport, RuntimeDriverError> {
    let observed_input_states = load_input_states_for_runtime(store, runtime_id)
        .await
        .map_err(|e| RuntimeDriverError::Internal(e.to_string()))?;
    // This wrapper reads every stored row, not the two sets a registration
    // observes. The terminal rows among them that still owe a completion or
    // a publication are the pending terminal carriers.
    let pending_terminal_carriers = observed_input_states
        .iter()
        .filter(|stored| {
            !crate::store::input_state_is_recovery_nonterminal(stored)
                && (stored
                    .state
                    .terminal_completion
                    .as_ref()
                    .is_some_and(|completion| {
                        matches!(
                            completion.phase,
                            crate::input_state::InputTerminalCompletionPhase::Pending
                        )
                    })
                    || stored
                        .state
                        .interaction_terminal_outbox
                        .as_ref()
                        .is_some_and(|outbox| {
                            !matches!(
                                outbox.phase,
                                crate::input_state::InteractionTerminalOutboxPhase::Published { .. }
                            )
                        }))
        })
        .map(|stored| stored.state.input_id.clone())
        .collect::<std::collections::HashSet<_>>();
    machine_recover_persistent_inputs_from_observed(
        store,
        runtime_id,
        driver,
        observed_input_states,
        &pending_terminal_carriers,
        recovered_unregister_progress,
        None,
    )
    .await
}

/// Recover one already-observed input-state image without re-reading it.
///
/// Conditional cold registration retains this exact image as the target-local
/// CAS precondition for the eventual fenced recovery write. A successor that
/// advances any input while recovery is being prepared therefore wins cleanly
/// instead of being overwritten by the stale preparation.
///
/// `pending_terminal_carriers` names the observed rows that came from the
/// store's pending terminal observation (the owners its index names and the
/// recipients of their batches), not from its nonterminal set. The generated
/// durability classification is asked with that fact and keeps such a row
/// whatever its durability, so every owner the store names is in the
/// recovered driver.
pub(crate) async fn machine_recover_persistent_inputs_from_observed(
    store: &dyn crate::store::RuntimeStore,
    runtime_id: &LogicalRuntimeId,
    driver: &mut crate::driver::ephemeral::EphemeralRuntimeDriver,
    observed_input_states: Vec<StoredInputState>,
    pending_terminal_carriers: &std::collections::HashSet<InputId>,
    recovered_unregister_progress: Option<&crate::store::MachineUnregisterProgressSnapshot>,
    resumable_run: Option<&crate::recovery::ResumableRunObservation>,
) -> Result<RecoveryReport, RuntimeDriverError> {
    let mut recovered_payloads = Vec::new();
    // Kept retained-resume rows whose host could not say yet whether it
    // supplies their controller client: held once the recovered image is
    // final.
    let mut controller_holds = Vec::new();

    // Mark the run the stored cursor names on the live authority before any
    // input is normalized, so its inputs stay bound instead of requeueing.
    // A refused mark (no Initializing, Idle or Attached phase, or a current
    // run) leaves the run to ordinary recovery: its inputs normalize as
    // today.
    let resumable_run = match resumable_run {
        Some(observation) => {
            if driver.mark_run_resumable(&observation.run_id) {
                Some(observation)
            } else {
                tracing::warn!(
                    %runtime_id,
                    run_id = %observation.run_id,
                    "the live authority refused to mark the stored cursor's run resumable; its inputs recover as an interrupted run's"
                );
                None
            }
        }
        None => None,
    };

    for bundle in observed_input_states {
        let (mut bundle, admission_sequence_recovery) =
            machine_normalize_recovered_input_state(store, runtime_id, bundle, resumable_run)
                .await?;

        let pending_terminal_carrier = pending_terminal_carriers.contains(&bundle.state.input_id);
        if matches!(
            machine_classify_recovered_input_durability(&bundle.state, pending_terminal_carrier)?,
            crate::meerkat_machine::dsl::RecoveredInputRecoveryDisposition::Discard
        ) {
            // A discarded input that the stored cursor of the marked run
            // names: the run goes on without it, and the live authority
            // records that, because the store holds no row of it afterwards.
            if let Some(observation) = resumable_run
                && observation.bound_input_ids.contains(&bundle.state.input_id)
                && !driver.record_recovery_discarded_cursor_input(
                    &observation.run_id,
                    &bundle.state.input_id,
                )
            {
                tracing::warn!(
                    %runtime_id,
                    run_id = %observation.run_id,
                    input_id = %bundle.state.input_id,
                    "the live authority refused to record a discarded input of the stored cursor; the recovery drive will read the cursor as naming an input that is not bound"
                );
            }
            continue;
        }

        if driver.input_state(&bundle.state.input_id).is_none() {
            if crate::meerkat_machine::input_seed_behavioral_terminality_via_authority(
                &bundle.state.input_id,
                &bundle.seed,
            )
            .map_err(RuntimeDriverError::Internal)?
            {
                driver.recover_terminal_input_lifecycle(
                    &bundle.state.input_id,
                    &bundle.seed,
                    bundle.state.idempotency_key.as_ref(),
                )?;
                bundle.state.authorization_audit = bundle
                    .state
                    .authorization_audit
                    .restore_observations_for_owner()
                    .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                        reason: error.to_string(),
                    })?;
                let inserted = driver.ledger_mut().recover(bundle.state.clone());
                if !inserted {
                    continue;
                }
                continue;
            }

            let Some(entry) = machine_build_recovered_ingress_entry(&bundle.state, &bundle.seed)
            else {
                return Err(RuntimeDriverError::Internal(
                    missing_recovered_ingress_entry_reason(&bundle.state, &bundle.seed),
                ));
            };

            driver.admit_recovered_to_ingress(
                bundle.state.input_id.clone(),
                entry.runtime_semantics,
                &bundle.state,
                &bundle.seed,
                None,
                None,
                admission_sequence_recovery,
            )?;

            // A kept row (a retained-resume row, or governed work admitted
            // under its own association, that a graceful requeue stop kept,
            // or a restart found) lost its controller client in the store:
            // one never survives persistence. Ask the installed host for it
            // once now. A row whose host cannot say yet is held by the
            // machine once recovery is done (it keeps its attempts). A row
            // the host refuses definitely keeps no client: a retained resume
            // is asked again at the runtime loop's first pass and ended as a
            // refused resume, and kept governed work is ended by the
            // attachment before it serves
            // (`EphemeralRuntimeDriver::ask_kept_resume_controllers`,
            // `MeerkatMachine::settle_kept_governed_inputs_without_controller`).
            match driver.reacquire_kept_input_client(&bundle.state) {
                Some(crate::retained_work::RetainedClientReacquisition::Pinned(client)) => {
                    bundle.state.controller_client = Some(client);
                }
                Some(crate::retained_work::RetainedClientReacquisition::NotReady(reason)) => {
                    tracing::info!(
                        %runtime_id,
                        input_id = %bundle.state.input_id,
                        ?reason,
                        "a kept input's host cannot say yet whether it supplies its controller client; the machine holds it"
                    );
                    controller_holds.push(bundle.state.input_id.clone());
                }
                Some(crate::retained_work::RetainedClientReacquisition::Refused) => {
                    tracing::info!(
                        %runtime_id,
                        input_id = %bundle.state.input_id,
                        "a kept input's host supplies no controller client for it; it ends as a refused resume"
                    );
                }
                None => {}
            }

            bundle.state.authorization_audit = bundle
                .state
                .authorization_audit
                .restore_observations_for_owner()
                .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                    reason: error.to_string(),
                })?;
            let inserted = driver.ledger_mut().recover(bundle.state.clone());
            if !inserted {
                continue;
            }

            if let Some(input) = bundle.state.persisted_input.clone() {
                recovered_payloads.push((bundle.state.input_id.clone(), input));
            }
        }
    }

    let report = machine_recover_ephemeral_driver_keeping(driver, resumable_run)?;

    // Generic input recovery may rebuild the ordinary runtime phase from
    // stored ingress. The durable unregister prefix is later lifecycle
    // authority, so replay it after that reconstruction and before the
    // PersistentRuntimeDriver persists the recovered image.
    if let Some(progress) = recovered_unregister_progress {
        let session_id = driver.session_authority_id_for_recovery();
        let authority = driver.shared_dsl_authority();
        let quiescence = driver.quiescence_counter();
        {
            let mut authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            super::session_management::replay_durable_unregister_progress_id(
                &mut authority,
                &quiescence,
                &session_id,
                Some(progress),
            )?;
        }
        driver.sync_control_projection_from_dsl_authority();
    }

    for (input_id, _input) in recovered_payloads {
        let should_requeue =
            driver.input_phase(&input_id) == Some(crate::input_state::InputLifecycleState::Queued);
        if should_requeue && !driver.has_queued_input(&input_id) {
            return Err(RuntimeDriverError::Internal(format!(
                "persistent recover left queued input '{input_id}' out of the machine-owned runtime lane"
            )));
        }
    }

    // Hold the kept rows whose host could not say yet, now that each is
    // queued or bound to the run marked resumable as recovery left it. A row
    // recovery normalized otherwise is asked again by the runtime loop
    // instead.
    let now = meerkat_core::time_compat::Instant::now();
    for input_id in controller_holds {
        if !driver.kept_input_waits_unstaged(&input_id) {
            continue;
        }
        if let Err(error) = driver.hold_input_controller(&input_id, now) {
            tracing::warn!(
                %runtime_id,
                %input_id,
                %error,
                "the machine refused to hold a kept input for its controller; the runtime loop asks its host again"
            );
        }
    }

    Ok(report)
}

/// Load `rows`, terminal input rows a registration's recovery does not load
/// (the consumed rows a recovered boundary left without a receipt, which a
/// predecessor settlement answers), into `driver`'s generated authority and
/// ledger exactly as a registration loads a pending-terminal row: each row
/// is normalized and enters through the existing `RecoverInputLifecycle`,
/// and no lifecycle transition runs. A row the driver already holds is left
/// as it is.
pub(crate) async fn machine_recover_settlement_terminal_rows(
    store: &dyn crate::store::RuntimeStore,
    runtime_id: &LogicalRuntimeId,
    driver: &mut DriverEntry,
    rows: Vec<StoredInputState>,
) -> Result<(), RuntimeDriverError> {
    let driver = match driver {
        DriverEntry::Ephemeral(driver) => driver,
        DriverEntry::Persistent(driver) => driver.inner_mut(),
    };
    for bundle in rows {
        let (mut bundle, _) =
            machine_normalize_recovered_input_state(store, runtime_id, bundle, None).await?;
        let input_id = bundle.state.input_id.clone();
        if !crate::meerkat_machine::input_seed_behavioral_terminality_via_authority(
            &input_id,
            &bundle.seed,
        )
        .map_err(RuntimeDriverError::Internal)?
        {
            return Err(RuntimeDriverError::RecoveryCorruption {
                reason: format!("settlement row {input_id} is not terminal"),
            });
        }
        if driver.input_state(&input_id).is_some() {
            continue;
        }
        driver.recover_terminal_input_lifecycle(
            &input_id,
            &bundle.seed,
            bundle.state.idempotency_key.as_ref(),
        )?;
        bundle.state.authorization_audit = bundle
            .state
            .authorization_audit
            .restore_observations_for_owner()
            .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                reason: error.to_string(),
            })?;
        driver.ledger_mut().recover(bundle.state);
    }
    Ok(())
}

pub(crate) fn machine_build_replay_plan(
    driver: &DriverEntry,
    contributing_work_ids: &[InputId],
    notice_kind: &'static str,
) -> crate::driver::ephemeral::ReplayQueuedContributorsPlan {
    let mut queue_work_ids = Vec::new();
    let mut steer_work_ids = Vec::new();
    for work_id in contributing_work_ids {
        match driver.driver_ingress().handling_mode(work_id) {
            Some(meerkat_core::types::HandlingMode::Steer) => steer_work_ids.push(work_id.clone()),
            _ => queue_work_ids.push(work_id.clone()),
        }
    }
    crate::driver::ephemeral::ReplayQueuedContributorsPlan {
        queue_work_ids,
        steer_work_ids,
        notice_kind,
    }
}

pub(crate) async fn machine_stop_runtime(
    driver: &mut DriverEntry,
    retained_before_exit: &[InputId],
) -> Result<(), RuntimeDriverError> {
    match driver {
        DriverEntry::Ephemeral(d) => {
            d.apply_runtime_executor_exited_authority()?;
            d.sync_control_projection_from_dsl_authority();
            d.finalize_stop_runtime(retained_before_exit)?;
            Ok(())
        }
        DriverEntry::Persistent(d) => d.finalize_runtime_executor_exit(retained_before_exit).await,
    }
}

// Exercise production durability gates in sibling runtime-loop tests using the
// same one-shot cold-install capability as registration.
#[cfg(test)]
pub(crate) fn ready_durability_health_for_test() -> super::DurabilityHealthHandle {
    let (health, install) = super::durability_health::begin_registration_cold_install();
    install
        .mark_ready()
        .expect("test cold install must publish readiness");
    health
}

#[cfg(test)]
mod tests {
    use super::*;

    fn staged_completion_batch_fixture(
        batch_key: crate::input_state::InputTerminalCompletionBatchKey,
        input_ids: Vec<InputId>,
        owner_input_id: InputId,
    ) -> StagedInputTerminalCompletionBatch {
        StagedInputTerminalCompletionBatch {
            input_ids,
            owner_input_id,
            batch_key,
            candidate_digest: "candidate-digest".to_string(),
            completion_input_ids_digest: "recipient-digest".to_string(),
        }
    }

    #[test]
    fn staged_completion_witness_seals_the_directed_outbox_scope() {
        let owner = InputId::new();
        let run_id = RunId::new();
        let run_witness = staged_completion_batch_fixture(
            crate::input_state::InputTerminalCompletionBatchKey::Run {
                run_id: run_id.clone(),
            },
            vec![owner.clone()],
            owner.clone(),
        );
        assert_eq!(
            run_witness.run_scoped_outbox_batch_key(&run_id).unwrap(),
            crate::input_state::InteractionTerminalBatchKey::Run {
                run_id: run_id.clone()
            }
        );
        assert_eq!(
            run_witness.directed_outbox_batch_key(&owner).unwrap(),
            crate::input_state::InteractionTerminalBatchKey::Run { run_id }
        );

        let directed_owner = InputId::new();
        let runless_witness = staged_completion_batch_fixture(
            crate::input_state::InputTerminalCompletionBatchKey::RuntimeTermination {
                owner_input_id: owner.clone(),
            },
            vec![owner.clone()],
            owner,
        );
        assert_eq!(
            runless_witness
                .directed_outbox_batch_key(&directed_owner)
                .unwrap(),
            crate::input_state::InteractionTerminalBatchKey::RuntimeTermination {
                candidate_owner_input_id: directed_owner
            }
        );
    }

    #[test]
    fn staged_completion_witness_rejects_a_run_authority_it_did_not_seal() {
        let owner = InputId::new();
        let witness = staged_completion_batch_fixture(
            crate::input_state::InputTerminalCompletionBatchKey::Run {
                run_id: RunId::new(),
            },
            vec![owner.clone()],
            owner,
        );
        assert!(
            witness
                .run_scoped_outbox_batch_key(&RunId::new())
                .unwrap_err()
                .contains("run authority disagrees with its terminal completion batch key")
        );
    }

    #[test]
    fn staged_completion_witness_rejects_a_runless_run_scoped_outbox() {
        let owner = InputId::new();
        let witness = staged_completion_batch_fixture(
            crate::input_state::InputTerminalCompletionBatchKey::RuntimeTermination {
                owner_input_id: owner.clone(),
            },
            vec![owner.clone()],
            owner,
        );
        assert!(
            witness
                .run_scoped_outbox_batch_key(&RunId::new())
                .unwrap_err()
                .contains("run authority disagrees with its terminal completion batch key")
        );
    }

    #[test]
    fn staged_completion_witness_rejects_a_runtime_termination_key_naming_another_owner() {
        let owner = InputId::new();
        let witness = staged_completion_batch_fixture(
            crate::input_state::InputTerminalCompletionBatchKey::RuntimeTermination {
                owner_input_id: InputId::new(),
            },
            vec![owner.clone()],
            owner.clone(),
        );
        assert!(
            witness
                .directed_outbox_batch_key(&owner)
                .unwrap_err()
                .contains("runtime-termination completion batch key names a different owner")
        );
    }

    #[test]
    fn staged_completion_witness_rejects_an_owner_outside_its_canonical_head() {
        let mut input_ids = vec![InputId::new(), InputId::new()];
        input_ids.sort_by_key(|input_id| input_id.0);
        let witness = staged_completion_batch_fixture(
            crate::input_state::InputTerminalCompletionBatchKey::Run {
                run_id: RunId::new(),
            },
            input_ids.clone(),
            input_ids[1].clone(),
        );
        assert!(
            witness
                .directed_outbox_batch_key(&input_ids[0])
                .unwrap_err()
                .contains("owner is not its canonical first recipient")
        );
    }

    #[test]
    fn linked_completion_batch_rejects_an_outbox_for_another_run() {
        let input_id = InputId::new();
        let linked = LinkedTerminalCompletionBatch {
            input_ids: vec![input_id.clone()],
            owner_input_id: input_id.clone(),
            batch_key: crate::input_state::InputTerminalCompletionBatchKey::Run {
                run_id: RunId::new(),
            },
            candidate: None,
        };
        let outbox = crate::input_state::InteractionTerminalOutbox {
            interaction_id: meerkat_core::interaction::InteractionId(input_id.0),
            input_id: input_id.clone(),
            batch_ordinal: 0,
            batch_key: crate::input_state::InteractionTerminalBatchKey::Run {
                run_id: RunId::new(),
            },
            owner_session_id: SessionId::new(),
            owner_agent_runtime_id: Some("runtime".to_string()),
            owner_fence_token: Some(1),
            owner_runtime_generation: Some(1),
            owner_runtime_epoch_id: Some("epoch".to_string()),
            candidate_owner_input_id: input_id,
            released_0831_candidate: None,
            candidate_digest: "candidate-digest".to_string(),
            released_0831_completion_input_ids: None,
            completion_input_ids_digest: "recipient-digest".to_string(),
            phase: crate::input_state::InteractionTerminalOutboxPhase::Candidate,
        };

        assert!(
            linked
                .validate_outbox_link(&outbox)
                .expect_err("another run must not claim the linked completion batch")
                .contains("scope disagrees")
        );
    }

    fn queued_seed() -> InputStateSeed {
        let mut seed = InputStateSeed::new_accepted();
        seed.phase = InputLifecycleState::Queued;
        seed.admission_sequence = Some(1_000_000_000_000);
        seed.recovery_lane = Some(meerkat_core::types::HandlingMode::Queue);
        seed
    }

    fn queue_policy(
        wake_mode: crate::policy::WakeMode,
        drain_policy: crate::policy::DrainPolicy,
    ) -> crate::policy::PolicyDecision {
        crate::policy::PolicyDecision {
            apply_mode: crate::policy::ApplyMode::StageRunStart,
            wake_mode,
            queue_mode: crate::policy::QueueMode::Fifo,
            consume_point: crate::policy::ConsumePoint::OnRunComplete,
            drain_policy,
            routing_disposition: crate::policy::RoutingDisposition::Queue,
            record_transcript: true,
            emit_operator_content: true,
            policy_version: crate::policy_table::generated_default_policy_version(),
        }
    }

    fn generated_runtime_semantics(input: &Input) -> crate::ingress_types::RuntimeInputSemantics {
        crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(input, true)
            .expect("generated admission semantics")
    }

    fn authorized_batch_input_ids(driver: &DriverEntry) -> Vec<InputId> {
        machine_authorize_runtime_loop_batch(driver)
            .expect("generated runtime-loop batch authority")
            .input_ids()
            .to_vec()
    }

    #[test]
    fn completion_recipient_ids_are_canonicalized_before_digest() {
        let low = InputId::from_uuid(uuid::Uuid::from_u128(1));
        let middle = InputId::from_uuid(uuid::Uuid::from_u128(2));
        let high = InputId::from_uuid(uuid::Uuid::from_u128(3));

        assert_eq!(
            canonical_completion_input_ids(&[high.clone(), low.clone(), middle.clone()]),
            vec![low, middle, high]
        );
    }

    #[test]
    fn machine_batch_execution_kind_requires_admitted_semantics() {
        let driver = DriverEntry::Ephemeral(EphemeralRuntimeDriver::new(
            crate::identifiers::LogicalRuntimeId::new("test"),
        ));
        let unstamped_input = InputId::new();

        assert_eq!(
            machine_batch_execution_kind(&driver, &[unstamped_input]),
            None,
            "missing runtime semantics must not locally default to ContentTurn"
        );
    }

    #[test]
    fn machine_input_boundary_requires_admitted_semantics() {
        let driver = DriverEntry::Ephemeral(EphemeralRuntimeDriver::new(
            crate::identifiers::LogicalRuntimeId::new("boundary-test"),
        ));
        let unstamped_input = InputId::new();

        assert_eq!(
            machine_input_boundary(&driver, &unstamped_input),
            None,
            "missing runtime semantics must not locally default to RunStart"
        );
    }

    #[tokio::test]
    async fn batch_selection_drains_queue_next_turn_after_prior_run_even_without_wake() {
        let mut driver = EphemeralRuntimeDriver::new(crate::identifiers::LogicalRuntimeId::new(
            "queue-next-turn-no-wake",
        ));
        driver
            .contract_begin_run_authority(RunId::new())
            .expect("test run must start through generated authority");
        let input = Input::Prompt(crate::input::PromptInput::new(
            "queued behind an active turn",
            None,
        ));
        let input_id = input.id().clone();
        let outcome = crate::traits::RuntimeDriver::accept_input(&mut driver, input)
            .await
            .expect("accept queued input behind active run");
        match outcome {
            AcceptOutcome::Accepted { policy, .. } => {
                assert_eq!(policy.wake_mode, crate::policy::WakeMode::None);
                assert_eq!(
                    policy.drain_policy,
                    crate::policy::DrainPolicy::QueueNextTurn
                );
            }
            other => panic!("expected accepted queued input, got {other:?}"),
        }

        let selected = authorized_batch_input_ids(&DriverEntry::Ephemeral(driver));

        assert_eq!(
            selected,
            vec![input_id],
            "QueueNextTurn is generated drain authority; WakeMode::None only suppresses the immediate wake"
        );
    }

    #[test]
    fn recovered_ingress_entry_requires_persisted_input_payload() {
        let mut state = InputState::new_accepted(InputId::new());
        state.policy = Some(crate::input_state::PolicySnapshot {
            version: crate::identifiers::PolicyVersion(1),
            decision: queue_policy(
                crate::policy::WakeMode::WakeIfIdle,
                crate::policy::DrainPolicy::QueueNextTurn,
            ),
        });

        assert!(
            machine_build_recovered_ingress_entry(&state, &queued_seed()).is_none(),
            "recovery must not infer Prompt/ContentTurn when persisted input payload is missing"
        );
    }

    #[test]
    fn recovered_ingress_admission_rejects_mismatched_runtime_semantics() {
        let mut driver = EphemeralRuntimeDriver::new(crate::identifiers::LogicalRuntimeId::new(
            "recovered-admission-mismatch",
        ));
        let input = Input::Prompt(crate::input::PromptInput::new("queued prompt", None));
        let input_id = input.id().clone();
        let mut state = InputState::new_accepted(input_id.clone());
        state.persisted_input = Some(input.clone());
        let seed = queued_seed();
        assert!(driver.ledger_mut().recover(state.clone()));
        let mut runtime_semantics = generated_runtime_semantics(&input);
        runtime_semantics.execution_kind =
            meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending;

        let err = driver
            .admit_recovered_to_ingress(
                input_id.clone(),
                runtime_semantics,
                &state,
                &seed,
                None,
                None,
                None,
            )
            .expect_err("lower-level recovered admission must reject contradictory stamps");

        assert!(
            err.to_string()
                .contains("generated recovered-admission authority"),
            "unexpected recovery error: {err}"
        );
        assert!(
            driver.admitted_runtime_semantics(&input_id).is_none(),
            "failed recovered admission must not record mismatched runtime semantics"
        );
    }

    #[test]
    fn prompt_batch_selection_drives_incompatible_prefix_before_prompt() {
        let mut driver = EphemeralRuntimeDriver::new(crate::identifiers::LogicalRuntimeId::new(
            "mixed-prefix-test",
        ));
        let resume_input = Input::Continuation(
            crate::input::ContinuationInput::detached_background_op_completed(),
        );
        let prompt_input = Input::Prompt(crate::input::PromptInput {
            injected_context: Vec::new(),
            header: crate::input::InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: chrono::Utc::now(),
                source: crate::input::InputOrigin::Operator,
                durability: crate::input::InputDurability::Durable,
                visibility: crate::input::InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            content: "drive the queue".into(),
            typed_turn_appends: Vec::new(),
            turn_metadata: None,
        });
        let resume_id = resume_input.id().clone();
        let prompt_id = prompt_input.id().clone();
        let mut resume_state = InputState::new_accepted(resume_id.clone());
        resume_state.persisted_input = Some(resume_input.clone());
        let mut prompt_state = InputState::new_accepted(prompt_id.clone());
        prompt_state.persisted_input = Some(prompt_input.clone());
        let seed = queued_seed();
        assert!(driver.ledger_mut().recover(resume_state.clone()));
        assert!(driver.ledger_mut().recover(prompt_state.clone()));

        driver
            .admit_recovered_to_ingress(
                resume_id.clone(),
                crate::ingress_types::RuntimeInputSemantics {
                    boundary:
                        meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunCheckpoint,
                    execution_kind: meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending,
                    execution_handling_mode: None,
                    peer_response_terminal_apply_intent: None,
                    live_interrupt_required: false,
                    live_boundary_delivery: None,
                },
                &resume_state,
                &seed,
                None,
                None,
                None,
            )
            .expect("recover queued resume input");
        driver
            .admit_recovered_to_ingress(
                prompt_id.clone(),
                crate::ingress_types::RuntimeInputSemantics {
                    boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunStart,
                    execution_kind: meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                    execution_handling_mode: None,
                    peer_response_terminal_apply_intent: None,
                    live_interrupt_required: false,
                    live_boundary_delivery: None,
                },
                &prompt_state,
                &seed,
                None,
                None,
                None,
            )
            .expect("recover queued prompt input");
        driver
            .validate_queue_payloads("after queued prompt recovery")
            .expect("machine-owned queue payloads");

        let entry = DriverEntry::Ephemeral(driver);
        let selected = authorized_batch_input_ids(&entry);

        assert_eq!(
            selected,
            vec![resume_id],
            "a later prompt may drive the queue, but selection must preserve the staged queue prefix when an older input has a different execution kind"
        );
    }

    #[test]
    fn batch_selection_surfaces_unstamped_no_wake_prefix_before_prompt() {
        let mut driver = EphemeralRuntimeDriver::new(crate::identifiers::LogicalRuntimeId::new(
            "missing-prefix-before-prompt-selection",
        ));
        let prefix_input = Input::Continuation(
            crate::input::ContinuationInput::detached_background_op_completed(),
        );
        let prompt_input = Input::Prompt(crate::input::PromptInput::new("drive the queue", None));
        let prefix_id = prefix_input.id().clone();
        let prompt_id = prompt_input.id().clone();
        let mut prefix_state = InputState::new_accepted(prefix_id.clone());
        prefix_state.persisted_input = Some(prefix_input.clone());
        let mut prompt_state = InputState::new_accepted(prompt_id.clone());
        prompt_state.persisted_input = Some(prompt_input.clone());
        let seed = queued_seed();
        assert!(driver.ledger_mut().recover(prefix_state.clone()));
        assert!(driver.ledger_mut().recover(prompt_state.clone()));

        driver
            .admit_recovered_to_ingress(
                prefix_id.clone(),
                crate::ingress_types::RuntimeInputSemantics {
                    boundary:
                        meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunCheckpoint,
                    execution_kind: meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending,
                    execution_handling_mode: None,
                    peer_response_terminal_apply_intent: None,
                    live_interrupt_required: false,
                    live_boundary_delivery: None,
                },
                &prefix_state,
                &seed,
                None,
                None,
                None,
            )
            .expect("recover queued prefix input");
        driver
            .admit_recovered_to_ingress(
                prompt_id,
                crate::ingress_types::RuntimeInputSemantics {
                    boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunStart,
                    execution_kind: meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                    execution_handling_mode: None,
                    peer_response_terminal_apply_intent: None,
                    live_interrupt_required: false,
                    live_boundary_delivery: None,
                },
                &prompt_state,
                &seed,
                None,
                None,
                None,
            )
            .expect("recover queued prompt input");
        driver
            .validate_queue_payloads("after queued prompt recovery")
            .expect("machine-owned queue payloads");
        driver.clear_admitted_runtime_semantics_for_test(&prefix_id);

        let entry = DriverEntry::Ephemeral(driver);
        let selected = authorized_batch_input_ids(&entry);

        assert_eq!(
            selected,
            vec![prefix_id],
            "an unstamped no-wake prefix entry must be selected before the later prompt so runtime-loop failure handling can consume the queue prefix"
        );
        assert!(
            machine_batch_runtime_semantics(&entry, &selected).is_none(),
            "selected unstamped prefix must flow into the runtime-loop metadata conflict path"
        );
    }

    #[test]
    fn batch_selection_non_prompt_driver_stops_before_following_prompt() {
        let mut driver = EphemeralRuntimeDriver::new(crate::identifiers::LogicalRuntimeId::new(
            "non-prompt-driver-before-prompt-selection",
        ));
        let event_input = Input::ExternalEvent(crate::input::ExternalEventInput {
            objective_id: None,
            header: crate::input::InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: chrono::Utc::now(),
                source: crate::input::InputOrigin::External {
                    source_name: "scheduler".into(),
                },
                durability: crate::input::InputDurability::Durable,
                visibility: crate::input::InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            event_type: "scheduler_tick".into(),
            payload: serde_json::json!({"body": "tick"}),
            blocks: None,
            handling_mode: meerkat_core::types::HandlingMode::Queue,
            render_metadata: None,
        });
        let prompt_input = Input::Prompt(crate::input::PromptInput::new(
            "operator prompt must wait",
            None,
        ));
        let event_id = event_input.id().clone();
        let prompt_id = prompt_input.id().clone();
        let mut event_state = InputState::new_accepted(event_id.clone());
        event_state.persisted_input = Some(event_input.clone());
        let mut prompt_state = InputState::new_accepted(prompt_id.clone());
        prompt_state.persisted_input = Some(prompt_input.clone());
        let seed = queued_seed();
        assert!(driver.ledger_mut().recover(event_state.clone()));
        assert!(driver.ledger_mut().recover(prompt_state.clone()));

        driver
            .admit_recovered_to_ingress(
                event_id.clone(),
                crate::ingress_types::RuntimeInputSemantics {
                    boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunStart,
                    execution_kind: meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                    execution_handling_mode: None,
                    peer_response_terminal_apply_intent: None,
                    live_interrupt_required: false,
                    live_boundary_delivery: None,
                },
                &event_state,
                &seed,
                None,
                None,
                None,
            )
            .expect("recover queued event input");
        driver
            .admit_recovered_to_ingress(
                prompt_id,
                crate::ingress_types::RuntimeInputSemantics {
                    boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunStart,
                    execution_kind: meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                    execution_handling_mode: None,
                    peer_response_terminal_apply_intent: None,
                    live_interrupt_required: false,
                    live_boundary_delivery: None,
                },
                &prompt_state,
                &seed,
                None,
                None,
                None,
            )
            .expect("recover queued prompt input");
        driver
            .validate_queue_payloads("after queued prompt recovery")
            .expect("machine-owned queue payloads");

        let entry = DriverEntry::Ephemeral(driver);
        let selected = authorized_batch_input_ids(&entry);

        assert_eq!(
            selected,
            vec![event_id],
            "a non-prompt-driven batch must not absorb a following prompt into the same run"
        );
    }

    #[test]
    fn batch_selection_surfaces_queued_input_missing_runtime_semantics() {
        let mut driver = EphemeralRuntimeDriver::new(crate::identifiers::LogicalRuntimeId::new(
            "missing-runtime-semantics-selection",
        ));
        let input = Input::Prompt(crate::input::PromptInput::new(
            "unstamped queued prompt",
            None,
        ));
        let input_id = input.id().clone();
        let mut state = InputState::new_accepted(input_id.clone());
        state.persisted_input = Some(input.clone());
        let seed = queued_seed();
        assert!(driver.ledger_mut().recover(state.clone()));
        driver
            .admit_recovered_to_ingress(
                input_id.clone(),
                crate::ingress_types::RuntimeInputSemantics {
                    boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunStart,
                    execution_kind: meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                    execution_handling_mode: None,
                    peer_response_terminal_apply_intent: None,
                    live_interrupt_required: false,
                    live_boundary_delivery: None,
                },
                &state,
                &seed,
                None,
                None,
                None,
            )
            .expect("recover queued prompt input");
        driver
            .validate_queue_payloads("after queued prompt recovery")
            .expect("machine-owned queue payloads");
        driver.clear_admitted_runtime_semantics_for_test(&input_id);

        let selected = authorized_batch_input_ids(&DriverEntry::Ephemeral(driver));

        assert_eq!(
            selected,
            vec![input_id],
            "missing runtime semantics must be selected so the runtime loop records a typed failure instead of treating the queue as empty"
        );
    }

    #[test]
    fn batch_selection_surfaces_steered_input_missing_runtime_semantics() {
        let mut driver = EphemeralRuntimeDriver::new(crate::identifiers::LogicalRuntimeId::new(
            "missing-steer-runtime-semantics-selection",
        ));
        let input = Input::Continuation(
            crate::input::ContinuationInput::detached_background_op_completed(),
        );
        let input_id = input.id().clone();
        let mut state = InputState::new_accepted(input_id.clone());
        state.persisted_input = Some(input.clone());
        let mut seed = queued_seed();
        seed.recovery_lane = Some(meerkat_core::types::HandlingMode::Steer);

        assert!(driver.ledger_mut().recover(state.clone()));
        driver
            .admit_recovered_to_ingress(
                input_id.clone(),
                crate::ingress_types::RuntimeInputSemantics {
                    boundary:
                        meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunCheckpoint,
                    execution_kind: meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending,
                    execution_handling_mode: None,
                    peer_response_terminal_apply_intent: None,
                    live_interrupt_required: false,
                    live_boundary_delivery: None,
                },
                &state,
                &seed,
                None,
                None,
                None,
            )
            .expect("recover steered continuation input");
        driver
            .validate_queue_payloads("after steered continuation recovery")
            .expect("machine-owned steer payloads");
        driver.clear_admitted_runtime_semantics_for_test(&input_id);

        let selected = authorized_batch_input_ids(&DriverEntry::Ephemeral(driver));

        assert_eq!(
            selected,
            vec![input_id],
            "missing runtime semantics in the steer lane must be selected so the runtime loop records a typed failure instead of treating the lane as empty"
        );
    }
}

pub(crate) fn machine_prepare_destroy(
    driver: &mut DriverEntry,
) -> Result<PreparedDestroy, RuntimeDriverError> {
    driver.prepare_destroy_lifecycle()
}

/// Commit a prepared destroy. A durable commit of the inputs the destroy
/// abandoned owes `runless_terminal` before the fallible steps after it, and
/// the commit itself owes `peer_end_answers`: the pass for the answers the
/// destroy's sweep made owed.
pub(crate) async fn machine_commit_prepared_destroy(
    driver: &mut DriverEntry,
    lifecycle: PreparedDestroyLifecycle,
    runless_terminal: &mut super::RunlessTerminalAnnouncement,
    peer_end_answers: &mut super::OwedPeerEndAnswerPass,
) -> Result<(), RuntimeDriverError> {
    Box::pin(driver.commit_prepared_destroy_lifecycle(
        lifecycle,
        runless_terminal,
        peer_end_answers,
    ))
    .await?;
    driver.sync_control_projection_from_dsl_authority();
    Ok(())
}

pub(crate) async fn machine_retire(
    driver: &mut DriverEntry,
) -> Result<RetireReport, RuntimeDriverError> {
    match driver {
        DriverEntry::Ephemeral(d) => {
            d.sync_control_projection_from_dsl_authority();
            Ok(d.finalize_retire())
        }
        DriverEntry::Persistent(d) => d.realize_retire_lifecycle().await,
    }
}

/// Realize Reset. The inputs it abandons are owed to `runless_terminal` at
/// their acknowledged commit, before the fallible steps after it.
pub(crate) async fn machine_reset(
    driver: &mut DriverEntry,
    runless_terminal: &mut super::RunlessTerminalAnnouncement,
) -> Result<ResetReport, RuntimeDriverError> {
    match driver {
        DriverEntry::Ephemeral(d) => {
            let report = d.reset_cleanup()?;
            if report.inputs_abandoned > 0 {
                runless_terminal.owe();
            }
            d.sync_control_projection_from_dsl_authority();
            Ok(report)
        }
        DriverEntry::Persistent(d) => d.realize_reset_lifecycle(runless_terminal).await,
    }
}

pub(crate) fn machine_prepare_bindings_projection(driver: &mut DriverEntry) {
    driver.sync_control_projection_from_dsl_authority();
}

pub(crate) async fn machine_recycle_preserving_work(
    driver: &mut DriverEntry,
) -> Result<usize, RuntimeDriverError> {
    match driver {
        DriverEntry::Ephemeral(driver) => {
            let transferred = driver.recycle_preserving_work()?;
            driver.sync_control_projection_from_dsl_authority();
            Ok(transferred)
        }
        DriverEntry::Persistent(driver) => driver.recycle_preserving_work().await,
    }
}

/// What happened when the runtime loop asked the machine to turn an authorized
/// batch into a run.
///
/// `StageRefused` is NOT a loop-stopping failure: the generated authority
/// declined to stage an accepted, queued batch, every member has been resolved
/// through machine authority (deferred behind the backlog for another attempt,
/// or terminalized at the retry cap), and the run has been returned. The caller
/// must keep draining - the field class this variant closes is a fifo head the
/// machine refuses forever while the wake is dropped, which starved every input
/// behind it (0.8.22, two members down ~4h).
///
/// `#[must_use]`: discarding the outcome silently accepts a refusal where the
/// caller believes it staged, which is exactly what two test fixtures did when
/// this was a bare `Result<(), _>` whose `Err` they unwrapped.
#[must_use]
#[derive(Debug)]
pub(crate) enum RuntimeLoopBatchStart {
    Started,
    /// Run starts are held (#1500): no run was established and nothing was
    /// staged, so the batch's inputs are still queued. The loop parks until
    /// the hold is released.
    RunStartsHeld,
    StageRefused {
        reason: String,
        abandoned_input_ids: Vec<InputId>,
    },
}

pub(crate) async fn prepare_runtime_loop_batch_start(
    driver: &SharedDriver,
    run_id: RunId,
    batch: AuthorizedRuntimeLoopBatch,
    runless_terminal: super::RunlessTerminalAnnouncement,
) -> Result<RuntimeLoopBatchStart, RuntimeDriverError> {
    let mut driver = Arc::clone(driver).lock_owned().await;
    let staged_ids = batch.input_ids().to_vec();
    let stage_source = batch.source();
    let begun = machine_begin_run(&mut driver, run_id.clone()).map_err(|err| {
        RuntimeDriverError::Internal(format!("failed to start runtime run: {err}"))
    })?;
    if begun == BeginRunOutcome::RunStartsHeld {
        return Ok(RuntimeLoopBatchStart::RunStartsHeld);
    }

    let stage_authority = match machine_authorize_stage_for_run(
        &driver,
        &run_id,
        &staged_ids,
        stage_source,
    ) {
        Some(stage_authority) => stage_authority,
        None => {
            let reason = format!(
                "generated machine did not authorize StageForRun for run {run_id:?} and inputs {staged_ids:?}"
            );
            // Count the refusal and let the machine decide the disposition
            // BEFORE returning the run: an uncounted refusal never reaches
            // the max-attempts valve, so the input would be re-selected as
            // the fifo head on every later wake forever.
            //
            // The disposition is applied to the WHOLE batch, mirroring the
            // existing whole-batch `ResolveStagedRollback` idiom: every still
            // queued member accrues an attempt and is re-minted behind the
            // backlog together, so at the retry cap the whole batch
            // terminalizes rather than only the culpable member. Blast radius
            // is therefore the batch size (`select_queue_batch` does batch
            // multiple non-prompt inputs). Accepted deliberately: a per-input
            // refusal probe cannot attribute a batch-level refusal to any
            // single member, so it would need a whole-batch fallback anyway -
            // a second, untested path through the never-starve floor.
            //
            // The handoff owns the announcement of the inputs it terminalizes
            // at the retry cap and tells it once the driver guard is
            // released, whether or not this caller still awaits the handoff.
            let handoff = crate::tokio::spawn(async move {
                let mut runless_terminal = runless_terminal;
                let resolved = {
                    let mut held_driver = driver;
                    held_driver
                        .resolve_unstageable_queued_inputs(&run_id, &staged_ids, &reason)
                        .await
                };
                let abandoned_input_ids = resolved.map_err(|resolve_err| {
                    RuntimeDriverError::Internal(format!(
                        "failed to resolve unstageable queued inputs: {resolve_err}; staging refusal: {reason}"
                    ))
                })?;
                if !abandoned_input_ids.is_empty() {
                    runless_terminal.owe();
                }
                Ok(RuntimeLoopBatchStart::StageRefused {
                    reason,
                    abandoned_input_ids,
                })
            });
            return handoff.await.map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "owned stage-refusal terminal commit task ended before completion: {error}"
                ))
            })?;
        }
    };

    if let Err(err) = driver.machine_realize_authorized_stage_batch(stage_authority) {
        let _ = driver.rollback_staged(&staged_ids);
        if let Err(rollback_err) = machine_apply_run_return_projection(
            &mut driver,
            &run_id,
            RunReturnDisposition::Rollback,
        ) {
            return Err(RuntimeDriverError::Internal(format!(
                "failed to roll back runtime run after batch staging failure: {rollback_err}; staging failure: {err}"
            )));
        }
        return Err(RuntimeDriverError::Internal(format!(
            "failed to stage accepted input batch: {err}"
        )));
    }

    // Make the input→run bindings durable BEFORE any execution: a crash
    // mid-run must leave identity evidence a later recovery can terminalize
    // against instead of holding the tail. Fail-closed — a persist failure
    // rolls the staged batch and the run back and the turn never starts.
    if let DriverEntry::Persistent(persistent) = &*driver
        && let Err(err) = persistent.persist_staged_input_bindings(&staged_ids).await
    {
        {
            let _ = driver.rollback_staged(&staged_ids);
            if let Err(rollback_err) = machine_apply_run_return_projection(
                &mut driver,
                &run_id,
                RunReturnDisposition::Rollback,
            ) {
                return Err(RuntimeDriverError::Internal(format!(
                    "failed to roll back runtime run after staged-binding persist failure: \
                     {rollback_err}; persist failure: {err}"
                )));
            }
            return Err(err);
        }
    }

    Ok(RuntimeLoopBatchStart::Started)
}

/// Validate the committed boundary witness.
///
/// The certified session inside `committed` is the exact document the selected
/// store profile consumes. Validating the typed half therefore validates the
/// head-canonical mutation without serialization and the whole-blob bytes if
/// that profile later requests them. An uncertified compatibility commit
/// carries bytes only; they remain the source of truth and are parsed as before.
fn sealed_session_boundary_facts(
    committed: &meerkat_core::lifecycle::core_executor::BoundSessionCommit,
) -> Result<(SessionId, usize, String), String> {
    if let Some(checkpoint) = committed.provisional_promotion_receipt() {
        let message_count = usize::try_from(checkpoint.message_count())
            .map_err(|_| "provisional promotion message count exceeds usize".to_string())?;
        return Ok((
            checkpoint.session_id().clone(),
            message_count,
            checkpoint.conversation_digest().to_string(),
        ));
    }
    if let Some(boundary) = committed.head_canonical() {
        let mutation = boundary.mutation();
        let successor = mutation.successor_head();
        let derived_token = meerkat_core::session_store::session_head_cas_token(successor)
            .map_err(|error| {
                format!("head-canonical successor token could not be verified: {error}")
            })?;
        if derived_token != mutation.successor_head_token() {
            return Err("head-canonical successor token differs from its sealed head".to_string());
        }
        let message_count = usize::try_from(successor.message_count)
            .map_err(|_| "head-canonical message count exceeds usize".to_string())?;
        return Ok((
            successor.id.clone(),
            message_count,
            successor.head_revision.clone(),
        ));
    }
    let owned_session;
    let session = match committed.session() {
        Some(session) => session,
        None => {
            let bytes = committed
                .whole_blob_bytes()
                .map_err(|error| format!("compatibility session could not be encoded: {error}"))?;
            owned_session = serde_json::from_slice::<meerkat_core::Session>(bytes)
                .map_err(|error| format!("session snapshot was not a Session: {error}"))?;
            &owned_session
        }
    };
    let digest = session
        .transcript_content_digest()
        .map_err(|error| format!("session messages could not be digested: {error}"))?;
    Ok((session.id().clone(), session.messages().len(), digest))
}

fn validate_completed_run_session_witness(
    owner_session_id: &SessionId,
    receipt: &RunBoundaryReceipt,
    committed: Option<&meerkat_core::lifecycle::core_executor::BoundSessionCommit>,
) -> Result<(), RuntimeDriverError> {
    let Some(committed) = committed else {
        return Ok(());
    };
    let (committed_session_id, committed_message_count, expected_digest) =
        sealed_session_boundary_facts(committed).map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: format!("completed-run {reason}"),
            }
        })?;
    if &committed_session_id != owner_session_id {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: format!(
                "completed-run session owner mismatch: generated {owner_session_id}, boundary {committed_session_id}",
            ),
        });
    }
    if receipt.message_count != committed_message_count {
        return Err(RuntimeDriverError::ValidationFailed {
            reason: format!(
                "completed-run receipt message count {} did not match boundary message count {committed_message_count}",
                receipt.message_count
            ),
        });
    }
    match receipt.conversation_digest.as_deref() {
        Some(actual_digest) if actual_digest == expected_digest => Ok(()),
        Some(actual_digest) => Err(RuntimeDriverError::ValidationFailed {
            reason: format!(
                "completed-run receipt digest {actual_digest} did not match session digest {expected_digest}"
            ),
        }),
        None => Err(RuntimeDriverError::ValidationFailed {
            reason: "completed-run receipt omitted the required SHA-256 session digest".to_string(),
        }),
    }
}

// Commit mirrors the run-boundary receipt payload exactly; keeping each
// carrier explicit prevents partial or reordered commits.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn commit_runtime_loop_run(
    driver: &SharedDriver,
    run_id: RunId,
    consumed_input_ids: Vec<InputId>,
    receipt: meerkat_core::lifecycle::RunBoundaryReceiptDraft,
    committed: Option<meerkat_core::lifecycle::core_executor::BoundSessionCommit>,
    directed_interaction_ids: Vec<meerkat_core::interaction::InteractionId>,
    terminal: Option<&meerkat_core::lifecycle::core_executor::CoreApplyTerminal>,
) -> Result<Option<crate::store::PreparedRuntimeSessionCommitResult>, RuntimeLoopRunCommitError> {
    let mut driver = driver.lock().await;
    let commit_authority =
        AuthorizedRuntimeLoopRunCommit::authorize(&driver, run_id, consumed_input_ids, receipt)
            .map_err(RuntimeLoopRunCommitError::Rejected)?;
    debug_assert_eq!(
        commit_authority.generated_plan(),
        generated_kernel_command_capabilities::CommandPlanKind::AuthorizedRuntimeLoopRunCommit
    );
    let completed_run_id = commit_authority.run_id().clone();
    let receipt = commit_authority.receipt().clone();
    let consumed_input_ids = commit_authority.consumed_input_ids().to_vec();
    let commit_input_id = commit_authority.commit_input_id().clone();
    validate_completed_run_session_witness(
        commit_authority.owner_session_id(),
        &receipt,
        committed.as_ref(),
    )
    .map_err(RuntimeLoopRunCommitError::Rejected)?;
    let completion_candidate =
        crate::input_state::InteractionTerminalCandidate::from_core_apply_terminal(terminal);

    validate_terminal_completion_bound(&consumed_input_ids)
        .map_err(RuntimeLoopRunCommitError::Rejected)?;
    let terminal_checkpoint = driver
        .begin_terminal_transition("completed_run_terminal_commit")
        .map_err(RuntimeLoopRunCommitError::Rejected)?;
    let completion_batch = match driver.stage_input_terminal_completion_batch(
        InteractionTerminalBatchScope::Run(&completed_run_id),
        &consumed_input_ids,
        completion_candidate.clone(),
        committed.is_some(),
    ) {
        Ok(batch) => batch,
        Err(err) => {
            let error = driver.fail_terminal_transition(
                terminal_checkpoint,
                "completed_run_completion_batch_stage",
                err,
            );
            return Err(RuntimeLoopRunCommitError::Rejected(error));
        }
    };
    let interaction_outboxes = match authorized_directed_terminal_outboxes(
        &driver,
        &commit_authority,
        &directed_interaction_ids,
        &completion_batch,
    ) {
        Ok(outboxes) => outboxes,
        Err(err) => {
            let error = driver.fail_terminal_transition(
                terminal_checkpoint,
                "completed_run_terminal_outbox_authorization",
                err,
            );
            return Err(RuntimeLoopRunCommitError::Rejected(error));
        }
    };
    if let Err(err) = driver.stage_interaction_terminal_outboxes(interaction_outboxes) {
        let error = driver.fail_terminal_transition(
            terminal_checkpoint,
            "completed_run_terminal_outbox_stage",
            err,
        );
        return Err(RuntimeLoopRunCommitError::Rejected(error));
    }
    if let Err(err) =
        driver.machine_commit_terminal_boundary_sequence(&completed_run_id, receipt.sequence)
    {
        let error = driver.fail_terminal_transition(
            terminal_checkpoint,
            "completed_run_terminal_boundary_sequence",
            err,
        );
        return Err(RuntimeLoopRunCommitError::BoundaryCommit(error));
    }
    if let Err(err) = driver.machine_realize_boundary_applied_in_memory(&completed_run_id, &receipt)
    {
        let error =
            RuntimeDriverError::Internal(format!("runtime boundary realization failed: {err}"));
        let error = driver.fail_terminal_transition(
            terminal_checkpoint,
            "completed_run_boundary_realization",
            error,
        );
        return Err(RuntimeLoopRunCommitError::BoundaryCommit(error));
    }

    if let Err(err) = machine_validate_run_completed(&driver, &consumed_input_ids) {
        let error = RuntimeDriverError::Internal(format!(
            "runtime completion validation failed after boundary commit: {err}"
        ));
        let error = driver.fail_terminal_transition(
            terminal_checkpoint,
            "completed_run_post_boundary_validation",
            error,
        );
        return Err(RuntimeLoopRunCommitError::PostBoundaryValidation(error));
    }
    if let Err(err) = machine_apply_turn_run_completed(&mut driver, &completed_run_id) {
        let error = driver.fail_terminal_transition(
            terminal_checkpoint,
            "completed_run_turn_transition",
            err,
        );
        return Err(RuntimeLoopRunCommitError::Rejected(error));
    }
    let _owner_runtime_binding = (
        commit_authority.owner_agent_runtime_id(),
        commit_authority.owner_fence_token(),
        commit_authority.owner_runtime_generation(),
        commit_authority.owner_runtime_epoch_id(),
    );
    // The live terminal after RunCompleted must still be the outcome that
    // was authorized: Completed, or the coherent budget terminal of exactly
    // this run.
    let live_terminal = {
        let authority = driver.shared_dsl_authority();
        let auth = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        TurnTerminalWitness::of(auth.state())
    };
    let completed_dsl_run_id = crate::meerkat_machine::dsl::RunId::from_domain(&completed_run_id);
    let expected_effect = match commit_authority.commit_outcome().outcome() {
        crate::meerkat_machine::dsl::TurnTerminalOutcome::Completed => {
            Some(RuntimeLoopRunCommitEffect::Completed)
        }
        crate::meerkat_machine::dsl::TurnTerminalOutcome::BudgetExhausted
            if live_terminal.is_budget_terminal_of(&completed_dsl_run_id) =>
        {
            Some(RuntimeLoopRunCommitEffect::BudgetExhausted)
        }
        _ => None,
    };
    if commit_authority.commit_outcome().run_id() != &completed_run_id || expected_effect.is_none()
    {
        let error = RuntimeDriverError::Internal(
            "runtime-loop run commit authority carried mismatched commit outcome".to_string(),
        );
        let error = driver.fail_terminal_transition(
            terminal_checkpoint,
            "completed_run_commit_outcome_validation",
            error,
        );
        return Err(RuntimeLoopRunCommitError::Rejected(error));
    }
    let expected_effect = expected_effect.unwrap_or(RuntimeLoopRunCommitEffect::Completed);
    if !commit_authority
        .effect_closure_obligations()
        .iter()
        .any(|obligation| obligation.is_satisfied_by(&completed_run_id, expected_effect))
    {
        let error = RuntimeDriverError::Internal(
            "runtime-loop run commit authority carried no completed-run effect closure obligation"
                .to_string(),
        );
        let error = driver.fail_terminal_transition(
            terminal_checkpoint,
            "completed_run_effect_closure_validation",
            error,
        );
        return Err(RuntimeLoopRunCommitError::Rejected(error));
    }
    let return_projection = match machine_apply_run_return_projection(
        &mut driver,
        &completed_run_id,
        RunReturnDisposition::Commit {
            input_id: &commit_input_id,
        },
    ) {
        Ok(projection) => projection,
        Err(err) => {
            let error = RuntimeDriverError::Internal(format!(
                "failed to apply runtime return projection after completion: {err}"
            ));
            let error = driver.fail_terminal_transition(
                terminal_checkpoint,
                "completed_run_return_projection",
                error,
            );
            return Err(RuntimeLoopRunCommitError::Rejected(error));
        }
    };
    if &return_projection != commit_authority.return_projection() {
        let error = RuntimeDriverError::Internal(format!(
            "runtime-loop run commit projection {:?} did not match generated authority {:?}",
            return_projection,
            commit_authority.return_projection()
        ));
        let error = driver.fail_terminal_transition(
            terminal_checkpoint,
            "completed_run_return_projection_validation",
            error,
        );
        return Err(RuntimeLoopRunCommitError::Rejected(error));
    }
    if let Err(err) =
        driver.machine_realize_run_completed_in_memory(&completed_run_id, &consumed_input_ids)
    {
        let error = RuntimeDriverError::Internal(format!(
            "failed to realize runtime completion snapshot: {err}"
        ));
        let error = driver.fail_terminal_transition(
            terminal_checkpoint,
            "completed_run_terminal_realization",
            error,
        );
        return Err(RuntimeLoopRunCommitError::Rejected(error));
    }
    let persistence = match driver
        .machine_commit_completed_boundary_snapshot(
            &receipt,
            committed,
            commit_authority.owner_session_id(),
        )
        .await
    {
        Ok(persistence) => persistence,
        Err(err) => {
            let error = RuntimeDriverError::Internal(format!(
                "failed to persist runtime completed-boundary snapshot: {err}"
            ));
            let error = driver.fail_terminal_transition(
                terminal_checkpoint,
                "completed_run_terminal_persist",
                error,
            );
            return Err(RuntimeLoopRunCommitError::TerminalSnapshot(error));
        }
    };
    if matches!(&*driver, DriverEntry::Persistent(_)) {
        driver.set_control_projection(
            return_projection.phase,
            return_projection.current_run_id,
            return_projection.pre_run_phase,
        );
    }

    let _receipt = commit_authority.into_receipt();
    terminal_checkpoint.complete();
    Ok(persistence)
}

pub(crate) fn machine_resolve_runtime_completion_result(
    driver: &DriverEntry,
    run_id: Option<&RunId>,
    terminal: crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation,
    finalization: crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation,
) -> Result<RuntimeCompletionResultAuthority, RuntimeDriverError> {
    let dsl_run_id = run_id.map(crate::meerkat_machine::dsl::RunId::from_domain);
    let input = crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveRuntimeCompletionResult {
        run_id: dsl_run_id.clone(),
        terminal,
        finalization,
    };
    let authority = driver.shared_dsl_authority();
    let state = {
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        authority.state().clone()
    };
    let mut preview = crate::meerkat_machine::dsl::MeerkatMachineAuthority::recover_from_state(
        state,
    )
    .map_err(|err| {
        RuntimeDriverError::Internal(crate::meerkat_machine::dsl_authority::map_error(
            err,
            "ResolveRuntimeCompletionResult",
        ))
    })?;
    let effects = crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(&mut preview, input)
        .map(|transition| transition.into_effects())
        .map_err(|err| RuntimeDriverError::ValidationFailed {
            reason: crate::meerkat_machine::dsl_authority::map_error(
                err,
                "ResolveRuntimeCompletionResult",
            ),
        })?;
    runtime_completion_result_authority_from_effects(dsl_run_id.as_ref(), finalization, &effects)
}

fn apply_runtime_completion_result_correlation_recovery(
    authority: &mut crate::meerkat_machine::dsl::MeerkatMachineAuthority,
    run_id: &RunId,
    terminal_recovery: crate::input_state::RuntimeCompletionTerminalRecovery,
) -> Result<(), RuntimeDriverError> {
    let (terminal_outcome, terminal_cause_kind) = match terminal_recovery {
        crate::input_state::RuntimeCompletionTerminalRecovery::NonMachine => (None, None),
        crate::input_state::RuntimeCompletionTerminalRecovery::Cancelled => (
            Some(crate::meerkat_machine::dsl::TurnTerminalOutcome::Cancelled),
            None,
        ),
        crate::input_state::RuntimeCompletionTerminalRecovery::MachineFailure {
            outcome,
            cause,
        } => (
            Some(crate::meerkat_machine::dsl::TurnTerminalOutcome::from(
                outcome,
            )),
            Some(crate::meerkat_machine::dsl::TurnTerminalCauseKind::from(
                cause,
            )),
        ),
    };
    crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
        authority,
        crate::meerkat_machine::dsl::MeerkatMachineInput::
            RecoverRuntimeCompletionResultCorrelation {
                run_id: crate::meerkat_machine::dsl::RunId::from_domain(run_id),
                terminal_outcome,
                terminal_cause_kind,
            },
    )
    .map(|_| ())
    .map_err(|error| RuntimeDriverError::ValidationFailed {
        reason: crate::meerkat_machine::dsl_authority::map_error(
            error,
            "RecoverRuntimeCompletionResultCorrelation",
        ),
    })
}

fn machine_validate_runtime_completion_result_correlation_recovery(
    driver: &DriverEntry,
    run_id: &RunId,
    terminal_recovery: crate::input_state::RuntimeCompletionTerminalRecovery,
) -> Result<(), RuntimeDriverError> {
    let authority = driver.shared_dsl_authority();
    let state = authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .state()
        .clone();
    let mut preview = crate::meerkat_machine::dsl::MeerkatMachineAuthority::recover_from_state(
        state,
    )
    .map_err(|error| {
        RuntimeDriverError::Internal(crate::meerkat_machine::dsl_authority::map_error(
            error,
            "RecoverRuntimeCompletionResultCorrelation preview",
        ))
    })?;
    apply_runtime_completion_result_correlation_recovery(&mut preview, run_id, terminal_recovery)
}

/// Restore the generated completion-result correlation and any exact terminal
/// facts from a validated durable batch after whole-image preview validation
/// and owner adoption have succeeded.
pub(crate) fn machine_recover_runtime_completion_result_correlation(
    driver: &DriverEntry,
    run_id: &RunId,
    terminal_recovery: crate::input_state::RuntimeCompletionTerminalRecovery,
) -> Result<(), RuntimeDriverError> {
    let authority = driver.shared_dsl_authority();
    let mut authority = authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    apply_runtime_completion_result_correlation_recovery(&mut authority, run_id, terminal_recovery)
}

#[cfg(test)]
pub(crate) fn machine_resolve_pre_resolved_runtime_completion_result(
    run_id: Option<&RunId>,
    terminal: crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation,
    finalization: crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation,
) -> Result<RuntimeCompletionResultAuthority, RuntimeDriverError> {
    let dsl_run_id = run_id.map(crate::meerkat_machine::dsl::RunId::from_domain);
    let session_id = SessionId::new();
    let dsl_session_id = crate::meerkat_machine::dsl::SessionId::from_domain(&session_id);
    let mut authority =
        crate::meerkat_machine::dsl_authority::new_registered_authority_without_runtime_entry(
            &session_id,
        )
        .map_err(|error| RuntimeDriverError::ValidationFailed {
            reason: crate::meerkat_machine::dsl_authority::map_error(
                error,
                "fresh pre-resolved completion authority",
            ),
        })?;

    if let Some(run_id) = dsl_run_id.clone() {
        apply_runtime_completion_authority_preview(
            &mut authority,
            crate::meerkat_machine::dsl::MeerkatMachineInput::PrepareBindings {
                agent_runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from(
                    "test-runtime-completion",
                ),
                fence_token: crate::meerkat_machine::dsl::FenceToken::from(1),
                generation: Some(crate::meerkat_machine::dsl::Generation::from(0)),
                runtime_epoch_id: None,
                session_id: dsl_session_id,
                residency_owner: crate::meerkat_machine::dsl::SessionResidencyOwner::Session,
            },
            "PrepareBindings",
        )?;
        apply_runtime_completion_authority_preview(
            &mut authority,
            crate::meerkat_machine::dsl::MeerkatMachineInput::StartConversationRun {
                run_id,
                primitive_kind: crate::meerkat_machine::dsl::TurnPrimitiveKind::ConversationTurn,
                admitted_content_shape: crate::meerkat_machine::dsl::ContentShape::Conversation,
                vision_enabled: false,
                image_tool_results_enabled: false,
                max_extraction_retries: 0,
            },
            "StartConversationRun",
        )?;
    }

    if finalization
        == crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded
        && let Some(run_id) = dsl_run_id.clone()
    {
        apply_runtime_completion_authority_preview(
            &mut authority,
            crate::meerkat_machine::dsl::MeerkatMachineInput::RunCompleted { run_id },
            "RunCompleted",
        )?;
    }

    let effects = apply_runtime_completion_authority_preview(
        &mut authority,
        crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveRuntimeCompletionResult {
            run_id: dsl_run_id.clone(),
            terminal,
            finalization,
        },
        "ResolveRuntimeCompletionResult",
    )?;

    runtime_completion_result_authority_from_effects(dsl_run_id.as_ref(), finalization, &effects)
}

#[cfg(test)]
fn apply_runtime_completion_authority_preview(
    authority: &mut crate::meerkat_machine::dsl::MeerkatMachineAuthority,
    input: crate::meerkat_machine::dsl::MeerkatMachineInput,
    context: &'static str,
) -> Result<Vec<crate::meerkat_machine::dsl::MeerkatMachineEffect>, RuntimeDriverError> {
    crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(authority, input)
        .map(|transition| transition.into_effects())
        .map_err(|err| RuntimeDriverError::ValidationFailed {
            reason: crate::meerkat_machine::dsl_authority::map_error(err, context),
        })
}

fn machine_classify_terminal_completion_correlation(
    driver: &DriverEntry,
    owner: &crate::input_state::InputTerminalCompletion,
    terminal: Option<crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation>,
) -> Result<crate::meerkat_machine::dsl::TerminalCompletionCorrelation, RuntimeDriverError> {
    use crate::meerkat_machine::dsl as mm;
    let owner_input_id = owner.owner_input_id.to_string();
    let run_id = owner.batch_key.run_id().map(mm::RunId::from_domain);
    let (terminal_outcome, terminal_cause_kind) = match owner
        .candidate
        .as_ref()
        .map(crate::input_state::InteractionTerminalCandidate::runtime_completion_terminal_recovery)
        .transpose()
        .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?
    {
        Some(crate::input_state::RuntimeCompletionTerminalRecovery::MachineFailure {
            outcome,
            cause,
        }) => (
            Some(mm::TurnTerminalOutcome::from(outcome)),
            Some(mm::TurnTerminalCauseKind::from(cause)),
        ),
        _ => (None, None),
    };
    let has_interaction_terminal_outbox = owner
        .completion_input_ids
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .any(|id| {
            driver
                .as_driver()
                .stored_input_state(id)
                .is_some_and(|stored| stored.state.interaction_terminal_outbox.is_some())
        });
    // Pass the whole batch so generated authority rejects partial consumption,
    // rather than treating the owner's completion as proof for every recipient.
    let shared = driver.shared_dsl_authority();
    let mut authority = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let transition = mm::MeerkatMachineMutator::apply(
        &mut *authority,
        mm::MeerkatMachineInput::ClassifyTerminalCompletionCorrelation {
            owner_input_id: owner_input_id.clone(),
            run_id: run_id.clone(),
            terminal,
            terminal_outcome,
            terminal_cause_kind,
            requires_session_checkpoint: owner.requires_session_checkpoint,
            has_interaction_terminal_outbox,
            recipient_input_ids: owner
                .completion_input_ids
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(ToString::to_string)
                .collect(),
        },
    )
    .map_err(|error| RuntimeDriverError::RecoveryCorruption {
        reason: crate::meerkat_machine::dsl_authority::map_error(
            error,
            "ClassifyTerminalCompletionCorrelation",
        ),
    })?;
    transition
        .effects()
        .iter()
        .find_map(|effect| match effect {
            mm::MeerkatMachineEffect::TerminalCompletionCorrelationClassified {
                owner_input_id: emitted_owner,
                run_id: emitted_run,
                correlation,
            } if emitted_owner == &owner_input_id && emitted_run == &run_id => Some(*correlation),
            _ => None,
        })
        .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
            reason: "completion correlation classification lost its exact owner/run".to_string(),
        })
}

/// Read a canonical failure only after generated authority classifies its
/// exact input-owned batch independently of the live run's terminal facts.
pub(crate) fn machine_abandoned_completion_error_for_batch(
    driver: &DriverEntry,
    witness: &InputTerminalCompletionAuthorizationWitness,
) -> Result<Option<meerkat_core::TurnErrorMetadata>, RuntimeDriverError> {
    use crate::meerkat_machine::dsl as mm;
    let input_ids = witness.input_ids().cloned().collect::<Vec<_>>();
    if driver.input_terminal_completion_authorization_witness(&input_ids)? != *witness {
        return Err(RuntimeDriverError::StaleAuthority {
            reason: "abandoned completion metadata lost its exact durable batch".to_string(),
        });
    }
    let owner = driver
        .as_driver()
        .stored_input_state(&witness.owner_input_id)
        .and_then(|stored| stored.state.terminal_completion)
        .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
            reason: "abandoned completion metadata lost its canonical owner".to_string(),
        })?;
    if machine_classify_terminal_completion_correlation(
        driver,
        &owner,
        Some(mm::RuntimeCompletionTerminalObservation::MachineTerminal),
    )? != mm::TerminalCompletionCorrelation::AbandonedInput
    {
        return Ok(None);
    }
    owner
        .candidate
        .as_ref()
        .and_then(crate::input_state::InteractionTerminalCandidate::completion_error_metadata)
        .map(Some)
        .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
            reason: "abandoned completion authority lost its canonical failure metadata"
                .to_string(),
        })
}

/// Resolve an exact checkpoint or abandoned input receipt without replacing
/// the live run's correlation. Ordinary run results retain their authority.
pub(crate) fn machine_resolve_runtime_completion_result_for_batch(
    driver: &DriverEntry,
    witness: &InputTerminalCompletionAuthorizationWitness,
    expected_run_id: Option<&RunId>,
    terminal: crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation,
    finalization: crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation,
) -> Result<RuntimeCompletionResultAuthority, RuntimeDriverError> {
    use crate::meerkat_machine::dsl as mm;
    let input_ids = witness.input_ids().cloned().collect::<Vec<_>>();
    if witness.batch_key.run_id() != expected_run_id
        || driver.input_terminal_completion_authorization_witness(&input_ids)? != *witness
    {
        return Err(RuntimeDriverError::StaleAuthority {
            reason: "completion resolution no longer owns the exact durable batch".to_string(),
        });
    }
    let owner = driver
        .as_driver()
        .stored_input_state(&witness.owner_input_id)
        .and_then(|stored| stored.state.terminal_completion)
        .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
            reason: "completion resolution lost its canonical owner".to_string(),
        })?;
    match machine_classify_terminal_completion_correlation(driver, &owner, Some(terminal))? {
        mm::TerminalCompletionCorrelation::Run => machine_resolve_runtime_completion_result(
            driver,
            witness.batch_key.run_id(),
            terminal,
            finalization,
        ),
        mm::TerminalCompletionCorrelation::CheckpointInput => {
            let run_id = witness.batch_key.run_id().ok_or_else(|| {
                RuntimeDriverError::RecoveryCorruption {
                    reason: "checkpoint completion has no exact run".to_string(),
                }
            })?;
            let shared = driver.shared_dsl_authority();
            let expected_recipients = witness
                .input_ids()
                .map(ToString::to_string)
                .collect::<std::collections::HashSet<_>>();
            let mut authority = shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let transition = mm::MeerkatMachineMutator::apply(
                &mut *authority,
                mm::MeerkatMachineInput::ResolveCheckpointCompletionResult {
                    owner_input_id: witness.owner_input_id.to_string(),
                    run_id: mm::RunId::from_domain(run_id),
                    candidate_digest: witness.candidate_digest.clone(),
                    completion_input_ids_digest: witness.completion_input_ids_digest.clone(),
                    requires_session_checkpoint: witness.requires_session_checkpoint,
                    recipient_input_ids: expected_recipients.iter().cloned().collect(),
                    finalization,
                },
            )
            .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                reason: crate::meerkat_machine::dsl_authority::map_error(
                    error,
                    "ResolveCheckpointCompletionResult",
                ),
            })?;
            let mut resolved = None;
            for effect in transition.effects() {
                let mm::MeerkatMachineEffect::CheckpointCompletionResultResolved {
                    session_id,
                    agent_runtime_id,
                    fence_token,
                    runtime_generation,
                    runtime_epoch_id,
                    run_id: emitted_run,
                    owner_input_id,
                    candidate_digest,
                    completion_input_ids_digest,
                    recipient_input_ids,
                    requires_session_checkpoint,
                    result_class,
                    cleanup_outcome,
                } = effect
                else {
                    continue;
                };
                if emitted_run != &mm::RunId::from_domain(run_id)
                    || owner_input_id != &witness.owner_input_id.to_string()
                    || candidate_digest != &witness.candidate_digest
                    || completion_input_ids_digest != &witness.completion_input_ids_digest
                    || *requires_session_checkpoint != witness.requires_session_checkpoint
                    || recipient_input_ids.len() != expected_recipients.len()
                    || !recipient_input_ids
                        .iter()
                        .all(|input_id| expected_recipients.contains(input_id))
                    || resolved.is_some()
                {
                    return Err(RuntimeDriverError::RecoveryCorruption {
                        reason: "checkpoint result effect changed its exact batch binding"
                            .to_string(),
                    });
                }
                let session_id = SessionId::parse(&session_id.0).map_err(|error| {
                    RuntimeDriverError::RecoveryCorruption {
                        reason: error.to_string(),
                    }
                })?;
                let mut projected = RuntimeCompletionResultAuthority::from_generated_effect(
                    session_id,
                    agent_runtime_id.clone(),
                    *fence_token,
                    *runtime_generation,
                    runtime_epoch_id.clone(),
                    Some(run_id.clone()),
                    finalization,
                    *result_class,
                    *cleanup_outcome,
                );
                projected.correlation = RuntimeCompletionAuthorityCorrelation::CheckpointInput {
                    owner_input_id: witness.owner_input_id.clone(),
                    recipient_input_ids: witness.input_ids().cloned().collect(),
                    candidate_digest: candidate_digest.clone(),
                    completion_input_ids_digest: completion_input_ids_digest.clone(),
                    requires_session_checkpoint: *requires_session_checkpoint,
                };
                resolved = Some(projected);
            }
            resolved.ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: "checkpoint completion emitted no exact result authority".to_string(),
            })
        }
        mm::TerminalCompletionCorrelation::AbandonedInput => {
            let run_id = witness.batch_key.run_id().ok_or_else(|| {
                RuntimeDriverError::RecoveryCorruption {
                    reason: "abandoned completion has no exact run".to_string(),
                }
            })?;
            let candidate =
                owner
                    .candidate
                    .as_ref()
                    .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                        reason: "abandoned completion lost its canonical failure candidate"
                            .to_string(),
                    })?;
            let crate::input_state::RuntimeCompletionTerminalRecovery::MachineFailure {
                outcome,
                cause,
            } = candidate
                .runtime_completion_terminal_recovery()
                .map_err(|reason| RuntimeDriverError::RecoveryCorruption { reason })?
            else {
                return Err(RuntimeDriverError::RecoveryCorruption {
                    reason: "abandoned completion candidate is not a typed machine failure"
                        .to_string(),
                });
            };
            let shared = driver.shared_dsl_authority();
            let expected_recipients = witness
                .input_ids()
                .map(ToString::to_string)
                .collect::<std::collections::HashSet<_>>();
            let state = shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .state()
                .clone();
            let mut preview =
                mm::MeerkatMachineAuthority::recover_from_state(state).map_err(|error| {
                    RuntimeDriverError::RecoveryCorruption {
                        reason: crate::meerkat_machine::dsl_authority::map_error(
                            error,
                            "ResolveAbandonedCompletionResult preview",
                        ),
                    }
                })?;
            // Authorization selects a result without settling live authority.
            // Carry this exact generated input through the receipt bundle;
            // only a successful durable finalization may realize it.
            let receipt_commit_input = mm::MeerkatMachineInput::ResolveAbandonedCompletionResult {
                owner_input_id: witness.owner_input_id.to_string(),
                run_id: mm::RunId::from_domain(run_id),
                candidate_digest: witness.candidate_digest.clone(),
                completion_input_ids_digest: witness.completion_input_ids_digest.clone(),
                requires_session_checkpoint: witness.requires_session_checkpoint,
                has_interaction_terminal_outbox: witness.has_interaction_terminal_outbox,
                terminal_outcome: mm::TurnTerminalOutcome::from(outcome),
                terminal_cause_kind: mm::TurnTerminalCauseKind::from(cause),
                recipient_input_ids: expected_recipients.iter().cloned().collect(),
                finalization,
            };
            let transition =
                mm::MeerkatMachineMutator::apply(&mut preview, receipt_commit_input.clone())
                    .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                        reason: crate::meerkat_machine::dsl_authority::map_error(
                            error,
                            "ResolveAbandonedCompletionResult",
                        ),
                    })?;
            let mut resolved = None;
            for effect in transition.effects() {
                let mm::MeerkatMachineEffect::AbandonedCompletionResultResolved {
                    session_id,
                    agent_runtime_id,
                    fence_token,
                    runtime_generation,
                    runtime_epoch_id,
                    run_id: emitted_run,
                    owner_input_id,
                    candidate_digest,
                    completion_input_ids_digest,
                    recipient_input_ids,
                    requires_session_checkpoint,
                    result_class,
                    cleanup_outcome,
                } = effect
                else {
                    continue;
                };
                if emitted_run != &mm::RunId::from_domain(run_id)
                    || owner_input_id != &witness.owner_input_id.to_string()
                    || candidate_digest != &witness.candidate_digest
                    || completion_input_ids_digest != &witness.completion_input_ids_digest
                    || *requires_session_checkpoint != witness.requires_session_checkpoint
                    || recipient_input_ids.len() != expected_recipients.len()
                    || !recipient_input_ids
                        .iter()
                        .all(|input_id| expected_recipients.contains(input_id))
                    || resolved.is_some()
                {
                    return Err(RuntimeDriverError::RecoveryCorruption {
                        reason: "abandoned result effect changed its exact batch binding"
                            .to_string(),
                    });
                }
                let session_id = SessionId::parse(&session_id.0).map_err(|error| {
                    RuntimeDriverError::RecoveryCorruption {
                        reason: error.to_string(),
                    }
                })?;
                let mut projected = RuntimeCompletionResultAuthority::from_generated_effect(
                    session_id,
                    agent_runtime_id.clone(),
                    *fence_token,
                    *runtime_generation,
                    runtime_epoch_id.clone(),
                    Some(run_id.clone()),
                    finalization,
                    *result_class,
                    *cleanup_outcome,
                );
                projected.receipt_commit_input = Some(Box::new(receipt_commit_input.clone()));
                projected.correlation = RuntimeCompletionAuthorityCorrelation::AbandonedInput {
                    owner_input_id: witness.owner_input_id.clone(),
                    recipient_input_ids: witness.input_ids().cloned().collect(),
                    candidate_digest: candidate_digest.clone(),
                    completion_input_ids_digest: completion_input_ids_digest.clone(),
                    requires_session_checkpoint: *requires_session_checkpoint,
                };
                resolved = Some(projected);
            }
            resolved.ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                reason: "abandoned completion emitted no exact result authority".to_string(),
            })
        }
    }
}

fn runtime_completion_result_authority_from_effects(
    expected_run_id: Option<&crate::meerkat_machine::dsl::RunId>,
    expected_finalization: crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation,
    effects: &[crate::meerkat_machine::dsl::MeerkatMachineEffect],
) -> Result<RuntimeCompletionResultAuthority, RuntimeDriverError> {
    let mut resolved = None;
    for effect in effects {
        let crate::meerkat_machine::dsl::MeerkatMachineEffect::RuntimeCompletionResultResolved {
            session_id,
            agent_runtime_id,
            fence_token,
            runtime_generation,
            runtime_epoch_id,
            run_id,
            result_class,
            cleanup_outcome,
        } = effect
        else {
            continue;
        };
        if run_id.as_ref() != expected_run_id {
            continue;
        }
        let session_id = SessionId::parse(&session_id.0).map_err(|err| {
            RuntimeDriverError::Internal(format!(
                "generated runtime completion authority emitted invalid session id '{}': {err}",
                session_id.0
            ))
        })?;
        let run_id = run_id
            .as_ref()
            .map(|run_id| {
                run_id
                    .0
                    .parse::<uuid::Uuid>()
                    .map(RunId::from_uuid)
                    .map_err(|error| {
                        RuntimeDriverError::Internal(format!(
                            "generated runtime completion authority emitted invalid run id '{}': {error}",
                            run_id.0
                        ))
                    })
            })
            .transpose()?;
        if resolved
            .replace(RuntimeCompletionResultAuthority::from_generated_effect(
                session_id,
                agent_runtime_id.clone(),
                *fence_token,
                *runtime_generation,
                runtime_epoch_id.clone(),
                run_id,
                expected_finalization,
                *result_class,
                *cleanup_outcome,
            ))
            .is_some()
        {
            return Err(RuntimeDriverError::Internal(
                "generated runtime completion authority emitted multiple public results"
                    .to_string(),
            ));
        }
    }

    resolved.ok_or_else(|| {
        RuntimeDriverError::Internal(format!(
            "ResolveRuntimeCompletionResult emitted no RuntimeCompletionResultResolved effect for run {expected_run_id:?}"
        ))
    })
}

pub(crate) async fn machine_resolve_runtime_terminated_completion_result(
    driver: &SharedDriver,
) -> Result<RuntimeCompletionResultAuthority, RuntimeDriverError> {
    let driver = driver.lock().await;
    machine_resolve_runtime_completion_result(
        &driver,
        None,
        crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::RuntimeTerminated,
        crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
    )
}

/// Terminalize a failed runtime-loop run, disposing of its staged contributors
/// as the caller's typed disposition says, with one exception the machine
/// decides: a caller's `Replayed` is realized as `Refused` when the cause the
/// machine recorded with `RunFailed` is a refused request (see
/// `fail_runtime_loop_run_inner`).
///
/// Apart from that the disposition is the caller's because only the runtime
/// loop knows whether the executor answered (nothing in flight, replay repeats
/// nothing) or whether the loop concluded non-progress and dropped an `apply`
/// whose fate it cannot observe (replay could execute the instruction twice).
pub(crate) async fn fail_runtime_loop_run(
    driver: &SharedDriver,
    run_id: RunId,
    failure: CoreApplyFailureCause,
    contributor_disposition: FailedRunContributorDisposition,
) -> Result<(), RuntimeLoopRunFailError> {
    fail_runtime_loop_run_inner(
        driver,
        run_id,
        RuntimeLoopRunFailureContext {
            terminal_error: failure.message().to_owned(),
            runtime_apply_failure: Some(failure),
            machine_terminal_failure_observed: false,
            machine_terminal_error: None,
            terminal_failure_source: None,
            contributor_disposition,
            applied_terminal: None,
        },
    )
    .await
    .map(|_| ())
}

#[cfg(test)]
pub(crate) async fn fail_machine_run(
    driver: &SharedDriver,
    run_id: RunId,
    failure: super::MeerkatMachineRunFailure,
) -> Result<(), RuntimeLoopRunFailError> {
    let contributor_disposition = if failure.machine_terminal_failure_observed {
        FailedRunContributorDisposition::Consumed
    } else {
        FailedRunContributorDisposition::Replayed
    };
    fail_runtime_loop_run_inner(
        driver,
        run_id,
        RuntimeLoopRunFailureContext {
            terminal_error: failure.error,
            runtime_apply_failure: None,
            machine_terminal_failure_observed: failure.machine_terminal_failure_observed,
            machine_terminal_error: failure.machine_terminal_error,
            terminal_failure_source: failure.source,
            contributor_disposition,
            applied_terminal: None,
        },
    )
    .await
    .map(|_| ())
}

pub(crate) async fn commit_machine_terminal_run(
    driver: &SharedDriver,
    run_id: RunId,
    error: meerkat_core::TurnErrorMetadata,
    applied: MachineTerminalAppliedDraft,
) -> Result<Option<crate::store::PreparedRuntimeSessionCommitResult>, RuntimeLoopRunFailError> {
    let failure = super::MeerkatMachineRunFailure::from_machine_terminal_failure(error);
    fail_runtime_loop_run_inner(
        driver,
        run_id,
        RuntimeLoopRunFailureContext {
            terminal_error: failure.error,
            runtime_apply_failure: None,
            machine_terminal_failure_observed: failure.machine_terminal_failure_observed,
            machine_terminal_error: failure.machine_terminal_error,
            terminal_failure_source: failure.source,
            contributor_disposition: FailedRunContributorDisposition::Consumed,
            applied_terminal: Some(applied),
        },
    )
    .await
}

pub(crate) async fn cancel_runtime_loop_run(
    driver: &SharedDriver,
    run_id: RunId,
) -> Result<(), RuntimeLoopRunFailError> {
    let mut driver = driver.lock().await;
    let cancelled_run_id = run_id.clone();
    let staged_input_ids = machine_staged_contributors(&driver);
    // A cancellation abandons every input bound to the run, the ones a
    // resumed run's committed rounds already applied included.
    let contributing_input_ids =
        machine_ended_run_contributors(&driver, &cancelled_run_id, &staged_input_ids);
    machine_validate_run_cancelled(&driver, &cancelled_run_id, &contributing_input_ids)
        .map_err(RuntimeLoopRunFailError::Rejected)?;
    validate_terminal_completion_bound(&contributing_input_ids)
        .map_err(RuntimeLoopRunFailError::Rejected)?;
    let terminal_checkpoint = driver
        .begin_terminal_transition("cancelled_run_terminal_commit")
        .map_err(RuntimeLoopRunFailError::Rejected)?;
    let candidate = crate::input_state::InteractionTerminalCandidate::Cancelled;
    let completion_batch = match driver.stage_input_terminal_completion_batch(
        InteractionTerminalBatchScope::Run(&cancelled_run_id),
        &contributing_input_ids,
        candidate.clone(),
        false,
    ) {
        Ok(batch) => batch,
        Err(error) => {
            let error = driver.fail_terminal_transition(
                terminal_checkpoint,
                "cancelled_run_completion_batch_stage",
                error,
            );
            return Err(RuntimeLoopRunFailError::Rejected(error));
        }
    };
    let interaction_outboxes = match authorized_staged_directed_terminal_outboxes(
        &driver,
        &contributing_input_ids,
        &completion_batch,
    ) {
        Ok(outboxes) => outboxes,
        Err(error) => {
            let error = driver.fail_terminal_transition(
                terminal_checkpoint,
                "cancelled_run_terminal_outbox_authorization",
                error,
            );
            return Err(RuntimeLoopRunFailError::Rejected(error));
        }
    };
    if let Err(error) = driver.stage_interaction_terminal_outboxes(interaction_outboxes) {
        let error = driver.fail_terminal_transition(
            terminal_checkpoint,
            "cancelled_run_terminal_outbox_stage",
            error,
        );
        return Err(RuntimeLoopRunFailError::Rejected(error));
    }
    if let Err(err) = machine_apply_turn_run_cancelled(&mut driver, &cancelled_run_id) {
        let error = driver.fail_terminal_transition(
            terminal_checkpoint,
            "cancelled_run_turn_transition",
            err,
        );
        return Err(RuntimeLoopRunFailError::Rejected(error));
    }
    if let Err(err) = machine_apply_run_return_projection(
        &mut driver,
        &cancelled_run_id,
        RunReturnDisposition::Cancelled,
    ) {
        let error = RuntimeDriverError::Internal(format!(
            "failed to apply runtime return projection after cancellation: {err}"
        ));
        let error = driver.fail_terminal_transition(
            terminal_checkpoint,
            "cancelled_run_return_projection",
            error,
        );
        return Err(RuntimeLoopRunFailError::Rejected(error));
    }
    if let Err(run_err) = driver
        .machine_realize_run_cancelled(cancelled_run_id.clone(), contributing_input_ids)
        .await
    {
        let error = RuntimeDriverError::Internal(format!(
            "failed to record run-cancelled event: {run_err}"
        ));
        let error = driver.fail_terminal_transition(
            terminal_checkpoint,
            "cancelled_run_terminal_persist",
            error,
        );
        return Err(RuntimeLoopRunFailError::TerminalSnapshot(error));
    }
    if matches!(&*driver, DriverEntry::Persistent(_)) {
        driver.sync_control_projection_from_dsl_authority();
    }
    terminal_checkpoint.complete();
    Ok(())
}

fn machine_terminal_carrier_validation_failed(reason: impl Into<String>) -> RuntimeDriverError {
    RuntimeDriverError::ValidationFailed {
        reason: reason.into(),
    }
}

/// Validate every executor-provided failed-but-applied witness against the
/// generated outer-machine state before any live or durable mutation occurs.
///
/// A compliant executor reaches the failed turn through its shared
/// `TurnStateHandle`, so the outer machine already owns the exact terminal
/// outcome/cause and session identity. An executor that bypasses that authority
/// cannot mint a `MachineTerminalFailure` carrier after the fact.
fn validate_machine_terminal_applied_commit(
    driver: &DriverEntry,
    failed_run_id: &RunId,
    contributing_input_ids: &[InputId],
    error: &meerkat_core::TurnErrorMetadata,
    applied: MachineTerminalAppliedDraft,
) -> Result<MachineTerminalAppliedCommit, RuntimeDriverError> {
    if !error.terminal {
        return Err(machine_terminal_carrier_validation_failed(
            "machine-terminal metadata was not marked terminal",
        ));
    }
    let outcome = error.outcome.ok_or_else(|| {
        machine_terminal_carrier_validation_failed(
            "machine-terminal metadata omitted its terminal outcome",
        )
    })?;
    if !error.kind.is_specific_failure_cause() {
        return Err(machine_terminal_carrier_validation_failed(
            "machine-terminal metadata used a nonspecific failure cause",
        ));
    }

    let (
        owner_session_id,
        generated_run_id,
        generated_turn_phase,
        generated_terminal_run_id,
        generated_terminal_outcome,
        generated_terminal_cause_kind,
    ) = {
        let authority = driver.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = authority.state();
        (
            state.session_id.clone(),
            state.current_run_id.clone(),
            state.turn_phase,
            state.turn_terminal_run_id.clone(),
            state.terminal_outcome,
            state.terminal_cause_kind,
        )
    };
    if generated_run_id.as_ref()
        != Some(&crate::meerkat_machine::dsl::RunId::from_domain(
            failed_run_id,
        ))
    {
        return Err(machine_terminal_carrier_validation_failed(format!(
            "machine-terminal carrier run {failed_run_id} did not match generated current run"
        )));
    }
    if generated_turn_phase != crate::meerkat_machine::dsl::TurnPhase::Failed {
        return Err(machine_terminal_carrier_validation_failed(
            "machine-terminal carrier lacked a generated failed turn",
        ));
    }
    if generated_terminal_run_id.as_ref()
        != Some(&crate::meerkat_machine::dsl::RunId::from_domain(
            failed_run_id,
        ))
    {
        return Err(machine_terminal_carrier_validation_failed(
            "machine-terminal carrier did not match the generated terminal run witness",
        ));
    }
    let expected_outcome = crate::meerkat_machine::dsl::TurnTerminalOutcome::from(outcome);
    if generated_terminal_outcome != Some(expected_outcome) {
        return Err(machine_terminal_carrier_validation_failed(format!(
            "machine-terminal outcome {outcome:?} did not match generated terminal outcome {generated_terminal_outcome:?}"
        )));
    }
    let expected_cause = crate::meerkat_machine::dsl::TurnTerminalCauseKind::from(error.kind);
    if generated_terminal_cause_kind != Some(expected_cause) {
        return Err(machine_terminal_carrier_validation_failed(format!(
            "machine-terminal cause {:?} did not match generated terminal cause {generated_terminal_cause_kind:?}",
            error.kind
        )));
    }

    let owner_session_id = owner_session_id
        .ok_or_else(|| {
            machine_terminal_carrier_validation_failed(
                "machine-terminal carrier lacked generated session ownership",
            )
        })
        .and_then(|session_id| {
            SessionId::parse(&session_id.0).map_err(|parse_error| {
                machine_terminal_carrier_validation_failed(format!(
                    "generated machine session identity was invalid: {parse_error}"
                ))
            })
        })?;
    let (committed_session_id, committed_message_count, expected_digest) =
        sealed_session_boundary_facts(&applied.session).map_err(|reason| {
            machine_terminal_carrier_validation_failed(format!("machine-terminal {reason}"))
        })?;
    if committed_session_id != owner_session_id {
        return Err(machine_terminal_carrier_validation_failed(format!(
            "machine-terminal session owner mismatch: generated {owner_session_id}, boundary {committed_session_id}",
        )));
    }

    let receipt = applied
        .receipt
        .into_sequenced(driver.terminal_boundary_sequence(failed_run_id)?);
    machine_validate_run_commit_receipt(driver, failed_run_id, contributing_input_ids, &receipt)?;
    if receipt.message_count != committed_message_count {
        return Err(machine_terminal_carrier_validation_failed(format!(
            "machine-terminal receipt message count {} did not match boundary message count {committed_message_count}",
            receipt.message_count
        )));
    }
    match receipt.conversation_digest.as_deref() {
        Some(actual_digest) if actual_digest == expected_digest => {}
        Some(actual_digest) => {
            return Err(machine_terminal_carrier_validation_failed(format!(
                "machine-terminal receipt digest {actual_digest} did not match session digest {expected_digest}"
            )));
        }
        None => {
            return Err(machine_terminal_carrier_validation_failed(
                "machine-terminal receipt omitted the required SHA-256 session digest",
            ));
        }
    }

    Ok(MachineTerminalAppliedCommit {
        receipt,
        session: applied.session,
        owner_session_id,
    })
}

struct RuntimeLoopRunFailureContext {
    terminal_error: String,
    runtime_apply_failure: Option<CoreApplyFailureCause>,
    machine_terminal_failure_observed: bool,
    machine_terminal_error: Option<meerkat_core::TurnErrorMetadata>,
    terminal_failure_source: Option<crate::meerkat_machine::dsl::RunFailureSourceKind>,
    contributor_disposition: FailedRunContributorDisposition,
    applied_terminal: Option<MachineTerminalAppliedDraft>,
}

async fn fail_runtime_loop_run_inner(
    driver: &SharedDriver,
    run_id: RunId,
    failure: RuntimeLoopRunFailureContext,
) -> Result<Option<crate::store::PreparedRuntimeSessionCommitResult>, RuntimeLoopRunFailError> {
    let RuntimeLoopRunFailureContext {
        terminal_error,
        runtime_apply_failure,
        machine_terminal_failure_observed,
        machine_terminal_error,
        terminal_failure_source,
        contributor_disposition,
        applied_terminal,
    } = failure;
    let mut driver = driver.lock().await;
    let failed_run_id = run_id.clone();
    let staged_input_ids = machine_staged_contributors(&driver);
    // Every disposition disposes of every input bound to the run, the ones a
    // resumed run's committed rounds already applied included.
    let contributing_input_ids =
        machine_ended_run_contributors(&driver, &failed_run_id, &staged_input_ids);
    machine_validate_run_failed(&driver, &failed_run_id, &contributing_input_ids)
        .map_err(RuntimeLoopRunFailError::Rejected)?;
    if machine_terminal_failure_observed != machine_terminal_error.is_some() {
        return Err(RuntimeLoopRunFailError::Rejected(
            RuntimeDriverError::ValidationFailed {
                reason: "machine-terminal failure observation and typed completion error disagreed"
                    .to_string(),
            },
        ));
    }
    // Consumed asserts the contributors were applied, which only a
    // machine-terminal failure witnesses. Fail closed rather than let a caller
    // consume inputs no turn ever touched, or replay ones a turn did.
    if machine_terminal_failure_observed
        != matches!(
            contributor_disposition,
            FailedRunContributorDisposition::Consumed
        )
    {
        return Err(RuntimeLoopRunFailError::Rejected(
            RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "machine-terminal failure observation and contributor disposition {} disagreed",
                    contributor_disposition.as_str()
                ),
            },
        ));
    }
    let prepared_applied_commit = match (machine_terminal_error.as_ref(), applied_terminal) {
        (Some(error), Some(applied)) => Some(
            validate_machine_terminal_applied_commit(
                &driver,
                &failed_run_id,
                &contributing_input_ids,
                error,
                applied,
            )
            .map_err(RuntimeLoopRunFailError::Rejected)?,
        ),
        (Some(_), None) => {
            return Err(RuntimeLoopRunFailError::Rejected(
                machine_terminal_carrier_validation_failed(
                    "machine-terminal failure must use the failed-but-applied output carrier",
                ),
            ));
        }
        (None, Some(_)) => {
            return Err(RuntimeLoopRunFailError::Rejected(
                machine_terminal_carrier_validation_failed(
                    "failed-but-applied commit lacked machine-terminal metadata",
                ),
            ));
        }
        (None, None) => None,
    };
    validate_terminal_completion_bound(&contributing_input_ids)
        .map_err(RuntimeLoopRunFailError::Rejected)?;
    let terminal_checkpoint = driver
        .begin_terminal_transition("failed_run_terminal_commit")
        .map_err(RuntimeLoopRunFailError::Rejected)?;
    let mut applied_commit = None;
    if let Some(error) = machine_terminal_error.as_ref() {
        let candidate = crate::input_state::InteractionTerminalCandidate::MachineTerminalFailure {
            error: error.clone(),
        };
        let completion_batch = match driver.stage_input_terminal_completion_batch(
            InteractionTerminalBatchScope::Run(&failed_run_id),
            &contributing_input_ids,
            candidate,
            true,
        ) {
            Ok(batch) => batch,
            Err(stage_error) => {
                let error = driver.fail_terminal_transition(
                    terminal_checkpoint,
                    "failed_run_completion_batch_stage",
                    stage_error,
                );
                return Err(RuntimeLoopRunFailError::Rejected(error));
            }
        };
        let interaction_outboxes = match authorized_staged_directed_terminal_outboxes(
            &driver,
            &contributing_input_ids,
            &completion_batch,
        ) {
            Ok(outboxes) => outboxes,
            Err(error) => {
                let error = driver.fail_terminal_transition(
                    terminal_checkpoint,
                    "failed_run_terminal_outbox_authorization",
                    error,
                );
                return Err(RuntimeLoopRunFailError::Rejected(error));
            }
        };
        if let Err(error) = driver.stage_interaction_terminal_outboxes(interaction_outboxes) {
            let error = driver.fail_terminal_transition(
                terminal_checkpoint,
                "failed_run_terminal_outbox_stage",
                error,
            );
            return Err(RuntimeLoopRunFailError::Rejected(error));
        }
        let terminal_boundary_sequence = match prepared_applied_commit.as_ref() {
            Some(commit) => commit.receipt.sequence,
            None => {
                let error = driver.fail_terminal_transition(
                    terminal_checkpoint,
                    "failed_run_terminal_boundary_sequence",
                    RuntimeDriverError::Internal(
                        "machine-terminal failure lost its prepared boundary sequence".to_string(),
                    ),
                );
                return Err(RuntimeLoopRunFailError::Rejected(error));
            }
        };
        if let Err(error) = driver
            .machine_commit_terminal_boundary_sequence(&failed_run_id, terminal_boundary_sequence)
        {
            let error = driver.fail_terminal_transition(
                terminal_checkpoint,
                "failed_run_terminal_boundary_sequence",
                error,
            );
            return Err(RuntimeLoopRunFailError::Rejected(error));
        }
        if let Err(error) = driver.machine_realize_terminal_failure_applied_in_memory(
            &failed_run_id,
            &contributing_input_ids,
        ) {
            let error = driver.fail_terminal_transition(
                terminal_checkpoint,
                "failed_run_applied_terminal_realization",
                error,
            );
            return Err(RuntimeLoopRunFailError::Rejected(error));
        }
        if let Some(commit) = prepared_applied_commit {
            if commit.receipt.sequence != driver.run_boundary_sequence(&failed_run_id) {
                let error = RuntimeDriverError::ValidationFailed {
                    reason: "machine-terminal boundary sequence changed during commit".to_string(),
                };
                let error = driver.fail_terminal_transition(
                    terminal_checkpoint,
                    "failed_run_boundary_sequence_validation",
                    error,
                );
                return Err(RuntimeLoopRunFailError::Rejected(error));
            }
            applied_commit = Some(commit);
        }
    }
    let run_failed_effects = match machine_apply_turn_run_failed(
        &mut driver,
        &failed_run_id,
        &terminal_error,
        runtime_apply_failure.as_ref(),
        machine_terminal_failure_observed,
        terminal_failure_source,
    ) {
        Ok(effects) => effects,
        Err(err) => {
            let error = driver.fail_terminal_transition(
                terminal_checkpoint,
                "failed_run_turn_transition",
                err,
            );
            return Err(RuntimeLoopRunFailError::Rejected(error));
        }
    };
    // A refused request's end is the machine's fact, not the caller's.
    // `RunFailed` has just recorded this run's apply failure cause: when it
    // is `RequestRefused` (the request was refused with nothing applied),
    // the contributors the caller handed over as replayable end with the
    // run instead, because a replay would only be refused again. No caller
    // chooses this from the error.
    let contributor_disposition = if contributor_disposition
        == FailedRunContributorDisposition::Replayed
        && machine_recorded_refused_request(&driver)
    {
        FailedRunContributorDisposition::Refused
    } else {
        contributor_disposition
    };
    let replay_plan = machine_build_replay_plan(&driver, &contributing_input_ids, "RunFailed");
    if let Err(err) = machine_apply_run_return_projection(
        &mut driver,
        &failed_run_id,
        RunReturnDisposition::Failed,
    ) {
        let error = RuntimeDriverError::Internal(format!(
            "failed to apply runtime return projection after failure: {err}"
        ));
        let error = driver.fail_terminal_transition(
            terminal_checkpoint,
            "failed_run_return_projection",
            error,
        );
        return Err(RuntimeLoopRunFailError::Rejected(error));
    }
    let persistence = match driver
        .machine_realize_run_failed(MachineRunFailureRealization {
            run_id: failed_run_id.clone(),
            contributing_input_ids,
            replay_plan,
            terminal_error,
            runtime_apply_failure,
            contributor_disposition,
            applied_commit,
        })
        .await
    {
        Ok(persistence) => persistence,
        Err(run_err) => {
            let error = RuntimeDriverError::Internal(format!(
                "failed to record run-failed event: {run_err}"
            ));
            let error = driver.fail_terminal_transition(
                terminal_checkpoint,
                "failed_run_terminal_persist",
                error,
            );
            return Err(RuntimeLoopRunFailError::TerminalSnapshot(error));
        }
    };
    driver.absorb_post_admission_effects(&run_failed_effects);
    if matches!(&*driver, DriverEntry::Persistent(_)) {
        driver.sync_control_projection_from_dsl_authority();
    }
    terminal_checkpoint.complete();
    Ok(persistence)
}

#[cfg(test)]
mod run_failed_cause_tests {
    use super::*;

    fn running_driver(run_id: &RunId) -> DriverEntry {
        let mut driver = crate::driver::ephemeral::EphemeralRuntimeDriver::new(
            LogicalRuntimeId::for_session(&SessionId::new()),
        );
        driver
            .contract_begin_run_authority(run_id.clone())
            .expect("test run must start through generated authority");
        DriverEntry::Ephemeral(driver)
    }

    fn assert_runtime_completion_authority(
        authority: RuntimeCompletionResultAuthority,
        expected_class: crate::meerkat_machine::dsl::RuntimeCompletionResultClass,
        expected_cleanup: crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome,
    ) {
        let attempt = authority.begin_surface_resolution();
        assert_eq!(attempt.class(), expected_class);
        let realized = attempt.realize();
        assert_eq!(realized.cleanup_observation(), expected_cleanup);
    }

    #[test]
    fn service_turn_terminal_validation_rejects_outcome_cause_mismatches() {
        use crate::meerkat_machine::dsl::{
            TurnPhase, TurnTerminalCauseKind as Cause, TurnTerminalOutcome as Outcome,
        };

        let coherent = [
            (TurnPhase::Completed, Some(Outcome::Completed), None),
            (
                TurnPhase::Failed,
                Some(Outcome::BudgetExhausted),
                Some(Cause::BudgetExhausted),
            ),
            (
                TurnPhase::Failed,
                Some(Outcome::TimeBudgetExceeded),
                Some(Cause::TimeBudgetExceeded),
            ),
            (
                TurnPhase::Failed,
                Some(Outcome::StructuredOutputValidationFailed),
                Some(Cause::StructuredOutputValidationFailed),
            ),
            (
                TurnPhase::Failed,
                Some(Outcome::Failed),
                Some(Cause::LlmFailure),
            ),
        ];
        for (phase, outcome, cause) in coherent {
            assert!(
                service_turn_terminal_is_coherent(phase, outcome, cause),
                "coherent terminal was rejected: phase={phase:?}, outcome={outcome:?}, cause={cause:?}"
            );
        }

        let mismatched = [
            (
                TurnPhase::Completed,
                Some(Outcome::Completed),
                Some(Cause::FatalFailure),
            ),
            (TurnPhase::Completed, Some(Outcome::Failed), None),
            (
                TurnPhase::Failed,
                Some(Outcome::BudgetExhausted),
                Some(Cause::TimeBudgetExceeded),
            ),
            (
                TurnPhase::Failed,
                Some(Outcome::Failed),
                Some(Cause::BudgetExhausted),
            ),
            (
                TurnPhase::Failed,
                Some(Outcome::StructuredOutputValidationFailed),
                Some(Cause::LlmFailure),
            ),
            (TurnPhase::Failed, None, Some(Cause::LlmFailure)),
            (
                TurnPhase::Failed,
                Some(Outcome::Failed),
                Some(Cause::Unknown),
            ),
        ];
        for (phase, outcome, cause) in mismatched {
            assert!(
                !service_turn_terminal_is_coherent(phase, outcome, cause),
                "mismatched terminal was accepted: phase={phase:?}, outcome={outcome:?}, cause={cause:?}"
            );
        }
    }

    #[test]
    fn runtime_completion_result_authority_classifies_success_result() {
        let run_id = RunId::new();
        let mut driver = running_driver(&run_id);
        machine_apply_turn_run_completed(&mut driver, &run_id)
            .expect("completion fact should be machine-owned");

        let class = machine_resolve_runtime_completion_result(
            &driver,
            Some(&run_id),
            crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::RunResult,
            crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
        )
        .expect("generated completion result authority should resolve");

        assert_runtime_completion_authority(
            class,
            crate::meerkat_machine::dsl::RuntimeCompletionResultClass::Completed,
            crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome::Completed,
        );
    }

    #[test]
    fn runtime_completion_result_authority_classifies_finalization_failure_with_result() {
        let run_id = RunId::new();
        let mut driver = running_driver(&run_id);
        machine_apply_turn_run_completed(&mut driver, &run_id)
            .expect("completion fact should be machine-owned");

        let class = machine_resolve_runtime_completion_result(
            &driver,
            Some(&run_id),
            crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::RunResult,
            crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Failed,
        )
        .expect("generated completion result authority should resolve");

        assert_runtime_completion_authority(
            class,
            crate::meerkat_machine::dsl::RuntimeCompletionResultClass::CompletedWithFinalizationFailure,
            crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome::FinalizationFailed,
        );
    }

    #[test]
    fn recovered_observed_phase_is_a_total_identity_projection_not_an_authority_step() {
        // `recovered_observed_phase` must remain a mechanical 1:1 boundary
        // type-translation from the durable runtime seed phase onto the DSL's
        // `RecoveredInputObservedPhase` — it must not collapse, infer, or
        // normalize any phase (that authority lives in
        // `NormalizeRecoveredInputLifecycle`). Every runtime phase variant maps
        // to its same-named observed-phase variant.
        use crate::meerkat_machine::dsl::RecoveredInputObservedPhase as Observed;
        let cases = [
            (InputLifecycleState::Accepted, Observed::Accepted),
            (InputLifecycleState::Queued, Observed::Queued),
            (InputLifecycleState::Staged, Observed::Staged),
            (InputLifecycleState::Applied, Observed::Applied),
            (
                InputLifecycleState::AppliedPendingConsumption,
                Observed::AppliedPendingConsumption,
            ),
            (InputLifecycleState::Consumed, Observed::Consumed),
            (InputLifecycleState::Superseded, Observed::Superseded),
            (InputLifecycleState::Coalesced, Observed::Coalesced),
            (InputLifecycleState::Abandoned, Observed::Abandoned),
        ];
        for (phase, expected) in cases {
            assert_eq!(
                recovered_observed_phase(phase),
                expected,
                "recovered_observed_phase must project {phase:?} onto its same-named observed phase without reclassification",
            );
        }
    }

    #[test]
    fn runtime_completion_result_authority_classifies_finalization_failure_without_result() {
        let run_id = RunId::new();
        let mut driver = running_driver(&run_id);
        machine_apply_turn_run_completed(&mut driver, &run_id)
            .expect("completion fact should be machine-owned");

        let class = machine_resolve_runtime_completion_result(
            &driver,
            Some(&run_id),
            crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::NoResult,
            crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Failed,
        )
        .expect("generated completion result authority should resolve");

        assert_runtime_completion_authority(
            class,
            crate::meerkat_machine::dsl::RuntimeCompletionResultClass::AbandonedWithError,
            crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome::RuntimeApplyFailed,
        );
    }

    #[test]
    fn runtime_completion_result_authority_classifies_machine_terminal_commit_failure() {
        let run_id = RunId::new();
        let driver = running_driver(&run_id);

        let class = machine_resolve_runtime_completion_result(
            &driver,
            Some(&run_id),
            crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::MachineTerminal,
            crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Failed,
        )
        .expect("failed machine-terminal commit should retain generated completion authority");

        assert_runtime_completion_authority(
            class,
            crate::meerkat_machine::dsl::RuntimeCompletionResultClass::AbandonedWithError,
            crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome::RuntimeApplyFailed,
        );
    }

    #[test]
    fn runtime_completion_result_authority_classifies_machine_cancellation() {
        let run_id = RunId::new();
        let mut driver = running_driver(&run_id);
        machine_apply_turn_run_cancelled(&mut driver, &run_id)
            .expect("cancellation fact should be machine-owned");

        let class = machine_resolve_runtime_completion_result(
            &driver,
            Some(&run_id),
            crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::MachineTerminal,
            crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
        )
        .expect("generated completion result authority should resolve");

        assert_runtime_completion_authority(
            class,
            crate::meerkat_machine::dsl::RuntimeCompletionResultClass::Cancelled,
            crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome::Cancelled,
        );
    }

    #[test]
    fn runtime_completion_result_authority_classifies_runtime_terminated_without_run() {
        let run_id = RunId::new();
        let driver = running_driver(&run_id);

        let class = machine_resolve_runtime_completion_result(
            &driver,
            None,
            crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::RuntimeTerminated,
            crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
        )
        .expect("generated completion result authority should resolve");

        assert_runtime_completion_authority(
            class,
            crate::meerkat_machine::dsl::RuntimeCompletionResultClass::RuntimeTerminated,
            crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome::RuntimeTerminated,
        );
    }

    #[test]
    fn runtime_completion_result_authority_rejects_unowned_run_id() {
        let run_id = RunId::new();
        let other_run_id = RunId::new();
        let mut driver = running_driver(&run_id);
        machine_apply_turn_run_completed(&mut driver, &run_id)
            .expect("completion fact should be machine-owned");

        let err = machine_resolve_runtime_completion_result(
            &driver,
            Some(&other_run_id),
            crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::RunResult,
            crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
        )
        .expect_err("generated completion result authority should reject mismatched run");

        assert!(format!("{err}").contains("ResolveRuntimeCompletionResult"));
    }

    #[test]
    fn run_failed_without_runtime_apply_cause_uses_fatal_terminal_cause() {
        let run_id = RunId::new();
        let mut driver = running_driver(&run_id);

        machine_apply_turn_run_failed(&mut driver, &run_id, "legacy failure", None, false, None)
            .expect("legacy run failure should apply");

        let authority = driver.shared_dsl_authority();
        let auth = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(
            auth.state().terminal_cause_kind,
            Some(crate::meerkat_machine::dsl::TurnTerminalCauseKind::FatalFailure)
        );
        assert_eq!(
            auth.state().terminal_outcome,
            Some(crate::meerkat_machine::dsl::TurnTerminalOutcome::Failed)
        );
        assert_eq!(auth.state().last_runtime_apply_failure_cause, None);
        assert_eq!(auth.state().last_runtime_apply_failure_message, None);
    }

    #[test]
    fn direct_run_failure_display_message_does_not_classify_terminal_cause() {
        let run_id = RunId::new();
        let mut driver = running_driver(&run_id);

        machine_apply_turn_run_failed(
            &mut driver,
            &run_id,
            "runtime apply failure: display-only text",
            None,
            false,
            None,
        )
        .expect("legacy run failure should apply");

        let authority = driver.shared_dsl_authority();
        let auth = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(
            auth.state().terminal_cause_kind,
            Some(crate::meerkat_machine::dsl::TurnTerminalCauseKind::FatalFailure)
        );
        assert_eq!(
            auth.state().terminal_outcome,
            Some(crate::meerkat_machine::dsl::TurnTerminalOutcome::Failed)
        );
        assert_eq!(auth.state().last_runtime_apply_failure_cause, None);
        assert_eq!(auth.state().last_runtime_apply_failure_message, None);
    }

    #[test]
    fn run_failed_with_runtime_apply_cause_uses_runtime_apply_terminal_cause() {
        let run_id = RunId::new();
        let mut driver = running_driver(&run_id);
        let failure = CoreApplyFailureCause::runtime_turn("runtime apply failed");

        machine_apply_turn_run_failed(
            &mut driver,
            &run_id,
            failure.message(),
            Some(&failure),
            false,
            None,
        )
        .expect("runtime apply failure should apply");

        let authority = driver.shared_dsl_authority();
        let auth = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(
            auth.state().terminal_cause_kind,
            Some(crate::meerkat_machine::dsl::TurnTerminalCauseKind::RuntimeApplyFailure)
        );
        assert_eq!(
            auth.state().terminal_outcome,
            Some(crate::meerkat_machine::dsl::TurnTerminalOutcome::Failed)
        );
        assert_eq!(
            auth.state().last_runtime_apply_failure_cause,
            Some(crate::meerkat_machine::dsl::RuntimeApplyFailureCause::RuntimeTurn)
        );
        assert_eq!(
            auth.state().last_runtime_apply_failure_message.as_deref(),
            Some("runtime apply failed")
        );
        drop(auth);

        let class = machine_resolve_runtime_completion_result(
            &driver,
            Some(&run_id),
            crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::MachineTerminal,
            crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
        )
        .expect("generated completion result authority should resolve runtime apply failure");
        assert_runtime_completion_authority(
            class,
            crate::meerkat_machine::dsl::RuntimeCompletionResultClass::AbandonedWithError,
            crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome::RuntimeApplyFailed,
        );
    }

    #[test]
    fn run_failed_rejects_machine_terminal_observation_without_generated_terminal_state() {
        let run_id = RunId::new();
        let mut driver = running_driver(&run_id);

        let err = machine_apply_turn_run_failed(
            &mut driver,
            &run_id,
            "caller supplied terminal failure",
            None,
            true,
            None,
        )
        .expect_err("machine terminal handoff without generated terminal state must fail closed");

        assert!(
            err.to_string().contains("guard rejected transition"),
            "unexpected machine terminal handoff error: {err}"
        );
        let authority = driver.shared_dsl_authority();
        let auth = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(auth.state().terminal_outcome, None);
        assert_eq!(auth.state().terminal_cause_kind, None);
    }

    #[test]
    fn run_failed_preserves_existing_generated_terminal_state_for_machine_terminal_observation() {
        let run_id = RunId::new();
        let mut driver = running_driver(&run_id);

        {
            let authority = driver.shared_dsl_authority();
            let mut auth = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                &mut *auth,
                crate::meerkat_machine::dsl::MeerkatMachineInput::BudgetExhausted {
                    run_id: crate::meerkat_machine::dsl::RunId::from_domain(&run_id),
                },
            )
            .expect("budget terminal should apply");
        }

        machine_apply_turn_run_failed(
            &mut driver,
            &run_id,
            "machine-observed terminal failure",
            None,
            true,
            None,
        )
        .expect("machine terminal handoff should preserve generated terminal state");

        let authority = driver.shared_dsl_authority();
        let auth = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(
            auth.state().terminal_outcome,
            Some(crate::meerkat_machine::dsl::TurnTerminalOutcome::BudgetExhausted)
        );
        assert_eq!(
            auth.state().terminal_cause_kind,
            Some(crate::meerkat_machine::dsl::TurnTerminalCauseKind::BudgetExhausted)
        );
        assert_eq!(auth.state().last_runtime_apply_failure_cause, None);
        assert_eq!(auth.state().last_runtime_apply_failure_message, None);
    }

    #[test]
    fn run_failed_rejects_when_generated_authority_is_absent() {
        let run_id = RunId::new();
        let other_run_id = RunId::new();
        let mut driver = running_driver(&other_run_id);

        let err =
            machine_apply_turn_run_failed(&mut driver, &run_id, "stale failure", None, false, None)
                .expect_err("stale run failure must not be treated as generated authority");

        assert!(
            err.to_string()
                .contains("generated RunFailed authority absent"),
            "unexpected stale RunFailed error: {err}"
        );
        let authority = driver.shared_dsl_authority();
        let auth = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(auth.state().terminal_outcome, None);
        assert_eq!(auth.state().terminal_cause_kind, None);
    }

    #[test]
    fn run_cancelled_rejects_when_generated_authority_is_absent() {
        let run_id = RunId::new();
        let other_run_id = RunId::new();
        let mut driver = running_driver(&other_run_id);

        let err = machine_apply_turn_run_cancelled(&mut driver, &run_id)
            .expect_err("stale cancellation must not be treated as generated authority");

        assert!(
            err.to_string()
                .contains("generated RunCancelled authority absent"),
            "unexpected stale RunCancelled error: {err}"
        );
        let authority = driver.shared_dsl_authority();
        let auth = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(auth.state().terminal_outcome, None);
        assert_eq!(auth.state().terminal_cause_kind, None);
    }

    fn witness(
        turn_phase: crate::meerkat_machine::dsl::TurnPhase,
        outcome: crate::meerkat_machine::dsl::TurnTerminalOutcome,
        cause: crate::meerkat_machine::dsl::TurnTerminalCauseKind,
        terminal_run: Option<&RunId>,
    ) -> TurnTerminalWitness {
        TurnTerminalWitness {
            turn_phase,
            terminal_outcome: Some(outcome),
            terminal_cause_kind: Some(cause),
            turn_terminal_run_id: terminal_run.map(crate::meerkat_machine::dsl::RunId::from_domain),
        }
    }

    #[test]
    fn run_commit_accepts_only_the_coherent_budget_terminal_of_this_run() {
        use crate::meerkat_machine::dsl::{
            TurnPhase, TurnTerminalCauseKind as Cause, TurnTerminalOutcome as Outcome,
        };

        let run_id = RunId::new();
        let other_run = RunId::new();
        let dsl_run = crate::meerkat_machine::dsl::RunId::from_domain(&run_id);
        let coherent = witness(
            TurnPhase::Failed,
            Outcome::BudgetExhausted,
            Cause::BudgetExhausted,
            Some(&run_id),
        );
        assert_eq!(
            runtime_loop_commit_outcome(&coherent, Some(Outcome::BudgetExhausted), &dsl_run),
            Some(Outcome::BudgetExhausted)
        );

        // Ordinary completion is unchanged.
        let open = TurnTerminalWitness {
            turn_phase: TurnPhase::ApplyingPrimitive,
            terminal_outcome: None,
            terminal_cause_kind: None,
            turn_terminal_run_id: None,
        };
        assert_eq!(
            runtime_loop_commit_outcome(&open, Some(Outcome::Completed), &dsl_run),
            Some(Outcome::Completed)
        );

        let incoherent = [
            // Another cause with the budget outcome.
            witness(
                TurnPhase::Failed,
                Outcome::BudgetExhausted,
                Cause::FatalFailure,
                Some(&run_id),
            ),
            // The budget terminal of another run.
            witness(
                TurnPhase::Failed,
                Outcome::BudgetExhausted,
                Cause::BudgetExhausted,
                Some(&other_run),
            ),
            // No terminal-run witness at all.
            witness(
                TurnPhase::Failed,
                Outcome::BudgetExhausted,
                Cause::BudgetExhausted,
                None,
            ),
            // Not a failed turn phase.
            witness(
                TurnPhase::Completed,
                Outcome::BudgetExhausted,
                Cause::BudgetExhausted,
                Some(&run_id),
            ),
        ];
        for before in &incoherent {
            assert_eq!(
                runtime_loop_commit_outcome(before, Some(Outcome::BudgetExhausted), &dsl_run),
                None,
                "{before:?}"
            );
        }

        // Every other non-Completed outcome keeps the refusal.
        let time_budget = witness(
            TurnPhase::Failed,
            Outcome::TimeBudgetExceeded,
            Cause::TimeBudgetExceeded,
            Some(&run_id),
        );
        for after in [
            Some(Outcome::TimeBudgetExceeded),
            Some(Outcome::Failed),
            Some(Outcome::Cancelled),
            None,
        ] {
            assert_eq!(
                runtime_loop_commit_outcome(&time_budget, after, &dsl_run),
                None,
                "{after:?}"
            );
            assert_eq!(
                runtime_loop_commit_outcome(&coherent, after, &dsl_run),
                None,
                "{after:?}"
            );
        }
    }

    #[test]
    fn budget_commit_carries_its_own_effect_obligation() {
        use crate::meerkat_machine::dsl::TurnTerminalOutcome as Outcome;

        let run_id = RunId::new();
        let budget =
            RuntimeLoopRunCommitEffectObligation::for_outcome(&run_id, Outcome::BudgetExhausted);
        assert!(
            budget
                .iter()
                .any(|o| o.is_satisfied_by(&run_id, RuntimeLoopRunCommitEffect::BudgetExhausted))
        );
        assert!(
            !budget
                .iter()
                .any(|o| o.is_satisfied_by(&run_id, RuntimeLoopRunCommitEffect::Completed))
        );
        assert!(!budget.iter().any(|o| {
            o.is_satisfied_by(&RunId::new(), RuntimeLoopRunCommitEffect::BudgetExhausted)
        }));
        for (outcome, effect) in [
            (Outcome::Completed, RuntimeLoopRunCommitEffect::Completed),
            (Outcome::Cancelled, RuntimeLoopRunCommitEffect::Cancelled),
            (
                Outcome::TimeBudgetExceeded,
                RuntimeLoopRunCommitEffect::Failed,
            ),
            (Outcome::Failed, RuntimeLoopRunCommitEffect::Failed),
        ] {
            assert!(
                RuntimeLoopRunCommitEffectObligation::for_outcome(&run_id, outcome)
                    .iter()
                    .any(|o| o.is_satisfied_by(&run_id, effect)),
                "{outcome:?}"
            );
        }
    }

    #[test]
    fn run_completed_preserves_existing_machine_terminal_outcome() {
        let run_id = RunId::new();
        let mut driver = running_driver(&run_id);

        {
            let authority = driver.shared_dsl_authority();
            let mut auth = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                &mut *auth,
                crate::meerkat_machine::dsl::MeerkatMachineInput::BudgetExhausted {
                    run_id: crate::meerkat_machine::dsl::RunId::from_domain(&run_id),
                },
            )
            .expect("budget terminal should apply");
        }

        machine_apply_turn_run_completed(&mut driver, &run_id)
            .expect("durable commit completion should not overwrite terminal evidence");

        let authority = driver.shared_dsl_authority();
        let auth = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(
            auth.state().turn_phase,
            crate::meerkat_machine::dsl::TurnPhase::Failed
        );
        assert_eq!(
            auth.state().terminal_outcome,
            Some(crate::meerkat_machine::dsl::TurnTerminalOutcome::BudgetExhausted)
        );
        assert_eq!(
            auth.state().terminal_cause_kind,
            Some(crate::meerkat_machine::dsl::TurnTerminalCauseKind::BudgetExhausted)
        );
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    use crate::policy::{
        ApplyMode, ConsumePoint, DrainPolicy, QueueMode, RoutingDisposition, WakeMode,
    };

    fn policy(apply_mode: ApplyMode) -> crate::policy::PolicyDecision {
        crate::policy::PolicyDecision {
            apply_mode,
            wake_mode: WakeMode::WakeIfIdle,
            queue_mode: QueueMode::Fifo,
            consume_point: ConsumePoint::OnRunComplete,
            drain_policy: DrainPolicy::QueueNextTurn,
            routing_disposition: RoutingDisposition::Queue,
            record_transcript: true,
            emit_operator_content: true,
            policy_version: crate::policy_table::generated_default_policy_version(),
        }
    }

    fn generated_runtime_semantics(input: &Input) -> crate::ingress_types::RuntimeInputSemantics {
        crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(input, true)
            .expect("generated admission semantics")
    }

    fn generated_runtime_semantics_by_kind(
        kind: crate::identifiers::InputKind,
    ) -> crate::ingress_types::RuntimeInputSemantics {
        crate::policy_table::generated_admission_projection_for_kind(
            crate::identifiers::KindId::new(kind),
            true,
        )
        .expect("generated admission semantics")
        .runtime_semantics
    }

    fn state_with_runtime_semantics(
        input: Input,
        decision: crate::policy::PolicyDecision,
        runtime_semantics: crate::ingress_types::RuntimeInputSemantics,
    ) -> crate::input_state::InputState {
        let mut state = crate::input_state::InputState::new_accepted(input.id().clone());
        state.persisted_input = Some(input);
        state.policy = Some(crate::input_state::PolicySnapshot {
            version: crate::policy_table::generated_default_policy_version(),
            decision,
        });
        state.runtime_semantics = Some(runtime_semantics);
        state
    }

    fn queued_seed() -> InputStateSeed {
        let mut seed = InputStateSeed::new_accepted();
        seed.phase = InputLifecycleState::Queued;
        seed.recovery_lane = Some(meerkat_core::types::HandlingMode::Queue);
        seed
    }

    fn queued_seed_with_admission_sequence(sequence: u64) -> InputStateSeed {
        let mut seed = queued_seed();
        seed.admission_sequence = Some(sequence);
        seed
    }

    fn persistable(
        bundle: crate::input_state::StoredInputState,
    ) -> crate::input_state::InputStatePersistenceRecord {
        crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(bundle)
            .expect("test input-state seed should pass generated persistence authority")
    }

    fn serialized_input_states(
        mut states: Vec<crate::input_state::StoredInputState>,
    ) -> Vec<serde_json::Value> {
        states.sort_by_key(|stored| stored.state.input_id.to_string());
        states
            .into_iter()
            .map(|stored| serde_json::to_value(stored).expect("serialize stored input state"))
            .collect()
    }

    /// How the seeded row mimics a durable shape.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum SeededTerminalShape {
        /// This binary's shape: the completion owner is the only candidate
        /// carrier and the outbox holds digests only.
        Current,
        /// Exact released 0.8.31 shape: both carriers exist, the outbox
        /// duplicates `candidate` and `completion_input_ids`, and the
        /// completion is already `Finalized` with `candidate: None` - the
        /// crash window where the legacy outbox holds the only candidate.
        Released0831FinalizedCompletion,
    }

    /// The exact finalized receipt the released binary would have recorded for
    /// one candidate.
    ///
    /// The fixture must not contradict its own candidate: the repaired batch
    /// is driven through finalization and publication, and both re-derive the
    /// terminal event from the candidate that repair restored.
    fn released_0831_finalized_receipt(
        candidate: &crate::input_state::InteractionTerminalCandidate,
    ) -> (
        crate::completion::CompletionOutcome,
        crate::input_state::InputTerminalCompletionFinalizationVerdict,
    ) {
        use crate::completion::CompletionOutcome;
        use crate::input_state::{
            InputTerminalCompletionFinalizationVerdict, InteractionTerminalCandidate,
        };

        let outcome = match candidate {
            InteractionTerminalCandidate::RunResult { result } => {
                CompletionOutcome::Completed(result.clone())
            }
            InteractionTerminalCandidate::CompletedWithoutResult => {
                CompletionOutcome::CompletedWithoutResult
            }
            InteractionTerminalCandidate::CallbackPending {
                tool_use_id,
                tool_name,
                args,
                dedupe_key,
            } => CompletionOutcome::CallbackPending {
                tool_use_id: tool_use_id.clone().unwrap_or_default(),
                tool_name: tool_name.clone(),
                args: args.clone(),
                dedupe_key: dedupe_key.clone(),
            },
            InteractionTerminalCandidate::CallbackBatchPending { pending_tool_calls } => {
                CompletionOutcome::CallbackBatchPending {
                    pending_tool_calls: pending_tool_calls.clone(),
                }
            }
            InteractionTerminalCandidate::MachineTerminalFailure { error } => {
                CompletionOutcome::AbandonedWithError {
                    reason: error.detail.clone().unwrap_or_default(),
                    error: error.clone(),
                }
            }
            InteractionTerminalCandidate::Cancelled => CompletionOutcome::Cancelled,
            InteractionTerminalCandidate::RuntimeTerminated { reason } => {
                CompletionOutcome::RuntimeTerminated {
                    reason: reason.clone(),
                    error: meerkat_core::TurnErrorMetadata::runtime_apply_failure(reason.clone()),
                }
            }
            InteractionTerminalCandidate::RecoveredBoundaryOutcomeUnknown { run_id } => {
                CompletionOutcome::recovered_boundary_outcome_unknown(run_id.clone())
            }
        };
        (
            outcome,
            InputTerminalCompletionFinalizationVerdict::Succeeded,
        )
    }

    async fn seed_terminal_recovery_outbox(
        persistent: &mut PersistentRuntimeDriver,
        session_id: &SessionId,
        runtime_id: &LogicalRuntimeId,
        batch_key: crate::input_state::InteractionTerminalBatchKey,
        candidate: crate::input_state::InteractionTerminalCandidate,
    ) -> InputId {
        seed_terminal_recovery_outbox_with_shape(
            persistent,
            session_id,
            runtime_id,
            batch_key,
            candidate,
            SeededTerminalShape::Current,
        )
        .await
    }

    async fn seed_terminal_recovery_outbox_with_shape(
        persistent: &mut PersistentRuntimeDriver,
        session_id: &SessionId,
        runtime_id: &LogicalRuntimeId,
        batch_key: crate::input_state::InteractionTerminalBatchKey,
        candidate: crate::input_state::InteractionTerminalCandidate,
        shape: SeededTerminalShape,
    ) -> InputId {
        use crate::input_state::{
            InputTerminalCompletion, InputTerminalCompletionBatchKey,
            InputTerminalCompletionFinalizationVerdict, InputTerminalCompletionPhase,
            InteractionTerminalOutbox, InteractionTerminalOutboxPhase,
        };

        let input_id = InputId::new();
        let input = crate::mob_adapter::create_tracked_flow_step_input(
            "terminal-recovery-step",
            meerkat_core::types::ContentInput::Text(format!(
                "terminal recovery batch {batch_key:?}"
            )),
            "terminal-recovery-flow",
            None,
            &input_id.to_string(),
        )
        .expect("build tracked directed terminal recovery input");
        assert!(
            persistent
                .accept_input(input)
                .await
                .expect("accept terminal recovery input")
                .is_accepted(),
            "seed unpublished terminal recovery input"
        );
        let completion_input_ids = vec![input_id.clone()];
        let candidate_digest = crate::input_state::interaction_terminal_payload_digest(&candidate)
            .expect("digest terminal candidate");
        let completion_input_ids_digest =
            crate::input_state::interaction_terminal_payload_digest(&completion_input_ids)
                .expect("digest completion recipients");
        let completion_batch_key = match &batch_key {
            crate::input_state::InteractionTerminalBatchKey::Run { run_id } => {
                InputTerminalCompletionBatchKey::Run {
                    run_id: run_id.clone(),
                }
            }
            crate::input_state::InteractionTerminalBatchKey::RuntimeTermination {
                candidate_owner_input_id,
            } => InputTerminalCompletionBatchKey::RuntimeTermination {
                owner_input_id: candidate_owner_input_id.clone(),
            },
        };
        let legacy = shape == SeededTerminalShape::Released0831FinalizedCompletion;
        let (completion_candidate, completion_outcome, completion_phase) = if legacy {
            let (outcome, finalization) = released_0831_finalized_receipt(&candidate);
            let receipt_digest =
                crate::input_state::interaction_terminal_payload_digest(&(&outcome, finalization))
                    .expect("digest released receipt");
            (
                None,
                Some(outcome),
                InputTerminalCompletionPhase::Finalized {
                    receipt_digest,
                    finalization,
                },
            )
        } else {
            (
                Some(candidate.clone()),
                None,
                InputTerminalCompletionPhase::Pending,
            )
        };
        let ledger = persistent.inner_mut().ledger_mut();
        let state = ledger
            .get_mut(&input_id)
            .expect("accepted terminal recovery input");
        state.terminal_completion = Some(InputTerminalCompletion {
            input_id: input_id.clone(),
            batch_ordinal: 0,
            batch_key: completion_batch_key,
            owner_input_id: input_id.clone(),
            candidate_digest: candidate_digest.clone(),
            completion_input_ids_digest: completion_input_ids_digest.clone(),
            requires_session_checkpoint: false,
            candidate: completion_candidate,
            completion_input_ids: Some(completion_input_ids.clone()),
            outcome: completion_outcome,
            phase: completion_phase,
        });
        state.interaction_terminal_outbox = Some(InteractionTerminalOutbox {
            interaction_id: meerkat_core::interaction::InteractionId(input_id.0),
            input_id: input_id.clone(),
            batch_ordinal: 0,
            batch_key,
            owner_session_id: session_id.clone(),
            owner_agent_runtime_id: Some(runtime_id.0.clone()),
            owner_fence_token: Some(1),
            owner_runtime_generation: Some(1),
            owner_runtime_epoch_id: Some("previous-epoch".to_string()),
            candidate_owner_input_id: input_id.clone(),
            released_0831_candidate: legacy.then_some(candidate),
            candidate_digest,
            released_0831_completion_input_ids: legacy.then_some(completion_input_ids),
            completion_input_ids_digest,
            phase: InteractionTerminalOutboxPhase::Candidate,
        });
        ledger.refresh_pending_terminal_owner(&input_id);
        input_id
    }

    async fn candidate_terminal_recovery_driver(
        runtime_name: &str,
        run_id: RunId,
    ) -> (
        LogicalRuntimeId,
        Arc<crate::store::InMemoryRuntimeStore>,
        DriverEntry,
        Vec<serde_json::Value>,
    ) {
        use crate::input_state::{InteractionTerminalBatchKey, InteractionTerminalCandidate};
        use crate::store::RuntimeStore;

        let runtime_id = LogicalRuntimeId::new(runtime_name);
        let session_id = SessionId::new();
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let store_trait: Arc<dyn RuntimeStore> = store.clone();
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let mut persistent =
            PersistentRuntimeDriver::new(runtime_id.clone(), store_trait, blob_store);
        persistent
            .inner_mut()
            .install_registered_authority_for_test(
                crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
                Some(&runtime_id),
                Some(2),
                Some(crate::meerkat_machine::dsl::Generation::from(2)),
                Some(crate::meerkat_machine::dsl::RuntimeEpochId::from(
                    "current-epoch".to_string(),
                )),
                crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
            )
            .expect("seed current runtime attachment authority");
        seed_terminal_recovery_outbox(
            &mut persistent,
            &session_id,
            &runtime_id,
            InteractionTerminalBatchKey::Run { run_id },
            InteractionTerminalCandidate::CompletedWithoutResult,
        )
        .await;

        let driver = DriverEntry::Persistent(persistent);
        let shell_before = driver
            .as_driver()
            .stored_input_states_snapshot()
            .expect("snapshot seeded terminal batch");
        for stored in &shell_before {
            store
                .persist_input_state(&runtime_id, &persistable(stored.clone()))
                .await
                .expect("persist seeded terminal batch");
        }
        (
            runtime_id,
            store,
            driver,
            serialized_input_states(shell_before),
        )
    }

    async fn registered_persistent_driver_for_test(
        runtime_name: &str,
    ) -> (
        LogicalRuntimeId,
        SessionId,
        Arc<crate::store::InMemoryRuntimeStore>,
        PersistentRuntimeDriver,
    ) {
        use crate::store::RuntimeStore;

        let runtime_id = LogicalRuntimeId::new(runtime_name);
        let session_id = SessionId::new();
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let store_trait: Arc<dyn RuntimeStore> = store.clone();
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let mut persistent =
            PersistentRuntimeDriver::new(runtime_id.clone(), store_trait, blob_store);
        persistent
            .inner_mut()
            .install_registered_authority_for_test(
                crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
                Some(&runtime_id),
                Some(2),
                Some(crate::meerkat_machine::dsl::Generation::from(2)),
                Some(crate::meerkat_machine::dsl::RuntimeEpochId::from(
                    "current-epoch".to_string(),
                )),
                crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
            )
            .expect("seed current runtime attachment authority");
        (runtime_id, session_id, store, persistent)
    }

    async fn persist_shell_snapshot(
        driver: &DriverEntry,
        store: &crate::store::InMemoryRuntimeStore,
        runtime_id: &LogicalRuntimeId,
    ) {
        use crate::store::RuntimeStore;

        for stored in driver
            .as_driver()
            .stored_input_states_snapshot()
            .expect("snapshot seeded terminal rows")
        {
            store
                .persist_input_state(runtime_id, &persistable(stored))
                .await
                .expect("persist seeded terminal row");
        }
    }

    /// Exact released-0.8.31 crash window: `InputTerminalCompletion` already
    /// `Finalized` with `candidate: None` while the directed outbox still
    /// holds the duplicated candidate. Recovery must move that candidate onto
    /// the single completion owner and drop both legacy outbox fields, without
    /// ever running two live candidate authorities.
    #[tokio::test]
    async fn released_0831_terminal_batch_normalizes_into_the_single_completion_owner() {
        use crate::input_state::{InteractionTerminalBatchKey, InteractionTerminalCandidate};
        use crate::store::RuntimeStore;

        let (runtime_id, session_id, store, mut persistent) =
            registered_persistent_driver_for_test("released-0831-terminal-repair").await;
        let input_id = seed_terminal_recovery_outbox_with_shape(
            &mut persistent,
            &session_id,
            &runtime_id,
            InteractionTerminalBatchKey::Run {
                run_id: RunId::new(),
            },
            InteractionTerminalCandidate::CompletedWithoutResult,
            SeededTerminalShape::Released0831FinalizedCompletion,
        )
        .await;

        let mut driver = DriverEntry::Persistent(persistent);
        persist_shell_snapshot(&driver, &store, &runtime_id).await;
        let durable_before = store
            .load_input_states_strict(&runtime_id)
            .await
            .expect("load released 0.8.31 durable image");
        let legacy_json = serde_json::to_value(
            durable_before
                .iter()
                .find(|stored| stored.state.input_id == input_id)
                .expect("durable released row")
                .state
                .interaction_terminal_outbox
                .as_ref()
                .expect("durable released outbox"),
        )
        .expect("serialize durable released outbox");
        assert!(
            legacy_json.get("candidate").is_some()
                && legacy_json.get("completion_input_ids").is_some(),
            "the fixture must reproduce the exact released duplication"
        );

        let batches = driver
            .interaction_terminal_recovery_batches()
            .await
            .expect("released 0.8.31 batch must recover after normalization");
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].input_ids, vec![input_id.clone()]);

        for (label, stored) in [
            (
                "shell",
                driver
                    .as_driver()
                    .stored_input_state(&input_id)
                    .expect("shell row after repair"),
            ),
            (
                "durable",
                store
                    .load_input_states_strict(&runtime_id)
                    .await
                    .expect("load durable image after repair")
                    .into_iter()
                    .find(|stored| stored.state.input_id == input_id)
                    .expect("durable row after repair"),
            ),
        ] {
            let completion = stored
                .state
                .terminal_completion
                .as_ref()
                .unwrap_or_else(|| panic!("{label} completion row"));
            assert!(
                matches!(
                    completion.candidate,
                    Some(InteractionTerminalCandidate::CompletedWithoutResult)
                ),
                "{label} completion owner must hold the single repaired candidate"
            );
            let outbox = stored
                .state
                .interaction_terminal_outbox
                .as_ref()
                .unwrap_or_else(|| panic!("{label} outbox row"));
            assert!(
                !outbox.has_released_0831_carriers(),
                "{label} outbox must lose both released duplicates"
            );
            let outbox_json = serde_json::to_value(outbox).expect("serialize repaired outbox");
            assert!(
                outbox_json.get("candidate").is_none()
                    && outbox_json.get("completion_input_ids").is_none(),
                "{label} outbox must not serialize the legacy fields after repair"
            );
        }

        // Discovery is not the point: the repaired batch must still be usable
        // terminal delivery. Drive it through finalization and publication,
        // both of which re-derive the terminal event from the single candidate
        // that repair restored onto the completion owner.
        let events = completed_terminal_events(&batches[0]);
        driver
            .finalize_interaction_terminal_outboxes(
                &input_id,
                &events,
                crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
            )
            .await
            .expect("repaired candidate must finalize its directed batch");
        let finalized = driver
            .interaction_terminal_recovery_batches()
            .await
            .expect("repaired batch must reload as finalized");
        let InteractionTerminalRecoveryPhase::Finalized {
            events: finalized_events,
            ..
        } = &finalized[0].phase
        else {
            panic!("repaired terminal batch must be finalized before publication");
        };
        let receipts = finalized_events
            .iter()
            .enumerate()
            .map(|(index, event)| {
                meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt::try_new(
                    event,
                    u64::try_from(index).expect("receipt index") + 1,
                )
                .expect("build exact terminal publication receipt")
            })
            .collect::<Vec<_>>();
        driver
            .mark_interaction_terminal_outboxes_published(&input_id, &receipts)
            .await
            .unwrap_or_else(|error| match error {
                // The seeded row never received a machine-owned terminal
                // seed, so post-publication archiving classifies it as
                // non-quiescent. The publication CAS itself has already
                // committed, which is the delivery step under test.
                RuntimeDriverError::Internal(ref reason)
                    if reason.contains("terminal-obligation inputs were durably quiescent") => {}
                other => panic!("repaired batch must publish: {other}"),
            });
        let durable_published = store
            .load_input_states_strict(&runtime_id)
            .await
            .expect("load durable image after publication")
            .into_iter()
            .find(|stored| stored.state.input_id == input_id)
            .expect("durable row after publication");
        assert!(matches!(
            durable_published
                .state
                .interaction_terminal_outbox
                .as_ref()
                .expect("published outbox")
                .phase,
            crate::input_state::InteractionTerminalOutboxPhase::Published { .. }
        ));
        assert!(
            durable_published
                .state
                .terminal_completion
                .as_ref()
                .expect("published completion")
                .candidate
                .is_none(),
            "publication must compact the single durable candidate"
        );
    }

    /// Seed the exact released-0.8.31 crash window for a batch whose single
    /// completion owner is a *different* row from the directed outbox owner.
    ///
    /// Only a nondirected recipient can be the canonical completion owner
    /// while another input owns the directed batch, so the completion owner is
    /// an operator prompt that sorts before the tracked directed input.
    /// Normalization therefore has to rewrite two rows atomically.
    async fn seed_released_0831_split_owner_batch(
        persistent: &mut PersistentRuntimeDriver,
        session_id: &SessionId,
        runtime_id: &LogicalRuntimeId,
        run_id: RunId,
        candidate: crate::input_state::InteractionTerminalCandidate,
    ) -> (InputId, InputId) {
        use crate::input_state::{
            InputTerminalCompletion, InputTerminalCompletionBatchKey, InputTerminalCompletionPhase,
            InteractionTerminalBatchKey, InteractionTerminalOutbox, InteractionTerminalOutboxPhase,
        };

        let completion_owner_input = Input::Prompt(crate::input::PromptInput::new(
            "released 0.8.31 nondirected completion recipient",
            None,
        ));
        let completion_owner_input_id = completion_owner_input.id().clone();
        assert!(
            persistent
                .accept_input(completion_owner_input)
                .await
                .expect("accept nondirected completion recipient")
                .is_accepted()
        );
        let mut directed_input_id = InputId::new();
        while directed_input_id.0 <= completion_owner_input_id.0 {
            directed_input_id = InputId::new();
        }
        let directed_input = crate::mob_adapter::create_tracked_flow_step_input(
            "released-0831-split-owner-step",
            meerkat_core::types::ContentInput::Text(
                "released 0.8.31 split-owner directed input".to_string(),
            ),
            "released-0831-split-owner-flow",
            None,
            &directed_input_id.to_string(),
        )
        .expect("build tracked directed terminal recovery input");
        assert!(
            persistent
                .accept_input(directed_input)
                .await
                .expect("accept directed terminal recovery input")
                .is_accepted()
        );

        let completion_input_ids =
            vec![completion_owner_input_id.clone(), directed_input_id.clone()];
        let candidate_digest = crate::input_state::interaction_terminal_payload_digest(&candidate)
            .expect("digest terminal candidate");
        let completion_input_ids_digest =
            crate::input_state::interaction_terminal_payload_digest(&completion_input_ids)
                .expect("digest completion recipients");
        let batch_key = InputTerminalCompletionBatchKey::Run {
            run_id: run_id.clone(),
        };
        let (outcome, finalization) = released_0831_finalized_receipt(&candidate);
        let receipt_digest =
            crate::input_state::interaction_terminal_payload_digest(&(&outcome, finalization))
                .expect("digest released receipt");
        let phase = InputTerminalCompletionPhase::Finalized {
            receipt_digest,
            finalization,
        };

        let ledger = persistent.inner_mut().ledger_mut();
        ledger
            .get_mut(&completion_owner_input_id)
            .expect("accepted completion owner input")
            .terminal_completion = Some(InputTerminalCompletion {
            input_id: completion_owner_input_id.clone(),
            batch_ordinal: 0,
            batch_key: batch_key.clone(),
            owner_input_id: completion_owner_input_id.clone(),
            candidate_digest: candidate_digest.clone(),
            completion_input_ids_digest: completion_input_ids_digest.clone(),
            requires_session_checkpoint: false,
            // The released crash window: the completion owner already
            // compacted its candidate at finalization while the outbox still
            // holds the only remaining copy.
            candidate: None,
            completion_input_ids: Some(completion_input_ids.clone()),
            outcome: Some(outcome),
            phase: phase.clone(),
        });
        let directed = ledger
            .get_mut(&directed_input_id)
            .expect("accepted directed terminal input");
        directed.terminal_completion = Some(InputTerminalCompletion {
            input_id: directed_input_id.clone(),
            batch_ordinal: 1,
            batch_key,
            owner_input_id: completion_owner_input_id.clone(),
            candidate_digest: candidate_digest.clone(),
            completion_input_ids_digest: completion_input_ids_digest.clone(),
            requires_session_checkpoint: false,
            candidate: None,
            completion_input_ids: None,
            outcome: None,
            phase,
        });
        directed.interaction_terminal_outbox = Some(InteractionTerminalOutbox {
            interaction_id: meerkat_core::interaction::InteractionId(directed_input_id.0),
            input_id: directed_input_id.clone(),
            batch_ordinal: 0,
            batch_key: InteractionTerminalBatchKey::Run { run_id },
            owner_session_id: session_id.clone(),
            owner_agent_runtime_id: Some(runtime_id.0.clone()),
            owner_fence_token: Some(1),
            owner_runtime_generation: Some(1),
            owner_runtime_epoch_id: Some("previous-epoch".to_string()),
            candidate_owner_input_id: directed_input_id.clone(),
            released_0831_candidate: Some(candidate),
            candidate_digest,
            released_0831_completion_input_ids: Some(completion_input_ids),
            completion_input_ids_digest,
            phase: InteractionTerminalOutboxPhase::Candidate,
        });
        ledger.refresh_pending_terminal_owner(&completion_owner_input_id);
        ledger.refresh_pending_terminal_owner(&directed_input_id);
        (completion_owner_input_id, directed_input_id)
    }

    fn released_0831_row_shape(stored: &crate::input_state::StoredInputState) -> (bool, bool) {
        (
            stored
                .state
                .terminal_completion
                .as_ref()
                .is_some_and(|completion| completion.candidate.is_some()),
            stored
                .state
                .interaction_terminal_outbox
                .as_ref()
                .is_some_and(
                    crate::input_state::InteractionTerminalOutbox::has_released_0831_carriers,
                ),
        )
    }

    /// The released-0.8.31 normalization repair is store-first, so its durable
    /// CAS can commit while the shell hydration is lost to cancellation. The
    /// next reconciliation must recognize the committed rows as the exact
    /// normalization successor of the stale legacy shell - across *both* rows,
    /// including the completion owner that carries no outbox of its own - and
    /// converge without a cold reload.
    #[tokio::test]
    async fn released_0831_repair_cancelled_after_commit_reconciles_both_rows() {
        use crate::input_state::InteractionTerminalCandidate;
        use crate::store::RuntimeStore;

        let (runtime_id, session_id, store, mut persistent) =
            registered_persistent_driver_for_test("released-0831-repair-cancel-after-commit").await;
        let (completion_owner_input_id, directed_input_id) = seed_released_0831_split_owner_batch(
            &mut persistent,
            &session_id,
            &runtime_id,
            RunId::new(),
            InteractionTerminalCandidate::CompletedWithoutResult,
        )
        .await;
        let driver = DriverEntry::Persistent(persistent);
        persist_shell_snapshot(&driver, &store, &runtime_id).await;
        let legacy_image = serialized_input_states(
            driver
                .as_driver()
                .stored_input_states_snapshot()
                .expect("snapshot seeded released rows"),
        );

        let entered = Arc::new(crate::tokio::sync::Notify::new());
        let release = Arc::new(crate::tokio::sync::Notify::new());
        store.block_next_input_state_batch_cas_after_commit(
            Arc::clone(&entered),
            Arc::clone(&release),
        );
        let driver = Arc::new(crate::tokio::sync::Mutex::new(driver));
        let task = crate::tokio::spawn({
            let driver = Arc::clone(&driver);
            async move {
                driver
                    .lock()
                    .await
                    .interaction_terminal_recovery_batches()
                    .await
            }
        });
        crate::tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
            .await
            .expect("released 0.8.31 repair CAS test block must be reached");
        task.abort();
        let join_error = match task.await {
            Ok(_) => panic!("blocked released 0.8.31 repair completed instead of being cancelled"),
            Err(error) => error,
        };
        assert!(
            join_error.is_cancelled(),
            "test cancellation must drop the repair acknowledgement"
        );
        release.notify_waiters();

        assert_eq!(
            serialized_input_states(
                driver
                    .lock()
                    .await
                    .as_driver()
                    .stored_input_states_snapshot()
                    .expect("snapshot shell after lost repair acknowledgement"),
            ),
            legacy_image,
            "a lost acknowledgement must leave the shell on the stale legacy image"
        );
        let durable_after_cancel = store
            .load_input_states_strict(&runtime_id)
            .await
            .expect("load durable image after lost repair acknowledgement");
        for stored in &durable_after_cancel {
            let (owns_candidate, has_carriers) = released_0831_row_shape(stored);
            if stored.state.input_id == completion_owner_input_id {
                assert!(owns_candidate, "durable completion owner must be repaired");
            }
            assert!(
                !has_carriers,
                "the committed durable image must have dropped both legacy carriers"
            );
        }
        assert_ne!(
            serialized_input_states(durable_after_cancel.clone()),
            legacy_image,
            "the injected boundary must observe a committed durable normalization"
        );

        let batches = driver
            .lock()
            .await
            .interaction_terminal_recovery_batches()
            .await
            .expect("normalized durable rows must be acknowledged without a cold reload");
        assert_eq!(batches.len(), 1);
        assert_eq!(
            batches[0].input_ids,
            vec![completion_owner_input_id.clone(), directed_input_id.clone()],
            "the recovered batch must address the whole completion recipient set"
        );
        assert_eq!(
            batches[0].interaction_ids,
            vec![meerkat_core::interaction::InteractionId(
                directed_input_id.0
            )],
            "only the directed row owns a public interaction terminal"
        );

        let shell_after_retry = driver
            .lock()
            .await
            .as_driver()
            .stored_input_states_snapshot()
            .expect("snapshot shell after acknowledged normalization");
        for stored in &shell_after_retry {
            let (owns_candidate, has_carriers) = released_0831_row_shape(stored);
            if stored.state.input_id == completion_owner_input_id {
                assert!(
                    owns_candidate,
                    "the hydrated shell completion owner must hold the single candidate"
                );
            }
            assert!(
                !has_carriers,
                "the hydrated shell must carry no released duplicate"
            );
        }
        assert_eq!(
            serialized_input_states(shell_after_retry),
            serialized_input_states(
                store
                    .load_input_states_strict(&runtime_id)
                    .await
                    .expect("load durable image after acknowledged normalization"),
            ),
            "shell and durable images must converge on the exact normalized successor"
        );
    }

    /// Fail-closed containment: every directed outbox row must name an input
    /// the linked completion batch actually addresses. The relation is a
    /// subset, not equality, because nondirected recipients own no outbox.
    #[tokio::test]
    async fn directed_outbox_outside_its_completion_recipient_set_fails_closed() {
        use crate::input_state::{InteractionTerminalBatchKey, InteractionTerminalCandidate};

        let (runtime_id, session_id, store, mut persistent) =
            registered_persistent_driver_for_test("terminal-recipient-containment").await;
        let batch_key = InteractionTerminalBatchKey::Run {
            run_id: RunId::new(),
        };
        let owner_input_id = seed_terminal_recovery_outbox(
            &mut persistent,
            &session_id,
            &runtime_id,
            batch_key.clone(),
            InteractionTerminalCandidate::CompletedWithoutResult,
        )
        .await;
        let extraneous_input_id = seed_terminal_recovery_outbox(
            &mut persistent,
            &session_id,
            &runtime_id,
            InteractionTerminalBatchKey::Run {
                run_id: RunId::new(),
            },
            InteractionTerminalCandidate::CompletedWithoutResult,
        )
        .await;

        let mut driver = DriverEntry::Persistent(persistent);
        let owner_outbox = driver
            .as_driver()
            .stored_input_state(&owner_input_id)
            .expect("owner row")
            .state
            .interaction_terminal_outbox
            .expect("owner outbox");
        {
            let ledger = driver.shell_driver_mut().ledger_mut();
            let extraneous = ledger
                .get_mut(&extraneous_input_id)
                .expect("extraneous input row");
            let outbox = extraneous
                .interaction_terminal_outbox
                .as_mut()
                .expect("extraneous outbox");
            outbox.batch_ordinal = 1;
            outbox.batch_key = owner_outbox.batch_key.clone();
            outbox.candidate_owner_input_id = owner_outbox.candidate_owner_input_id.clone();
            outbox.candidate_digest = owner_outbox.candidate_digest.clone();
            outbox.completion_input_ids_digest = owner_outbox.completion_input_ids_digest.clone();
            outbox
                .validate()
                .expect("the extraneous row is structurally valid on its own");
            ledger.refresh_pending_terminal_owner(&extraneous_input_id);
        }
        persist_shell_snapshot(&driver, &store, &runtime_id).await;

        let error = match driver.interaction_terminal_recovery_batches().await {
            Ok(_) => panic!("a directed row outside the completion recipient set must fail closed"),
            Err(error) => error,
        };
        assert!(
            matches!(
                error,
                RuntimeDriverError::RecoveryCorruption { ref reason }
                    if reason.contains("is not a recipient of its linked terminal-completion batch")
            ),
            "unexpected containment error: {error}"
        );
    }

    #[tokio::test]
    async fn runless_recovery_links_directed_outbox_to_nondirected_first_completion_owner() {
        let (runtime_id, _session_id, _store, mut persistent) =
            registered_persistent_driver_for_test("runless-mixed-recipient-correlation").await;

        let nondirected = Input::Prompt(crate::input::PromptInput::new(
            "canonical first nondirected recipient",
            None,
        ));
        let nondirected_id = nondirected.id().clone();
        assert!(
            persistent
                .accept_input(nondirected)
                .await
                .expect("accept nondirected recipient")
                .is_accepted()
        );
        let mut directed_id = InputId::new();
        while directed_id.0 <= nondirected_id.0 {
            directed_id = InputId::new();
        }
        let directed = crate::mob_adapter::create_tracked_flow_step_input(
            "runless-mixed-recipient-step",
            meerkat_core::types::ContentInput::Text(
                "directed recipient sorts after nondirected owner".to_string(),
            ),
            "runless-mixed-recipient-flow",
            None,
            &directed_id.to_string(),
        )
        .expect("build directed recipient");
        assert!(
            persistent
                .accept_input(directed)
                .await
                .expect("accept directed recipient")
                .is_accepted()
        );
        let mut driver = DriverEntry::Persistent(persistent);

        let recipients = vec![nondirected_id.clone(), directed_id.clone()];
        let prepared = driver
            .prepare_runless_runtime_terminated_interaction_outboxes(
                &recipients,
                "runtime stopped".to_string(),
            )
            .expect("stage one mixed runless terminal batch");
        assert_eq!(
            RunlessTerminalBatch::only_batch_owner_for_test(
                DriverEntry::commit_prepared_runless_interaction_terminal_outboxes(prepared),
            ),
            Some(directed_id.clone()),
            "the directed subset has its own outbox owner"
        );
        assert_eq!(
            driver
                .abandon_pending_inputs(crate::input_state::InputAbandonReason::Stopped)
                .await
                .expect("terminalize the exact runless recipients"),
            2
        );

        let batches = driver
            .input_terminal_completion_recovery_batches()
            .await
            .expect("recover the committed mixed runless batch");
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].input_ids, recipients);
        assert!(
            batches[0].has_interaction_terminal_outbox,
            "the directed outbox must correlate through the actual nondirected completion owner"
        );
        assert!(
            driver
                .as_driver()
                .stored_input_state(&nondirected_id)
                .and_then(|stored| stored.state.terminal_completion)
                .is_some_and(|completion| completion.candidate.is_some()),
            "recovery must retain the sole candidate until directed publication"
        );

        driver
            .shell_driver_mut()
            .ledger_mut()
            .get_mut(&directed_id)
            .expect("directed recipient")
            .interaction_terminal_outbox
            .as_mut()
            .expect("directed outbox")
            .batch_key = crate::input_state::InteractionTerminalBatchKey::Run {
            run_id: RunId::new(),
        };
        let error = match driver.input_terminal_completion_recovery_batches().await {
            Ok(_) => panic!("cross-scope outbox claimed a runless completion batch"),
            Err(error) => error,
        };
        assert!(
            matches!(
                error,
                RuntimeDriverError::RecoveryCorruption { ref reason }
                    if reason.contains("scope disagrees")
            ),
            "unexpected cross-scope error: {error}"
        );
        assert_eq!(driver.runtime_id(), &runtime_id);
    }

    fn completed_terminal_events(
        batch: &InteractionTerminalRecoveryBatch,
    ) -> Vec<meerkat_core::event::AgentEvent> {
        batch
            .interaction_ids
            .iter()
            .map(
                |interaction_id| meerkat_core::event::AgentEvent::InteractionComplete {
                    interaction_id: *interaction_id,
                    result: String::new(),
                    structured_output: None,
                },
            )
            .collect()
    }

    /// A termination of one input stages its one terminal-completion batch:
    /// its directed owner is the input itself when the input is directed,
    /// and none otherwise. A termination of more inputs than one batch names
    /// stages a batch per 256 in canonical order, and each directed batch has
    /// its own owner, the first of its recipients; publication handles every
    /// one of them.
    #[tokio::test]
    async fn a_sole_termination_owns_its_one_batch_and_a_larger_one_owns_each_directed_batch() {
        let (_runtime_id, _session_id, _store, mut persistent) =
            registered_persistent_driver_for_test("runless-sole-and-several-directed").await;
        let mut directed_ids = Vec::with_capacity(300);
        for ordinal in 0..300 {
            let directed = crate::mob_adapter::create_tracked_flow_step_input(
                &format!("several-directed-step-{ordinal}"),
                meerkat_core::types::ContentInput::Text(format!("directed step {ordinal}")),
                "runless-several-directed-flow",
                None,
                &InputId::new().to_string(),
            )
            .expect("build a directed input");
            directed_ids.push(directed.id().clone());
            assert!(
                persistent
                    .accept_input(directed)
                    .await
                    .expect("accept a directed input")
                    .is_accepted()
            );
        }
        let nondirected =
            Input::Prompt(crate::input::PromptInput::new("a nondirected input", None));
        let nondirected_id = nondirected.id().clone();
        assert!(
            persistent
                .accept_input(nondirected)
                .await
                .expect("accept a nondirected input")
                .is_accepted()
        );
        let mut driver = DriverEntry::Persistent(persistent);

        let sole = driver
            .prepare_sole_runless_runtime_termination(
                &nondirected_id,
                "runtime stopped".to_string(),
            )
            .expect("prepare the nondirected input's termination");
        assert!(!sole.is_directed());
        assert_eq!(
            DriverEntry::commit_prepared_sole_runless_termination(sole),
            None
        );

        let sole = driver
            .prepare_sole_runless_runtime_termination(
                &directed_ids[0],
                "runtime stopped".to_string(),
            )
            .expect("prepare one directed input's termination");
        assert!(sole.is_directed());
        assert_eq!(
            DriverEntry::commit_prepared_sole_runless_termination(sole),
            Some(directed_ids[0].clone())
        );

        let rest = &directed_ids[1..];
        let prepared = driver
            .prepare_runless_runtime_terminated_interaction_outboxes(
                rest,
                "runtime stopped".to_string(),
            )
            .expect("prepare the termination of 299 directed inputs");
        let batches = DriverEntry::commit_prepared_runless_interaction_terminal_outboxes(prepared);
        let mut canonical = rest.to_vec();
        canonical.sort_by_key(|input_id| input_id.0);
        assert_eq!(
            batches
                .iter()
                .map(|batch| batch.input_ids().to_vec())
                .collect::<Vec<_>>(),
            vec![canonical[..256].to_vec(), canonical[256..].to_vec()],
            "a batch per 256 recipients, in canonical order"
        );
        assert_eq!(
            batches
                .iter()
                .map(|batch| batch.candidate_owner_input_id().cloned())
                .collect::<Vec<_>>(),
            vec![Some(canonical[0].clone()), Some(canonical[256].clone())],
            "each directed batch has its own owner"
        );
    }

    #[tokio::test]
    async fn terminal_recovery_cancelled_before_cas_leaves_both_images_unchanged() {
        use crate::store::RuntimeStore;

        let (runtime_id, store, driver, before) =
            candidate_terminal_recovery_driver("terminal-recovery-cancel-before-cas", RunId::new())
                .await;
        let entered = Arc::new(crate::tokio::sync::Notify::new());
        let release = Arc::new(crate::tokio::sync::Notify::new());
        store.block_next_input_state_batch_cas_before_mutation(
            Arc::clone(&entered),
            Arc::clone(&release),
        );
        let driver = Arc::new(crate::tokio::sync::Mutex::new(driver));
        let task = crate::tokio::spawn({
            let driver = Arc::clone(&driver);
            async move {
                driver
                    .lock()
                    .await
                    .interaction_terminal_recovery_batches()
                    .await
            }
        });
        crate::tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
            .await
            .expect("pre-CAS test block must be reached");
        task.abort();
        let join_error = match task.await {
            Ok(_) => panic!("blocked recovery completed instead of being cancelled"),
            Err(error) => error,
        };
        assert!(
            join_error.is_cancelled(),
            "test cancellation must stop recovery before the durable CAS"
        );
        release.notify_waiters();

        let shell_after_cancel = serialized_input_states(
            driver
                .lock()
                .await
                .as_driver()
                .stored_input_states_snapshot()
                .expect("snapshot shell after cancellation"),
        );
        let durable_after_cancel = serialized_input_states(
            store
                .load_input_states_strict(&runtime_id)
                .await
                .expect("load durable image after cancellation"),
        );
        assert_eq!(shell_after_cancel, before);
        assert_eq!(durable_after_cancel, before);

        let batches = driver
            .lock()
            .await
            .interaction_terminal_recovery_batches()
            .await
            .expect("retry after pre-CAS cancellation must succeed");
        assert_eq!(batches.len(), 1);
    }

    #[tokio::test]
    async fn terminal_recovery_cancelled_after_store_commit_retries_idempotently() {
        use crate::store::RuntimeStore;

        let (runtime_id, store, driver, before) =
            candidate_terminal_recovery_driver("terminal-recovery-cancel-after-cas", RunId::new())
                .await;
        let entered = Arc::new(crate::tokio::sync::Notify::new());
        let release = Arc::new(crate::tokio::sync::Notify::new());
        store.block_next_input_state_batch_cas_after_commit(
            Arc::clone(&entered),
            Arc::clone(&release),
        );
        let driver = Arc::new(crate::tokio::sync::Mutex::new(driver));
        let task = crate::tokio::spawn({
            let driver = Arc::clone(&driver);
            async move {
                driver
                    .lock()
                    .await
                    .interaction_terminal_recovery_batches()
                    .await
            }
        });
        crate::tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
            .await
            .expect("post-commit recovery CAS test block must be reached");
        task.abort();
        let join_error = match task.await {
            Ok(_) => panic!("blocked recovery completed instead of being cancelled"),
            Err(error) => error,
        };
        assert!(
            join_error.is_cancelled(),
            "test cancellation must drop the store acknowledgement"
        );
        release.notify_waiters();

        let shell_after_cancel = serialized_input_states(
            driver
                .lock()
                .await
                .as_driver()
                .stored_input_states_snapshot()
                .expect("snapshot shell after lost acknowledgement"),
        );
        let durable_after_cancel = serialized_input_states(
            store
                .load_input_states_strict(&runtime_id)
                .await
                .expect("load committed durable image"),
        );
        assert_eq!(
            shell_after_cancel, before,
            "store-first recovery must not publish shell state before CAS acknowledgement"
        );
        assert_ne!(
            durable_after_cancel, before,
            "the injected boundary must observe a committed durable replacement"
        );

        let batches = driver
            .lock()
            .await
            .interaction_terminal_recovery_batches()
            .await
            .expect("byte-identical CAS retry must acknowledge and publish the shell");
        assert_eq!(batches.len(), 1);
        let shell_after_retry = serialized_input_states(
            driver
                .lock()
                .await
                .as_driver()
                .stored_input_states_snapshot()
                .expect("snapshot shell after idempotent retry"),
        );
        let durable_after_retry = serialized_input_states(
            store
                .load_input_states_strict(&runtime_id)
                .await
                .expect("load durable image after idempotent retry"),
        );
        assert_eq!(shell_after_retry, durable_after_retry);
        assert_eq!(durable_after_retry, durable_after_cancel);
    }

    #[tokio::test]
    async fn terminal_finalization_cancelled_after_commit_reconciles_then_adopts_new_owner() {
        use crate::input_state::InteractionTerminalOutboxPhase;
        use crate::store::RuntimeStore;

        let (runtime_id, store, driver, _) = candidate_terminal_recovery_driver(
            "terminal-finalization-cancel-after-commit",
            RunId::new(),
        )
        .await;
        let driver = Arc::new(crate::tokio::sync::Mutex::new(driver));
        let candidate_batch = {
            let mut driver = driver.lock().await;
            let mut batches = driver
                .interaction_terminal_recovery_batches()
                .await
                .expect("initial recovery must adopt the candidate owner");
            assert_eq!(batches.len(), 1);
            batches.remove(0)
        };
        let candidate_owner_input_id = candidate_batch.input_ids[0].clone();
        let events = completed_terminal_events(&candidate_batch);
        let entered = Arc::new(crate::tokio::sync::Notify::new());
        let release = Arc::new(crate::tokio::sync::Notify::new());
        store.block_next_input_state_batch_cas_after_commit(
            Arc::clone(&entered),
            Arc::clone(&release),
        );
        let task = crate::tokio::spawn({
            let driver = Arc::clone(&driver);
            let candidate_owner_input_id = candidate_owner_input_id.clone();
            let events = events.clone();
            async move {
                driver
                    .lock()
                    .await
                    .finalize_interaction_terminal_outboxes(
                        &candidate_owner_input_id,
                        &events,
                        crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
                    )
                    .await
            }
        });
        crate::tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
            .await
            .expect("post-commit finalization CAS test block must be reached");
        task.abort();
        let join_error = match task.await {
            Ok(_) => panic!("blocked terminal finalization completed instead of being cancelled"),
            Err(error) => error,
        };
        assert!(join_error.is_cancelled());
        release.notify_waiters();

        let shell_phase = {
            let driver = driver.lock().await;
            let stored = driver
                .as_driver()
                .stored_input_states_snapshot()
                .expect("snapshot shell after lost finalization acknowledgement");
            let outbox = stored[0]
                .state
                .interaction_terminal_outbox
                .as_ref()
                .expect("shell terminal outbox");
            outbox.phase.clone()
        };
        assert!(matches!(
            shell_phase,
            InteractionTerminalOutboxPhase::Candidate
        ));
        let durable = store
            .load_input_states_strict(&runtime_id)
            .await
            .expect("load durable finalized outbox");
        assert!(matches!(
            &durable[0]
                .state
                .interaction_terminal_outbox
                .as_ref()
                .expect("durable terminal outbox")
                .phase,
            InteractionTerminalOutboxPhase::Finalized { .. }
        ));

        // Replace machine owner B with C after B's Finalized CAS committed.
        // Recovery must hydrate B's exact committed phase, then use ordinary
        // exact adoption to bind the unpublished batch to C.
        {
            let authority = driver.lock().await.shared_dsl_authority();
            let mut authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut rotated = authority.state().clone();
            rotated.active_fence_token = Some(crate::meerkat_machine::dsl::FenceToken::from(3));
            rotated.active_runtime_generation =
                Some(crate::meerkat_machine::dsl::Generation::from(3));
            rotated.active_runtime_epoch_id = Some(
                crate::meerkat_machine::dsl::RuntimeEpochId::from("replacement-epoch".to_string()),
            );
            *authority =
                crate::meerkat_machine::dsl::MeerkatMachineAuthority::recover_from_state(rotated)
                    .expect("rotate terminal recovery owner without losing input authority");
        }

        let recovered = driver
            .lock()
            .await
            .interaction_terminal_recovery_batches()
            .await
            .expect("lost finalization acknowledgement must reconcile and adopt");
        assert_eq!(recovered.len(), 1);
        assert!(matches!(
            &recovered[0].phase,
            InteractionTerminalRecoveryPhase::Finalized { .. }
        ));
        let shell = driver
            .lock()
            .await
            .as_driver()
            .stored_input_states_snapshot()
            .expect("snapshot reconciled finalized shell");
        assert_eq!(
            shell[0]
                .state
                .interaction_terminal_outbox
                .as_ref()
                .expect("reconciled terminal outbox")
                .owner_fence_token,
            Some(3)
        );
    }

    #[tokio::test]
    async fn terminal_publication_requires_exact_finalized_completion_receipt() {
        use crate::store::RuntimeStore;

        let (runtime_id, store, driver, _) = candidate_terminal_recovery_driver(
            "terminal-publication-requires-finalized-completion",
            RunId::new(),
        )
        .await;
        let driver = Arc::new(crate::tokio::sync::Mutex::new(driver));
        let candidate_batch = {
            let mut driver = driver.lock().await;
            let mut batches = driver
                .interaction_terminal_recovery_batches()
                .await
                .expect("initial recovery must adopt the candidate owner");
            assert_eq!(batches.len(), 1);
            batches.remove(0)
        };
        let candidate_owner_input_id = candidate_batch.input_ids[0].clone();
        let events = completed_terminal_events(&candidate_batch);
        driver
            .lock()
            .await
            .finalize_interaction_terminal_outboxes(
                &candidate_owner_input_id,
                &events,
                crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
            )
            .await
            .expect("finalize terminal outbox before publication");
        let finalized = driver
            .lock()
            .await
            .interaction_terminal_recovery_batches()
            .await
            .expect("load finalized recovery batch");
        let InteractionTerminalRecoveryPhase::Finalized {
            events: finalized_events,
            ..
        } = &finalized[0].phase
        else {
            panic!("terminal batch must be finalized before publication");
        };
        let receipts = finalized_events
            .iter()
            .enumerate()
            .map(|(index, event)| {
                meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt::try_new(
                    event,
                    u64::try_from(index).expect("receipt index") + 1,
                )
                .expect("build exact terminal publication receipt")
            })
            .collect::<Vec<_>>();

        let shell_before = serialized_input_states(
            driver
                .lock()
                .await
                .as_driver()
                .stored_input_states_snapshot()
                .expect("snapshot shell before rejected publication"),
        );
        let durable_before = serialized_input_states(
            store
                .load_input_states_strict(&runtime_id)
                .await
                .expect("load durable image before rejected publication"),
        );
        let error = driver
            .lock()
            .await
            .mark_interaction_terminal_outboxes_published(&candidate_owner_input_id, &receipts)
            .await
            .expect_err("publication must require the exact finalized completion receipt");
        assert!(
            matches!(
                error,
                RuntimeDriverError::RecoveryCorruption { ref reason }
                    if reason.contains(
                        "not bound to one exact finalized terminal-completion batch"
                    )
            ),
            "publication must require a finalized completion receipt: {error}"
        );
        assert_eq!(
            serialized_input_states(
                driver
                    .lock()
                    .await
                    .as_driver()
                    .stored_input_states_snapshot()
                    .expect("snapshot shell after rejected publication"),
            ),
            shell_before,
            "completion authority rejection must precede shell mutation"
        );
        assert_eq!(
            serialized_input_states(
                store
                    .load_input_states_strict(&runtime_id)
                    .await
                    .expect("load durable image after rejected publication"),
            ),
            durable_before,
            "completion authority rejection must precede durable mutation"
        );
        assert_eq!(
            store
                .load_pending_terminal_owner_ids_page(&runtime_id, None, 2)
                .await
                .expect("load pending terminal owner after rejected publication"),
            vec![candidate_owner_input_id],
            "rejected publication must leave the finalized outbox recoverable"
        );
    }

    #[tokio::test]
    async fn split_run_terminal_recovery_rejects_before_any_owner_mutation() {
        use crate::input_state::{InteractionTerminalBatchKey, InteractionTerminalCandidate};
        use crate::store::RuntimeStore;

        let runtime_id = LogicalRuntimeId::new("split-run-terminal-recovery");
        let session_id = SessionId::new();
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let store_trait: Arc<dyn RuntimeStore> = store.clone();
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let mut persistent =
            PersistentRuntimeDriver::new(runtime_id.clone(), store_trait, blob_store);
        persistent
            .inner_mut()
            .install_registered_authority_for_test(
                crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
                Some(&runtime_id),
                Some(2),
                Some(crate::meerkat_machine::dsl::Generation::from(2)),
                Some(crate::meerkat_machine::dsl::RuntimeEpochId::from(
                    "current-epoch".to_string(),
                )),
                crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
            )
            .expect("seed current runtime attachment authority");

        for run_id in [RunId::new(), RunId::new()] {
            seed_terminal_recovery_outbox(
                &mut persistent,
                &session_id,
                &runtime_id,
                InteractionTerminalBatchKey::Run { run_id },
                InteractionTerminalCandidate::CompletedWithoutResult,
            )
            .await;
        }

        let mut driver = DriverEntry::Persistent(persistent);
        let shell_before = driver
            .as_driver()
            .stored_input_states_snapshot()
            .expect("snapshot seeded terminal batches");
        for stored in &shell_before {
            store
                .persist_input_state(&runtime_id, &persistable(stored.clone()))
                .await
                .expect("persist seeded terminal batch");
        }
        let shell_before = serialized_input_states(shell_before);
        let durable_before = serialized_input_states(
            store
                .load_input_states_strict(&runtime_id)
                .await
                .expect("load durable terminal batches"),
        );

        let error = match driver.interaction_terminal_recovery_batches().await {
            Ok(_) => panic!("distinct unpublished run batches must fail closed"),
            Err(error) => error,
        };
        assert!(
            matches!(
                error,
                RuntimeDriverError::RecoveryCorruption { ref reason }
                    if reason.contains("distinct runs")
            ),
            "unexpected split-run recovery error: {error}"
        );

        let shell_after = serialized_input_states(
            driver
                .as_driver()
                .stored_input_states_snapshot()
                .expect("snapshot terminal batches after rejection"),
        );
        let durable_after = serialized_input_states(
            store
                .load_input_states_strict(&runtime_id)
                .await
                .expect("load durable terminal batches after rejection"),
        );
        assert_eq!(
            shell_after, shell_before,
            "split-run rejection must not adopt either shell owner binding"
        );
        assert_eq!(
            durable_after, durable_before,
            "split-run rejection must not persist either owner adoption"
        );
    }

    #[tokio::test]
    async fn conflicting_machine_run_correlation_rejects_before_any_owner_mutation() {
        use crate::input_state::{InteractionTerminalBatchKey, InteractionTerminalCandidate};
        use crate::store::RuntimeStore;

        let runtime_id = LogicalRuntimeId::new("conflicting-run-terminal-recovery");
        let session_id = SessionId::new();
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let store_trait: Arc<dyn RuntimeStore> = store.clone();
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let mut persistent =
            PersistentRuntimeDriver::new(runtime_id.clone(), store_trait, blob_store);
        persistent
            .inner_mut()
            .install_registered_authority_for_test(
                crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
                Some(&runtime_id),
                Some(2),
                Some(crate::meerkat_machine::dsl::Generation::from(2)),
                Some(crate::meerkat_machine::dsl::RuntimeEpochId::from(
                    "current-epoch".to_string(),
                )),
                crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
            )
            .expect("seed current runtime attachment authority");
        let durable_run_id = RunId::new();
        seed_terminal_recovery_outbox(
            &mut persistent,
            &session_id,
            &runtime_id,
            InteractionTerminalBatchKey::Run {
                run_id: durable_run_id,
            },
            InteractionTerminalCandidate::CompletedWithoutResult,
        )
        .await;

        let machine_run_id = RunId::new();
        let mut driver = DriverEntry::Persistent(persistent);
        machine_recover_runtime_completion_result_correlation(
            &driver,
            &machine_run_id,
            crate::input_state::RuntimeCompletionTerminalRecovery::NonMachine,
        )
        .expect("seed a different machine-owned run correlation");
        let shell_before = driver
            .as_driver()
            .stored_input_states_snapshot()
            .expect("snapshot seeded terminal batch");
        for stored in &shell_before {
            store
                .persist_input_state(&runtime_id, &persistable(stored.clone()))
                .await
                .expect("persist seeded terminal batch");
        }
        let shell_before = serialized_input_states(shell_before);
        let durable_before = serialized_input_states(
            store
                .load_input_states_strict(&runtime_id)
                .await
                .expect("load durable terminal batch"),
        );

        let error = match driver.interaction_terminal_recovery_batches().await {
            Ok(_) => panic!("a different machine-owned run correlation must fail closed"),
            Err(error) => error,
        };
        assert!(
            matches!(error, RuntimeDriverError::ValidationFailed { .. }),
            "unexpected correlation recovery error: {error}"
        );
        assert_eq!(
            serialized_input_states(
                driver
                    .as_driver()
                    .stored_input_states_snapshot()
                    .expect("snapshot terminal batch after rejection"),
            ),
            shell_before,
            "correlation rejection must precede shell owner adoption"
        );
        assert_eq!(
            serialized_input_states(
                store
                    .load_input_states_strict(&runtime_id)
                    .await
                    .expect("load durable terminal batch after rejection"),
            ),
            durable_before,
            "correlation rejection must precede durable owner adoption"
        );
    }

    #[test]
    fn recovered_durability_retention_is_generated() {
        let mut state = crate::input_state::InputState::new_accepted(InputId::new());

        state.durability = Some(crate::input::InputDurability::Ephemeral);
        assert_eq!(
            machine_classify_recovered_input_durability(&state, false)
                .expect("generated durability classification should accept ephemeral witness"),
            crate::meerkat_machine::dsl::RecoveredInputRecoveryDisposition::Discard
        );
        assert_eq!(
            machine_classify_recovered_input_durability(&state, true).expect(
                "generated durability classification should accept an ephemeral terminal carrier"
            ),
            crate::meerkat_machine::dsl::RecoveredInputRecoveryDisposition::Retain,
            "a pending terminal carrier is kept whatever its durability"
        );

        state.durability = Some(crate::input::InputDurability::Durable);
        for pending_terminal_carrier in [false, true] {
            assert_eq!(
                machine_classify_recovered_input_durability(&state, pending_terminal_carrier)
                    .expect("generated durability classification should accept durable witness"),
                crate::meerkat_machine::dsl::RecoveredInputRecoveryDisposition::Retain
            );
        }

        state.durability = Some(crate::input::InputDurability::Derived);
        for pending_terminal_carrier in [false, true] {
            assert_eq!(
                machine_classify_recovered_input_durability(&state, pending_terminal_carrier)
                    .expect("generated durability classification should accept derived witness"),
                crate::meerkat_machine::dsl::RecoveredInputRecoveryDisposition::Retain
            );
        }

        state.durability = None;
        for pending_terminal_carrier in [false, true] {
            assert_eq!(
                machine_classify_recovered_input_durability(&state, pending_terminal_carrier)
                    .expect("generated durability classification should accept missing witness"),
                crate::meerkat_machine::dsl::RecoveredInputRecoveryDisposition::Retain
            );
        }
    }

    fn recovered_admission_rejection(state: crate::input_state::InputState) -> String {
        let seed = queued_seed();
        let entry = machine_build_recovered_ingress_entry(&state, &seed)
            .expect("test state should carry the recovered admission witness fields");
        let mut driver = crate::driver::ephemeral::EphemeralRuntimeDriver::new(
            LogicalRuntimeId::new("recovered-admission-authority-test"),
        );
        let input_id = state.input_id.clone();
        let err = driver
            .admit_recovered_to_ingress(
                input_id.clone(),
                entry.runtime_semantics,
                &state,
                &seed,
                None,
                None,
                None,
            )
            .expect_err("generated recovered-admission authority must reject this witness");
        assert!(
            driver.admitted_runtime_semantics(&input_id).is_none(),
            "rejected recovered admission must not record runtime semantics"
        );
        err.to_string()
    }

    #[test]
    fn recovered_ingress_entry_requires_persisted_input_for_content_shape() {
        let mut state = crate::input_state::InputState::new_accepted(InputId::new());
        state.policy = Some(crate::input_state::PolicySnapshot {
            version: crate::policy_table::generated_default_policy_version(),
            decision: policy(ApplyMode::StageRunStart),
        });

        assert!(
            machine_build_recovered_ingress_entry(&state, &queued_seed()).is_none(),
            "recovery must not synthesize an unknown admitted-input content shape"
        );
    }

    #[test]
    fn recovered_ingress_entry_requires_runtime_semantics_stamp() {
        let input = Input::Prompt(crate::input::PromptInput::new("queued prompt", None));
        let mut state = crate::input_state::InputState::new_accepted(input.id().clone());
        state.persisted_input = Some(input);
        state.policy = Some(crate::input_state::PolicySnapshot {
            version: crate::policy_table::generated_default_policy_version(),
            decision: policy(ApplyMode::StageRunStart),
        });

        assert!(
            machine_build_recovered_ingress_entry(&state, &queued_seed()).is_none(),
            "recovery must not derive execution kind from payload/policy when the durable runtime semantics stamp is missing"
        );
    }

    #[test]
    fn recovered_ingress_entry_requires_generated_recovery_lane() {
        let input = Input::Prompt(crate::input::PromptInput::new("queued prompt", None));
        let mut state = crate::input_state::InputState::new_accepted(input.id().clone());
        state.runtime_semantics = Some(generated_runtime_semantics(&input));
        state.persisted_input = Some(input);
        let mut seed = queued_seed();
        seed.recovery_lane = None;

        assert!(
            machine_build_recovered_ingress_entry(&state, &seed).is_none(),
            "recovery must not derive lane metadata from policy or handling-mode caches"
        );
    }

    #[test]
    fn recovered_admission_authority_rejects_prompt_stamped_as_resume_pending() {
        let input = Input::Prompt(crate::input::PromptInput::new("queued prompt", None));
        let decision = policy(ApplyMode::StageRunStart);
        let mut runtime_semantics = generated_runtime_semantics(&input);
        runtime_semantics.execution_kind =
            meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending;
        let state = state_with_runtime_semantics(input, decision, runtime_semantics);

        assert!(
            recovered_admission_rejection(state)
                .contains("generated recovered-admission authority"),
            "recovery must reject a prompt row whose durable stamp says ResumePending"
        );
    }

    #[test]
    fn recovered_admission_authority_rejects_continuation_stamped_as_content_turn() {
        let input = Input::Continuation(
            crate::input::ContinuationInput::detached_background_op_completed(),
        );
        let decision = policy(ApplyMode::StageRunBoundary);
        let mut runtime_semantics = generated_runtime_semantics(&input);
        runtime_semantics.execution_kind =
            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn;
        let state = state_with_runtime_semantics(input, decision, runtime_semantics);

        assert!(
            recovered_admission_rejection(state)
                .contains("generated recovered-admission authority"),
            "recovery must reject a continuation row whose durable stamp says ContentTurn"
        );
    }

    #[test]
    fn recovered_admission_authority_rejects_immediate_boundary_on_queue_lane() {
        let input = Input::Prompt(crate::input::PromptInput::new("queued prompt", None));
        let decision = policy(ApplyMode::StageRunStart);
        let mut runtime_semantics = generated_runtime_semantics(&input);
        runtime_semantics.boundary =
            meerkat_core::lifecycle::run_primitive::RunApplyBoundary::Immediate;
        let state = state_with_runtime_semantics(input, decision, runtime_semantics);

        assert!(
            recovered_admission_rejection(state)
                .contains("generated recovered-admission authority"),
            "recovery must reject an immediate runtime boundary without a generated steer lane"
        );
    }

    #[test]
    fn recovered_admission_authority_rejects_terminal_intent_mismatch() {
        let input = crate::input::peer_response_terminal_input(
            meerkat_core::comms::PeerId::new(),
            Some(meerkat_core::comms::PeerName::new("reviewer").expect("peer name")),
            meerkat_core::PeerCorrelationId::new(),
            meerkat_contracts::PeerResponseTerminalStatusWire::Completed,
            serde_json::json!({"status": "complete"}),
        );
        let decision = policy(ApplyMode::StageRunStart);
        let mut runtime_semantics = generated_runtime_semantics(&input);
        runtime_semantics.peer_response_terminal_apply_intent = None;
        let state = state_with_runtime_semantics(input, decision, runtime_semantics);

        assert!(
            recovered_admission_rejection(state)
                .contains("generated recovered-admission authority"),
            "recovery must reject a terminal peer-response stamp with missing terminal apply intent"
        );
    }

    #[tokio::test]
    async fn persistent_recovery_rejects_state_without_runtime_semantics_stamp() {
        use crate::store::RuntimeStore;

        let runtime_id = LogicalRuntimeId::new("missing-runtime-semantics-stamp");
        let input = Input::Prompt(crate::input::PromptInput::new("queued prompt", None));
        let input_id = input.id().clone();
        let mut state = crate::input_state::InputState::new_accepted(input_id.clone());
        state.persisted_input = Some(input);
        state.policy = Some(crate::input_state::PolicySnapshot {
            version: crate::policy_table::generated_default_policy_version(),
            decision: policy(ApplyMode::StageRunStart),
        });
        let mut seed = InputStateSeed::new_accepted();
        seed.phase = InputLifecycleState::Queued;
        let bundle = crate::input_state::StoredInputState { state, seed };
        let store = crate::store::memory::InMemoryRuntimeStore::new();
        store
            .persist_input_state(&runtime_id, &persistable(bundle))
            .await
            .expect("persist corrupt recovered input state");

        let mut driver = crate::driver::ephemeral::EphemeralRuntimeDriver::new(runtime_id.clone());
        let err = machine_recover_persistent_driver(&store, &runtime_id, &mut driver)
            .await
            .expect_err("unstamped recovered input must not recover through local classification");

        assert!(
            err.to_string()
                .contains("missing runtime execution semantics stamp"),
            "unexpected recovery error: {err}"
        );
        assert!(
            driver.input_state(&input_id).is_none(),
            "failed recovery must not leave a ledger-only input row"
        );
    }

    #[tokio::test]
    async fn persistent_recovery_accepts_state_without_policy_snapshot_when_lane_witness_exists() {
        use crate::store::RuntimeStore;

        let runtime_id = LogicalRuntimeId::new("policyless-with-generated-lane");
        let input = Input::Prompt(crate::input::PromptInput::new("queued prompt", None));
        let input_id = input.id().clone();
        let mut state = crate::input_state::InputState::new_accepted(input_id.clone());
        state.runtime_semantics = Some(generated_runtime_semantics(&input));
        state.persisted_input = Some(input);
        let seed = queued_seed_with_admission_sequence(10);
        let bundle = crate::input_state::StoredInputState { state, seed };
        let store = crate::store::memory::InMemoryRuntimeStore::new();
        store
            .persist_input_state(&runtime_id, &persistable(bundle))
            .await
            .expect("persist corrupt recovered input state");

        let mut driver = crate::driver::ephemeral::EphemeralRuntimeDriver::new(runtime_id.clone());
        machine_recover_persistent_driver(&store, &runtime_id, &mut driver)
            .await
            .expect("policy-less recovered input should recover through generated lane witness");

        assert!(
            driver.input_state(&input_id).is_some(),
            "successful recovery should restore the input row"
        );
        assert_eq!(driver.queue_lane(), vec![input_id]);
    }

    /// A host that stops while a job-end turn is queued leaves that turn's
    /// continuation in the store, as its producer built it and as admission
    /// stamped it. The next process recovers the runtime and serves the
    /// session: the continuation is not recovered (the job's end is told by
    /// the shell's notice after a restart), and a prompt queued behind it is
    /// recovered as the store holds it.
    #[tokio::test]
    async fn persistent_recovery_serves_a_runtime_whose_job_end_turn_was_queued_at_the_stop() {
        use crate::store::RuntimeStore;

        let runtime_id = LogicalRuntimeId::new("job-end-turn-queued-at-the-stop");
        let record = meerkat_core::types::SystemNoticeMessage::persisted_background_job(
            "shell",
            "job-1",
            meerkat_core::event::BackgroundJobTerminalStatus::Completed,
            "exit code 0".to_string(),
        );
        let job_end = Input::Continuation(crate::input::ContinuationInput::starter_job_ended(
            record,
            Vec::new(),
        ));
        let job_end_id = job_end.id().clone();
        let mut state = crate::input_state::InputState::new_accepted(job_end_id.clone());
        state.durability = Some(job_end.header().durability);
        state.runtime_semantics = Some(
            crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(
                &job_end, true,
            )
            .expect("the job-end continuation's generated admission"),
        );
        state.persisted_input = Some(job_end);
        let job_end_row = crate::input_state::StoredInputState {
            state,
            seed: queued_seed_with_admission_sequence(10),
        };

        let prompt = Input::Prompt(crate::input::PromptInput::new("queued prompt", None));
        let prompt_id = prompt.id().clone();
        let mut state = crate::input_state::InputState::new_accepted(prompt_id.clone());
        state.runtime_semantics = Some(generated_runtime_semantics(&prompt));
        state.persisted_input = Some(prompt);
        let prompt_row = crate::input_state::StoredInputState {
            state,
            seed: queued_seed_with_admission_sequence(11),
        };

        let store = crate::store::memory::InMemoryRuntimeStore::new();
        for row in [job_end_row, prompt_row] {
            store
                .persist_input_state(&runtime_id, &persistable(row))
                .await
                .expect("persist the queued row");
        }

        let mut driver = crate::driver::ephemeral::EphemeralRuntimeDriver::new(runtime_id.clone());
        machine_recover_persistent_driver(&store, &runtime_id, &mut driver)
            .await
            .expect("a runtime whose job-end turn was queued at the stop recovers");

        assert!(
            driver.input_state(&job_end_id).is_none(),
            "the job-end continuation is not recovered"
        );
        assert_eq!(driver.queue_lane(), vec![prompt_id]);
    }

    /// A crash during a materialization rollback that began with the keep
    /// disposition leaves the keep in the unregister's progress record. The
    /// new process recovers the session's inputs from the store before it
    /// serves anything, then replays the unregister: the keep still stands
    /// (the new registration served no live work), and its stop keeps the
    /// recovered prompt exactly as the store holds it, as the interrupted
    /// rollback would.
    #[tokio::test]
    async fn a_replayed_keep_unregister_keeps_what_the_new_process_recovered() {
        use crate::store::RuntimeStore;
        use crate::traits::RuntimeDriver as _;

        let runtime_id = LogicalRuntimeId::new("replayed-keep-unregister");
        let input = Input::Prompt(crate::input::PromptInput::new(
            "queued when the process stopped",
            None,
        ));
        let input_id = input.id().clone();
        let mut state = crate::input_state::InputState::new_accepted(input_id.clone());
        state.runtime_semantics = Some(generated_runtime_semantics(&input));
        state.persisted_input = Some(input);
        let bundle = crate::input_state::StoredInputState {
            state,
            seed: queued_seed_with_admission_sequence(1),
        };
        let store = crate::store::memory::InMemoryRuntimeStore::new();
        store
            .persist_input_state(&runtime_id, &persistable(bundle))
            .await
            .expect("persist the queued prompt's row");

        let mut driver = crate::driver::ephemeral::EphemeralRuntimeDriver::new(runtime_id.clone());
        driver
            .ensure_contract_session_authority()
            .expect("contract session authority");
        let progress =
            crate::store::MachineUnregisterProgressSnapshot::new(true, true, true, false, false)
                .with_keeps_recovered_inputs(true);
        machine_recover_persistent_inputs(&store, &runtime_id, &mut driver, Some(&progress))
            .await
            .expect("the new process recovers the prompt and replays the keep");
        {
            let authority = driver.shared_dsl_authority();
            let authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            assert_eq!(
                authority.state().unregister_queued_inputs,
                crate::meerkat_machine::dsl::UnregisterQueuedInputsDisposition::Keep,
                "a registration that served no live work keeps"
            );
        }

        let active = driver.active_input_ids();
        let before_exit = driver.stop_retained_input_ids(&active).unwrap();
        let kept = driver.stop_non_terminal_inputs(&before_exit).unwrap();
        assert_eq!(kept, vec![input_id.clone()], "the recovered prompt is kept");
        let state = driver.input_state(&input_id).expect("the prompt's row");
        assert!(state.stop_requeue.is_none(), "kept with no requeue mark");
        assert_eq!(
            driver.input_phase(&input_id),
            Some(InputLifecycleState::Queued)
        );
    }

    #[tokio::test]
    async fn persistent_recovery_normalizes_cold_running_lifecycle_to_idle() {
        use crate::store::RuntimeStore;

        let session_id = SessionId::new();
        let runtime_id = LogicalRuntimeId::for_session(&session_id);
        let store = crate::store::memory::InMemoryRuntimeStore::new();
        store
            .commit_machine_lifecycle(
                &runtime_id,
                crate::store::MachineLifecycleCommit::new_with_binding(
                    RuntimeState::Running,
                    crate::store::MachineLifecycleBindingFacts::new(None, None, None, None),
                    crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                ),
                &[],
            )
            .await
            .expect("persist cold Running lifecycle fixture");

        let mut driver = crate::driver::ephemeral::EphemeralRuntimeDriver::new(runtime_id.clone());
        machine_recover_persistent_driver(&store, &runtime_id, &mut driver)
            .await
            .expect("cold Running lifecycle should normalize through generated authority");

        assert_eq!(driver.phase(), RuntimeState::Idle);
        assert!(driver.current_run_id().is_none());
        assert!(driver.pre_run_phase().is_none());
    }

    #[tokio::test]
    async fn cold_runtime_normalization_preserves_supervisor_and_unregister_custody() {
        use crate::store::{MachineLifecycleObservation, RuntimeStore};

        let session_id = SessionId::new();
        let runtime_id = LogicalRuntimeId::for_session(&session_id);
        let store = crate::store::memory::InMemoryRuntimeStore::new();
        let supervisor_pubkey = [0x11; 32];
        let supervisor = crate::store::SupervisorAuthoritySnapshot::Bound(
            crate::store::SupervisorBindingReceipt::new(
                "supervisor".to_string(),
                meerkat_core::comms::PeerId::from_ed25519_pubkey(&supervisor_pubkey).as_str(),
                "inproc://supervisor".to_string(),
                crate::comms_drain::encode_supervisor_signing_public_key(supervisor_pubkey),
                7,
            ),
        );
        let unregister_progress =
            crate::store::MachineUnregisterProgressSnapshot::new(true, false, true, false, false);
        store
            .commit_machine_lifecycle(
                &runtime_id,
                crate::store::MachineLifecycleCommit::new_with_binding_and_unregister_progress(
                    RuntimeState::Running,
                    crate::store::MachineLifecycleBindingFacts::new(
                        Some("dead-runtime".to_string()),
                        Some(41),
                        Some(9),
                        Some("dead-process-epoch".to_string()),
                    ),
                    supervisor.clone(),
                    Some(unregister_progress.clone()),
                ),
                &[],
            )
            .await
            .expect("persist cold lifecycle with independent custody");

        let reconciled = reconcile_runtime_authority_for_cold_recovery(
            &store,
            &runtime_id,
            &session_id,
            &meerkat_core::RuntimeEpochId::new(),
        )
        .await
        .expect("cold lifecycle should normalize without erasing custody");
        assert_eq!(
            reconciled.unregister_progress,
            Some(unregister_progress.clone())
        );

        let MachineLifecycleObservation::Decoded { record, .. } = store
            .observe_machine_lifecycle(&runtime_id)
            .await
            .expect("observe normalized lifecycle")
        else {
            panic!("normalized lifecycle must decode");
        };
        assert_eq!(record.runtime_state(), Some(RuntimeState::Idle));
        assert_eq!(
            record.binding(),
            &crate::store::MachineLifecycleBindingFacts::default()
        );
        assert_eq!(record.supervisor_authority(), &supervisor);
        assert_eq!(record.unregister_progress(), Some(&unregister_progress));
    }

    /// A predecessor settlement's reconcile keeps its placement witness in
    /// the clean row it converges to (record version 7), whether it
    /// normalizes a bound row or finds the row converged without it, and
    /// writes it once: a converged row that already carries it is left as it
    /// is, by the settlement's repeat and by a plain registration alike.
    #[tokio::test]
    async fn a_settlement_reconcile_keeps_its_placement_witness_in_the_converged_row() {
        use crate::store::{MachineLifecycleObservation, RuntimeStore};

        let placement = crate::input_state::InteractionTerminalPlacement {
            agent_runtime_id: "predecessor-runtime".to_string(),
            fence_token: 41,
            runtime_generation: 9,
            runtime_epoch_id: Some("predecessor-epoch".to_string()),
        };
        let observe = |store: &crate::store::memory::InMemoryRuntimeStore,
                       runtime_id: &LogicalRuntimeId| {
            let store = store.clone();
            let runtime_id = runtime_id.clone();
            async move {
                let MachineLifecycleObservation::Decoded { record, version } = store
                    .observe_machine_lifecycle(&runtime_id)
                    .await
                    .expect("observe the lifecycle row")
                else {
                    panic!("the lifecycle row decodes");
                };
                (record, version)
            }
        };

        // A bound row: normalization writes the clean row with the witness.
        let session_id = SessionId::new();
        let runtime_id = LogicalRuntimeId::for_session(&session_id);
        let store = crate::store::memory::InMemoryRuntimeStore::new();
        store
            .commit_machine_lifecycle(
                &runtime_id,
                crate::store::MachineLifecycleCommit::new_with_binding(
                    RuntimeState::Idle,
                    placement.lifecycle_binding(),
                    crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                ),
                &[],
            )
            .await
            .expect("persist the predecessor's bound row");
        reconcile_runtime_authority_for_cold_recovery_with_placement_witness(
            &store,
            &runtime_id,
            &session_id,
            &meerkat_core::RuntimeEpochId::new(),
            Some(&placement),
        )
        .await
        .expect("the settlement's reconcile converges");
        let (record, version) = observe(&store, &runtime_id).await;
        assert_eq!(record.runtime_state(), Some(RuntimeState::Idle));
        assert_eq!(
            record.binding(),
            &crate::store::MachineLifecycleBindingFacts::default()
        );
        assert_eq!(
            record.record_version(),
            crate::store::PLACEMENT_WITNESS_MACHINE_LIFECYCLE_STORE_RECORD_VERSION
        );
        assert_eq!(
            record.placement_witness(),
            Some(&placement.lifecycle_binding())
        );

        // Converged with the witness: the repeat and a plain registration
        // write nothing.
        reconcile_runtime_authority_for_cold_recovery_with_placement_witness(
            &store,
            &runtime_id,
            &session_id,
            &meerkat_core::RuntimeEpochId::new(),
            Some(&placement),
        )
        .await
        .expect("the repeat converges");
        reconcile_runtime_authority_for_cold_recovery(
            &store,
            &runtime_id,
            &session_id,
            &meerkat_core::RuntimeEpochId::new(),
        )
        .await
        .expect("a plain registration converges");
        assert_eq!(observe(&store, &runtime_id).await.1, version);

        // A clean row without the witness: the settlement writes it once.
        let session_id = SessionId::new();
        let runtime_id = LogicalRuntimeId::for_session(&session_id);
        let store = crate::store::memory::InMemoryRuntimeStore::new();
        store
            .commit_machine_lifecycle(
                &runtime_id,
                crate::store::MachineLifecycleCommit::new_with_binding(
                    RuntimeState::Idle,
                    crate::store::MachineLifecycleBindingFacts::default(),
                    crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                ),
                &[],
            )
            .await
            .expect("persist a clean row");
        let (clean, clean_version) = observe(&store, &runtime_id).await;
        assert_eq!(clean.placement_witness(), None);
        reconcile_runtime_authority_for_cold_recovery_with_placement_witness(
            &store,
            &runtime_id,
            &session_id,
            &meerkat_core::RuntimeEpochId::new(),
            Some(&placement),
        )
        .await
        .expect("the settlement's reconcile converges");
        let (witnessed, witnessed_version) = observe(&store, &runtime_id).await;
        assert_ne!(witnessed_version, clean_version);
        assert_eq!(
            witnessed.placement_witness(),
            Some(&placement.lifecycle_binding())
        );
        assert_eq!(witnessed.binding(), clean.binding());
    }

    #[tokio::test]
    async fn cold_runtime_driver_totalizes_decoded_torn_observation_product() {
        use crate::store::{MachineLifecycleObservation, RuntimeStore};

        let session_id = SessionId::new();
        let runtime_id = LogicalRuntimeId::for_session(&session_id);
        let run_id = RunId::new();
        let states = [
            None,
            Some(RuntimeState::Initializing),
            Some(RuntimeState::Idle),
            Some(RuntimeState::Attached),
            Some(RuntimeState::Running),
            Some(RuntimeState::Retired),
            Some(RuntimeState::Stopped),
            Some(RuntimeState::Destroyed),
        ];
        let pre_run_phases = [
            None,
            Some(crate::store::MachineLifecyclePreRunPhase::Idle),
            Some(crate::store::MachineLifecyclePreRunPhase::Attached),
            Some(crate::store::MachineLifecyclePreRunPhase::Retired),
        ];

        let mut classified = 0usize;
        for state in states {
            for binding_bits in 0u8..16 {
                for run_present in [false, true] {
                    for pre_run_phase in pre_run_phases {
                        let raw = serde_json::to_vec(&serde_json::json!({
                            "record_version": crate::store::MACHINE_LIFECYCLE_STORE_RECORD_VERSION,
                            "runtime_state": state,
                            "binding": {
                                "agent_runtime_id": (binding_bits & 1 != 0).then(|| runtime_id.0.clone()),
                                "fence_token": (binding_bits & 2 != 0).then_some(41_u64),
                                "runtime_generation": (binding_bits & 4 != 0).then_some(7_u64),
                                "runtime_epoch_id": (binding_bits & 8 != 0).then_some("dead-process-epoch"),
                            },
                            "current_run_id": run_present.then_some(&run_id),
                            "pre_run_phase": pre_run_phase,
                            "supervisor_authority": { "kind": "unbound_no_receipt" },
                            "unregister_progress": null,
                            "live_bridge_recovery": crate::live_execution::LiveBridgeRecoveryImage::default(),
                        }))
                        .expect("serialize torn runtime observation");
                        let store = crate::store::InMemoryRuntimeStore::new();
                        store.seed_machine_lifecycle_raw(&runtime_id, raw).await;

                        let reconciled = reconcile_runtime_authority_for_cold_recovery(
                            &store,
                            &runtime_id,
                            &session_id,
                            &meerkat_core::RuntimeEpochId::new(),
                        )
                        .await
                        .expect("every decoded torn tuple must converge through a typed decision");
                        assert_eq!(
                            reconciled.authority.state().lifecycle_phase,
                            crate::meerkat_machine::dsl::MeerkatPhase::Idle
                        );
                        let MachineLifecycleObservation::Decoded { record, .. } =
                            store.observe_machine_lifecycle(&runtime_id).await.unwrap()
                        else {
                            panic!("reconciled lifecycle row must decode");
                        };
                        assert_eq!(record.runtime_state(), Some(RuntimeState::Idle));
                        // The clean UNPLACED Idle row is the classifier's fixed
                        // point, so it is left byte-identical - including a
                        // retained entry epoch, which is a registration fact of
                        // the process that wrote the row rather than evidence of a
                        // torn placement. Every other tuple is normalized to a
                        // cleared placement.
                        // `trailing_zeros() >= 3`: the three placement bits
                        // (runtime id, fence token, generation) are all clear.
                        let converged_fixed_point = state == Some(RuntimeState::Idle)
                            && binding_bits.trailing_zeros() >= 3
                            && !run_present
                            && pre_run_phase.is_none();
                        let expected_binding = if converged_fixed_point && binding_bits & 8 != 0 {
                            crate::store::MachineLifecycleBindingFacts::new(
                                None,
                                None,
                                None,
                                Some("dead-process-epoch".to_string()),
                            )
                        } else {
                            crate::store::MachineLifecycleBindingFacts::default()
                        };
                        assert_eq!(record.binding(), &expected_binding);
                        assert_eq!(
                            record.run(),
                            &crate::store::MachineLifecycleRunFacts::default()
                        );
                        classified += 1;
                    }
                }
            }
        }
        assert_eq!(classified, 1_024);
    }

    #[tokio::test]
    async fn cold_runtime_driver_blocks_unsafe_bytes_and_requeues_transport_or_conflict() {
        use crate::store::{MachineLifecycleObservation, RuntimeStore};

        let session_id = SessionId::new();
        let runtime_id = LogicalRuntimeId::for_session(&session_id);
        for raw in [
            br"not-json".to_vec(),
            br#"{"record_version":999,"future":"opaque"}"#.to_vec(),
        ] {
            let store = crate::store::InMemoryRuntimeStore::new();
            store
                .seed_machine_lifecycle_raw(&runtime_id, raw.clone())
                .await;
            let error = match reconcile_runtime_authority_for_cold_recovery(
                &store,
                &runtime_id,
                &session_id,
                &meerkat_core::RuntimeEpochId::new(),
            )
            .await
            {
                Ok(_) => panic!("malformed and unsupported rows must fail closed"),
                Err(error) => error,
            };
            assert!(matches!(
                error,
                RuntimeDriverError::RecoveryRepairBlocked { .. }
            ));
            assert_eq!(
                store
                    .load_machine_lifecycle_record(&runtime_id)
                    .await
                    .unwrap(),
                Some(raw),
                "blocked evidence must remain byte-identical"
            );
        }

        let unavailable = crate::store::InMemoryRuntimeStore::new();
        unavailable.fail_next_machine_lifecycle_observation();
        assert!(matches!(
            reconcile_runtime_authority_for_cold_recovery(
                &unavailable,
                &runtime_id,
                &session_id,
                &meerkat_core::RuntimeEpochId::new(),
            )
            .await,
            Err(RuntimeDriverError::RecoveryBackoff { .. })
        ));

        let conflict = crate::store::InMemoryRuntimeStore::new();
        conflict
            .commit_machine_lifecycle(
                &runtime_id,
                crate::store::MachineLifecycleCommit::new_with_binding(
                    RuntimeState::Running,
                    crate::store::MachineLifecycleBindingFacts::default(),
                    crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                ),
                &[],
            )
            .await
            .unwrap();
        conflict.conflict_next_machine_lifecycle_cas();
        assert!(matches!(
            reconcile_runtime_authority_for_cold_recovery(
                &conflict,
                &runtime_id,
                &session_id,
                &meerkat_core::RuntimeEpochId::new(),
            )
            .await,
            Err(RuntimeDriverError::RecoveryBackoff { .. })
        ));
        assert!(matches!(
            conflict.observe_machine_lifecycle(&runtime_id).await.unwrap(),
            MachineLifecycleObservation::Decoded { ref record, .. }
                if record.runtime_state() == Some(RuntimeState::Running)
        ));

        reconcile_runtime_authority_for_cold_recovery(
            &conflict,
            &runtime_id,
            &session_id,
            &meerkat_core::RuntimeEpochId::new(),
        )
        .await
        .expect("requeued conflict must converge on its next pass");
        let fixed_version = conflict
            .observe_machine_lifecycle(&runtime_id)
            .await
            .unwrap()
            .version()
            .cloned()
            .expect("fixed lifecycle row version");
        reconcile_runtime_authority_for_cold_recovery(
            &conflict,
            &runtime_id,
            &session_id,
            &meerkat_core::RuntimeEpochId::new(),
        )
        .await
        .expect("fixed point must remain converged");
        assert_eq!(
            conflict
                .observe_machine_lifecycle(&runtime_id)
                .await
                .unwrap()
                .version(),
            Some(&fixed_version),
            "a converged second pass must not rewrite the lifecycle row"
        );
    }

    #[tokio::test]
    async fn persistent_recovery_rejects_state_without_persisted_input_content_shape() {
        use crate::store::RuntimeStore;

        let runtime_id = LogicalRuntimeId::new("missing-persisted-input-content-shape");
        let input_id = InputId::new();
        let store = crate::store::memory::InMemoryRuntimeStore::new();
        let bundle = crate::input_state::StoredInputState::new_accepted(input_id.clone());
        store
            .persist_input_state(&runtime_id, &persistable(bundle))
            .await
            .expect("persist corrupt recovered input state");

        let mut driver = crate::driver::ephemeral::EphemeralRuntimeDriver::new(runtime_id.clone());
        let err = machine_recover_persistent_driver(&store, &runtime_id, &mut driver)
            .await
            .expect_err("missing persisted input must not recover as a ledger-only row");

        assert!(
            err.to_string()
                .contains("cannot derive admitted-input content shape"),
            "unexpected recovery error: {err}"
        );
        assert!(
            driver.input_state(&input_id).is_none(),
            "failed recovery must not leave a ledger-only input row"
        );
    }

    #[tokio::test]
    async fn persistent_recovery_rejects_queued_state_without_admission_sequence() {
        use crate::store::RuntimeStore;

        let runtime_id = LogicalRuntimeId::new("missing-admission-sequence");
        let input = Input::Prompt(crate::input::PromptInput::new("queued prompt", None));
        let input_id = input.id().clone();
        let decision = policy(ApplyMode::StageRunStart);
        let runtime_semantics = generated_runtime_semantics(&input);
        let state = state_with_runtime_semantics(input, decision, runtime_semantics);
        let bundle = crate::input_state::StoredInputState {
            state,
            seed: queued_seed(),
        };
        let store = crate::store::memory::InMemoryRuntimeStore::new();
        store
            .persist_input_state(&runtime_id, &persistable(bundle))
            .await
            .expect("persist corrupt recovered input state");

        let mut driver = crate::driver::ephemeral::EphemeralRuntimeDriver::new(runtime_id.clone());
        let err = machine_recover_persistent_driver(&store, &runtime_id, &mut driver)
            .await
            .expect_err("queued recovery must fail closed without generated order witness");

        assert!(
            err.to_string().contains("RecoverInputLifecycle"),
            "unexpected recovery error: {err}"
        );
        assert!(
            driver.input_state(&input_id).is_none(),
            "failed recovery must not leave a ledger-only input row"
        );
    }

    #[tokio::test]
    async fn persistent_recovery_restores_queue_order_from_admission_sequence() {
        use crate::store::RuntimeStore;

        let runtime_id = LogicalRuntimeId::new("restore-admission-sequence");
        let first_input = Input::Prompt(crate::input::PromptInput::new("first", None));
        let second_input = Input::Prompt(crate::input::PromptInput::new("second", None));
        let first_id = first_input.id().clone();
        let second_id = second_input.id().clone();
        let first_decision = policy(ApplyMode::StageRunStart);
        let second_decision = policy(ApplyMode::StageRunStart);
        let first_state = state_with_runtime_semantics(
            first_input,
            first_decision.clone(),
            generated_runtime_semantics_by_kind(crate::identifiers::InputKind::Prompt),
        );
        let second_state = state_with_runtime_semantics(
            second_input,
            second_decision.clone(),
            generated_runtime_semantics_by_kind(crate::identifiers::InputKind::Prompt),
        );
        let first_bundle = crate::input_state::StoredInputState {
            state: first_state,
            seed: queued_seed_with_admission_sequence(10),
        };
        let second_bundle = crate::input_state::StoredInputState {
            state: second_state,
            seed: queued_seed_with_admission_sequence(20),
        };
        let store = crate::store::memory::InMemoryRuntimeStore::new();
        store
            .persist_input_state(&runtime_id, &persistable(second_bundle))
            .await
            .expect("persist later input first");
        store
            .persist_input_state(&runtime_id, &persistable(first_bundle))
            .await
            .expect("persist earlier input second");

        let mut driver = crate::driver::ephemeral::EphemeralRuntimeDriver::new(runtime_id.clone());
        machine_recover_persistent_driver(&store, &runtime_id, &mut driver)
            .await
            .expect("recover queued inputs");

        assert_eq!(
            driver.queue_lane(),
            vec![first_id.clone(), second_id.clone()],
            "queue order must follow the machine-owned recovered admission sequence, not store iteration order"
        );
        assert_eq!(
            driver.admission_order(),
            vec![first_id.clone(), second_id.clone()],
            "public admission projection must follow the machine-owned recovered admission sequence, not store iteration order"
        );
        assert_eq!(driver.input_admission_sequence(&first_id), Some(10));
        assert_eq!(driver.input_admission_sequence(&second_id), Some(20));
    }

    #[tokio::test]
    async fn ephemeral_recovery_rejects_state_without_persisted_input_content_shape() {
        let runtime_id = LogicalRuntimeId::new("ephemeral-missing-persisted-content-shape");
        let mut driver = crate::driver::ephemeral::EphemeralRuntimeDriver::new(runtime_id);
        let input = Input::Prompt(crate::input::PromptInput::new("queued prompt", None));
        let input_id = input.id().clone();

        driver.accept_input(input).await.expect("accept input");
        driver
            .ledger_mut()
            .get_mut(&input_id)
            .expect("accepted input ledger state")
            .persisted_input = None;

        let err = machine_recover_ephemeral_driver(&mut driver)
            .expect_err("missing persisted input must not be silently skipped");

        assert!(
            err.to_string()
                .contains("cannot derive admitted-input content shape"),
            "unexpected recovery error: {err}"
        );
    }

    /// An input a store-owned recovery ended outside this runtime is adopted
    /// with the terminal its row holds, and its waiter is told that terminal:
    /// a consumed input's waiter that a recovery consumed it, an abandoned
    /// input's that one abandoned it and why, never that it was consumed.
    #[tokio::test]
    async fn an_input_adopted_from_an_outside_terminal_tells_its_waiter_that_terminal() {
        use crate::store::RuntimeStore;

        let (runtime_id, _session_id, store, mut persistent) =
            registered_persistent_driver_for_test("outside-terminal-waiters").await;
        let consumed = Input::Prompt(crate::input::PromptInput::new("consumed outside", None));
        let consumed_id = consumed.id().clone();
        let abandoned = Input::Prompt(crate::input::PromptInput::new("abandoned outside", None));
        let abandoned_id = abandoned.id().clone();
        for input in [consumed, abandoned] {
            assert!(
                persistent
                    .accept_input(input)
                    .await
                    .expect("accept the input")
                    .is_accepted(),
                "the input is admitted"
            );
        }
        // The rows a store-owned recovery leaves: consumed with the run whose
        // tail it committed, and abandoned with its reason.
        let reason = crate::input_state::InputAbandonReason::Cancelled;
        for (input_id, phase, outcome) in [
            (
                &consumed_id,
                InputLifecycleState::Consumed,
                InputTerminalOutcome::Consumed,
            ),
            (
                &abandoned_id,
                InputLifecycleState::Abandoned,
                InputTerminalOutcome::Abandoned {
                    reason: reason.clone(),
                },
            ),
        ] {
            let mut ended = store
                .load_input_state(&runtime_id, input_id)
                .await
                .expect("read the input's row")
                .expect("the admitted input's row");
            ended.seed.phase = phase;
            ended.seed.terminal_outcome = Some(outcome);
            ended.seed.recovery_lane = None;
            if phase == InputLifecycleState::Consumed {
                ended.seed.last_run_id = Some(RunId::new());
                ended.seed.last_boundary_sequence = Some(1);
            }
            store
                .persist_input_state(&runtime_id, &persistable(ended))
                .await
                .expect("a writer outside the driver ends the row");
        }

        let mut driver = DriverEntry::Persistent(persistent);
        let completions: SharedCompletionRegistry =
            Arc::new(Mutex::new(crate::completion::CompletionRegistry::new()));
        let (consumed_waiter, abandoned_waiter) = {
            let mut registry = completions.lock().await;
            (
                registry.register(consumed_id.clone()),
                registry.register(abandoned_id.clone()),
            )
        };
        let adopted = driver
            .adopt_durable_terminals_of(
                &[consumed_id.clone(), abandoned_id.clone()],
                Some(&completions),
            )
            .await
            .expect("adopt the terminals the store holds");
        assert_eq!(adopted, vec![consumed_id.clone(), abandoned_id.clone()]);
        assert_eq!(
            driver.input_terminal_outcome(&consumed_id),
            Some(InputTerminalOutcome::Consumed)
        );
        assert_eq!(
            driver.input_terminal_outcome(&abandoned_id),
            Some(InputTerminalOutcome::Abandoned { reason })
        );

        let consumed_error = consumed_waiter
            .wait()
            .await
            .expect_err("the consumed input's waiter fails");
        let crate::completion::CompletionWaitError::AuthorityUnavailable(consumed_detail) =
            &consumed_error
        else {
            panic!("the consumed input's waiter: {consumed_error:?}");
        };
        assert!(
            consumed_detail.contains("consumed the input"),
            "{consumed_detail}"
        );
        let abandoned_error = abandoned_waiter
            .wait()
            .await
            .expect_err("the abandoned input's waiter fails");
        let crate::completion::CompletionWaitError::AuthorityUnavailable(abandoned_detail) =
            &abandoned_error
        else {
            panic!("the abandoned input's waiter: {abandoned_error:?}");
        };
        assert!(
            abandoned_detail.contains("abandoned the input (Cancelled)")
                && !abandoned_detail.contains("consumed"),
            "{abandoned_detail}"
        );
    }
}
