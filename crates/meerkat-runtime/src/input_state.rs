//! §13 InputState — per-input data shell.
//!
//! Canonical lifecycle truth for every input lives in the MeerkatMachine DSL
//! (`input_phases`, `input_run_associations`, `input_boundary_sequences` plus
//! the `QueueAccepted` / `StageForRun` / `RecordBoundarySeq` / etc.
//! transitions). This module owns ONLY the per-input shell metadata needed for
//! persistence/projection: a history log, timestamps, compatibility policy
//! snapshot, durability observation, idempotency key, and the cached payload
//! needed to rebuild queued work after recovery. Durability admission validity
//! and recovered keep/drop behavior are emitted by generated MeerkatMachine
//! inputs/effects.
//!
//! Terminal outcome and attempt count are DSL-owned facts. Live reads go
//! through `EphemeralRuntimeDriver::input_terminal_outcome` /
//! `input_attempt_count`; persistence carries them on [`InputStateSeed`].
//! `InputState` holds no copy of either.

use chrono::{DateTime, Utc};
use meerkat_core::event::AgentEvent;
use meerkat_core::interaction::InteractionId;
use meerkat_core::lifecycle::{InputId, RunId};
use meerkat_core::types::{HandlingMode, SessionId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::identifiers::{InputKind, PolicyVersion};
use crate::ingress_types::RuntimeInputSemantics;
use crate::input::Input;
use crate::policy::PolicyDecision;

/// The lifecycle state of an input — mirrors the DSL's `input_phases` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum InputLifecycleState {
    Accepted,
    Queued,
    Staged,
    Applied,
    AppliedPendingConsumption,
    Consumed,
    Superseded,
    Coalesced,
    Abandoned,
}

/// Why an input was abandoned.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum InputAbandonReason {
    Retired,
    Reset,
    Stopped,
    Destroyed,
    Cancelled,
    MaxAttemptsExhausted {
        attempts: u32,
    },
    /// The input was staged onto a run that never began executing, and the
    /// runtime refused the run rather than releasing the input back to a work
    /// lane where an unobservable late execution could carry it out twice.
    ///
    /// Deliberately distinct from [`Self::Cancelled`]: nobody asked for this
    /// work to stop. A host reading the reason is asking why its work did not
    /// run, and "cancelled" would answer that question with something that
    /// never happened.
    NeverExecuted,
    /// The input's run was in flight when its host stopped abruptly, and the
    /// host's durable process custody proved that a tool process of that run
    /// had already started (killed by recovery, or already exited). The input
    /// is settled instead of replayed, so the tool's effects are never
    /// repeated unknowingly; the model is told through a typed
    /// tool-process-interrupted notice. Abandoned silently, without a receipt,
    /// like a recovered predecessor input.
    ToolProcessInterrupted,
    /// A graceful stop kept the input durably queued for the next start
    /// ([`crate::UnregisterQueuedInputs::Requeue`]), and the next start came
    /// more than that stop's max age after the stop, so the input ended
    /// without running. Resubmitting it is now correct.
    RequeueExpired,
    /// The input's resume was refused, so it ended without running. Either
    /// its run was left open when its host stopped and is not resumed (the
    /// host's resumed-run admission refused it, its first input is kept
    /// governed work whose controller cannot be supplied again, or an input
    /// of it is a kept resume refused as below), or the input itself is kept
    /// governed work that a store kept (a graceful requeue stop kept it, or a
    /// restart found it) and whose controller client did not survive the
    /// store:
    ///
    /// - a governed resume of retained work whose installed host answers
    ///   definitely that it supplies no controller for that work any more,
    ///   does not answer within its budget, or whose destination its session
    ///   has since superseded. A host that only cannot say now leaves it
    ///   queued, with its attempts, until that budget runs out;
    /// - a governed input admitted under its own authority association (a
    ///   governed prompt, for example), whose client the host contract can
    ///   supply again only with a fresh authentication of its caller. It ends
    ///   before its attachment serves.
    ///
    /// Such an input ends before it is staged, and the runtime stages its
    /// runtime-termination receipt in the same commit, as it does for a
    /// settled run's inputs (rows 0.9.5 wrote for a settled run carry none).
    /// Resubmitting it is correct only when the host knows the work was not
    /// done elsewhere; a governed input is resubmitted with a fresh
    /// authentication of its caller.
    ///
    /// The same reason also records the end of a run left marked resumable
    /// with no input bound to it: nothing refused that run, there was nothing
    /// to resume, and no input carries this reason for it.
    ResumeRefused,
    /// The input was bound to a run that is never run again, and that run
    /// failed in a way the runtime would answer for a fresh run by queueing
    /// its inputs for another attempt. Two kinds of run end their inputs
    /// this way, and both store this one value:
    ///
    /// - a run that resumed from its committed rounds after a restart (its
    ///   dispatch refused before it ran, an ordinary apply failure, a
    ///   request refused with nothing applied);
    /// - a run that had committed work of its own before it failed: a tool
    ///   round, whose call may have run, or a re-base, which put the run's
    ///   inputs into the committed body. The reason keeps its name for such
    ///   a run although the run never resumed.
    ///
    /// The reason is about the input, not the run. The run ended as a failed
    /// run, and the input's receipt is that run's own, with the run's typed
    /// failure. The run's committed rounds hold the input's content and may
    /// have carried out calls, so what the run did for the input is not
    /// known: this reason says neither that the input ran nor that it did
    /// not. The input ends with the run, in the commit of the run's
    /// terminal, and is never queued or run again.
    ///
    /// Deliberately distinct from [`Self::NeverExecuted`], which says no
    /// executor carried the input's run out, and from
    /// [`Self::ResumeRefused`], whose run was settled without being
    /// dispatched again. Do not redeliver or resubmit such an input
    /// automatically: only someone who knows whether its work was done can
    /// decide that.
    ResumedRunFailed,
}

/// Terminal outcome for an input.
///
/// The authoritative live copy is split across the DSL's typed terminal maps;
/// persistence carries it on [`InputStateSeed`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "outcome_type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum InputTerminalOutcome {
    Consumed,
    Superseded { superseded_by: InputId },
    Coalesced { aggregate_id: InputId },
    Abandoned { reason: InputAbandonReason },
}

/// The durable mark of an input a graceful stop kept queued for the next
/// start ([`crate::UnregisterQueuedInputs::Requeue`]). The next start runs the
/// input unless more than `max_age_ms` has passed since `stopped_at`, the
/// time the stop kept it, however long before the stop it was admitted; such
/// an input ends as [`InputAbandonReason::RequeueExpired`]. The mark stays
/// until the input runs or expires. A later graceful stop that keeps the
/// input again before a start runs it replaces the mark with its own time and
/// max age, so the input's age counts from the last stop that kept it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopRequeueMark {
    /// When the stop kept the input: the origin of its requeue age.
    pub stopped_at: DateTime<Utc>,
    /// The max age the stop's unregister began with, in milliseconds.
    pub max_age_ms: u64,
}

/// A single entry in the input's state history (shell bookkeeping).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputStateHistoryEntry {
    pub timestamp: DateTime<Utc>,
    pub from: InputLifecycleState,
    pub to: InputLifecycleState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Snapshot of the policy that was applied to this input.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicySnapshot {
    pub version: PolicyVersion,
    pub decision: PolicyDecision,
}

/// How a derived input can be reconstructed after crash recovery.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "source_type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReconstructionSource {
    Projection {
        rule_id: String,
        source_event_id: String,
    },
    Coalescing {
        source_input_ids: Vec<InputId>,
    },
}

/// Payload observed at the runtime boundary for one exact directed input.
/// Generated completion authority later classifies this candidate after the
/// runtime commit and session checkpoint have finalized.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "candidate_type", rename_all = "snake_case")]
pub(crate) enum InteractionTerminalCandidate {
    RunResult {
        result: Box<meerkat_core::types::RunResult>,
    },
    CompletedWithoutResult,
    CallbackPending {
        /// `None` on rows persisted by pre-durable-callback (v0.8.7) binaries,
        /// which wrote this variant without the field. The option is part of
        /// the persisted contract: a legacy row must re-serialize
        /// byte-identically so its stored `candidate_digest` keeps verifying.
        /// Live producers always write `Some`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_use_id: Option<String>,
        tool_name: String,
        args: serde_json::Value,
        /// The call's dedupe key. Absent for a call outside an agent-loop
        /// round and on rows written before keys existed; skipped when
        /// absent, so such a row re-serializes byte-identically.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dedupe_key: Option<meerkat_core::ToolCallDedupeKey>,
    },
    CallbackBatchPending {
        pending_tool_calls: Vec<meerkat_core::error::PendingCallbackToolCall>,
    },
    /// The runtime executor observed that the agent's generated turn machine
    /// had already reached a typed hard-failure terminal.  The metadata is
    /// durable because recovery must publish the same failure class and detail
    /// as the live completion path; display-text reclassification is forbidden.
    MachineTerminalFailure {
        error: meerkat_core::TurnErrorMetadata,
    },
    Cancelled,
    RuntimeTerminated {
        reason: String,
    },
    /// A predecessor settlement's runless answer to an input that a recovered
    /// boundary consumed without staging its receipt: the input was consumed
    /// by `run_id` at that boundary, and what the run did for it is not
    /// known. It carries no result payload and is never a completion.
    RecoveredBoundaryOutcomeUnknown {
        run_id: RunId,
    },
}

impl InteractionTerminalCandidate {
    /// Whether this candidate carries a result payload (a run result or
    /// callback arguments).
    pub(crate) fn carries_result_payload(&self) -> bool {
        matches!(
            self,
            Self::RunResult { .. }
                | Self::CallbackPending { .. }
                | Self::CallbackBatchPending { .. }
        )
    }

    /// Whether this candidate belongs to a runless (runtime-termination)
    /// batch: a runtime termination, or a settlement's outcome-unknown
    /// answer. Every other candidate belongs to a run.
    pub(crate) fn is_runless(&self) -> bool {
        matches!(
            self,
            Self::RuntimeTerminated { .. } | Self::RecoveredBoundaryOutcomeUnknown { .. }
        )
    }
}

/// Exact generated-machine facts recoverable from one validated durable
/// terminal candidate. This is deliberately closed: ordinary completion
/// candidates carry no terminal facts, cancellation carries only its outcome,
/// and a machine failure must carry both a failure outcome and a specific
/// machine-owned cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuntimeCompletionTerminalRecovery {
    NonMachine,
    Cancelled,
    MachineFailure {
        outcome: meerkat_core::TurnTerminalOutcome,
        cause: meerkat_core::TurnTerminalCauseKind,
    },
}

impl InteractionTerminalCandidate {
    pub(crate) fn from_core_apply_terminal(
        terminal: Option<&meerkat_core::lifecycle::core_executor::CoreApplyTerminal>,
    ) -> Self {
        use meerkat_core::lifecycle::core_executor::CoreApplyTerminal;
        match terminal {
            Some(CoreApplyTerminal::RunResult(result)) => Self::RunResult {
                result: result.clone(),
            },
            Some(CoreApplyTerminal::CallbackPending {
                tool_use_id,
                tool_name,
                args,
                dedupe_key,
            }) => Self::CallbackPending {
                tool_use_id: Some(tool_use_id.clone()),
                tool_name: tool_name.clone(),
                args: args.clone(),
                dedupe_key: dedupe_key.clone(),
            },
            Some(CoreApplyTerminal::CallbackBatchPending { pending_tool_calls }) => {
                Self::CallbackBatchPending {
                    pending_tool_calls: pending_tool_calls.clone(),
                }
            }
            Some(CoreApplyTerminal::MachineTerminalFailure { error }) => {
                Self::MachineTerminalFailure {
                    error: error.clone(),
                }
            }
            Some(CoreApplyTerminal::NoPendingBoundary) | None => Self::CompletedWithoutResult,
        }
    }

    pub(crate) fn core_apply_terminal(
        &self,
    ) -> Option<meerkat_core::lifecycle::core_executor::CoreApplyTerminal> {
        use meerkat_core::lifecycle::core_executor::CoreApplyTerminal;
        match self {
            Self::RunResult { result } => Some(CoreApplyTerminal::RunResult(result.clone())),
            Self::CompletedWithoutResult => Some(CoreApplyTerminal::NoPendingBoundary),
            Self::CallbackPending {
                tool_use_id,
                tool_name,
                args,
                dedupe_key,
            } => Some(CoreApplyTerminal::CallbackPending {
                // A v0.8.7 row never recorded the id; empty means "identity
                // unknown, pre-0.8.8 row". Durable-callback consumers that
                // need the id never see such rows because the protocol did
                // not exist when they were written.
                tool_use_id: tool_use_id.clone().unwrap_or_default(),
                tool_name: tool_name.clone(),
                args: args.clone(),
                dedupe_key: dedupe_key.clone(),
            }),
            Self::CallbackBatchPending { pending_tool_calls } => {
                Some(CoreApplyTerminal::CallbackBatchPending {
                    pending_tool_calls: pending_tool_calls.clone(),
                })
            }
            Self::MachineTerminalFailure { error } => {
                Some(CoreApplyTerminal::MachineTerminalFailure {
                    error: error.clone(),
                })
            }
            Self::Cancelled
            | Self::RuntimeTerminated { .. }
            | Self::RecoveredBoundaryOutcomeUnknown { .. } => None,
        }
    }

    pub(crate) fn terminal_observation(
        &self,
    ) -> crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation {
        use crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation;
        match self {
            Self::RunResult { .. } => RuntimeCompletionTerminalObservation::RunResult,
            Self::CallbackPending { .. } | Self::CallbackBatchPending { .. } => {
                RuntimeCompletionTerminalObservation::CallbackPending
            }
            Self::RuntimeTerminated { .. } => {
                RuntimeCompletionTerminalObservation::RuntimeTerminated
            }
            Self::RecoveredBoundaryOutcomeUnknown { .. } => {
                RuntimeCompletionTerminalObservation::OutcomeUnknown
            }
            Self::MachineTerminalFailure { .. } | Self::Cancelled => {
                RuntimeCompletionTerminalObservation::MachineTerminal
            }
            Self::CompletedWithoutResult => RuntimeCompletionTerminalObservation::NoResult,
        }
    }

    pub(crate) fn completion_error_metadata(&self) -> Option<meerkat_core::TurnErrorMetadata> {
        match self {
            Self::MachineTerminalFailure { error } => Some(error.clone()),
            _ => None,
        }
    }

    pub(crate) fn runtime_completion_terminal_recovery(
        &self,
    ) -> Result<RuntimeCompletionTerminalRecovery, String> {
        use meerkat_core::TurnTerminalOutcome;

        match self {
            Self::MachineTerminalFailure { error } => {
                if !error.terminal {
                    return Err(
                        "durable machine-terminal recovery metadata was not marked terminal"
                            .to_string(),
                    );
                }
                let outcome = error.outcome.ok_or_else(|| {
                    "durable machine-terminal recovery metadata omitted its terminal outcome"
                        .to_string()
                })?;
                if !matches!(
                    outcome,
                    TurnTerminalOutcome::Failed
                        | TurnTerminalOutcome::BudgetExhausted
                        | TurnTerminalOutcome::TimeBudgetExceeded
                        | TurnTerminalOutcome::StructuredOutputValidationFailed
                ) {
                    return Err(format!(
                        "durable machine-terminal recovery metadata carried non-failure outcome {outcome:?}"
                    ));
                }
                if !error.kind.is_specific_failure_cause() {
                    return Err(
                        "durable machine-terminal recovery metadata used a nonspecific failure cause"
                            .to_string(),
                    );
                }
                let expected_outcome = match error.kind {
                    meerkat_core::TurnTerminalCauseKind::BudgetExhausted => {
                        TurnTerminalOutcome::BudgetExhausted
                    }
                    meerkat_core::TurnTerminalCauseKind::TimeBudgetExceeded => {
                        TurnTerminalOutcome::TimeBudgetExceeded
                    }
                    meerkat_core::TurnTerminalCauseKind::StructuredOutputValidationFailed => {
                        TurnTerminalOutcome::StructuredOutputValidationFailed
                    }
                    _ => TurnTerminalOutcome::Failed,
                };
                if outcome != expected_outcome {
                    return Err(format!(
                        "durable machine-terminal recovery outcome {outcome:?} does not match cause {:?}",
                        error.kind
                    ));
                }
                Ok(RuntimeCompletionTerminalRecovery::MachineFailure {
                    outcome,
                    cause: error.kind,
                })
            }
            Self::Cancelled => Ok(RuntimeCompletionTerminalRecovery::Cancelled),
            Self::RunResult { .. }
            | Self::CompletedWithoutResult
            | Self::CallbackPending { .. }
            | Self::CallbackBatchPending { .. }
            | Self::RuntimeTerminated { .. }
            | Self::RecoveredBoundaryOutcomeUnknown { .. } => {
                Ok(RuntimeCompletionTerminalRecovery::NonMachine)
            }
        }
    }
}

/// The most inputs one terminal-completion batch names.
///
/// The batch's owner row carries the whole recipient set, every reader
/// validates this bound at load (a larger batch is corruption to every
/// released reader), and the batch's finalization and receipt writes are one
/// input-state batch CAS, which the store contract caps at
/// [`crate::store::MAX_INPUT_STATE_BATCH_CAS`] rows. Producers keep within
/// it: a runtime-loop batch stages at most this many inputs and a run takes
/// a durable Steer join only while its contributors stay within it
/// (generated `RUNTIME_LOOP_BATCH_MAX_INPUTS` and the
/// `run_contributor_capacity` guard), and a runless termination splits its
/// recipients into batches of at most this many.
pub(crate) const TERMINAL_COMPLETION_BATCH_MAX_INPUTS: usize = 256;

const _: () = assert!(
    TERMINAL_COMPLETION_BATCH_MAX_INPUTS == crate::store::MAX_INPUT_STATE_BATCH_CAS,
    "a terminal-completion batch must fit one input-state batch CAS"
);
const _: () = assert!(
    TERMINAL_COMPLETION_BATCH_MAX_INPUTS
        == crate::meerkat_machine::dsl::command_capabilities::RUNTIME_LOOP_BATCH_MAX_INPUTS,
    "a runtime-loop batch must fit one terminal-completion batch"
);

/// Stable identity for one exact terminal-completion batch.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub(crate) enum InputTerminalCompletionBatchKey {
    Run { run_id: RunId },
    RuntimeTermination { owner_input_id: InputId },
}

impl InputTerminalCompletionBatchKey {
    pub(crate) fn run_id(&self) -> Option<&RunId> {
        match self {
            Self::Run { run_id } => Some(run_id),
            Self::RuntimeTermination { .. } => None,
        }
    }

    /// Stable, total textual identity for machine-authority inputs and audit
    /// records. Also the deterministic sort key recovery uses, so that a
    /// disposition can never depend on hash-map iteration order.
    pub(crate) fn audit_key(&self) -> String {
        match self {
            Self::Run { run_id } => format!("run:{run_id}"),
            Self::RuntimeTermination { owner_input_id } => {
                format!("runtime-termination:{owner_input_id}")
            }
        }
    }
}

/// Machine-authorized verdict for the post-terminal finalization step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum InputTerminalCompletionFinalizationVerdict {
    Succeeded,
    Failed,
}

impl InputTerminalCompletionFinalizationVerdict {
    pub(crate) fn from_runtime_observation(
        observation: crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation,
    ) -> Self {
        match observation {
            crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded => {
                Self::Succeeded
            }
            crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Failed => {
                Self::Failed
            }
        }
    }

    pub(crate) fn runtime_observation(
        self,
    ) -> crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation {
        match self {
            Self::Succeeded => {
                crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded
            }
            Self::Failed => {
                crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Failed
            }
        }
    }
}

/// Durable phase of one exact input-completion batch.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub(crate) enum InputTerminalCompletionPhase {
    /// The terminal transaction retained the executor-observed candidate, but
    /// post-commit projection/checkpoint finalization has not selected the
    /// public completion class yet.
    Pending,
    /// Generated completion authority selected the exact public outcome. Only
    /// the canonical owner row carries the payload; peers bind it by digest.
    Finalized {
        receipt_digest: String,
        finalization: InputTerminalCompletionFinalizationVerdict,
    },
}

/// Durable exact-completion carrier attached to every terminal input row.
///
/// The potentially large candidate/outcome payload is stored on exactly one
/// canonical owner row. Other rows carry only immutable batch identity and
/// digests, keeping multi-input turns O(one result + batch cardinality).
///
/// This row is the *sole* durable candidate authority and the sole full
/// completion recipient-set carrier. [`InteractionTerminalOutbox`] keeps only
/// directed publication identity, placement, batch linkage, digests, and
/// receipt state, and binds back here by `candidate_digest` plus
/// `completion_input_ids_digest`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct InputTerminalCompletion {
    pub(crate) input_id: InputId,
    pub(crate) batch_ordinal: u16,
    pub(crate) batch_key: InputTerminalCompletionBatchKey,
    pub(crate) owner_input_id: InputId,
    pub(crate) candidate_digest: String,
    pub(crate) completion_input_ids_digest: String,
    pub(crate) requires_session_checkpoint: bool,
    /// The single durable candidate for the whole batch, held only by the
    /// canonical owner row. It is retained across finalization because
    /// directed publication reads it from here; non-directed finalization and
    /// directed publication compact it once no later delivery needs it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) candidate: Option<InteractionTerminalCandidate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) completion_input_ids: Option<Vec<InputId>>,
    /// The finalized outcome, kept for as long as the row is stored.
    ///
    /// Stored-form rule. An earlier release decodes this value with its
    /// own types and recomputes the receipt digest (and, where the
    /// candidate is kept, the candidate digest) from what it decoded. A new
    /// optional member anywhere under the outcome (the run result and its
    /// nested types, the error metadata and its nested types) is dropped
    /// there and changes the digest; a new enum value is a decode error
    /// there. Either makes every row that holds it unreadable by the
    /// earlier release, with no step that repairs it. A change that adds
    /// one decides how the row stays readable: left out of the digests,
    /// as the run result's reasoning effort report is (see
    /// [`InteractionTerminalDigestPayload`]), or not stored in this form,
    /// as a failed turn's typed provider-auth failure is not (the error of
    /// such a turn is stored as the previous release wrote it).
    /// It also adds a rollback row: a stored row, read the way the
    /// previous release's shape decodes it, still verifies
    /// (`a_finished_level_turns_stored_row_verifies_without_its_report`
    /// and
    /// `a_provider_auth_failed_turns_stored_rows_verify_with_the_released_v0_9_19_types`
    /// are the models).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) outcome: Option<crate::completion::CompletionOutcome>,
    pub(crate) phase: InputTerminalCompletionPhase,
}

impl InputTerminalCompletion {
    /// Prove that the single owner-held candidate matches this row's immutable
    /// digest and batch scope. This is the only durable candidate authority,
    /// so the check is identical in every phase that still carries it.
    fn validate_owner_candidate(
        &self,
        candidate: &InteractionTerminalCandidate,
    ) -> Result<(), String> {
        if !interaction_terminal_payload_digest_matches(candidate, &self.candidate_digest)? {
            return Err("terminal completion candidate digest mismatch".into());
        }
        match (&self.batch_key, candidate.is_runless()) {
            (InputTerminalCompletionBatchKey::RuntimeTermination { .. }, true)
            | (InputTerminalCompletionBatchKey::Run { .. }, false) => {}
            (InputTerminalCompletionBatchKey::RuntimeTermination { .. }, false)
            | (InputTerminalCompletionBatchKey::Run { .. }, true) => {
                return Err("terminal completion scope does not match its candidate".into());
            }
        }
        Ok(())
    }

    pub(crate) fn validate_row(&self) -> Result<(), String> {
        if self.candidate_digest.is_empty() || self.completion_input_ids_digest.is_empty() {
            return Err("terminal completion row carried an empty immutable digest".into());
        }
        if self.candidate_digest == WITHHELD_PAYLOAD_DIGEST
            || matches!(
                &self.phase,
                InputTerminalCompletionPhase::Finalized { receipt_digest, .. }
                    if receipt_digest == WITHHELD_PAYLOAD_DIGEST
            )
        {
            return Err("terminal completion row carried a withheld payload digest".into());
        }
        let owns_payload = self.input_id == self.owner_input_id;
        if owns_payload != (self.batch_ordinal == 0) {
            return Err("terminal completion owner/ordinal mismatch".into());
        }
        if let InputTerminalCompletionBatchKey::RuntimeTermination { owner_input_id } =
            &self.batch_key
            && owner_input_id != &self.owner_input_id
        {
            return Err("runless terminal completion key/owner mismatch".into());
        }
        if matches!(
            &self.batch_key,
            InputTerminalCompletionBatchKey::RuntimeTermination { .. }
        ) && self.requires_session_checkpoint
        {
            return Err("runless terminal completion unexpectedly requires a checkpoint".into());
        }
        match (&self.completion_input_ids, owns_payload) {
            (Some(input_ids), true) => {
                if input_ids.is_empty() || input_ids.len() > TERMINAL_COMPLETION_BATCH_MAX_INPUTS {
                    return Err("terminal completion recipient set has invalid size".into());
                }
                if input_ids
                    .iter()
                    .collect::<std::collections::HashSet<_>>()
                    .len()
                    != input_ids.len()
                {
                    return Err("terminal completion recipient set contains duplicates".into());
                }
                if input_ids
                    .windows(2)
                    .any(|window| window[0].0 >= window[1].0)
                {
                    return Err(
                        "terminal completion recipient set is not in canonical order".into(),
                    );
                }
                if input_ids.first() != Some(&self.owner_input_id) {
                    return Err("terminal completion recipient set lost its canonical owner".into());
                }
                if interaction_terminal_payload_digest(input_ids)?
                    != self.completion_input_ids_digest
                {
                    return Err("terminal completion recipient digest mismatch".into());
                }
            }
            (None, false) => {}
            _ => return Err("terminal completion payload ownership is invalid".into()),
        }
        match (&self.phase, &self.candidate, &self.outcome, owns_payload) {
            (InputTerminalCompletionPhase::Pending, Some(candidate), None, true) => {
                self.validate_owner_candidate(candidate)?;
            }
            (InputTerminalCompletionPhase::Pending, None, None, false) => {}
            (
                InputTerminalCompletionPhase::Finalized {
                    receipt_digest,
                    finalization,
                },
                candidate,
                Some(outcome),
                true,
            ) => {
                // The owner normally keeps its candidate through directed
                // publication. `None` is accepted only because exact released
                // 0.8.31 rows compacted it here at finalization; those rows
                // are repaired from their outbox copy before adoption.
                if let Some(candidate) = candidate {
                    self.validate_owner_candidate(candidate)?;
                }
                if !interaction_terminal_payload_digest_matches(
                    &(outcome, finalization),
                    receipt_digest,
                )? {
                    return Err("terminal completion receipt digest mismatch".into());
                }
                match (finalization, outcome) {
                    (
                        InputTerminalCompletionFinalizationVerdict::Failed,
                        crate::completion::CompletionOutcome::CompletedWithFinalizationFailure {
                            ..
                        }
                        | crate::completion::CompletionOutcome::AbandonedWithError { .. },
                    ) => {}
                    (
                        InputTerminalCompletionFinalizationVerdict::Succeeded,
                        crate::completion::CompletionOutcome::CompletedWithFinalizationFailure {
                            ..
                        },
                    )
                    | (InputTerminalCompletionFinalizationVerdict::Failed, _) => {
                        return Err(
                            "terminal completion outcome contradicts its finalization verdict"
                                .into(),
                        );
                    }
                    (InputTerminalCompletionFinalizationVerdict::Succeeded, _) => {}
                }
            }
            (InputTerminalCompletionPhase::Finalized { .. }, None, None, false) => {}
            _ => return Err("terminal completion phase/payload shape is invalid".into()),
        }
        Ok(())
    }
}

/// Validate one complete terminal-completion batch and return its canonical
/// owner row. Callers must supply every row in ordinal order.
pub(crate) fn validate_input_terminal_completion_batch(
    rows: &[InputTerminalCompletion],
) -> Result<&InputTerminalCompletion, String> {
    if rows.is_empty() || rows.len() > TERMINAL_COMPLETION_BATCH_MAX_INPUTS {
        return Err("terminal completion batch has invalid size".into());
    }
    let owner = &rows[0];
    let owner_input_ids = owner
        .completion_input_ids
        .as_ref()
        .ok_or_else(|| "terminal completion batch owner lost recipient set".to_string())?;
    if owner_input_ids.len() != rows.len() {
        return Err("terminal completion batch row/recipient cardinality mismatch".into());
    }
    for (ordinal, row) in rows.iter().enumerate() {
        row.validate_row()?;
        if usize::from(row.batch_ordinal) != ordinal
            || row.input_id != owner_input_ids[ordinal]
            || row.batch_key != owner.batch_key
            || row.owner_input_id != owner.owner_input_id
            || row.candidate_digest != owner.candidate_digest
            || row.completion_input_ids_digest != owner.completion_input_ids_digest
            || row.requires_session_checkpoint != owner.requires_session_checkpoint
        {
            return Err("terminal completion batch has split immutable identity".into());
        }
        match (&owner.phase, &row.phase) {
            (InputTerminalCompletionPhase::Pending, InputTerminalCompletionPhase::Pending) => {}
            (
                InputTerminalCompletionPhase::Finalized {
                    receipt_digest: owner_digest,
                    finalization: owner_finalization,
                },
                InputTerminalCompletionPhase::Finalized {
                    receipt_digest,
                    finalization,
                },
            ) if receipt_digest == owner_digest && finalization == owner_finalization => {}
            _ => return Err("terminal completion batch has split phase".into()),
        }
    }
    Ok(owner)
}

/// Durable receipt proving that the exact interaction terminal row was
/// appended (or byte-identically replayed) in the session event store.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct InteractionTerminalPublication {
    pub(crate) terminal_seq: u64,
    pub(crate) payload_digest: String,
}

/// Structurally valid durable phases for one directed-terminal outbox row.
///
/// The batch candidate remains on exactly one owner row until publication.
/// Once an exact event-store receipt is durable, both the candidate and the
/// finalized event are compacted away; their immutable digests and the exact
/// terminal sequence remain as the retry/provenance witness.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub(crate) enum InteractionTerminalOutboxPhase {
    Candidate,
    Finalized {
        finalization_failed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        finalized_event: Option<AgentEvent>,
        finalized_payload_digest: String,
    },
    Published {
        finalization_failed: bool,
        publication: InteractionTerminalPublication,
    },
}

/// Typed durable identity for one exact terminal batch.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub(crate) enum InteractionTerminalBatchKey {
    Run { run_id: RunId },
    RuntimeTermination { candidate_owner_input_id: InputId },
}

impl InteractionTerminalBatchKey {
    pub(crate) fn run_id(&self) -> Option<&RunId> {
        match self {
            Self::Run { run_id } => Some(run_id),
            Self::RuntimeTermination { .. } => None,
        }
    }
}

/// Retry carrier for an exact per-input terminal publication.
///
/// This is shell payload, not a competing lifecycle machine: candidate
/// creation is bound to the machine-owned run commit/failure path, final event
/// creation consumes generated runtime-completion authority, and publication
/// is accepted only with an exact event-store receipt.
///
/// The row deliberately carries no candidate and no recipient vector of its
/// own. [`InputTerminalCompletion`] is the sole durable candidate and
/// recipient-set authority; this row keeps only directed publication identity,
/// runtime placement, batch linkage, the two immutable digests that bind it
/// back to that authority, and finalized-event/publication receipt state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct InteractionTerminalOutbox {
    pub(crate) interaction_id: InteractionId,
    pub(crate) input_id: InputId,
    /// Stable position in the directed event batch. Ordinals are contiguous
    /// from zero and the shared candidate owner is always ordinal zero.
    pub(crate) batch_ordinal: u16,
    pub(crate) batch_key: InteractionTerminalBatchKey,
    pub(crate) owner_session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) owner_agent_runtime_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) owner_fence_token: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) owner_runtime_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) owner_runtime_epoch_id: Option<String>,
    /// Input row that owns the batch's single shared candidate payload, which
    /// lives on that row's [`InputTerminalCompletion`].
    pub(crate) candidate_owner_input_id: InputId,
    /// Read-back-only carrier for the duplicated candidate that released
    /// 0.8.31 wrote here. It is never populated by this binary; it exists so
    /// exact byte-CAS can still address a legacy row, and so the one-way
    /// repair can copy the payload into the single completion owner and then
    /// drop it. Declared in the released field position and under the released
    /// name so a legacy row round-trips byte-identically until repaired.
    #[serde(default, rename = "candidate", skip_serializing_if = "Option::is_none")]
    pub(crate) released_0831_candidate: Option<InteractionTerminalCandidate>,
    pub(crate) candidate_digest: String,
    /// Read-back-only carrier for the duplicated recipient vector that
    /// released 0.8.31 wrote here. See `released_0831_candidate`; the exact
    /// recipient set is owned by [`InputTerminalCompletion`].
    #[serde(
        default,
        rename = "completion_input_ids",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) released_0831_completion_input_ids: Option<Vec<InputId>>,
    /// Shared immutable proof that links this directed-publication projection
    /// to the exact recipient set owned by [`InputTerminalCompletion`].
    pub(crate) completion_input_ids_digest: String,
    pub(crate) phase: InteractionTerminalOutboxPhase,
}

/// The value a released copy carries in place of every digest derived from
/// a withheld result payload ([`StoredInputState::withhold_result_payload`]).
/// It is no SHA-256 hex digest, so it never equals a real one, and every
/// validation of a stored or decoded row refuses it.
pub(crate) const WITHHELD_PAYLOAD_DIGEST: &str = "withheld";

/// A complete runtime placement a directed terminal outbox names as its
/// owner: the placement triple every outbox row requires, plus the optional
/// epoch.
///
/// A path that stages an outbox without a placed runtime (a recovered
/// boundary's commit, a predecessor settlement's internal registration)
/// takes it from the session's last durable placement, its lifecycle row's
/// binding or the placement witness the row carries: the placement of the
/// runtime whose work it ends. A later drain adopts such an outbox exactly
/// as it adopts one that runtime left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InteractionTerminalPlacement {
    pub(crate) agent_runtime_id: String,
    pub(crate) fence_token: u64,
    pub(crate) runtime_generation: u64,
    pub(crate) runtime_epoch_id: Option<String>,
}

impl InteractionTerminalPlacement {
    /// The placement `binding` records, or `None` when it lacks any of the
    /// runtime id, fence token and generation.
    pub(crate) fn from_lifecycle_binding(
        binding: &crate::store::MachineLifecycleBindingFacts,
    ) -> Option<Self> {
        Some(Self {
            agent_runtime_id: binding.agent_runtime_id()?.to_string(),
            fence_token: binding.fence_token()?,
            runtime_generation: binding.runtime_generation()?,
            runtime_epoch_id: binding.runtime_epoch_id().map(str::to_string),
        })
    }

    /// The placement a session's lifecycle row records: its binding when
    /// that is a complete placement, else the placement witness a
    /// predecessor settlement keeps in the row (record version 7), else
    /// none. The one rule every unplaced path selects its placement by.
    pub(crate) fn from_lifecycle_row(
        binding: &crate::store::MachineLifecycleBindingFacts,
        placement_witness: Option<&crate::store::MachineLifecycleBindingFacts>,
    ) -> Option<Self> {
        Self::from_lifecycle_binding(binding)
            .or_else(|| placement_witness.and_then(Self::from_lifecycle_binding))
    }

    /// The binding facts that record this placement.
    pub(crate) fn lifecycle_binding(&self) -> crate::store::MachineLifecycleBindingFacts {
        crate::store::MachineLifecycleBindingFacts::new(
            Some(self.agent_runtime_id.clone()),
            Some(self.fence_token),
            Some(self.runtime_generation),
            self.runtime_epoch_id.clone(),
        )
    }
}

/// What an interaction terminal digest covers.
///
/// Implemented by exactly the payloads a stored row digests: the terminal
/// candidate, the finalized outcome with its verdict, the recipient set and
/// a terminal event. The bytes are the value's own JSON, with one
/// exception: a run result's reasoning effort report is NOT part of them.
/// An earlier release's run result has no member for the report: it drops
/// the member when it decodes a stored row and recomputes the row's digests
/// from what it decoded, so a digest over the report would make every
/// finished turn that ran with a level unreadable there. The report stays
/// in the stored value; these digests do not bind it.
pub(crate) trait InteractionTerminalDigestPayload {
    /// The bytes the digest is computed over.
    fn digest_bytes(&self) -> Result<Vec<u8>, serde_json::Error>;

    /// The bytes of the whole value, where they differ from
    /// [`Self::digest_bytes`]. Pre-release builds of this release digested
    /// the whole value; a store they wrote is still read (see
    /// [`interaction_terminal_payload_digest_matches`]).
    fn whole_value_bytes(&self) -> Option<Result<Vec<u8>, serde_json::Error>> {
        None
    }
}

impl<T: InteractionTerminalDigestPayload + ?Sized> InteractionTerminalDigestPayload for &T {
    fn digest_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        (**self).digest_bytes()
    }

    fn whole_value_bytes(&self) -> Option<Result<Vec<u8>, serde_json::Error>> {
        (**self).whole_value_bytes()
    }
}

/// `result` as the digests see it: without its reasoning effort report.
///
/// Every member of the run result is named here on purpose. A member that
/// is added to the run result does not compile here until its place under
/// the digests is decided: an earlier release drops a member it does not
/// know and recomputes the digests without it (the rule is written at
/// `RunResult::reasoning_effort` and at `InputTerminalCompletion::outcome`).
fn run_result_without_level_report(
    result: &meerkat_core::types::RunResult,
) -> Box<meerkat_core::types::RunResult> {
    let meerkat_core::types::RunResult {
        text,
        session_id,
        usage,
        run_usage,
        request_usage,
        turns,
        tool_calls,
        terminal_cause_kind,
        structured_output,
        extraction_error,
        schema_warnings,
        skill_diagnostics,
        reasoning_effort: _,
    } = result.clone();
    Box::new(meerkat_core::types::RunResult {
        text,
        session_id,
        usage,
        run_usage,
        request_usage,
        turns,
        tool_calls,
        terminal_cause_kind,
        structured_output,
        extraction_error,
        schema_warnings,
        skill_diagnostics,
        reasoning_effort: None,
    })
}

impl InteractionTerminalDigestPayload for InteractionTerminalCandidate {
    fn digest_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        match self {
            Self::RunResult { result } if result.reasoning_effort.is_some() => {
                serde_json::to_vec(&Self::RunResult {
                    result: run_result_without_level_report(result),
                })
            }
            candidate => serde_json::to_vec(candidate),
        }
    }

    fn whole_value_bytes(&self) -> Option<Result<Vec<u8>, serde_json::Error>> {
        matches!(self, Self::RunResult { result } if result.reasoning_effort.is_some())
            .then(|| serde_json::to_vec(self))
    }
}

/// The finalized outcome with its finalization verdict: the receipt.
impl<O, V> InteractionTerminalDigestPayload for (O, V)
where
    O: std::borrow::Borrow<crate::completion::CompletionOutcome>,
    V: std::borrow::Borrow<InputTerminalCompletionFinalizationVerdict>,
{
    fn digest_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        let (outcome, verdict) = (self.0.borrow(), self.1.borrow());
        match outcome {
            crate::completion::CompletionOutcome::Completed(result)
                if result.reasoning_effort.is_some() =>
            {
                serde_json::to_vec(&(
                    &crate::completion::CompletionOutcome::Completed(
                        run_result_without_level_report(result),
                    ),
                    verdict,
                ))
            }
            outcome => serde_json::to_vec(&(outcome, verdict)),
        }
    }

    fn whole_value_bytes(&self) -> Option<Result<Vec<u8>, serde_json::Error>> {
        let (outcome, verdict) = (self.0.borrow(), self.1.borrow());
        matches!(
            outcome,
            crate::completion::CompletionOutcome::Completed(result)
                if result.reasoning_effort.is_some()
        )
        .then(|| serde_json::to_vec(&(outcome, verdict)))
    }
}

impl InteractionTerminalDigestPayload for [InputId] {
    fn digest_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }
}

impl InteractionTerminalDigestPayload for Vec<InputId> {
    fn digest_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }
}

impl InteractionTerminalDigestPayload for AgentEvent {
    fn digest_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }
}

fn interaction_terminal_digest_of(
    bytes: Result<Vec<u8>, serde_json::Error>,
) -> Result<String, String> {
    bytes
        .map(|encoded| format!("{:x}", Sha256::digest(encoded)))
        .map_err(|error| format!("failed to encode interaction terminal payload: {error}"))
}

/// The digest a stored row carries for `payload`: the one this release
/// writes.
pub(crate) fn interaction_terminal_payload_digest<T>(payload: &T) -> Result<String, String>
where
    T: InteractionTerminalDigestPayload + ?Sized,
{
    interaction_terminal_digest_of(payload.digest_bytes())
}

/// Whether `stored` is the digest of `payload`: the digest this release
/// writes, or, for a payload whose run result carries a reasoning effort
/// report, the digest over the whole value. The second form exists for
/// stores written by pre-release builds of this release, which digested
/// the report too; no release writes it.
pub(crate) fn interaction_terminal_payload_digest_matches<T>(
    payload: &T,
    stored: &str,
) -> Result<bool, String>
where
    T: InteractionTerminalDigestPayload + ?Sized,
{
    if interaction_terminal_payload_digest(payload)? == stored {
        return Ok(true);
    }
    match payload.whole_value_bytes() {
        Some(bytes) => Ok(interaction_terminal_digest_of(bytes)? == stored),
        None => Ok(false),
    }
}

pub(crate) fn interaction_terminal_event_id(event: &AgentEvent) -> Option<InteractionId> {
    match event {
        AgentEvent::InteractionComplete { interaction_id, .. }
        | AgentEvent::InteractionCallbackPending { interaction_id, .. }
        | AgentEvent::InteractionFailed { interaction_id, .. } => Some(*interaction_id),
        _ => None,
    }
}

pub(crate) fn interaction_terminal_event_for_id(
    event: &AgentEvent,
    interaction_id: InteractionId,
) -> Option<AgentEvent> {
    match event {
        AgentEvent::InteractionComplete {
            result,
            structured_output,
            ..
        } => Some(AgentEvent::InteractionComplete {
            interaction_id,
            result: result.clone(),
            structured_output: structured_output.clone(),
        }),
        AgentEvent::InteractionCallbackPending {
            tool_name,
            args,
            pending_tool_calls,
            ..
        } => Some(AgentEvent::InteractionCallbackPending {
            interaction_id,
            tool_name: tool_name.clone(),
            args: args.clone(),
            pending_tool_calls: pending_tool_calls.clone(),
        }),
        AgentEvent::InteractionFailed { reason, .. } => Some(AgentEvent::InteractionFailed {
            interaction_id,
            reason: reason.clone(),
        }),
        _ => None,
    }
}

impl InteractionTerminalOutbox {
    /// Whether a digest of this row is the [`WITHHELD_PAYLOAD_DIGEST`] a
    /// released copy carries.
    fn carries_withheld_payload_digest(&self) -> bool {
        self.candidate_digest == WITHHELD_PAYLOAD_DIGEST
            || match &self.phase {
                InteractionTerminalOutboxPhase::Candidate => false,
                InteractionTerminalOutboxPhase::Finalized {
                    finalized_payload_digest,
                    ..
                } => finalized_payload_digest == WITHHELD_PAYLOAD_DIGEST,
                InteractionTerminalOutboxPhase::Published { publication, .. } => {
                    publication.payload_digest == WITHHELD_PAYLOAD_DIGEST
                }
            }
    }

    /// Whether this row still carries the duplicated released-0.8.31 payloads
    /// that must be normalized into the single completion owner.
    pub(crate) fn has_released_0831_carriers(&self) -> bool {
        self.released_0831_candidate.is_some() || self.released_0831_completion_input_ids.is_some()
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.input_id.0 != self.interaction_id.0 {
            return Err("interaction terminal outbox input/interaction identity mismatch".into());
        }
        if self.candidate_digest.is_empty() {
            return Err("interaction terminal outbox candidate digest is empty".into());
        }
        if self.carries_withheld_payload_digest() {
            return Err("interaction terminal outbox carried a withheld payload digest".into());
        }
        if self.completion_input_ids_digest.is_empty() {
            return Err("interaction terminal outbox completion recipient digest is empty".into());
        }
        if self.owner_agent_runtime_id.is_none()
            || self.owner_fence_token.is_none()
            || self.owner_runtime_generation.is_none()
        {
            return Err(
                "interaction terminal outbox is missing required runtime placement binding".into(),
            );
        }
        if let InteractionTerminalBatchKey::RuntimeTermination {
            candidate_owner_input_id,
        } = &self.batch_key
            && candidate_owner_input_id != &self.candidate_owner_input_id
        {
            return Err("runtime-termination batch key/candidate-owner mismatch".into());
        }
        let published = matches!(self.phase, InteractionTerminalOutboxPhase::Published { .. });
        let owns_candidate = self.input_id == self.candidate_owner_input_id;
        if owns_candidate != (self.batch_ordinal == 0) {
            return Err("interaction terminal outbox candidate owner/ordinal mismatch".into());
        }
        // The released-0.8.31 duplicates are tolerated exactly where that
        // release could have written them, and only while they still prove the
        // immutable digests they duplicated. Anything else is corruption, not
        // a legacy row.
        match (&self.released_0831_candidate, owns_candidate, published) {
            (Some(candidate), true, false) => {
                if !interaction_terminal_payload_digest_matches(candidate, &self.candidate_digest)?
                {
                    return Err(
                        "released 0.8.31 interaction terminal candidate digest mismatch".into(),
                    );
                }
                if let InteractionTerminalCandidate::RunResult { result } = candidate
                    && result.session_id != self.owner_session_id
                {
                    return Err("interaction terminal candidate session/owner mismatch".into());
                }
                // That release wrote runtime terminations as its only runless
                // candidate.
                match (&self.batch_key, candidate) {
                    (
                        InteractionTerminalBatchKey::RuntimeTermination { .. },
                        InteractionTerminalCandidate::RuntimeTerminated { .. },
                    ) => {}
                    (InteractionTerminalBatchKey::RuntimeTermination { .. }, _) => {
                        return Err(
                            "released 0.8.31 interaction terminal scope/candidate mismatch".into(),
                        );
                    }
                    (InteractionTerminalBatchKey::Run { .. }, candidate)
                        if candidate.is_runless() =>
                    {
                        return Err(
                            "released 0.8.31 interaction terminal scope/candidate mismatch".into(),
                        );
                    }
                    (InteractionTerminalBatchKey::Run { .. }, _) => {}
                }
            }
            (None, _, _) => {}
            (Some(_), false, _) => {
                return Err("non-owner interaction outbox duplicated shared candidate".into());
            }
            (Some(_), true, true) => {
                return Err("published interaction outbox retained its shared candidate".into());
            }
        }
        match (
            &self.released_0831_completion_input_ids,
            owns_candidate,
            published,
        ) {
            (Some(input_ids), true, false) => {
                if interaction_terminal_payload_digest(input_ids)?
                    != self.completion_input_ids_digest
                {
                    return Err(
                        "released 0.8.31 interaction terminal recipient digest mismatch".into(),
                    );
                }
            }
            (None, _, _) => {}
            (Some(_), false, _) => {
                return Err("non-owner interaction outbox duplicated completion recipients".into());
            }
            (Some(_), true, true) => {
                return Err("published interaction outbox retained completion recipients".into());
            }
        }
        match &self.phase {
            InteractionTerminalOutboxPhase::Candidate => {}
            InteractionTerminalOutboxPhase::Finalized {
                finalized_event: Some(event),
                finalized_payload_digest: digest,
                ..
            } if owns_candidate => {
                if interaction_terminal_event_id(event) != Some(self.interaction_id) {
                    return Err(
                        "interaction terminal outbox finalized event identity mismatch".into(),
                    );
                }
                if interaction_terminal_payload_digest(event)? != *digest {
                    return Err("interaction terminal outbox finalized digest mismatch".into());
                }
            }
            InteractionTerminalOutboxPhase::Finalized {
                finalized_event: None,
                finalized_payload_digest,
                ..
            } if !owns_candidate && !finalized_payload_digest.is_empty() => {}
            InteractionTerminalOutboxPhase::Finalized { .. } => {
                return Err(
                    "interaction terminal outbox finalized payload ownership is invalid".into(),
                );
            }
            InteractionTerminalOutboxPhase::Published { publication, .. } => {
                if publication.terminal_seq == 0 {
                    return Err("interaction terminal publication sequence must be non-zero".into());
                }
                if publication.payload_digest.is_empty() {
                    return Err("interaction terminal publication digest is empty".into());
                }
            }
        }
        Ok(())
    }
}

/// Validate immutable cross-row identity and ordering for one exact terminal
/// batch. Callers must order rows by `batch_ordinal` first.
pub(crate) fn validate_interaction_terminal_outbox_batch_shape(
    outboxes: &[InteractionTerminalOutbox],
) -> Result<(), String> {
    if outboxes.is_empty() || outboxes.len() > TERMINAL_COMPLETION_BATCH_MAX_INPUTS {
        return Err("interaction terminal batch has invalid directed-row count".into());
    }
    let owner = &outboxes[0];
    if owner.batch_ordinal != 0 || owner.input_id != owner.candidate_owner_input_id {
        return Err("interaction terminal batch has no ordinal-zero candidate owner".into());
    }
    let mut row_input_ids = std::collections::HashSet::new();
    for (ordinal, outbox) in outboxes.iter().enumerate() {
        outbox.validate()?;
        if usize::from(outbox.batch_ordinal) != ordinal {
            return Err("interaction terminal batch ordinals are not contiguous".into());
        }
        if outbox.batch_key != owner.batch_key
            || outbox.candidate_owner_input_id != owner.candidate_owner_input_id
            || outbox.candidate_digest != owner.candidate_digest
            || outbox.completion_input_ids_digest != owner.completion_input_ids_digest
        {
            return Err("interaction terminal batch has split immutable identity".into());
        }
        if !row_input_ids.insert(outbox.input_id.clone()) {
            return Err("interaction terminal batch repeats a directed input".into());
        }
    }
    Ok(())
}

/// Validate the cross-row invariants of one unpublished exact terminal batch.
/// Callers must order rows by `batch_ordinal` before invoking this helper.
pub(crate) fn validate_unpublished_interaction_terminal_outbox_batch(
    outboxes: &[InteractionTerminalOutbox],
) -> Result<(), String> {
    validate_interaction_terminal_outbox_batch_shape(outboxes)?;
    for outbox in outboxes {
        if matches!(
            outbox.phase,
            InteractionTerminalOutboxPhase::Published { .. }
        ) {
            return Err("published row appeared in an unpublished terminal batch".into());
        }
    }
    Ok(())
}

/// Cross-check one directed terminal batch against the single candidate owned
/// by its linked [`InputTerminalCompletion`].
///
/// The outbox no longer keeps a second candidate copy, so this is the only
/// place where scope, session, digest, and finalized-event agreement with the
/// candidate can be proven. Callers must order rows by `batch_ordinal`.
pub(crate) fn validate_interaction_terminal_outbox_batch_against_candidate(
    outboxes: &[InteractionTerminalOutbox],
    candidate: &InteractionTerminalCandidate,
) -> Result<(), String> {
    validate_interaction_terminal_outbox_batch_shape(outboxes)?;
    let owner = &outboxes[0];
    if !interaction_terminal_payload_digest_matches(candidate, &owner.candidate_digest)? {
        return Err("interaction terminal batch candidate digest mismatch".into());
    }
    match (&owner.batch_key, candidate.is_runless()) {
        (InteractionTerminalBatchKey::RuntimeTermination { .. }, true)
        | (InteractionTerminalBatchKey::Run { .. }, false) => {}
        (InteractionTerminalBatchKey::Run { .. }, true) => {
            return Err("run-scoped terminal batch carried a runless candidate".into());
        }
        (InteractionTerminalBatchKey::RuntimeTermination { .. }, false) => {
            return Err("runtime-termination batch carried a run-scoped candidate".into());
        }
    }
    if let InteractionTerminalCandidate::RunResult { result } = candidate
        && result.session_id != owner.owner_session_id
    {
        return Err("interaction terminal candidate session/owner mismatch".into());
    }
    for outbox in outboxes {
        if let InteractionTerminalOutboxPhase::Finalized {
            finalization_failed,
            finalized_event: Some(event),
            ..
        } = &outbox.phase
            && !interaction_terminal_candidate_matches_event(
                candidate,
                outbox.interaction_id,
                event,
                *finalization_failed,
            )
        {
            return Err("interaction terminal finalized event/candidate mismatch".into());
        }
    }
    Ok(())
}

pub(crate) fn interaction_terminal_candidate_matches_event(
    candidate: &InteractionTerminalCandidate,
    interaction_id: InteractionId,
    event: &AgentEvent,
    finalization_failed: bool,
) -> bool {
    use meerkat_core::event::InteractionFailureReason;
    if interaction_terminal_event_id(event) != Some(interaction_id) {
        return false;
    }
    if finalization_failed {
        return matches!(
            (candidate, event),
            (
                InteractionTerminalCandidate::RunResult { .. },
                AgentEvent::InteractionFailed {
                    reason: InteractionFailureReason::FinalizationFailed { .. },
                    ..
                },
            ) | (
                InteractionTerminalCandidate::CompletedWithoutResult
                    | InteractionTerminalCandidate::CallbackPending { .. }
                    | InteractionTerminalCandidate::CallbackBatchPending { .. }
                    | InteractionTerminalCandidate::MachineTerminalFailure { .. },
                AgentEvent::InteractionFailed {
                    reason: InteractionFailureReason::Abandoned { .. },
                    ..
                },
            )
        );
    }
    match (candidate, event) {
        (
            InteractionTerminalCandidate::RunResult { result },
            AgentEvent::InteractionComplete {
                result: event_result,
                structured_output: event_structured,
                ..
            },
        ) if result.extraction_error.is_none() => {
            result.text == *event_result && result.structured_output == *event_structured
        }
        (
            InteractionTerminalCandidate::RunResult { result },
            AgentEvent::InteractionFailed {
                reason:
                    InteractionFailureReason::ExtractionFailed {
                        last_output,
                        attempts,
                        reason,
                    },
                ..
            },
        ) if result.extraction_error.is_some() => {
            let Some(extraction) = result.extraction_error.as_ref() else {
                return false;
            };
            extraction.last_output == *last_output
                && extraction.attempts == *attempts
                && extraction.reason == *reason
        }
        (
            InteractionTerminalCandidate::CompletedWithoutResult,
            AgentEvent::InteractionComplete {
                result,
                structured_output,
                ..
            },
        ) => result.is_empty() && structured_output.is_none(),
        (
            InteractionTerminalCandidate::CallbackPending {
                tool_use_id,
                tool_name,
                args,
                dedupe_key,
            },
            AgentEvent::InteractionCallbackPending {
                tool_name: event_tool,
                args: event_args,
                pending_tool_calls,
                ..
            },
        ) => {
            tool_name == event_tool
                && args == event_args
                && match tool_use_id {
                    Some(tool_use_id) => {
                        pending_tool_calls.as_slice()
                            == [meerkat_core::error::PendingCallbackToolCall {
                                tool_use_id: tool_use_id.clone(),
                                tool_name: tool_name.clone(),
                                args: args.clone(),
                                settlement_failures: Vec::new(),
                                dedupe_key: dedupe_key.clone(),
                            }]
                    }
                    // A v0.8.7 candidate pairs with a v0.8.7 finalized event
                    // (no pending set) or with an event this binary finalized
                    // from the same legacy candidate (unknown-identity id).
                    None => {
                        pending_tool_calls.is_empty()
                            || pending_tool_calls.as_slice()
                                == [meerkat_core::error::PendingCallbackToolCall {
                                    tool_use_id: String::new(),
                                    tool_name: tool_name.clone(),
                                    args: args.clone(),
                                    settlement_failures: Vec::new(),
                                    dedupe_key: dedupe_key.clone(),
                                }]
                    }
                }
        }
        (
            InteractionTerminalCandidate::CallbackBatchPending { pending_tool_calls },
            AgentEvent::InteractionCallbackPending {
                pending_tool_calls: event_pending,
                ..
            },
        ) => pending_tool_calls == event_pending,
        (
            InteractionTerminalCandidate::MachineTerminalFailure { error },
            AgentEvent::InteractionFailed {
                reason: InteractionFailureReason::Abandoned { detail },
                ..
            },
        ) => error.detail.as_deref() == Some(detail.as_str()),
        (
            InteractionTerminalCandidate::Cancelled,
            AgentEvent::InteractionFailed {
                reason: InteractionFailureReason::Cancelled,
                ..
            },
        ) => true,
        (
            InteractionTerminalCandidate::RuntimeTerminated { reason },
            AgentEvent::InteractionFailed {
                reason: InteractionFailureReason::Abandoned { detail },
                ..
            },
        ) => reason == detail,
        (InteractionTerminalCandidate::RecoveredBoundaryOutcomeUnknown { .. }, event) => {
            crate::completion::is_outcome_unknown_interaction_terminal(event)
        }
        _ => false,
    }
}

/// An event on an input's state (for event sourcing).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputStateEvent {
    pub timestamp: DateTime<Utc>,
    pub state: InputLifecycleState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// DSL-owned lifecycle projection for an input.
///
/// Carries the fields that are authoritative in the MeerkatMachine DSL
/// (`input_phases`, `input_run_associations`, `input_boundary_sequences`,
/// `input_terminal_kind` + `input_superseded_by` / `input_aggregate_id` /
/// `input_abandon_reason` / `input_abandon_attempt_count`, and
/// `input_attempt_counts` / `input_admission_seq` / `input_recovery_lanes`) so
/// they can travel alongside a persisted [`InputState`] at the store boundary,
/// where no live DSL is available to query. Inside a running driver, these
/// values are always read from the DSL directly, never from the seed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputStateSeed {
    pub phase: InputLifecycleState,
    pub last_run_id: Option<RunId>,
    pub last_boundary_sequence: Option<u64>,
    pub admission_sequence: Option<u64>,
    pub terminal_outcome: Option<InputTerminalOutcome>,
    pub attempt_count: u32,
    pub recovery_lane: Option<HandlingMode>,
}

impl InputStateSeed {
    /// Freshly-accepted input: no run association, no boundary sequence,
    /// no terminal outcome, zero attempts.
    pub fn new_accepted() -> Self {
        Self {
            phase: InputLifecycleState::Accepted,
            last_run_id: None,
            last_boundary_sequence: None,
            admission_sequence: None,
            terminal_outcome: None,
            attempt_count: 0,
            recovery_lane: None,
        }
    }
}

/// Persisted bundle: shell [`InputState`] plus its [`InputStateSeed`].
///
/// Used at the store boundary so the DSL-owned fields survive persistence
/// without being re-shadowed onto `InputState` itself. Recovery treats the
/// seed as a durable witness and re-enters the recovered facts through typed
/// machine inputs; it does not hydrate DSL state directly from this bundle.
#[derive(Debug, Clone)]
pub struct StoredInputState {
    pub state: InputState,
    pub seed: InputStateSeed,
}

/// Runtime-issued proof that an exact directed interaction terminal was
/// durably published. The private fields prevent consumers from fabricating
/// proof out of public input-shell metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedDirectedTerminalBinding {
    input_id: InputId,
    interaction_id: InteractionId,
}

impl PublishedDirectedTerminalBinding {
    pub fn binds(&self, input_id: &InputId, interaction_id: InteractionId) -> bool {
        &self.input_id == input_id && self.interaction_id == interaction_id
    }
}

impl StoredInputState {
    /// Whether this row was admitted under its submitter's own idempotency
    /// key `key`: its admission key is `key` itself, or it is a governed row
    /// whose admission key is `key` qualified under the row's own retained
    /// association (a governed admission binds that qualification, never the
    /// submitter's key). Holds for a terminal row whose payload is retired.
    #[must_use]
    pub fn admitted_under_idempotency_key(&self, key: &str) -> bool {
        self.state
            .idempotency_key
            .as_ref()
            .is_some_and(|admitted| admitted.0 == key)
            || crate::input_authority::governed_row_admitted_under(&self.state, key)
    }

    /// Withhold everything of the result payload from a copy released to a
    /// public reader that may not receive it: the result or callback
    /// arguments on the completion and the 0.8.31 outbox carrier, the
    /// directed terminal event a finalized outbox keeps until publication,
    /// and every digest derived from the batch's payload, which reads
    /// [`WITHHELD_PAYLOAD_DIGEST`]. The copy is marked
    /// (`result_payload_withheld`), in process only. Every body-free
    /// lifecycle fact stays: phase, terminal, receipt identity (input, owner,
    /// batch, ordinal and recipients, with their digest), history and the
    /// destination witness. The marks a peer message's sender set on it
    /// (`message_marks`) stay too: they are what was sent, not a result.
    /// The urgent operator notice's facts and the acknowledgement time are
    /// withheld with the payload: such a reader gets nothing that shows
    /// whether a notice was told or acknowledged.
    /// A row that holds none of this is marked all the same when its reader
    /// may not receive the result, so the reader's answer does not change
    /// when the row later holds a fact.
    /// Never applied to a row that is stored or compared.
    pub(crate) fn withhold_result_payload(&mut self) {
        if let Some(completion) = self.state.terminal_completion.as_mut() {
            if completion
                .outcome
                .as_ref()
                .is_some_and(crate::completion::CompletionOutcome::carries_result_payload)
            {
                completion.outcome = None;
            }
            if completion
                .candidate
                .as_ref()
                .is_some_and(InteractionTerminalCandidate::carries_result_payload)
            {
                completion.candidate = None;
            }
            completion.candidate_digest = WITHHELD_PAYLOAD_DIGEST.to_string();
            if let InputTerminalCompletionPhase::Finalized { receipt_digest, .. } =
                &mut completion.phase
            {
                *receipt_digest = WITHHELD_PAYLOAD_DIGEST.to_string();
            }
        }
        if let Some(outbox) = self.state.interaction_terminal_outbox.as_mut() {
            if outbox
                .released_0831_candidate
                .as_ref()
                .is_some_and(InteractionTerminalCandidate::carries_result_payload)
            {
                outbox.released_0831_candidate = None;
            }
            outbox.candidate_digest = WITHHELD_PAYLOAD_DIGEST.to_string();
            match &mut outbox.phase {
                InteractionTerminalOutboxPhase::Candidate => {}
                InteractionTerminalOutboxPhase::Finalized {
                    finalized_event,
                    finalized_payload_digest,
                    ..
                } => {
                    *finalized_event = None;
                    *finalized_payload_digest = WITHHELD_PAYLOAD_DIGEST.to_string();
                }
                InteractionTerminalOutboxPhase::Published { publication, .. } => {
                    publication.payload_digest = WITHHELD_PAYLOAD_DIGEST.to_string();
                }
            }
        }
        self.state.operator_notice = None;
        self.state.acknowledged_at = None;
        self.state.result_payload_withheld = true;
    }

    /// A freshly accepted row for `input` carrying the replay witnesses its
    /// native admission records (idempotency key, exact prompt and event
    /// identities, retained authority), for host test doubles that stand in
    /// for a session's input ledger.
    #[cfg(any(test, feature = "test-support"))]
    pub fn accepted_for_test(input: &Input) -> Result<Self, crate::RuntimeDriverError> {
        let mut stored = Self::new_accepted(input.id().clone());
        stored.state.idempotency_key = input.header().idempotency_key.clone();
        stored.state.prompt_replay_identity = PromptReplayIdentity::from_admission(input, None)?;
        stored.state.external_event_replay_identity =
            ExternalEventReplayIdentity::from_input(input)?;
        stored.state.authority_contributors =
            crate::input_authority::RetainedInputAuthority::from_input(input)?
                .into_iter()
                .collect();
        Ok(stored)
    }

    /// Convenience: freshly-accepted bundle.
    pub fn new_accepted(input_id: InputId) -> Self {
        Self {
            state: InputState::new_accepted(input_id),
            seed: InputStateSeed::new_accepted(),
        }
    }

    /// Return a sealed compact binding only after the runtime-private terminal
    /// outbox validates and carries its durable publication receipt.
    ///
    /// On a copy a public read released without its result payload (marked in
    /// process only), whose digests and event are withheld, the binding is
    /// decided from the outbox's identity and phase alone; the stored row it
    /// was copied from was validated when read. A row that is not so marked
    /// is validated in full, and a withheld digest on it is refused.
    pub fn published_directed_terminal_binding(
        &self,
    ) -> Result<Option<PublishedDirectedTerminalBinding>, String> {
        let Some(outbox) = self.state.interaction_terminal_outbox.as_ref() else {
            return Ok(None);
        };
        if self.state.result_payload_withheld {
            if outbox.input_id.0 != outbox.interaction_id.0 {
                return Err(
                    "interaction terminal outbox input/interaction identity mismatch".into(),
                );
            }
        } else {
            outbox.validate()?;
        }
        if !matches!(
            outbox.phase,
            InteractionTerminalOutboxPhase::Published { .. }
        ) {
            return Ok(None);
        }
        Ok(Some(PublishedDirectedTerminalBinding {
            input_id: outbox.input_id.clone(),
            interaction_id: outbox.interaction_id,
        }))
    }
}

/// Validated view of the exact terminal-completion batch one input belongs to.
///
/// This is the single projection shared by the public completion reader
/// ([`input_terminal_completion_outcome`]) and the terminal-receipt reader in
/// [`crate::terminal_status`], so both classify the same durable rows the
/// same way.
pub(crate) enum InputTerminalCompletionBatchRead<'a> {
    /// The target input is not among the supplied rows.
    TargetAbsent,
    /// The target input carries no terminal-completion receipt row.
    NoReceipt { target: &'a StoredInputState },
    /// The target's batch validated. `owner` is the canonical owner row,
    /// which alone carries the recipient set and the finalized outcome.
    Batch {
        target: &'a StoredInputState,
        owner: InputTerminalCompletion,
    },
}

/// Resolve and validate the terminal-completion batch of `input_id` from a
/// runtime input snapshot that holds every row of that batch.
///
/// Any partial batch, digest mismatch, or owner loss is corruption rather
/// than absence.
pub(crate) fn input_terminal_completion_batch<'a>(
    states: &'a [StoredInputState],
    input_id: &InputId,
) -> Result<InputTerminalCompletionBatchRead<'a>, InputTerminalCompletionReadError> {
    let Some(stored) = states
        .iter()
        .find(|stored| &stored.state.input_id == input_id)
    else {
        return Ok(InputTerminalCompletionBatchRead::TargetAbsent);
    };
    let Some(target) = stored.state.terminal_completion.as_ref() else {
        return Ok(InputTerminalCompletionBatchRead::NoReceipt { target: stored });
    };
    if states.iter().any(|stored| {
        stored
            .state
            .terminal_completion
            .as_ref()
            .is_some_and(|completion| {
                completion.input_id != stored.state.input_id
                    || stored.seed.terminal_outcome.is_none()
            })
    }) {
        return Err(InputTerminalCompletionReadError::Corrupt(
            "terminal completion row is not bound to the same terminal input state".to_string(),
        ));
    }
    let mut rows = states
        .iter()
        .filter_map(|stored| stored.state.terminal_completion.clone())
        .filter(|row| row.batch_key == target.batch_key)
        .collect::<Vec<_>>();
    rows.sort_by_key(|row| row.batch_ordinal);
    validate_input_terminal_completion_batch(&rows)
        .map_err(InputTerminalCompletionReadError::Corrupt)?;
    // Validation proved the batch nonempty and that row 0 is its owner.
    let owner = rows.into_iter().next().ok_or_else(|| {
        InputTerminalCompletionReadError::Corrupt(
            "validated terminal completion batch lost its owner row".to_string(),
        )
    })?;
    Ok(InputTerminalCompletionBatchRead::Batch {
        target: stored,
        owner,
    })
}

/// Resolve one exact public completion from a full runtime input snapshot.
///
/// `Ok(None)` means no finalized receipt exists. Any partial batch, digest
/// mismatch, or owner loss is corruption rather than absence.
pub(crate) fn input_terminal_completion_outcome(
    states: &[StoredInputState],
    input_id: &InputId,
) -> Result<Option<crate::completion::CompletionOutcome>, InputTerminalCompletionReadError> {
    match input_terminal_completion_batch(states, input_id)? {
        InputTerminalCompletionBatchRead::TargetAbsent => Ok(None),
        InputTerminalCompletionBatchRead::NoReceipt { target } => {
            match receipt_less_terminal(target)? {
                None => Ok(None),
                Some(terminal) => Err(InputTerminalCompletionReadError::TerminalWithoutReceipt {
                    input_id: target.state.input_id.clone(),
                    terminal,
                }),
            }
        }
        InputTerminalCompletionBatchRead::Batch { owner, .. } => match &owner.phase {
            InputTerminalCompletionPhase::Pending => Ok(None),
            InputTerminalCompletionPhase::Finalized { .. } => {
                owner.outcome.map(Some).ok_or_else(|| {
                    InputTerminalCompletionReadError::Corrupt(
                        "finalized terminal completion owner lost outcome".to_string(),
                    )
                })
            }
        },
    }
}

/// Classify one input row that carries no terminal-completion receipt.
///
/// This is the one classification both public readers share: the exact
/// completion reader ([`input_terminal_completion_outcome`]) and the
/// terminal-receipt reader in [`crate::terminal_status`]. `Ok(None)` means the
/// input is not terminal. `Ok(Some(terminal))` means the machine reached that
/// terminal through a transition that never stages a receipt:
///
/// - `Superseded` / `Coalesced`: a later admission displaced the queued input
///   (`SupersedeInput` / `CoalesceInput` when that admission commits). No
///   runtime version ever staged a receipt for them, so a migrated 0.8.10 row
///   classifies the same way.
/// - `Consumed` with no run: the admission plan consumed the input on accept
///   (`ConsumeOnAccept`).
/// - `Abandoned { Cancelled }`: member-host boot revival silently cancels the
///   interrupted predecessor's inputs
///   (`abandon_recovered_predecessor_inputs`), with no receipt and no
///   interaction terminal by design.
/// - `Abandoned { MaxAttemptsExhausted }`: a batch start that fails after
///   staging (stage realization or staged-binding persistence) rolls its
///   inputs back through `ResolveStagedRollback`, which abandons an input at
///   the stage-attempt cap without a receipt.
/// - `Abandoned { ToolProcessInterrupted }`: plain-session materialization
///   silently settles the recovered inputs of a run whose tool process host
///   custody proved had started
///   (`PendingRuntimeExecutorAttachment::abandon_interrupted_run_inputs`).
/// - `Abandoned { RequeueExpired }`: the same pre-serve settlement ends an
///   input a graceful stop kept queued once more than the stop's max age has
///   passed since that stop
///   (`PendingRuntimeExecutorAttachment::settle_expired_stop_requeued_inputs`).
/// - `Abandoned { ResumeRefused }` (and the receipt-less `Cancelled` and
///   `RequeueExpired` of the same path), on rows 0.9.5 wrote: a run left open
///   by a restart that is settled instead of resumed. Since then the
///   settlement (`DriverEntry::settle_resumable_run_with_terminals`) stages
///   a runtime-termination batch for those inputs in the same commit, so a
///   newer row has its receipt, as a kept input refused on its own has
///   (`DriverEntry::settle_refused_queued_resumes`).
///
/// `Cancelled` and `MaxAttemptsExhausted` are also reached with a receipt
/// (tracked cancel, attachment replacement, a failed run's batch); a row of
/// either kind without one is read as the receipt-less transition above.
/// Every other receipt-less terminal is an evidence gap: a migrated 0.8.10
/// row is repair-blocked, and anything else is corruption, because every
/// other terminalizing path stages its batch in the same transaction - runs
/// that consume their inputs, failed and refused runs (`NeverExecuted`), a
/// failed resumed run (`ResumedRunFailed`), and runtime termination
/// (`Retired`, `Reset`, `Stopped`, `Destroyed`).
pub(crate) fn receipt_less_terminal(
    target: &StoredInputState,
) -> Result<Option<InputTerminalOutcome>, InputTerminalCompletionReadError> {
    let Some(terminal) = target.seed.terminal_outcome.as_ref() else {
        return Ok(None);
    };
    let never_receipted = matches!(
        terminal,
        InputTerminalOutcome::Superseded { .. } | InputTerminalOutcome::Coalesced { .. }
    );
    if !never_receipted && target.state.terminal_completion_unavailable {
        return Err(InputTerminalCompletionReadError::MigratedReceiptUnavailable);
    }
    let staged_without_receipt = match terminal {
        InputTerminalOutcome::Superseded { .. } | InputTerminalOutcome::Coalesced { .. } => true,
        InputTerminalOutcome::Consumed => target.seed.last_run_id.is_none(),
        InputTerminalOutcome::Abandoned { reason } => match reason {
            InputAbandonReason::Cancelled
            | InputAbandonReason::MaxAttemptsExhausted { .. }
            | InputAbandonReason::ToolProcessInterrupted
            | InputAbandonReason::RequeueExpired
            | InputAbandonReason::ResumeRefused => true,
            InputAbandonReason::Retired
            | InputAbandonReason::Reset
            | InputAbandonReason::Stopped
            | InputAbandonReason::Destroyed
            | InputAbandonReason::NeverExecuted
            | InputAbandonReason::ResumedRunFailed => false,
        },
    };
    if staged_without_receipt {
        Ok(Some(terminal.clone()))
    } else {
        Err(InputTerminalCompletionReadError::Corrupt(
            "v5 terminal input lost its exact completion receipt".to_string(),
        ))
    }
}

impl InputTerminalCompletionReadError {
    /// The one driver-error mapping every exact-completion reader uses.
    pub(crate) fn into_driver_error(self) -> crate::traits::RuntimeDriverError {
        match self {
            error @ Self::MigratedReceiptUnavailable => {
                crate::traits::RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: error.to_string(),
                }
            }
            Self::Corrupt(reason) => {
                crate::traits::RuntimeDriverError::RecoveryCorruption { reason }
            }
            Self::TerminalWithoutReceipt { input_id, terminal } => {
                crate::traits::RuntimeDriverError::InputTerminalWithoutReceipt {
                    input_id,
                    terminal,
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum InputTerminalCompletionReadError {
    #[error(
        "0.8.10 terminal input predates exact completion receipts; its public outcome cannot be reconstructed"
    )]
    MigratedReceiptUnavailable,
    #[error("{0}")]
    Corrupt(String),
    /// A terminal the machine reached without staging a receipt (see
    /// [`receipt_less_terminal`]); no public completion exists for it.
    #[error("input {input_id} is terminal ({terminal:?}) without a terminal-completion receipt")]
    TerminalWithoutReceipt {
        input_id: InputId,
        terminal: InputTerminalOutcome,
    },
}

/// Store-write wrapper for an input-state bundle whose DSL-owned seed facts
/// came from a generated MeerkatMachine-owned snapshot.
#[derive(Debug, Clone)]
pub struct InputStatePersistenceRecord {
    bundle: StoredInputState,
    expected_row_digest: Option<String>,
}

impl InputStatePersistenceRecord {
    /// Package a store-bound input-state bundle that was read from generated
    /// MeerkatMachine authority. This is intentionally crate-private so
    /// callers cannot mint persistence records from handwritten seed facts.
    pub(crate) fn from_machine_snapshot(mut bundle: StoredInputState) -> Result<Self, String> {
        crate::meerkat_machine::authorize_stored_input_state_seed(
            &bundle.state.input_id,
            &bundle.seed,
        )?;
        bundle.state.authorization_audit = bundle
            .state
            .authorization_audit
            .freeze_for_persistence()
            .map_err(|error| error.to_string())?;
        // Memory stores can clone this record without a serde boundary. Never
        // let a durable candidate retain process authentication or a runnable
        // client; the actual live input row keeps its separately owned pin.
        bundle.state.controller_client = None;
        if let Some(input) = bundle.state.persisted_input.as_mut() {
            input.header_mut().ingress_context = None;
            input.header_mut().retained_resume = None;
        }
        // A terminal row and a row whose payload retired hold no turn
        // context, in a store that keeps this record without a serde
        // boundary too.
        if !row_holds_admitted_turn_context(
            bundle.seed.terminal_outcome.as_ref(),
            bundle.state.persisted_input.is_some(),
        ) {
            bundle.state.admitted_turn_context = None;
        }
        Ok(Self {
            bundle,
            expected_row_digest: None,
        })
    }

    /// Test support: package an exact stored row, so recovery tests can start
    /// from a durable row the current runtime no longer writes (an input a
    /// pre-release build left staged for a run that never committed). The
    /// seed still passes the machine's stored-seed authority.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn stored_row_for_test(bundle: StoredInputState) -> Result<Self, String> {
        Self::from_machine_snapshot(bundle)
    }

    /// Fence this update on the exact stored row bytes it was derived from
    /// (domain-prefixed SHA-256, as reported by
    /// `RuntimeStore::load_input_states_with_versions`). A store applying a
    /// fenced record MUST verify the current stored row still hashes to this
    /// digest inside the same transaction and fail the whole boundary with
    /// `RuntimeStoreError::InputRowVersionConflict` otherwise. Cold recovery
    /// uses this: between loading a row and committing the recovered
    /// boundary, another process may advance, adopt, or terminalize the
    /// input, and a blind upsert would overwrite the newer truth.
    pub(crate) fn with_expected_row_digest(mut self, digest: String) -> Self {
        self.expected_row_digest = Some(digest);
        self
    }

    /// Exact prior row digest this update is fenced on, when present.
    pub fn expected_row_digest(&self) -> Option<&str> {
        self.expected_row_digest.as_deref()
    }

    /// Raw bundle approved for durable persistence.
    pub fn as_stored(&self) -> &StoredInputState {
        &self.bundle
    }

    /// Clone the approved raw bundle.
    pub fn clone_stored(&self) -> StoredInputState {
        self.bundle.clone()
    }

    /// Consume the approved record into its raw bundle.
    pub fn into_stored(self) -> StoredInputState {
        self.bundle
    }

    /// Consume the approved record into its raw bundle plus the expected
    /// prior row digest it is fenced on.
    pub fn into_stored_and_expected(self) -> (StoredInputState, Option<String>) {
        (self.bundle, self.expected_row_digest)
    }
}

/// Per-input shell data. Plain fields, no hidden state machine.
///
/// All DSL-owned lifecycle fields (`phase`, `last_run_id`,
/// `last_boundary_sequence`, `terminal_outcome`, `attempt_count`,
/// `recovery_lane`) are
/// authoritative in the DSL. Live code reads them via
/// `EphemeralRuntimeDriver::input_phase` / `input_last_run_id` /
/// `input_last_boundary_sequence` / `input_terminal_outcome` /
/// `input_attempt_count` / `input_recovery_lane`. Persistence callsites
/// serialize them via [`InputStateSeed`] bundled on [`StoredInputState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectedInputKind {
    FlowStep,
    PeerMessage,
}

impl DirectedInputKind {
    pub fn input_kind(self) -> InputKind {
        match self {
            Self::FlowStep => InputKind::FlowStep,
            Self::PeerMessage => InputKind::PeerMessage,
        }
    }
}

/// Compact admission-stamped identity retained after a directed input's
/// O(payload) replay material is retired.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectedRunStartedAttribution {
    kind: DirectedInputKind,
    content_digest: String,
}

impl DirectedRunStartedAttribution {
    /// Derive attribution only from a fully validated directed input. Ordinary
    /// FlowStep and PeerMessage inputs return `None`.
    pub fn from_input(input: &Input) -> Result<Option<Self>, String> {
        if crate::input::validated_directed_interaction_id(input)?.is_none() {
            return Ok(None);
        }
        let kind = match input.kind() {
            InputKind::FlowStep => DirectedInputKind::FlowStep,
            InputKind::PeerMessage => DirectedInputKind::PeerMessage,
            other => {
                return Err(format!(
                    "directed interaction custody belongs to unsupported {other:?} input kind"
                ));
            }
        };
        let content_digest = crate::input::directed_input_run_started_content_digest(input)?;
        Ok(Some(Self {
            kind,
            content_digest,
        }))
    }

    pub fn kind(&self) -> DirectedInputKind {
        self.kind
    }

    pub fn content_digest(&self) -> &str {
        &self.content_digest
    }

    fn validate(&self) -> Result<(), String> {
        if self.content_digest.is_empty() {
            return Err("directed RunStarted attribution digest is empty".to_string());
        }
        Ok(())
    }
}

/// Exact prompt admission identity, retained after the replay payload retires.
/// Fresh input IDs and timestamps are observation details, not replay identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptReplayIdentity([u8; 32]);

impl PromptReplayIdentity {
    /// The identity of `input` as it is admitted: as an ordinary input, or
    /// through an urgent operator notice entry with `operator_notice`. The
    /// mark is no member of the input, and it is part of the exact original
    /// all the same: a retry that sends the prompt as a notice when the
    /// first admission did not, or the reverse, is not a replay. `input` is
    /// the prompt as the host sent it, before the notice's line is stored
    /// with it ([`crate::operator_notice::stored_notice_input`]).
    pub(crate) fn from_admission(
        input: &Input,
        operator_notice: Option<crate::input::OperatorNoticeMark>,
    ) -> Result<Option<Self>, crate::RuntimeDriverError> {
        let Input::Prompt(prompt) = input else {
            return Ok(None);
        };
        if prompt.header.idempotency_key.is_none() {
            return Ok(None);
        }
        let crate::input::PromptInput {
            header,
            content,
            typed_turn_appends,
            injected_context,
            turn_metadata,
        } = prompt;
        let crate::input::InputHeader {
            ingress_context: _,
            retained_resume: _,
            authority_association,
            id: _,
            timestamp: _,
            source,
            durability,
            visibility,
            idempotency_key: _,
            supersession_key,
            correlation_id,
            requester,
        } = header;
        // The host-work mark and the runtime's entry that a turn answers an
        // operator prompt are statements about the prompt, not part of it:
        // the identity is that of the same prompt without them, so a retry
        // that differs only in one of them is a replay, and a row admitted
        // before they existed still matches its retry.
        let unmarked;
        let turn_metadata = if crate::runtime_loop::prompt_carries_turn_statement(prompt) {
            unmarked = turn_metadata.clone().map(|mut metadata| {
                crate::runtime_loop::take_turn_statements(&mut metadata);
                metadata
            });
            &unmarked
        } else {
            turn_metadata
        };
        let mut bytes = serde_json::to_vec(&(
            authority_association,
            source,
            durability,
            visibility,
            supersession_key,
            correlation_id,
            content,
            typed_turn_appends,
            injected_context,
            turn_metadata,
        ))
        .map_err(|error| {
            crate::RuntimeDriverError::Internal(format!(
                "failed to bind prompt replay identity: {error}"
            ))
        })?;
        // A requester is part of the exact original: a retry for another
        // requester is not a replay. Absent, the identity keeps its bytes, so
        // rows admitted before requesters existed still match their retries.
        if let Some(requester) = requester {
            bytes.extend_from_slice(b"\0requester\0");
            serde_json::to_writer(&mut bytes, requester).map_err(|error| {
                crate::RuntimeDriverError::Internal(format!(
                    "failed to bind prompt replay identity: {error}"
                ))
            })?;
        }
        // The operator's notice mark is part of the exact original too.
        // Absent, the identity keeps its bytes.
        if let Some(operator_notice) = operator_notice {
            bytes.extend_from_slice(b"\0operator_notice\0");
            serde_json::to_writer(&mut bytes, &operator_notice).map_err(|error| {
                crate::RuntimeDriverError::Internal(format!(
                    "failed to bind prompt replay identity: {error}"
                ))
            })?;
        }
        Ok(Some(Self(Sha256::digest(bytes).into())))
    }

    /// Strict callers must prove exact original content and semantic slots.
    /// Generic callers retain their existing key-only replay contract, except
    /// that an external event never dedupes against a recorded event with
    /// other content (see [`ExternalEventReplayIdentity`]).
    pub(crate) fn verify_replay(
        state: &InputState,
        input: &Input,
        policy: crate::accept::InputReplayPolicy,
    ) -> Result<(), crate::RuntimeDriverError> {
        Self::verify_admission_replay(state, input, None, policy)
    }

    /// [`Self::verify_replay`] for `input` as it is admitted now: as an
    /// ordinary input, or through an urgent operator notice entry with
    /// `operator_notice` ([`Self::from_admission`]).
    pub(crate) fn verify_admission_replay(
        state: &InputState,
        input: &Input,
        operator_notice: Option<crate::input::OperatorNoticeMark>,
        policy: crate::accept::InputReplayPolicy,
    ) -> Result<(), crate::RuntimeDriverError> {
        ExternalEventReplayIdentity::verify_replay(state, input)?;
        if policy == crate::accept::InputReplayPolicy::KeyOnly {
            return Ok(());
        }
        let incoming = Self::from_admission(input, operator_notice)?;
        if incoming.is_none() || state.prompt_replay_identity != incoming {
            return Err(crate::RuntimeDriverError::InputIdempotencyConflict {
                existing_id: state.input_id.clone(),
            });
        }
        Ok(())
    }
}

/// Verify that the accepted row `stored` is an exact replay of the prompt
/// `expected` resuming retained work `identity`: the same content and
/// semantic header slots, and the same retained work. A row admitted
/// without that identity never matches.
///
/// # Errors
/// [`crate::RuntimeDriverError::InputIdempotencyConflict`] naming the row
/// when it is not an exact replay.
pub fn verify_exact_resume_replay(
    stored: &InputState,
    expected: &Input,
    identity: &meerkat_core::retained_work::RetainedWorkIdentity,
) -> Result<(), crate::RuntimeDriverError> {
    PromptReplayIdentity::verify_replay(
        stored,
        expected,
        crate::accept::InputReplayPolicy::ExactPrompt,
    )?;
    if stored
        .retained_resume
        .as_ref()
        .map(|record| &record.identity)
        != Some(identity)
    {
        return Err(crate::RuntimeDriverError::InputIdempotencyConflict {
            existing_id: stored.input_id.clone(),
        });
    }
    Ok(())
}

/// Verify that the accepted row `stored` is an exact replay of `expected`.
/// Prompts retain their exact prompt identity and retained-authority checks;
/// their fresh input id and timestamp are not part of that identity.
///
/// A keyed governed peer input must instead name the row's exact input id and
/// qualified event key, with exactly one own contributor, the same association
/// (including the original work), and its native canonical replay digest.
/// The digest retains all semantic input fields but normalizes the observation
/// timestamp. This proof survives payload retirement; it admits no ungoverned
/// peer, retained resume, or row without its own native authority witness.
///
/// Other input families and prompt rows without an exact prompt identity
/// never match. A key alone never stands in for an admission. The comparison
/// grants no current operation authority and does not prove completion.
///
/// # Errors
/// [`crate::RuntimeDriverError::InputIdempotencyConflict`] naming the row
/// when it is not an exact replay.
pub fn verify_exact_replay(
    stored: &InputState,
    expected: &Input,
) -> Result<(), crate::RuntimeDriverError> {
    if matches!(expected, Input::Peer(_)) {
        let conflict = || crate::RuntimeDriverError::InputIdempotencyConflict {
            existing_id: stored.input_id.clone(),
        };
        if stored.input_id != *expected.id()
            || stored.retained_resume.is_some()
            || expected.header().retained_resume.is_some()
        {
            return Err(conflict());
        }
        let association = expected
            .header()
            .authority_association
            .as_ref()
            .ok_or_else(conflict)?;
        let key = crate::input_authority::qualified_idempotency_key(expected)
            .map_err(|_| conflict())?
            .ok_or_else(conflict)?;
        if stored.idempotency_key.as_ref() != Some(&key) {
            return Err(conflict());
        }
        let mut own = stored
            .authority_contributors
            .iter()
            .filter(|contributor| contributor.input_id() == &stored.input_id);
        let (Some(own), None) = (own.next(), own.next()) else {
            return Err(conflict());
        };
        if own.association() != association {
            return Err(conflict());
        }
        return own.verify_replay(expected);
    }
    PromptReplayIdentity::verify_replay(
        stored,
        expected,
        crate::accept::InputReplayPolicy::ExactPrompt,
    )?;
    crate::input_authority::verify_retained_replay(stored, expected)
}

/// [`verify_exact_replay`] for a prompt admitted through an urgent operator
/// notice entry with `mark`
/// ([`crate::MeerkatMachine::accept_operator_notice_with_completion`] and
/// its siblings). `expected` is the prompt as the host sent it. The row is
/// its exact replay only when it was admitted as a notice with the same
/// mark for the same prompt: a row admitted as an ordinary input never
/// matches, and [`verify_exact_replay`] never matches a notice's row.
///
/// # Errors
/// [`crate::RuntimeDriverError::InputIdempotencyConflict`] naming the row
/// when it is not an exact replay.
pub fn verify_exact_operator_notice_replay(
    stored: &InputState,
    expected: &Input,
    mark: crate::input::OperatorNoticeMark,
) -> Result<(), crate::RuntimeDriverError> {
    PromptReplayIdentity::verify_admission_replay(
        stored,
        expected,
        Some(mark),
        crate::accept::InputReplayPolicy::ExactPrompt,
    )?;
    crate::input_authority::verify_retained_replay(stored, expected)
}

/// Keyed external event admission identity: the event's content and
/// semantic header slots, without its fresh input id and timestamp.
///
/// A same-key event whose identity differs from a recorded one is an
/// idempotency conflict under every replay policy, never a silent dedupe that
/// drops the new payload. Admissions recorded before this identity existed
/// keep their key-only replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ExternalEventReplayIdentity([u8; 32]);

impl ExternalEventReplayIdentity {
    pub(crate) fn from_input(input: &Input) -> Result<Option<Self>, crate::RuntimeDriverError> {
        let Input::ExternalEvent(event) = input else {
            return Ok(None);
        };
        if event.header.idempotency_key.is_none() {
            return Ok(None);
        }
        let crate::input::ExternalEventInput {
            header,
            event_type,
            payload,
            blocks,
            handling_mode,
            render_metadata,
            objective_id,
        } = event;
        let crate::input::InputHeader {
            ingress_context: _,
            retained_resume: _,
            authority_association,
            id: _,
            timestamp: _,
            source,
            durability,
            visibility,
            idempotency_key: _,
            supersession_key,
            correlation_id,
            requester,
        } = header;
        let mut bytes = serde_json::to_vec(&(
            authority_association,
            source,
            durability,
            visibility,
            supersession_key,
            correlation_id,
            event_type,
            payload,
            blocks,
            handling_mode,
            render_metadata,
            objective_id,
        ))
        .map_err(|error| {
            crate::RuntimeDriverError::Internal(format!(
                "failed to bind external event replay identity: {error}"
            ))
        })?;
        // As for a prompt: a requester is part of the exact original, and an
        // absent one keeps the identity's bytes.
        if let Some(requester) = requester {
            bytes.extend_from_slice(b"\0requester\0");
            serde_json::to_writer(&mut bytes, requester).map_err(|error| {
                crate::RuntimeDriverError::Internal(format!(
                    "failed to bind external event replay identity: {error}"
                ))
            })?;
        }
        Ok(Some(Self(Sha256::digest(bytes).into())))
    }

    fn verify_replay(state: &InputState, input: &Input) -> Result<(), crate::RuntimeDriverError> {
        let Some(recorded) = state.external_event_replay_identity.as_ref() else {
            return Ok(());
        };
        if !matches!(input, Input::ExternalEvent(_)) {
            return Ok(());
        }
        if Self::from_input(input)?.as_ref() != Some(recorded) {
            return Err(crate::RuntimeDriverError::InputIdempotencyConflict {
                existing_id: state.input_id.clone(),
            });
        }
        Ok(())
    }
}

/// The scoped destination an input was admitted under: the original
/// destination witness its row keeps for result disclosure. It is not an
/// authority and grants nothing; it only names what the input was admitted
/// for.
///
/// `Unrecorded` (the serde default) is a row written before admissions
/// recorded this, or by a path that does not: it never means the input was
/// unscoped.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScopedDestinationWitness {
    #[default]
    Unrecorded,
    /// Admitted while the session document had never served a scoped
    /// destination.
    NeverScoped,
    /// Admitted under the exact destination binding (an opaque digest of the
    /// canonical target).
    Bound { binding: String },
    /// Admitted without a destination on a session document that serves (or
    /// requires) one.
    Unbound,
}

impl ScopedDestinationWitness {
    pub fn is_unrecorded(&self) -> bool {
        matches!(self, Self::Unrecorded)
    }
}

#[derive(Debug, Clone)]
pub struct InputState {
    /// Actual selected client custody. Never encoded by StoredInputState; a
    /// recovered row needs trusted setup to reattach the exact selected client.
    pub(crate) controller_client: Option<meerkat_core::ControllerModelClient>,
    pub(crate) authorization_audit: crate::input_audit::InputAuthorizationAudit,
    /// Every original association retained on this row. No live permission.
    pub authority_contributors: Vec<crate::input_authority::RetainedInputAuthority>,
    /// The retained work this row resumes, when it was admitted as a governed
    /// resume (its contributors are then that work's originals, not its own).
    pub retained_resume: Option<crate::retained_work::RetainedResumeRecord>,
    pub input_id: InputId,
    pub history: Vec<InputStateHistoryEntry>,
    pub updated_at: DateTime<Utc>,
    pub policy: Option<PolicySnapshot>,
    /// Runtime-stamped run semantics captured at admission and persisted so
    /// recovery does not reclassify execution kind from payload shape.
    pub runtime_semantics: Option<RuntimeInputSemantics>,
    /// Typed input family plus digest of the exact canonical `RunStarted`
    /// content for a directed FlowStep/Peer input. This compact witness
    /// survives terminal payload retirement and binds host-journal
    /// reconstruction without retaining the original O(payload) input.
    pub directed_run_started_attribution: Option<DirectedRunStartedAttribution>,
    pub durability: Option<crate::input::InputDurability>,
    pub idempotency_key: Option<crate::identifiers::IdempotencyKey>,
    /// The requester the host supplied for this ungoverned input
    /// ([`crate::input::InputHeader::requester`]), kept on the row so it
    /// outlives the retired payload. A governed row keeps none here: its
    /// requester is its retained association's. Read it through
    /// [`InputState::requester()`].
    pub(crate) requester: Option<meerkat_core::PrincipalRef>,
    /// The delivery marks an authenticated peer put on the message this
    /// input is ([`meerkat_core::comms::PeerMessageMarks`]): what it
    /// attaches, with the size the sender's host measured, and its brief.
    /// The drain takes them from the claim it accepted the message under.
    /// Every other input has none, and so has a message whose sender's
    /// authentication was not established. Kept on the row so that the
    /// typed facts outlive the retired payload and a restart. Read them
    /// through [`InputState::message_marks()`].
    pub(crate) message_marks: meerkat_core::comms::PeerMessageMarks,
    /// Runtime-issued exact prompt witness; absent for non-prompt and older
    /// admissions. Absence never authorizes a new prompt's replay claim.
    pub prompt_replay_identity: Option<PromptReplayIdentity>,
    /// Runtime-issued keyed external event witness; absent for other inputs
    /// and older admissions.
    pub(crate) external_event_replay_identity: Option<ExternalEventReplayIdentity>,
    pub recovery_count: u32,
    pub reconstruction_source: Option<ReconstructionSource>,
    /// Durable pre-finalization candidate or exact finalized public completion
    /// for this input's terminal batch.
    pub(crate) terminal_completion: Option<InputTerminalCompletion>,
    /// One-time v4 -> v5 migration witness: this input was already terminal in
    /// 0.8.10, which did not retain enough evidence to reconstruct its exact
    /// public completion. Current-version rows may carry this marker only when
    /// terminal and receipt-less.
    pub(crate) terminal_completion_unavailable: bool,
    /// Exact directed-terminal retry carrier, when this input came from the
    /// tracked cross-host flow lane.
    pub(crate) interaction_terminal_outbox: Option<InteractionTerminalOutbox>,
    /// The scoped destination this input was admitted under, as the machine
    /// recorded it. Decides disclosure of its result to later readers; never
    /// an authority.
    pub scoped_destination: ScopedDestinationWitness,
    /// Original ingress material retained only while crash redelivery,
    /// durable-tail attribution, or directed-terminal materialization may
    /// still need it. Authoritative terminal commits retire this payload
    /// after completion/publication obligations close; terminal history is
    /// carried by the seed and receipts above.
    pub persisted_input: Option<Input>,
    /// Request-only context the admission of this input handed the runtime
    /// beside it (a scheduled event's wake facts), for the turn that takes
    /// the input. It is no part of the input: it enters no replay identity
    /// and no content digest, and a duplicate admission never changes it.
    /// The row holds it only while it waits with its payload
    /// ([`Self::persisted_input`]); a terminal row and a row whose payload
    /// retired hold none.
    pub(crate) admitted_turn_context:
        Option<meerkat_core::lifecycle::run_primitive::TurnRequestContext>,
    /// Set when a graceful stop kept this queued input for the next start.
    pub stop_requeue: Option<StopRequeueMark>,
    /// Set when this input was admitted as an urgent operator notice: when
    /// its member was told of it. The machine owns the notice's phase; this
    /// is the clock reading of its step. Additive on the stored row: an
    /// older reader drops it, which leaves an ordinary input with no notice
    /// facts.
    pub operator_notice: Option<crate::operator_notice::OperatorNoticeState>,
    /// When the member of the session acknowledged this input
    /// ([`crate::MeerkatMachine::acknowledge_input`]). The machine owns the
    /// fact (its set of acknowledged input ids); this is its clock reading,
    /// and the fact itself once the row has left the live machine. Additive
    /// on the stored row: an older reader drops it.
    pub acknowledged_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// Set only on an in-process copy released to a reader that may not
    /// receive this input's result ([`StoredInputState::withhold_result_payload`]).
    /// Never serialized (the on-disk row has no such field), so a stored or
    /// decoded row is never marked, and its validation refuses the
    /// [`WITHHELD_PAYLOAD_DIGEST`] a released copy carries.
    pub(crate) result_payload_withheld: bool,
}

impl InputState {
    /// Whether this is an in-process copy released to a reader that may not
    /// receive this input's result: its result payload, its notice facts
    /// ([`Self::operator_notice`]) and its acknowledgement time
    /// ([`Self::acknowledged_at`]) were withheld, so their absence here says
    /// nothing about the input. A reader that answers those facts reads
    /// this first and answers "not known" for such a copy, never "none".
    /// Every copy released to such a reader is marked, also one that held
    /// none of them: the mark follows who may read, not what the row
    /// holds. Never true for a stored or decoded row.
    pub fn result_payload_withheld(&self) -> bool {
        self.result_payload_withheld
    }

    /// Create a fresh InputState. Paired DSL state starts in the `Accepted`
    /// phase via [`InputStateSeed::new_accepted`]; callers that need the
    /// bundle use [`StoredInputState::new_accepted`].
    pub fn new_accepted(input_id: InputId) -> Self {
        let now = Utc::now();
        Self {
            controller_client: None,
            authorization_audit: crate::input_audit::InputAuthorizationAudit::default(),
            authority_contributors: Vec::new(),
            retained_resume: None,
            input_id,
            history: Vec::new(),
            updated_at: now,
            policy: None,
            runtime_semantics: None,
            directed_run_started_attribution: None,
            durability: None,
            idempotency_key: None,
            requester: None,
            message_marks: meerkat_core::comms::PeerMessageMarks::default(),
            prompt_replay_identity: None,
            external_event_replay_identity: None,
            recovery_count: 0,
            reconstruction_source: None,
            terminal_completion: None,
            terminal_completion_unavailable: false,
            interaction_terminal_outbox: None,
            scoped_destination: ScopedDestinationWitness::Unrecorded,
            persisted_input: None,
            admitted_turn_context: None,
            stop_requeue: None,
            operator_notice: None,
            acknowledged_at: None,
            created_at: now,
            result_payload_withheld: false,
        }
    }

    /// The delivery marks of the peer message this input is, as the drain
    /// took them from the claim it accepted the message under: its
    /// attachments and its brief. Empty for every other input. They are the
    /// sender's labels on its own message, never routing or authority, and
    /// they outlive the input's retired payload and a restart.
    pub fn message_marks(&self) -> &meerkat_core::comms::PeerMessageMarks {
        &self.message_marks
    }

    /// The original requester of this input, read from the row: a governed
    /// row's retained association names it (its own original, or a retained
    /// resume's canonical original); any other row keeps the requester its
    /// host supplied. This is the receipt's requester: it outlives the
    /// input's retired payload and a restart.
    pub fn requester(&self) -> Option<&meerkat_core::PrincipalRef> {
        let governed = if self.retained_resume.is_some() {
            self.authority_contributors.first()
        } else {
            self.authority_contributors
                .iter()
                .find(|original| original.input_id() == &self.input_id)
        };
        match governed {
            Some(original) => Some(&original.association().candidate().requester),
            None => self.requester.as_ref(),
        }
    }

    pub fn history(&self) -> &[InputStateHistoryEntry] {
        &self.history
    }

    pub fn updated_at(&self) -> DateTime<Utc> {
        self.updated_at
    }
}

// ---------------------------------------------------------------------------
// Custom Serialize / Deserialize — preserves the on-disk wire format
// ---------------------------------------------------------------------------
//
// `InputStateSerde` is the on-disk contract exercised by
// `recovery_contract`, `recovery_replay`, and `driver_persistent` tests.
// Legacy field names, types, defaults, and `skip_serializing_if` markers stay
// stable. The v5 compact directed attribution is additive and defaults absent
// while v3/v4 rows derive it from their still-retained replay payload.
// Serialization flows through [`StoredInputState`] so shell + generated seed
// facts remain one store-bound wire row.

fn is_false(value: &bool) -> bool {
    !*value
}

/// Read a stored `admitted_turn_context`: a non-empty string is the
/// context, and any other value (an empty string, a value that is no
/// string) reads as none. The key is request-only context for one turn, so
/// a value this build cannot use costs that turn the context and never the
/// row.
fn stored_admitted_turn_context<'de, D>(
    deserializer: D,
) -> Result<Option<meerkat_core::lifecycle::run_primitive::TurnRequestContext>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Text(String),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Stored::deserialize(deserializer)? {
        Stored::Text(text) => {
            meerkat_core::lifecycle::run_primitive::TurnRequestContext::new(text).ok()
        }
        Stored::Other(_) => None,
    })
}

/// Whether a row with this terminal outcome and payload presence holds the
/// context its admission carried: only one that still waits for its turn
/// with its payload.
fn row_holds_admitted_turn_context(
    terminal_outcome: Option<&InputTerminalOutcome>,
    payload_present: bool,
) -> bool {
    terminal_outcome.is_none() && payload_present
}

#[derive(Serialize, Deserialize)]
struct InputStateSerde {
    #[serde(
        default,
        skip_serializing_if = "crate::input_audit::InputAuthorizationAudit::is_empty"
    )]
    authorization_audit: crate::input_audit::InputAuthorizationAudit,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    authority_contributors: Vec<crate::input_authority::RetainedInputAuthority>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retained_resume: Option<crate::retained_work::RetainedResumeRecord>,
    stored_input_state_version: u32,
    input_id: InputId,
    current_state: InputLifecycleState,
    #[serde(skip_serializing_if = "Option::is_none")]
    policy: Option<PolicySnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    runtime_semantics: Option<RuntimeInputSemantics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    directed_run_started_attribution: Option<DirectedRunStartedAttribution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    terminal_outcome: Option<InputTerminalOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    durability: Option<crate::input::InputDurability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    idempotency_key: Option<crate::identifiers::IdempotencyKey>,
    /// The ungoverned row's host-supplied requester (an older reader drops
    /// it, which leaves the row without one: no requester grants nothing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    requester: Option<meerkat_core::PrincipalRef>,
    /// The delivery marks of the peer message this input is, omitted when
    /// it has none (an older reader drops them, which leaves the row without
    /// marks: it shows no attachment and grants nothing).
    #[serde(
        default,
        skip_serializing_if = "meerkat_core::comms::PeerMessageMarks::is_empty"
    )]
    message_marks: meerkat_core::comms::PeerMessageMarks,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt_replay_identity: Option<PromptReplayIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    external_event_replay_identity: Option<ExternalEventReplayIdentity>,
    #[serde(default)]
    attempt_count: u32,
    #[serde(default)]
    recovery_count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    history: Vec<InputStateHistoryEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reconstruction_source: Option<ReconstructionSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    terminal_completion: Option<InputTerminalCompletion>,
    #[serde(default, skip_serializing_if = "is_false")]
    terminal_completion_unavailable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    interaction_terminal_outbox: Option<InteractionTerminalOutbox>,
    #[serde(
        default,
        skip_serializing_if = "ScopedDestinationWitness::is_unrecorded"
    )]
    scoped_destination: ScopedDestinationWitness,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    persisted_input: Option<Input>,
    /// The request-only context the input's admission carried beside it
    /// ([`InputState::admitted_turn_context`]): written only for a row that
    /// waits with its payload, and absent from every row admitted without
    /// one, which keeps the released row form. Read leniently: a stored
    /// value that is no turn context is dropped, never a corrupt row. An
    /// older reader drops the key, which leaves the turn without the
    /// context and changes nothing else.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "stored_admitted_turn_context"
    )]
    admitted_turn_context: Option<meerkat_core::lifecycle::run_primitive::TurnRequestContext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stop_requeue: Option<StopRequeueMark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operator_notice: Option<crate::operator_notice::OperatorNoticeState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    acknowledged_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_boundary_sequence: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    admission_sequence: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recovery_lane: Option<HandlingMode>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl Serialize for StoredInputState {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.state.terminal_completion_unavailable
            && (self.seed.terminal_outcome.is_none() || self.state.terminal_completion.is_some())
        {
            return Err(serde::ser::Error::custom(
                "terminal completion unavailable marker has an invalid v5 shape",
            ));
        }
        let helper = InputStateSerde {
            authorization_audit: self.state.authorization_audit.clone(),
            authority_contributors: self.state.authority_contributors.clone(),
            retained_resume: self.state.retained_resume.clone(),
            stored_input_state_version:
                meerkat_core::generated::session_persistence_version_authority::stored_input_state_version_for_row(
                    carries_requeue_facts(self.state.stop_requeue.as_ref(), self.seed.terminal_outcome.as_ref()),
                ),
            input_id: self.state.input_id.clone(),
            current_state: self.seed.phase,
            policy: self.state.policy.clone(),
            runtime_semantics: self.state.runtime_semantics,
            directed_run_started_attribution: self
                .state
                .directed_run_started_attribution
                .clone(),
            terminal_outcome: self.seed.terminal_outcome.clone(),
            durability: self.state.durability,
            idempotency_key: self.state.idempotency_key.clone(),
            requester: self.state.requester.clone(),
            message_marks: self.state.message_marks.clone(),
            prompt_replay_identity: self.state.prompt_replay_identity.clone(),
            external_event_replay_identity: self.state.external_event_replay_identity.clone(),
            attempt_count: self.seed.attempt_count,
            recovery_count: self.state.recovery_count,
            history: self.state.history.clone(),
            reconstruction_source: self.state.reconstruction_source.clone(),
            terminal_completion: self.state.terminal_completion.clone(),
            terminal_completion_unavailable: self.state.terminal_completion_unavailable,
            interaction_terminal_outbox: self.state.interaction_terminal_outbox.clone(),
            scoped_destination: self.state.scoped_destination.clone(),
            persisted_input: self.state.persisted_input.clone(),
            admitted_turn_context: self
                .state
                .admitted_turn_context
                .clone()
                .filter(|_| {
                    row_holds_admitted_turn_context(
                        self.seed.terminal_outcome.as_ref(),
                        self.state.persisted_input.is_some(),
                    )
                }),
            stop_requeue: self.state.stop_requeue,
            operator_notice: self.state.operator_notice,
            acknowledged_at: self.state.acknowledged_at,
            last_run_id: self.seed.last_run_id.clone(),
            last_boundary_sequence: self.seed.last_boundary_sequence,
            admission_sequence: self.seed.admission_sequence,
            recovery_lane: self.seed.recovery_lane,
            created_at: self.state.created_at,
            updated_at: self.state.updated_at,
        };
        helper.serialize(serializer)
    }
}

/// Whether an input a graceful stop kept queued has expired at `now`: more
/// than the mark's max age has passed since `stopped_at`, the time the stop
/// kept it. The input's admission does not count, so the max age bounds the
/// outage after which kept work still runs, however long before the stop
/// the input was admitted. An input without a mark never expires (it is not
/// a kept input), and a negative age (the clock went back) is not expired.
#[must_use]
pub(crate) fn stop_requeue_expired(mark: Option<&StopRequeueMark>, now: DateTime<Utc>) -> bool {
    let Some(mark) = mark else {
        return false;
    };
    let Ok(kept_for_ms) = u64::try_from((now - mark.stopped_at).num_milliseconds()) else {
        return false;
    };
    kept_for_ms > mark.max_age_ms
}

/// The active inputs an attachment at `now` ends as expired: every input an
/// earlier graceful stop kept queued for which more than that stop's max age
/// has passed since the stop ([`stop_requeue_expired`]). The stop's mark
/// stays on a kept input until it runs or expires, so every attachment that
/// still finds it queued checks it again: one that finds it within the bound
/// leaves it queued and marked, and a later one can end it.
pub(crate) fn expired_stop_requeued_inputs(
    driver: &dyn crate::traits::RuntimeDriver,
    now: DateTime<Utc>,
) -> Vec<InputId> {
    driver
        .active_input_ids()
        .into_iter()
        .filter(|input_id| {
            driver
                .input_state(input_id)
                .is_some_and(|state| input_stop_requeue_expired(state, now))
        })
        .collect()
}

/// Whether the input carries a graceful stop's mark that has expired at
/// `now` ([`stop_requeue_expired`]): its age counts from the stop that kept
/// it, never from the input's admission (its payload's timestamp or the
/// row's creation).
pub(crate) fn input_stop_requeue_expired(state: &InputState, now: DateTime<Utc>) -> bool {
    stop_requeue_expired(state.stop_requeue.as_ref(), now)
}

/// Whether the row carries a fact only stored input state v8 can hold: a
/// stop's requeue mark or the requeue-expired abandon reason. Such a row is
/// written as v8; every other row stays v7, so a host that never requeues
/// keeps the v7 downgrade.
fn carries_requeue_facts(
    stop_requeue: Option<&StopRequeueMark>,
    terminal_outcome: Option<&InputTerminalOutcome>,
) -> bool {
    stop_requeue.is_some()
        || matches!(
            terminal_outcome,
            Some(InputTerminalOutcome::Abandoned {
                reason: InputAbandonReason::RequeueExpired
            })
        )
}

/// Whether an authority association the row carries bounds its resource
/// domains by owner (`DomainBound::OwnedBy`) in either ceiling, in the
/// persisted input or in a retained contributor. Only stored input state v7
/// and later can carry that bound.
fn carries_owner_scoped_resource_domains(helper: &InputStateSerde) -> bool {
    use meerkat_authorization_contracts::constraints::DomainBound;
    use meerkat_authorization_contracts::work_association::InputAuthorityAssociation;
    let owner_scoped = |association: &InputAuthorityAssociation| {
        let claims = association.candidate();
        [&claims.controller_ceiling, &claims.admitted_ceiling]
            .into_iter()
            .any(|ceiling| matches!(ceiling.resource_domains.bound(), DomainBound::OwnedBy(_)))
    };
    helper
        .persisted_input
        .as_ref()
        .and_then(|input| input.header().authority_association.as_ref())
        .is_some_and(owner_scoped)
        || helper
            .authority_contributors
            .iter()
            .any(|contributor| owner_scoped(contributor.association()))
}

impl<'de> Deserialize<'de> for StoredInputState {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let helper = InputStateSerde::deserialize(deserializer)?;
        let observed_stored_input_state_version = helper.stored_input_state_version;
        let _stored_input_state_version =
            meerkat_core::generated::session_persistence_version_authority::restore_stored_input_state_version(
                observed_stored_input_state_version,
            )
            .map_err(<D::Error as serde::de::Error>::custom)?;
        if observed_stored_input_state_version < 5 && helper.terminal_completion.is_some() {
            return Err(<D::Error as serde::de::Error>::custom(
                "stored input state before v5 cannot carry a terminal completion receipt",
            ));
        }
        if observed_stored_input_state_version < 5 && helper.terminal_completion_unavailable {
            return Err(<D::Error as serde::de::Error>::custom(
                "stored input state before v5 cannot carry a completion-unavailable marker",
            ));
        }
        if observed_stored_input_state_version < 5
            && helper.directed_run_started_attribution.is_some()
        {
            return Err(<D::Error as serde::de::Error>::custom(
                "stored input state before v5 cannot carry compact directed attribution",
            ));
        }
        if observed_stored_input_state_version < 6
            && helper.authorization_audit.has_mandatory_hook_withholding()
        {
            return Err(<D::Error as serde::de::Error>::custom(
                "stored input state before v6 cannot carry a mandatory hook withholding record",
            ));
        }
        if observed_stored_input_state_version < 7 && carries_owner_scoped_resource_domains(&helper)
        {
            return Err(<D::Error as serde::de::Error>::custom(
                "stored input state before v7 cannot carry an owner-scoped resource restriction",
            ));
        }
        if observed_stored_input_state_version < 7
            && helper.authorization_audit.has_publication_read()
        {
            return Err(<D::Error as serde::de::Error>::custom(
                "stored input state before v7 cannot carry an authorization audit refusal read \
                 or a policy read's publication instance",
            ));
        }
        if observed_stored_input_state_version < 8 && helper.stop_requeue.is_some() {
            return Err(<D::Error as serde::de::Error>::custom(
                "stored input state before v8 cannot carry a stop requeue mark",
            ));
        }
        if observed_stored_input_state_version < 8
            && matches!(
                helper.terminal_outcome,
                Some(InputTerminalOutcome::Abandoned {
                    reason: InputAbandonReason::RequeueExpired
                })
            )
        {
            return Err(<D::Error as serde::de::Error>::custom(
                "stored input state before v8 cannot carry the requeue-expired abandon reason",
            ));
        }
        if observed_stored_input_state_version == 3 && helper.interaction_terminal_outbox.is_some()
        {
            return Err(<D::Error as serde::de::Error>::custom(
                "stored input state v3 cannot carry an interaction terminal outbox",
            ));
        }
        if let Some(outbox) = helper.interaction_terminal_outbox.as_ref() {
            outbox
                .validate()
                .map_err(<D::Error as serde::de::Error>::custom)?;
        }
        if let Some(completion) = helper.terminal_completion.as_ref() {
            if completion.input_id != helper.input_id || helper.terminal_outcome.is_none() {
                return Err(<D::Error as serde::de::Error>::custom(
                    "terminal completion row is not bound to the same terminal input state",
                ));
            }
            completion
                .validate_row()
                .map_err(<D::Error as serde::de::Error>::custom)?;
        }
        let terminal_completion_unavailable = if observed_stored_input_state_version < 5 {
            helper.terminal_outcome.is_some() && helper.terminal_completion.is_none()
        } else {
            helper.terminal_completion_unavailable
        };
        if terminal_completion_unavailable
            && (helper.terminal_outcome.is_none() || helper.terminal_completion.is_some())
        {
            return Err(<D::Error as serde::de::Error>::custom(
                "terminal completion unavailable marker has an invalid v5 shape",
            ));
        }
        if let Some(stored) = helper.directed_run_started_attribution.as_ref() {
            stored
                .validate()
                .map_err(<D::Error as serde::de::Error>::custom)?;
        }
        let payload_directed_attribution = helper
            .persisted_input
            .as_ref()
            .map(DirectedRunStartedAttribution::from_input)
            .transpose()
            .map_err(<D::Error as serde::de::Error>::custom)?
            .flatten();
        if helper.directed_run_started_attribution.is_some()
            && helper.persisted_input.is_some()
            && payload_directed_attribution.is_none()
        {
            return Err(<D::Error as serde::de::Error>::custom(
                "stored directed RunStarted attribution belongs to a non-directed replay payload",
            ));
        }
        if helper.directed_run_started_attribution.is_some()
            && payload_directed_attribution.is_some()
            && helper.directed_run_started_attribution != payload_directed_attribution
        {
            return Err(<D::Error as serde::de::Error>::custom(
                "stored directed RunStarted attribution disagrees with the retained replay payload",
            ));
        }
        let directed_run_started_attribution = helper
            .directed_run_started_attribution
            .or(payload_directed_attribution);
        let holds_admitted_turn_context = row_holds_admitted_turn_context(
            helper.terminal_outcome.as_ref(),
            helper.persisted_input.is_some(),
        );
        let admitted_turn_context = helper
            .admitted_turn_context
            .filter(|_| holds_admitted_turn_context);
        let state = InputState {
            controller_client: None,
            authorization_audit: helper.authorization_audit,
            authority_contributors: helper.authority_contributors,
            retained_resume: helper.retained_resume,
            input_id: helper.input_id,
            history: helper.history,
            updated_at: helper.updated_at,
            policy: helper.policy,
            runtime_semantics: helper.runtime_semantics,
            directed_run_started_attribution,
            durability: helper.durability,
            idempotency_key: helper.idempotency_key,
            requester: helper.requester,
            message_marks: helper.message_marks,
            prompt_replay_identity: helper.prompt_replay_identity,
            external_event_replay_identity: helper.external_event_replay_identity,
            recovery_count: helper.recovery_count,
            reconstruction_source: helper.reconstruction_source,
            terminal_completion: helper.terminal_completion,
            terminal_completion_unavailable,
            interaction_terminal_outbox: helper.interaction_terminal_outbox,
            scoped_destination: helper.scoped_destination,
            persisted_input: helper.persisted_input,
            admitted_turn_context,
            stop_requeue: helper.stop_requeue,
            operator_notice: helper.operator_notice,
            acknowledged_at: helper.acknowledged_at,
            created_at: helper.created_at,
            result_payload_withheld: false,
        };
        let seed = InputStateSeed {
            phase: helper.current_state,
            last_run_id: helper.last_run_id,
            last_boundary_sequence: helper.last_boundary_sequence,
            admission_sequence: helper.admission_sequence,
            terminal_outcome: helper.terminal_outcome,
            attempt_count: helper.attempt_count,
            recovery_lane: helper.recovery_lane,
        };
        Ok(StoredInputState { state, seed })
    }
}

/// What a released v0.9.19 runtime does with a stored input row, as far as
/// the row's own keys go. `InputStateSerde` here is the released row form,
/// byte for byte: lines 2649-2716 of src/input_state.rs at commit
/// 36533a7c8a5f7d12875c1fe512daf56a5332fe44 (blob
/// bce082f55be24c2e429b9a2b079f4ceddc9d8960), every member under its released
/// name with its released serde marks and, as there, no
/// `deny_unknown_fields`. The members' own types are this build's, so this
/// stand-in judges which keys of a row the released form reads, drops and
/// writes again, and nothing of a member's own shape. The released decoder
/// reads a row into this form and its writer builds this form anew from what
/// it read (the same blob, lines 2859 and 2727), which [`rewrite`] does in
/// one step.
#[cfg(test)]
#[allow(dead_code)]
pub(crate) mod released_v0_9_19_stored_row {
    use super::*;

    fn is_false(value: &bool) -> bool {
        !*value
    }

    include!("../tests/fixtures/v0_9_19_input_state_serde.rs.txt");

    /// SHA-256 of the fixture, which is the released lines byte for byte.
    pub(crate) const FIXTURE_SHA256: &str =
        "9f5695d293deee3ed366578dafd7d5d189a0526e34a1bcc679902c18f9cca142";

    pub(crate) fn fixture_sha256() -> String {
        format!(
            "{:x}",
            Sha256::digest(include_bytes!(
                "../tests/fixtures/v0_9_19_input_state_serde.rs.txt"
            ))
        )
    }

    /// The row as the released form writes it after reading `stored`.
    pub(crate) fn rewrite(stored: &[u8]) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(&serde_json::from_slice::<InputStateSerde>(stored)?)
    }

    /// The released exact compare token of one stored row's bytes
    /// (src/store/sqlite.rs lines 11216-11219 at the same commit, blob
    /// 2ddedbe66cc6cc8e4fdb4fe4874e9077d53c6053): the SQLite store takes it
    /// over the stored bytes when it observes a row (line 11328) and again
    /// over the then current bytes when it compares (lines 11650 and 11796).
    pub(crate) fn row_version_digest(stored: &[u8]) -> String {
        format!("sha256:{:x}", Sha256::digest(stored))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::policy::{
        ApplyMode, ConsumePoint, DrainPolicy, QueueMode, RoutingDisposition, WakeMode,
    };
    use meerkat_core::ops::{OpEvent, OperationId};

    #[test]
    fn strict_prompt_replay_binds_roles_context_and_mode_not_attempt_identity() {
        use crate::accept::InputReplayPolicy;
        use crate::identifiers::IdempotencyKey;
        use crate::input::PromptInput;
        use meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata;

        let mut prompt = PromptInput::new("human intent", None);
        prompt.header.idempotency_key = Some(IdempotencyKey::new("stable-human"));
        let input = Input::Prompt(prompt.clone());
        let mut state = InputState::new_accepted(input.id().clone());
        state.prompt_replay_identity = PromptReplayIdentity::from_admission(&input, None).unwrap();
        prompt.header.id = InputId::new();
        prompt.header.timestamp = Utc::now();
        PromptReplayIdentity::verify_replay(
            &state,
            &Input::Prompt(prompt.clone()),
            InputReplayPolicy::ExactPrompt,
        )
        .unwrap();
        let mut injected = prompt.clone();
        injected.injected_context.push("ambient memory".into());
        let mut steered = prompt.clone();
        steered.turn_metadata = Some(RuntimeTurnMetadata {
            handling_mode: Some(HandlingMode::Steer),
            ..Default::default()
        });
        let mut system = prompt.clone();
        system.turn_metadata = Some(RuntimeTurnMetadata {
            system_prompts: vec!["platform instruction".into()],
            ..Default::default()
        });
        for changed in [injected, steered, system] {
            assert!(matches!(
                PromptReplayIdentity::verify_replay(
                    &state,
                    &Input::Prompt(changed),
                    InputReplayPolicy::ExactPrompt,
                ),
                Err(crate::RuntimeDriverError::InputIdempotencyConflict { .. }),
            ));
        }
        let legacy = InputState::new_accepted(InputId::new());
        assert!(matches!(
            PromptReplayIdentity::verify_replay(&legacy, &input, InputReplayPolicy::ExactPrompt,),
            Err(crate::RuntimeDriverError::InputIdempotencyConflict { .. }),
        ));
        PromptReplayIdentity::verify_replay(&legacy, &input, InputReplayPolicy::KeyOnly).unwrap();
    }

    /// The host-work mark is no part of a prompt's replay identity: a prompt
    /// that carries the mark is an exact replay of the same prompt admitted
    /// without it, and the mark hides no other difference.
    #[test]
    fn strict_prompt_replay_does_not_bind_the_host_work_mark() {
        use crate::accept::InputReplayPolicy;
        use crate::identifiers::IdempotencyKey;
        use crate::input::PromptInput;
        use meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata;

        let mut prompt = PromptInput::new(
            "a schedule fired",
            Some(RuntimeTurnMetadata {
                handling_mode: Some(HandlingMode::Queue),
                ..Default::default()
            }),
        );
        prompt.header.idempotency_key = Some(IdempotencyKey::new("stable-fire"));
        let input = Input::Prompt(prompt.clone());
        let mut state = InputState::new_accepted(input.id().clone());
        state.prompt_replay_identity = PromptReplayIdentity::from_admission(&input, None).unwrap();

        let mut marked = prompt;
        marked.turn_metadata.as_mut().unwrap().turn_tool_overlay =
            Some(meerkat_core::service::TurnToolOverlay {
                dispatch_context: std::collections::BTreeMap::from([(
                    meerkat_core::service::OPERATOR_PROMPT_IS_HOST_WORK_CONTEXT_KEY.to_string(),
                    serde_json::Value::Bool(true),
                )]),
                ..Default::default()
            });
        PromptReplayIdentity::verify_replay(
            &state,
            &Input::Prompt(marked.clone()),
            InputReplayPolicy::ExactPrompt,
        )
        .unwrap();

        let mut marked_and_changed = marked;
        marked_and_changed
            .turn_metadata
            .as_mut()
            .unwrap()
            .system_prompts
            .push("platform instruction".into());
        assert!(matches!(
            PromptReplayIdentity::verify_replay(
                &state,
                &Input::Prompt(marked_and_changed),
                InputReplayPolicy::ExactPrompt,
            ),
            Err(crate::RuntimeDriverError::InputIdempotencyConflict { .. }),
        ));
    }

    #[test]
    fn a_keyed_external_event_with_a_changed_payload_conflicts_under_every_policy() {
        use crate::accept::InputReplayPolicy;
        use crate::identifiers::IdempotencyKey;
        use crate::input::{ExternalEventInput, InputHeader};

        let event = |payload: serde_json::Value| {
            Input::ExternalEvent(ExternalEventInput {
                header: InputHeader {
                    id: InputId::new(),
                    timestamp: Utc::now(),
                    source: crate::InputOrigin::External {
                        source_name: "webhook".into(),
                    },
                    durability: crate::input::InputDurability::Durable,
                    visibility: crate::input::InputVisibility::default(),
                    idempotency_key: Some(IdempotencyKey::new("event-1")),
                    supersession_key: None,
                    correlation_id: None,
                    ingress_context: None,
                    retained_resume: None,
                    authority_association: None,
                    requester: None,
                },
                event_type: "build".into(),
                payload,
                blocks: None,
                handling_mode: HandlingMode::Queue,
                render_metadata: None,
                objective_id: None,
            })
        };
        let original = event(serde_json::json!({"status": "green"}));
        let mut state = InputState::new_accepted(original.id().clone());
        state.external_event_replay_identity =
            ExternalEventReplayIdentity::from_input(&original).unwrap();
        assert!(state.external_event_replay_identity.is_some());
        PromptReplayIdentity::verify_replay(
            &state,
            &event(serde_json::json!({"status": "green"})),
            InputReplayPolicy::KeyOnly,
        )
        .expect("a fresh id and timestamp with the same content dedupe");
        assert!(matches!(
            PromptReplayIdentity::verify_replay(
                &state,
                &event(serde_json::json!({"status": "red"})),
                InputReplayPolicy::KeyOnly,
            ),
            Err(crate::RuntimeDriverError::InputIdempotencyConflict { .. }),
        ));

        let stored = StoredInputState {
            state: state.clone(),
            seed: InputStateSeed::new_accepted(),
        };
        let decoded: StoredInputState =
            serde_json::from_value(serde_json::to_value(&stored).unwrap()).unwrap();
        assert_eq!(
            decoded.state.external_event_replay_identity, state.external_event_replay_identity,
            "the witness survives persistence"
        );

        let legacy = InputState::new_accepted(InputId::new());
        PromptReplayIdentity::verify_replay(
            &legacy,
            &event(serde_json::json!({"status": "red"})),
            InputReplayPolicy::KeyOnly,
        )
        .expect("an admission recorded without the witness keeps key-only replay");
    }

    /// The bytes a terminal digest covers are fixed. A run result without a
    /// reasoning effort level has the candidate digest and the receipt
    /// digest it had before the level existed (the literals were computed by
    /// the code as it was then), so a change of field order or of any byte
    /// of the digested form fails here.
    #[test]
    fn a_run_result_without_a_level_keeps_its_terminal_digests() {
        let result: meerkat_core::types::RunResult = serde_json::from_value(serde_json::json!({
            "text": "pinned answer",
            "session_id": "018f7b9a-1c2d-7e3f-8a4b-5c6d7e8f9a0b",
            "usage": meerkat_core::Usage::default(),
            "turns": 1,
            "tool_calls": 0,
        }))
        .unwrap();
        let candidate = InteractionTerminalCandidate::RunResult {
            result: Box::new(result.clone()),
        };
        let outcome = crate::completion::CompletionOutcome::Completed(Box::new(result));
        let finalization = InputTerminalCompletionFinalizationVerdict::Succeeded;
        assert_eq!(
            (
                interaction_terminal_payload_digest(&candidate).unwrap(),
                interaction_terminal_payload_digest(&(&outcome, &finalization)).unwrap(),
            ),
            (
                "48361bbf24f7a638ad944804e284c2190243ca341e9ddebac836e926d7e54ca5".to_string(),
                "8cfcc1586eb7b5e1206b7d36c1d0c41fd2a58a67f29037b0f5d3a5250be7cd43".to_string()
            ),
            "(candidate digest, receipt digest)"
        );
    }

    /// A run result that carries a reasoning effort report, as a run that
    /// sent `requests` requests with a level has it; the session id is fixed.
    fn run_result_with_level_report(text: &str, requests: u64) -> meerkat_core::types::RunResult {
        serde_json::from_value(serde_json::json!({
            "text": text,
            "session_id": "018f7b9a-1c2d-7e3f-8a4b-5c6d7e8f9a0b",
            "usage": meerkat_core::Usage::default(),
            "turns": 1,
            "tool_calls": 0,
            "reasoning_effort": {
                "requested": "high",
                "sent": [{
                    "level": "high",
                    "provider": "openai",
                    "model": "test-openai-default",
                    "route": {"backend": "openai_api", "api": "responses"},
                    "fields": ["reasoning.effort"],
                    "facts": "catalog",
                    "decided_by": "request",
                    "requests": requests
                }]
            },
        }))
        .unwrap()
    }

    /// [`run_result_with_level_report`] with every optional member of the
    /// run result set. The destructuring names every member, so a member
    /// added to the run result does not compile here until this sample
    /// sets it.
    fn full_run_result_with_level_report() -> meerkat_core::types::RunResult {
        let mut usage = serde_json::to_value(meerkat_core::Usage::default()).unwrap();
        usage["input_tokens"] = serde_json::json!(11);
        usage["output_tokens"] = serde_json::json!(7);
        let mut request_usage = usage.clone();
        request_usage["accounting"] = serde_json::to_value(
            meerkat_core::provider_evidence::ProviderTokenAccounting::openai(
                "test-openai-default",
                11,
            ),
        )
        .unwrap();
        let mut value = serde_json::to_value(run_result_with_level_report("answer", 2)).unwrap();
        value["run_usage"] = usage;
        value["request_usage"] = serde_json::json!([request_usage]);
        value["terminal_cause_kind"] = serde_json::json!("turn_limit_reached");
        value["structured_output"] = serde_json::json!({"answer": 42});
        value["extraction_error"] =
            serde_json::json!({"last_output": "raw", "attempts": 2, "reason": "no JSON"});
        value["schema_warnings"] = serde_json::json!([{
            "provider": meerkat_core::Provider::OpenAI,
            "path": "/answer",
            "message": "lowered",
        }]);
        value["skill_diagnostics"] = serde_json::json!({
            "source_health": meerkat_core::skills::SourceHealthSnapshot::default(),
            "quarantined": [],
        });
        let result: meerkat_core::types::RunResult = serde_json::from_value(value).unwrap();
        let meerkat_core::types::RunResult {
            text: _,
            session_id: _,
            usage: _,
            run_usage,
            request_usage,
            turns: _,
            tool_calls: _,
            terminal_cause_kind,
            structured_output,
            extraction_error,
            schema_warnings,
            skill_diagnostics,
            reasoning_effort,
        } = &result;
        assert!(
            run_usage.is_some()
                && !request_usage.is_empty()
                && terminal_cause_kind.is_some()
                && structured_output.is_some()
                && extraction_error.is_some()
                && schema_warnings.is_some()
                && skill_diagnostics.is_some()
                && reasoning_effort.is_some(),
            "the sample sets every optional member: {result:?}"
        );
        result
    }

    /// The finalized terminal completion of one input whose run produced
    /// `result`, its candidate kept. `whole_value` digests the candidate and
    /// the receipt over the whole value, report included, as a pre-release
    /// build of this release did; otherwise they are the digests this
    /// release writes.
    fn finalized_completion_of(
        result: &meerkat_core::types::RunResult,
        whole_value: bool,
    ) -> InputTerminalCompletion {
        let input_id = InputId::new();
        let candidate = InteractionTerminalCandidate::RunResult {
            result: Box::new(result.clone()),
        };
        let outcome = crate::completion::CompletionOutcome::Completed(Box::new(result.clone()));
        let finalization = InputTerminalCompletionFinalizationVerdict::Succeeded;
        let (candidate_digest, receipt_digest) = if whole_value {
            (
                interaction_terminal_digest_of(serde_json::to_vec(&candidate)).unwrap(),
                interaction_terminal_digest_of(serde_json::to_vec(&(&outcome, &finalization)))
                    .unwrap(),
            )
        } else {
            (
                interaction_terminal_payload_digest(&candidate).unwrap(),
                interaction_terminal_payload_digest(&(&outcome, &finalization)).unwrap(),
            )
        };
        let input_ids = vec![input_id.clone()];
        InputTerminalCompletion {
            input_id: input_id.clone(),
            batch_ordinal: 0,
            batch_key: InputTerminalCompletionBatchKey::Run {
                run_id: RunId::new(),
            },
            owner_input_id: input_id,
            candidate_digest,
            completion_input_ids_digest: interaction_terminal_payload_digest(&input_ids).unwrap(),
            requires_session_checkpoint: true,
            candidate: Some(candidate),
            completion_input_ids: Some(input_ids),
            outcome: Some(outcome),
            phase: InputTerminalCompletionPhase::Finalized {
                receipt_digest,
                finalization,
            },
        }
    }

    /// A run result's reasoning effort report is not part of the digests of
    /// a terminal completion: the candidate's digest and the receipt's are
    /// the same with the report and without it. An earlier release, whose
    /// run result has no member for the report, therefore recomputes the
    /// digests the row stores. Everything else in the result still moves
    /// both digests.
    #[test]
    fn a_level_report_is_not_part_of_the_terminal_digests() {
        let with_report = run_result_with_level_report("answer", 1);
        let mut without_report = with_report.clone();
        without_report.reasoning_effort = None;
        let other_text = run_result_with_level_report("another answer", 1);
        let finalization = InputTerminalCompletionFinalizationVerdict::Succeeded;
        let candidate =
            |result: &meerkat_core::types::RunResult| InteractionTerminalCandidate::RunResult {
                result: Box::new(result.clone()),
            };
        let outcome = |result: &meerkat_core::types::RunResult| {
            crate::completion::CompletionOutcome::Completed(Box::new(result.clone()))
        };

        assert_eq!(
            interaction_terminal_payload_digest(&candidate(&with_report)).unwrap(),
            interaction_terminal_payload_digest(&candidate(&without_report)).unwrap(),
            "the candidate's digest"
        );
        assert_eq!(
            interaction_terminal_payload_digest(&(&outcome(&with_report), &finalization)).unwrap(),
            interaction_terminal_payload_digest(&(&outcome(&without_report), &finalization))
                .unwrap(),
            "the receipt's digest"
        );
        assert_ne!(
            interaction_terminal_payload_digest(&candidate(&with_report)).unwrap(),
            interaction_terminal_payload_digest(&candidate(&other_text)).unwrap(),
            "the candidate's digest covers the result's text"
        );
        assert_ne!(
            interaction_terminal_payload_digest(&(&outcome(&with_report), &finalization)).unwrap(),
            interaction_terminal_payload_digest(&(&outcome(&other_text), &finalization)).unwrap(),
            "the receipt's digest covers the result's text"
        );
        // The same for a result with every optional member set: the report
        // is the one member the digests leave out, and the digested form is
        // the whole value without it.
        let full = full_run_result_with_level_report();
        let mut full_without_report = full.clone();
        full_without_report.reasoning_effort = None;
        assert_eq!(
            interaction_terminal_payload_digest(&candidate(&full)).unwrap(),
            interaction_terminal_payload_digest(&candidate(&full_without_report)).unwrap(),
            "the candidate's digest, every optional member set"
        );
        assert_eq!(
            interaction_terminal_payload_digest(&(&outcome(&full), &finalization)).unwrap(),
            interaction_terminal_payload_digest(&(&outcome(&full_without_report), &finalization))
                .unwrap(),
            "the receipt's digest, every optional member set"
        );
        assert_ne!(
            interaction_terminal_payload_digest(&candidate(&full)).unwrap(),
            interaction_terminal_payload_digest(&candidate(&with_report)).unwrap(),
            "the optional members are digested"
        );
        let mut whole = serde_json::to_value(&full).unwrap();
        assert!(
            whole
                .as_object_mut()
                .unwrap()
                .remove("reasoning_effort")
                .is_some()
        );
        assert_eq!(
            serde_json::to_value(run_result_without_level_report(&full)).unwrap(),
            whole,
            "the digested form drops the report and nothing else"
        );

        // Only a value with a report has a second, whole-value form.
        assert!(candidate(&with_report).whole_value_bytes().is_some());
        assert!(candidate(&without_report).whole_value_bytes().is_none());
        assert!(
            (&outcome(&with_report), &finalization)
                .whole_value_bytes()
                .is_some()
        );
        assert!(
            (&outcome(&without_report), &finalization)
                .whole_value_bytes()
                .is_none()
        );
    }

    /// A store written by a pre-release build of this release holds rows
    /// whose digests cover the whole value, report included. The row check
    /// accepts them beside the rows this release writes.
    #[test]
    fn a_row_digested_over_the_whole_value_still_verifies() {
        let result = run_result_with_level_report("answer", 1);
        let written_now = finalized_completion_of(&result, false);
        let written_by_a_pre_release_build = finalized_completion_of(&result, true);
        assert_ne!(
            written_now.candidate_digest,
            written_by_a_pre_release_build.candidate_digest
        );
        assert_eq!(written_now.validate_row(), Ok(()));
        assert_eq!(written_by_a_pre_release_build.validate_row(), Ok(()));

        // A result without a report has one form only.
        let mut plain = result;
        plain.reasoning_effort = None;
        assert_eq!(
            finalized_completion_of(&plain, false).candidate_digest,
            finalized_completion_of(&plain, true).candidate_digest
        );
    }

    /// The rollback case for a row that still keeps its candidate and has
    /// no outcome yet: a terminal completion that is staged and not
    /// finalized. An earlier release's decoder drops the report from the
    /// stored candidate and digests the whole value it decoded. With the
    /// report removed that way the row passes the row check, and the digest
    /// over what was decoded is the digest the row stores.
    #[test]
    fn a_staged_level_turns_row_verifies_without_its_report() {
        for result in [
            run_result_with_level_report("answer", 1),
            full_run_result_with_level_report(),
        ] {
            let mut staged = finalized_completion_of(&result, false);
            staged.outcome = None;
            staged.phase = InputTerminalCompletionPhase::Pending;
            assert_eq!(staged.validate_row(), Ok(()));

            let mut stored = serde_json::to_value(&staged).unwrap();
            assert!(stored.get("outcome").is_none_or(serde_json::Value::is_null));
            let dropped = stored["candidate"]["result"]
                .as_object_mut()
                .unwrap()
                .remove("reasoning_effort");
            assert!(
                dropped.is_some(),
                "the stored candidate holds the report: {stored}"
            );
            let decoded: InputTerminalCompletion = serde_json::from_value(stored).unwrap();
            assert_eq!(decoded.validate_row(), Ok(()));
            assert_eq!(
                interaction_terminal_digest_of(serde_json::to_vec(
                    decoded.candidate.as_ref().unwrap()
                ))
                .unwrap(),
                staged.candidate_digest,
                "the digest over the decoded candidate is the stored one"
            );
        }
    }

    /// The limit of leaving the report out of the digests, pinned. The row
    /// check does NOT detect a report that was changed, removed or added in
    /// a stored row, nor a candidate and an outcome of one row that carry
    /// different reports. A changed byte of anything else in the result
    /// still is detected, in the outcome and in the candidate.
    #[test]
    fn the_terminal_digests_do_not_bind_the_level_report_and_bind_the_rest() {
        let stored = finalized_completion_of(&run_result_with_level_report("answer", 1), false);
        assert_eq!(stored.validate_row(), Ok(()));

        let other_report = run_result_with_level_report("answer", 7);
        let mut changed_report = stored.clone();
        changed_report.candidate = Some(InteractionTerminalCandidate::RunResult {
            result: Box::new(other_report.clone()),
        });
        changed_report.outcome = Some(crate::completion::CompletionOutcome::Completed(Box::new(
            other_report,
        )));
        assert_eq!(
            changed_report.validate_row(),
            Ok(()),
            "the digests do not bind the report"
        );

        // A removed report, in both places and in one of them.
        let mut no_report = run_result_with_level_report("answer", 1);
        no_report.reasoning_effort = None;
        let mut removed_report = stored.clone();
        removed_report.candidate = Some(InteractionTerminalCandidate::RunResult {
            result: Box::new(no_report.clone()),
        });
        assert_eq!(
            removed_report.validate_row(),
            Ok(()),
            "a candidate without the report beside an outcome with it"
        );
        removed_report.outcome = Some(crate::completion::CompletionOutcome::Completed(Box::new(
            no_report.clone(),
        )));
        assert_eq!(removed_report.validate_row(), Ok(()), "a removed report");

        // An added report: the row was written for a result without one.
        let mut added_report = finalized_completion_of(&no_report, false);
        assert_eq!(added_report.validate_row(), Ok(()));
        added_report.outcome = Some(crate::completion::CompletionOutcome::Completed(Box::new(
            run_result_with_level_report("answer", 1),
        )));
        assert_eq!(added_report.validate_row(), Ok(()), "an added report");

        // A candidate and an outcome that carry different reports.
        let mut two_reports = stored.clone();
        two_reports.outcome = Some(crate::completion::CompletionOutcome::Completed(Box::new(
            run_result_with_level_report("answer", 7),
        )));
        assert_eq!(
            two_reports.validate_row(),
            Ok(()),
            "a candidate and an outcome with different reports"
        );

        let other_text = run_result_with_level_report("another answer", 1);
        let mut changed_outcome = stored.clone();
        changed_outcome.outcome = Some(crate::completion::CompletionOutcome::Completed(Box::new(
            other_text.clone(),
        )));
        assert_eq!(
            changed_outcome.validate_row(),
            Err("terminal completion receipt digest mismatch".to_string())
        );
        let mut changed_candidate = stored;
        changed_candidate.candidate = Some(InteractionTerminalCandidate::RunResult {
            result: Box::new(other_text),
        });
        assert_eq!(
            changed_candidate.validate_row(),
            Err("terminal completion candidate digest mismatch".to_string())
        );
    }

    fn terminal_outbox_batch_fixture() -> Vec<InteractionTerminalOutbox> {
        let mut completion_input_ids = vec![InputId::new(), InputId::new(), InputId::new()];
        completion_input_ids.sort_by_key(|input_id| input_id.0);
        let directed_input_ids = vec![
            completion_input_ids[0].clone(),
            completion_input_ids[2].clone(),
        ];
        let candidate = InteractionTerminalCandidate::CompletedWithoutResult;
        let candidate_digest = interaction_terminal_payload_digest(&candidate).unwrap();
        let completion_input_ids_digest =
            interaction_terminal_payload_digest(&completion_input_ids).unwrap();
        let candidate_owner_input_id = directed_input_ids[0].clone();
        let batch_key = InteractionTerminalBatchKey::Run {
            run_id: RunId::new(),
        };
        directed_input_ids
            .into_iter()
            .enumerate()
            .map(|(ordinal, input_id)| InteractionTerminalOutbox {
                interaction_id: InteractionId(input_id.0),
                input_id,
                batch_ordinal: ordinal as u16,
                batch_key: batch_key.clone(),
                owner_session_id: SessionId::new(),
                owner_agent_runtime_id: Some("fixture-runtime".to_string()),
                owner_fence_token: Some(7),
                owner_runtime_generation: Some(3),
                owner_runtime_epoch_id: Some("fixture-epoch".to_string()),
                candidate_owner_input_id: candidate_owner_input_id.clone(),
                released_0831_candidate: None,
                candidate_digest: candidate_digest.clone(),
                released_0831_completion_input_ids: None,
                completion_input_ids_digest: completion_input_ids_digest.clone(),
                phase: InteractionTerminalOutboxPhase::Candidate,
            })
            .collect()
    }

    fn pending_terminal_completion_batch_fixture() -> Vec<StoredInputState> {
        let mut input_ids = vec![InputId::new(), InputId::new()];
        input_ids.sort_by_key(|input_id| input_id.0);
        let owner_input_id = input_ids[0].clone();
        let candidate = InteractionTerminalCandidate::MachineTerminalFailure {
            error: meerkat_core::TurnErrorMetadata::runtime_apply_failure(
                "executor failed after applying the input boundary",
            ),
        };
        let candidate_digest = interaction_terminal_payload_digest(&candidate).unwrap();
        let completion_input_ids_digest = interaction_terminal_payload_digest(&input_ids).unwrap();
        let batch_key = InputTerminalCompletionBatchKey::Run {
            run_id: RunId::new(),
        };
        input_ids
            .iter()
            .enumerate()
            .map(|(ordinal, input_id)| {
                let owns_payload = input_id == &owner_input_id;
                let mut stored = StoredInputState::new_accepted(input_id.clone());
                stored.seed.phase = InputLifecycleState::Consumed;
                stored.seed.terminal_outcome = Some(InputTerminalOutcome::Consumed);
                stored.state.terminal_completion = Some(InputTerminalCompletion {
                    input_id: input_id.clone(),
                    batch_ordinal: ordinal as u16,
                    batch_key: batch_key.clone(),
                    owner_input_id: owner_input_id.clone(),
                    candidate_digest: candidate_digest.clone(),
                    completion_input_ids_digest: completion_input_ids_digest.clone(),
                    requires_session_checkpoint: true,
                    candidate: owns_payload.then(|| candidate.clone()),
                    completion_input_ids: owns_payload.then(|| input_ids.clone()),
                    outcome: None,
                    phase: InputTerminalCompletionPhase::Pending,
                });
                stored
            })
            .collect()
    }

    /// One finalized directed batch of two recipients (its canonical owner and
    /// a peer) whose run returned a result carrying `marker`: each row holds
    /// its terminal completion and its directed outbox, finalized and not yet
    /// published, the owner's outbox keeping its terminal event for the
    /// publication's retry.
    fn finalized_directed_batch_fixture(marker: &str) -> Vec<StoredInputState> {
        let mut input_ids = vec![InputId::new(), InputId::new()];
        input_ids.sort_by_key(|input_id| input_id.0);
        let owner_input_id = input_ids[0].clone();
        let session_id = SessionId::new();
        let run_id = RunId::new();
        let result: meerkat_core::types::RunResult = serde_json::from_value(serde_json::json!({
            "text": marker,
            "session_id": session_id,
            "usage": meerkat_core::Usage::default(),
            "turns": 1,
            "tool_calls": 0,
        }))
        .unwrap();
        let candidate = InteractionTerminalCandidate::RunResult {
            result: Box::new(result.clone()),
        };
        let outcome = crate::completion::CompletionOutcome::Completed(Box::new(result));
        let finalization = InputTerminalCompletionFinalizationVerdict::Succeeded;
        let candidate_digest = interaction_terminal_payload_digest(&candidate).unwrap();
        let receipt_digest =
            interaction_terminal_payload_digest(&(&outcome, &finalization)).unwrap();
        let completion_input_ids_digest = interaction_terminal_payload_digest(&input_ids).unwrap();
        input_ids
            .iter()
            .enumerate()
            .map(|(ordinal, input_id)| {
                let owns = input_id == &owner_input_id;
                let event = AgentEvent::InteractionComplete {
                    interaction_id: InteractionId(input_id.0),
                    result: marker.to_string(),
                    structured_output: None,
                };
                let event_digest = interaction_terminal_payload_digest(&event).unwrap();
                let mut stored = StoredInputState::new_accepted(input_id.clone());
                stored.seed.phase = InputLifecycleState::Consumed;
                stored.seed.terminal_outcome = Some(InputTerminalOutcome::Consumed);
                stored.state.terminal_completion = Some(InputTerminalCompletion {
                    input_id: input_id.clone(),
                    batch_ordinal: ordinal as u16,
                    batch_key: InputTerminalCompletionBatchKey::Run {
                        run_id: run_id.clone(),
                    },
                    owner_input_id: owner_input_id.clone(),
                    candidate_digest: candidate_digest.clone(),
                    completion_input_ids_digest: completion_input_ids_digest.clone(),
                    requires_session_checkpoint: true,
                    candidate: owns.then(|| candidate.clone()),
                    completion_input_ids: owns.then(|| input_ids.clone()),
                    outcome: owns.then(|| outcome.clone()),
                    phase: InputTerminalCompletionPhase::Finalized {
                        receipt_digest: receipt_digest.clone(),
                        finalization,
                    },
                });
                stored.state.interaction_terminal_outbox = Some(InteractionTerminalOutbox {
                    interaction_id: InteractionId(input_id.0),
                    input_id: input_id.clone(),
                    batch_ordinal: ordinal as u16,
                    batch_key: InteractionTerminalBatchKey::Run {
                        run_id: run_id.clone(),
                    },
                    owner_session_id: session_id.clone(),
                    owner_agent_runtime_id: Some("fixture-runtime".to_string()),
                    owner_fence_token: Some(7),
                    owner_runtime_generation: Some(3),
                    owner_runtime_epoch_id: Some("fixture-epoch".to_string()),
                    candidate_owner_input_id: owner_input_id.clone(),
                    released_0831_candidate: None,
                    candidate_digest: candidate_digest.clone(),
                    released_0831_completion_input_ids: None,
                    completion_input_ids_digest: completion_input_ids_digest.clone(),
                    phase: InteractionTerminalOutboxPhase::Finalized {
                        finalization_failed: false,
                        finalized_event: owns.then_some(event),
                        finalized_payload_digest: event_digest,
                    },
                });
                stored
            })
            .collect()
    }

    /// Every digest a row derives from its batch's payload.
    fn row_payload_digests(row: &StoredInputState) -> Vec<String> {
        let mut digests = Vec::new();
        if let Some(completion) = row.state.terminal_completion.as_ref() {
            digests.push(completion.candidate_digest.clone());
            if let InputTerminalCompletionPhase::Finalized { receipt_digest, .. } =
                &completion.phase
            {
                digests.push(receipt_digest.clone());
            }
        }
        if let Some(outbox) = row.state.interaction_terminal_outbox.as_ref() {
            digests.push(outbox.candidate_digest.clone());
            match &outbox.phase {
                InteractionTerminalOutboxPhase::Finalized {
                    finalized_payload_digest,
                    ..
                } => digests.push(finalized_payload_digest.clone()),
                InteractionTerminalOutboxPhase::Published { publication, .. } => {
                    digests.push(publication.payload_digest.clone());
                }
                InteractionTerminalOutboxPhase::Candidate => {}
            }
        }
        digests
    }

    /// A copy released to a reader its destination does not permit carries
    /// no payload and nothing derived from one, on the batch's canonical owner
    /// and on a peer, which holds the shared digests but no payload: not the
    /// result, not the owner's finalized terminal event, and none of the
    /// payload digests. Every identity, the phases and the recipient digest
    /// stay, and the stored row is untouched.
    #[test]
    fn a_withheld_copy_carries_no_payload_and_no_payload_digest() {
        let marker = "withheld-copy-result-marker";
        for row in finalized_directed_batch_fixture(marker) {
            let stored_bytes = serde_json::to_vec(&row).unwrap();
            let round_trip: StoredInputState = serde_json::from_slice(&stored_bytes)
                .expect("the stored fixture row is a valid stored row");
            assert_eq!(serde_json::to_vec(&round_trip).unwrap(), stored_bytes);
            let mut copy = row.clone();
            copy.withhold_result_payload();
            assert_eq!(
                serde_json::to_vec(&row).unwrap(),
                stored_bytes,
                "the stored row is untouched"
            );
            let released = serde_json::to_string(&copy).unwrap();
            assert!(!released.contains(marker), "{released}");
            for digest in row_payload_digests(&row) {
                assert!(
                    !released.contains(&digest),
                    "the payload digest {digest} came out: {released}"
                );
            }
            let stored_completion = row.state.terminal_completion.as_ref().unwrap();
            let completion = copy.state.terminal_completion.as_ref().unwrap();
            assert_eq!(completion.input_id, stored_completion.input_id);
            assert_eq!(completion.owner_input_id, stored_completion.owner_input_id);
            assert_eq!(completion.batch_key, stored_completion.batch_key);
            assert_eq!(completion.batch_ordinal, stored_completion.batch_ordinal);
            assert_eq!(
                completion.completion_input_ids_digest,
                stored_completion.completion_input_ids_digest
            );
            assert_eq!(
                completion.completion_input_ids,
                stored_completion.completion_input_ids
            );
            assert!(matches!(
                completion.phase,
                InputTerminalCompletionPhase::Finalized { .. }
            ));
            let outbox = copy.state.interaction_terminal_outbox.as_ref().unwrap();
            assert!(
                matches!(
                    outbox.phase,
                    InteractionTerminalOutboxPhase::Finalized {
                        finalized_event: None,
                        ..
                    }
                ),
                "the finalized terminal event is withheld"
            );
            assert_eq!(outbox.input_id, completion.input_id);
            assert_eq!(outbox.interaction_id, InteractionId(completion.input_id.0));
        }
    }

    /// The withheld digest never passes for a real one. A released copy
    /// written out and read back is refused (it carries the sentinel and no
    /// mark), and on an otherwise valid stored row each digest set to the
    /// sentinel is refused by the row's own validation.
    #[test]
    fn a_withheld_digest_never_passes_as_a_real_digest() {
        let rows = finalized_directed_batch_fixture("sentinel-result-marker");
        for row in &rows {
            let mut copy = row.clone();
            copy.withhold_result_payload();
            assert!(
                copy.state.result_payload_withheld,
                "the copy is marked in process"
            );
            let written = serde_json::to_vec(&copy).unwrap();
            assert!(
                !String::from_utf8_lossy(&written).contains("result_payload_withheld"),
                "the mark is never written"
            );
            assert!(
                serde_json::from_slice::<StoredInputState>(&written).is_err(),
                "a released copy read back is refused"
            );
        }

        let peer = &rows[1];
        let mut completion = peer.state.terminal_completion.clone().unwrap();
        completion
            .validate_row()
            .expect("the stored peer completion is valid");
        completion.candidate_digest = WITHHELD_PAYLOAD_DIGEST.to_string();
        assert!(
            completion
                .validate_row()
                .is_err_and(|error| error.contains("withheld")),
            "a withheld candidate digest is refused"
        );
        let mut completion = peer.state.terminal_completion.clone().unwrap();
        if let InputTerminalCompletionPhase::Finalized { receipt_digest, .. } =
            &mut completion.phase
        {
            *receipt_digest = WITHHELD_PAYLOAD_DIGEST.to_string();
        }
        assert!(
            completion
                .validate_row()
                .is_err_and(|error| error.contains("withheld")),
            "a withheld receipt digest is refused"
        );
        let mut outbox = peer.state.interaction_terminal_outbox.clone().unwrap();
        outbox.validate().expect("the stored peer outbox is valid");
        outbox.candidate_digest = WITHHELD_PAYLOAD_DIGEST.to_string();
        assert!(
            outbox
                .validate()
                .is_err_and(|error| error.contains("withheld")),
            "a withheld outbox candidate digest is refused"
        );
        let mut outbox = peer.state.interaction_terminal_outbox.clone().unwrap();
        if let InteractionTerminalOutboxPhase::Finalized {
            finalized_payload_digest,
            ..
        } = &mut outbox.phase
        {
            *finalized_payload_digest = WITHHELD_PAYLOAD_DIGEST.to_string();
        }
        assert!(
            outbox
                .validate()
                .is_err_and(|error| error.contains("withheld")),
            "a withheld event digest is refused"
        );
    }

    /// The published binding is decided on a released copy from the outbox's
    /// identity and phase alone: it answers for a published row and is
    /// absent for a finalized one, whose event and digests are withheld. A
    /// row that is not a released copy keeps its full validation and refuses
    /// a withheld digest.
    #[test]
    fn the_published_binding_answers_on_a_withheld_copy_from_identity_and_phase() {
        let mut owner = finalized_directed_batch_fixture("binding-result-marker").remove(0);
        let finalized_copy = {
            let mut copy = owner.clone();
            copy.withhold_result_payload();
            copy
        };
        assert!(matches!(
            finalized_copy.published_directed_terminal_binding(),
            Ok(None)
        ));

        let outbox = owner.state.interaction_terminal_outbox.as_mut().unwrap();
        let InteractionTerminalOutboxPhase::Finalized {
            finalization_failed,
            finalized_payload_digest,
            ..
        } = outbox.phase.clone()
        else {
            panic!("finalized fixture")
        };
        outbox.phase = InteractionTerminalOutboxPhase::Published {
            finalization_failed,
            publication: InteractionTerminalPublication {
                terminal_seq: 1,
                payload_digest: finalized_payload_digest,
            },
        };
        let input_id = owner.state.input_id.clone();
        let stored_binding = owner
            .published_directed_terminal_binding()
            .expect("the stored published row validates")
            .expect("published");
        assert!(stored_binding.binds(&input_id, InteractionId(input_id.0)));

        let mut released = owner.clone();
        released.withhold_result_payload();
        let binding = released
            .published_directed_terminal_binding()
            .expect("the released copy answers")
            .expect("published");
        assert!(binding.binds(&input_id, InteractionId(input_id.0)));

        let mut unmarked = released.clone();
        unmarked.state.result_payload_withheld = false;
        assert!(
            unmarked.published_directed_terminal_binding().is_err(),
            "an unmarked row with a withheld digest is refused"
        );
    }

    fn restart_terminal_completion_rows(rows: Vec<StoredInputState>) -> Vec<StoredInputState> {
        rows.into_iter()
            .map(|row| {
                let bytes = serde_json::to_vec(&row).unwrap();
                serde_json::from_slice(&bytes).unwrap()
            })
            .collect()
    }

    #[test]
    fn restart_after_terminal_transaction_observes_pending_exact_receipt() {
        let rows = restart_terminal_completion_rows(pending_terminal_completion_batch_fixture());
        let input_id = rows[1].state.input_id.clone();
        let carriers = rows
            .iter()
            .map(|row| row.state.terminal_completion.clone().unwrap())
            .collect::<Vec<_>>();

        validate_input_terminal_completion_batch(&carriers).unwrap();
        assert!(
            input_terminal_completion_outcome(&rows, &input_id)
                .unwrap()
                .is_none(),
            "a kill after the terminal transaction must recover the candidate, not invent a final outcome"
        );
    }

    #[test]
    fn terminal_recovery_candidate_accepts_exact_special_failure_pairs() {
        use meerkat_core::{TurnErrorMetadata, TurnTerminalCauseKind, TurnTerminalOutcome};

        for (outcome, cause) in [
            (
                TurnTerminalOutcome::BudgetExhausted,
                TurnTerminalCauseKind::BudgetExhausted,
            ),
            (
                TurnTerminalOutcome::TimeBudgetExceeded,
                TurnTerminalCauseKind::TimeBudgetExceeded,
            ),
            (
                TurnTerminalOutcome::StructuredOutputValidationFailed,
                TurnTerminalCauseKind::StructuredOutputValidationFailed,
            ),
        ] {
            let recovery = InteractionTerminalCandidate::MachineTerminalFailure {
                error: TurnErrorMetadata::terminal(cause, outcome, "exact special pair"),
            }
            .runtime_completion_terminal_recovery()
            .unwrap_or_else(|error| {
                panic!("candidate rejected exact pair {outcome:?}/{cause:?}: {error}")
            });
            assert_eq!(
                recovery,
                RuntimeCompletionTerminalRecovery::MachineFailure { outcome, cause }
            );
        }
    }

    /// The outcome-unknown candidate belongs to a runless batch only: it
    /// pairs with a runtime-termination key and never with a run's key, it
    /// carries no result payload, and it observes its own terminal.
    #[test]
    fn outcome_unknown_candidate_pairs_with_a_runless_batch_only() {
        use crate::meerkat_machine::driver::{
            InteractionTerminalBatchScope, build_input_terminal_completion_rows,
        };
        let run_id = RunId::new();
        let candidate = InteractionTerminalCandidate::RecoveredBoundaryOutcomeUnknown {
            run_id: run_id.clone(),
        };
        assert!(candidate.is_runless());
        assert!(!candidate.carries_result_payload());
        assert!(candidate.core_apply_terminal().is_none());
        assert_eq!(
            candidate.terminal_observation(),
            crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::OutcomeUnknown
        );
        assert_eq!(
            candidate.runtime_completion_terminal_recovery().unwrap(),
            RuntimeCompletionTerminalRecovery::NonMachine
        );
        let input_id = InputId::new();
        let runless = build_input_terminal_completion_rows(
            InteractionTerminalBatchScope::RuntimeTermination,
            std::slice::from_ref(&input_id),
            candidate.clone(),
            false,
        )
        .unwrap();
        assert!(runless[0].validate_row().is_ok());
        assert!(
            build_input_terminal_completion_rows(
                InteractionTerminalBatchScope::Run(&run_id),
                std::slice::from_ref(&input_id),
                candidate,
                false,
            )
            .is_err(),
            "a run's batch never carries the outcome-unknown candidate"
        );
    }

    #[test]
    fn restart_after_receipt_cas_recovers_exact_public_outcome() {
        let mut rows = pending_terminal_completion_batch_fixture();
        let input_id = rows[1].state.input_id.clone();
        let outcome = crate::completion::CompletionOutcome::CompletedWithFinalizationFailure {
            error: meerkat_core::TurnErrorMetadata::runtime_apply_failure(
                "checkpoint rejected the committed snapshot",
            ),
        };
        let finalization = InputTerminalCompletionFinalizationVerdict::Failed;
        let receipt_digest =
            interaction_terminal_payload_digest(&(&outcome, finalization)).unwrap();
        for row in &mut rows {
            let completion = row.state.terminal_completion.as_mut().unwrap();
            completion.candidate = None;
            completion.outcome =
                (completion.input_id == completion.owner_input_id).then(|| outcome.clone());
            completion.phase = InputTerminalCompletionPhase::Finalized {
                receipt_digest: receipt_digest.clone(),
                finalization,
            };
        }

        let mut forged_verdict = serde_json::to_value(&rows[0]).unwrap();
        forged_verdict["terminal_completion"]["phase"]["finalization"] =
            serde_json::json!("succeeded");
        let error = serde_json::from_value::<StoredInputState>(forged_verdict)
            .expect_err("the receipt digest must bind the typed finalization verdict");
        assert!(error.to_string().contains("receipt digest mismatch"));

        let rows = restart_terminal_completion_rows(rows);
        let recovered = input_terminal_completion_outcome(&rows, &input_id)
            .unwrap()
            .expect("a kill after receipt CAS must recover the exact outcome");
        assert_eq!(
            serde_json::to_value(recovered).unwrap(),
            serde_json::to_value(outcome).unwrap()
        );
    }

    #[test]
    fn terminal_outbox_batch_references_one_mixed_completion_recipient_owner() {
        let outboxes = terminal_outbox_batch_fixture();
        validate_unpublished_interaction_terminal_outbox_batch(&outboxes).unwrap();

        assert_eq!(outboxes.len(), 2);
        assert_eq!(
            outboxes[0].completion_input_ids_digest,
            outboxes[1].completion_input_ids_digest
        );
    }

    #[test]
    fn terminal_outbox_batch_rejects_noncontiguous_or_reordered_ordinals() {
        let mut outboxes = terminal_outbox_batch_fixture();
        outboxes[1].batch_ordinal = 2;
        assert!(
            validate_unpublished_interaction_terminal_outbox_batch(&outboxes)
                .unwrap_err()
                .contains("ordinals are not contiguous")
        );
    }

    /// Exact released-0.8.31 `runtime_input_states.state_json` outbox shape:
    /// both `candidate` and `completion_input_ids` are duplicated onto the
    /// directed outbox alongside the digests. This binary must read that row,
    /// validate it, and re-serialize it byte-identically - the input-state CAS
    /// compares serialized bytes, so a lossy round-trip would make every
    /// legacy row permanently un-CAS-able.
    fn released_0831_outbox_json() -> (String, InteractionTerminalOutbox) {
        let input_id = InputId::new();
        let run_id = RunId::new();
        let session_id = SessionId::new();
        let candidate = InteractionTerminalCandidate::CompletedWithoutResult;
        let recipients = vec![input_id.clone()];
        let candidate_json = serde_json::to_string(&candidate).unwrap();
        let recipients_json = serde_json::to_string(&recipients).unwrap();
        let candidate_digest = interaction_terminal_payload_digest(&candidate).unwrap();
        let recipients_digest = interaction_terminal_payload_digest(&recipients).unwrap();
        let json = format!(
            concat!(
                r#"{{"interaction_id":"{id}","input_id":"{id}","batch_ordinal":0,"#,
                r#""batch_key":{{"scope":"run","run_id":"{run_id}"}},"#,
                r#""owner_session_id":"{session_id}","owner_agent_runtime_id":"released-runtime","#,
                r#""owner_fence_token":7,"owner_runtime_generation":3,"#,
                r#""owner_runtime_epoch_id":"released-epoch","candidate_owner_input_id":"{id}","#,
                r#""candidate":{candidate},"candidate_digest":"{candidate_digest}","#,
                r#""completion_input_ids":{recipients},"#,
                r#""completion_input_ids_digest":"{recipients_digest}","#,
                r#""phase":{{"phase":"candidate"}}}}"#
            ),
            id = input_id,
            run_id = run_id,
            session_id = session_id,
            candidate = candidate_json,
            candidate_digest = candidate_digest,
            recipients = recipients_json,
            recipients_digest = recipients_digest,
        );
        let decoded: InteractionTerminalOutbox = serde_json::from_str(&json).unwrap();
        (json, decoded)
    }

    #[test]
    fn released_0831_outbox_row_round_trips_byte_identically_until_repaired() {
        let (json, decoded) = released_0831_outbox_json();
        decoded.validate().unwrap();
        assert!(decoded.has_released_0831_carriers());
        assert_eq!(
            serde_json::to_string(&decoded).unwrap(),
            json,
            "a legacy row must re-serialize byte-identically or the exact input-state CAS can never address it"
        );
    }

    #[test]
    fn repaired_released_0831_outbox_row_drops_both_duplicate_fields() {
        let (_, mut outbox) = released_0831_outbox_json();
        outbox.released_0831_candidate = None;
        outbox.released_0831_completion_input_ids = None;
        outbox.validate().unwrap();
        assert!(!outbox.has_released_0831_carriers());

        let repaired = serde_json::to_value(&outbox).unwrap();
        assert!(
            repaired.get("candidate").is_none() && repaired.get("completion_input_ids").is_none(),
            "after repair no outbox row may serialize a second candidate or recipient vector"
        );
    }

    #[test]
    fn released_0831_outbox_row_rejects_a_forged_duplicate_candidate() {
        let (json, _) = released_0831_outbox_json();
        let mut forged: serde_json::Value = serde_json::from_str(&json).unwrap();
        forged["candidate"] = serde_json::json!({"candidate_type":"cancelled"});
        let outbox: InteractionTerminalOutbox = serde_json::from_value(forged).unwrap();
        assert!(
            outbox
                .validate()
                .unwrap_err()
                .contains("released 0.8.31 interaction terminal candidate digest mismatch")
        );
    }

    #[test]
    fn released_0831_outbox_row_rejects_a_forged_duplicate_recipient_set() {
        let (json, _) = released_0831_outbox_json();
        let mut forged: serde_json::Value = serde_json::from_str(&json).unwrap();
        forged["completion_input_ids"] = serde_json::json!([InputId::new().to_string()]);
        let outbox: InteractionTerminalOutbox = serde_json::from_value(forged).unwrap();
        assert!(
            outbox
                .validate()
                .unwrap_err()
                .contains("released 0.8.31 interaction terminal recipient digest mismatch")
        );
    }

    /// The completion owner is the single candidate authority, so it keeps its
    /// candidate across finalization. The released-0.8.31 shape (finalized,
    /// candidate compacted away) must still decode so its outbox copy can be
    /// repaired back into this row.
    #[test]
    fn finalized_terminal_completion_owner_keeps_its_single_candidate() {
        let mut rows = pending_terminal_completion_batch_fixture();
        let outcome = crate::completion::CompletionOutcome::CompletedWithoutResult;
        let finalization = InputTerminalCompletionFinalizationVerdict::Succeeded;
        let receipt_digest =
            interaction_terminal_payload_digest(&(&outcome, finalization)).unwrap();
        for row in &mut rows {
            let completion = row.state.terminal_completion.as_mut().unwrap();
            let owns_payload = completion.input_id == completion.owner_input_id;
            completion.outcome = owns_payload.then(|| outcome.clone());
            completion.phase = InputTerminalCompletionPhase::Finalized {
                receipt_digest: receipt_digest.clone(),
                finalization,
            };
        }
        let carriers = rows
            .iter()
            .map(|row| row.state.terminal_completion.clone().unwrap())
            .collect::<Vec<_>>();
        validate_input_terminal_completion_batch(&carriers).unwrap();
        assert!(
            carriers[0].candidate.is_some(),
            "finalization must not compact the only durable candidate"
        );
        assert!(carriers[1].candidate.is_none(), "peers never carry payload");

        // The released 0.8.31 crash-window shape decodes too.
        let mut released = carriers;
        released[0].candidate = None;
        validate_input_terminal_completion_batch(&released).unwrap();
    }

    #[test]
    fn finalized_terminal_completion_owner_rejects_a_forged_candidate() {
        let mut rows = pending_terminal_completion_batch_fixture();
        let completion = rows[0].state.terminal_completion.as_mut().unwrap();
        completion.candidate = Some(InteractionTerminalCandidate::Cancelled);
        assert!(
            completion
                .validate_row()
                .unwrap_err()
                .contains("terminal completion candidate digest mismatch")
        );
    }

    #[test]
    fn terminal_outbox_resource_bounds_reject_257_rows() {
        let fixture = terminal_outbox_batch_fixture();
        let oversized_rows = vec![fixture[0].clone(); 257];
        assert!(
            validate_interaction_terminal_outbox_batch_shape(&oversized_rows)
                .unwrap_err()
                .contains("invalid directed-row count")
        );
    }

    #[test]
    fn published_terminal_outbox_compaction_retains_only_immutable_proofs() {
        let mut outbox = terminal_outbox_batch_fixture().remove(0);
        let recipient_digest = outbox.completion_input_ids_digest.clone();
        let candidate_digest = outbox.candidate_digest.clone();
        outbox.phase = InteractionTerminalOutboxPhase::Published {
            finalization_failed: false,
            publication: InteractionTerminalPublication {
                terminal_seq: 9,
                payload_digest: "published-event-digest".to_string(),
            },
        };

        outbox.validate().unwrap();
        assert_eq!(outbox.candidate_digest, candidate_digest);
        assert_eq!(outbox.completion_input_ids_digest, recipient_digest);
    }

    #[test]
    fn published_terminal_batch_rejects_split_immutable_recipient_proof() {
        let mut outboxes = terminal_outbox_batch_fixture();
        for outbox in &mut outboxes {
            outbox.phase = InteractionTerminalOutboxPhase::Published {
                finalization_failed: false,
                publication: InteractionTerminalPublication {
                    terminal_seq: u64::from(outbox.batch_ordinal) + 1,
                    payload_digest: format!("event-{}", outbox.batch_ordinal),
                },
            };
        }
        outboxes[1].completion_input_ids_digest = "split-proof".to_string();

        assert!(
            validate_interaction_terminal_outbox_batch_shape(&outboxes)
                .unwrap_err()
                .contains("split immutable identity")
        );
    }

    #[test]
    fn new_accepted_starts_with_no_shell_history() {
        let id = InputId::new();
        let state = InputState::new_accepted(id.clone());
        assert_eq!(state.input_id, id);
        assert!(state.history.is_empty());
    }

    #[test]
    fn seed_new_accepted_defaults_match_queue_lifecycle() {
        let seed = InputStateSeed::new_accepted();
        assert_eq!(seed.phase, InputLifecycleState::Accepted);
        assert!(seed.last_run_id.is_none());
        assert!(seed.last_boundary_sequence.is_none());
        assert!(seed.admission_sequence.is_none());
        assert!(seed.terminal_outcome.is_none());
        assert_eq!(seed.attempt_count, 0);
    }

    #[test]
    fn lifecycle_state_serde() {
        for state in [
            InputLifecycleState::Accepted,
            InputLifecycleState::Queued,
            InputLifecycleState::Staged,
            InputLifecycleState::Applied,
            InputLifecycleState::AppliedPendingConsumption,
            InputLifecycleState::Consumed,
            InputLifecycleState::Superseded,
            InputLifecycleState::Coalesced,
            InputLifecycleState::Abandoned,
        ] {
            let json = serde_json::to_value(state).unwrap();
            let parsed: InputLifecycleState = serde_json::from_value(json).unwrap();
            assert_eq!(state, parsed);
        }
    }

    #[test]
    fn stored_input_state_serde_roundtrip_preserves_fields() {
        let mut state = InputState::new_accepted(InputId::new());
        let policy = PolicyDecision {
            apply_mode: ApplyMode::StageRunStart,
            wake_mode: WakeMode::WakeIfIdle,
            queue_mode: QueueMode::Fifo,
            consume_point: ConsumePoint::OnRunComplete,
            drain_policy: DrainPolicy::QueueNextTurn,
            routing_disposition: RoutingDisposition::Queue,
            record_transcript: true,
            emit_operator_content: true,
            policy_version: PolicyVersion(1),
        };
        state.policy = Some(PolicySnapshot {
            version: PolicyVersion(1),
            decision: policy.clone(),
        });
        state.runtime_semantics = Some(
            crate::policy_table::generated_admission_projection_for_kind(
                crate::identifiers::KindId::new(crate::identifiers::InputKind::Prompt),
                true,
            )
            .expect("generated admission projection")
            .runtime_semantics,
        );
        state.history.push(InputStateHistoryEntry {
            timestamp: state.updated_at,
            from: InputLifecycleState::Accepted,
            to: InputLifecycleState::Queued,
            reason: Some("QueueAccepted".into()),
        });
        let bundle = StoredInputState {
            state,
            seed: InputStateSeed {
                phase: InputLifecycleState::Queued,
                last_run_id: None,
                last_boundary_sequence: None,
                admission_sequence: Some(42),
                terminal_outcome: None,
                attempt_count: 0,
                recovery_lane: Some(HandlingMode::Queue),
            },
        };

        let json = serde_json::to_value(&bundle).unwrap();
        let parsed: StoredInputState = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.state.input_id, bundle.state.input_id);
        assert_eq!(parsed.seed.phase, bundle.seed.phase);
        assert_eq!(
            parsed.seed.admission_sequence,
            bundle.seed.admission_sequence
        );
        assert_eq!(parsed.seed.recovery_lane, bundle.seed.recovery_lane);
        assert_eq!(
            parsed.state.runtime_semantics,
            bundle.state.runtime_semantics
        );
        assert_eq!(parsed.state.history.len(), 1);
    }

    #[test]
    fn v4_directed_attribution_migrates_from_payload_but_ordinary_flow_stays_untracked() {
        let stable = uuid::Uuid::from_u128(0x00000000000040008000000000000123);
        let directed = crate::mob_adapter::create_tracked_flow_step_input(
            "step-1",
            meerkat_core::types::ContentInput::Text("directed".to_string()),
            "flow-1",
            None,
            &stable.to_string(),
        )
        .expect("directed fixture");
        let mut directed_row = StoredInputState::new_accepted(directed.id().clone());
        directed_row.state.persisted_input = Some(directed);
        let mut directed_json = serde_json::to_value(directed_row).expect("serialize fixture");
        directed_json["stored_input_state_version"] = serde_json::json!(4);
        directed_json
            .as_object_mut()
            .expect("fixture is an object")
            .remove("directed_run_started_attribution");
        let migrated: StoredInputState =
            serde_json::from_value(directed_json).expect("v4 directed row migrates from payload");
        assert!(migrated.state.directed_run_started_attribution.is_some());

        let ordinary = crate::mob_adapter::create_flow_step_input(
            "step-2",
            meerkat_core::types::ContentInput::Text("ordinary".to_string()),
            "flow-1",
            2,
            None,
        );
        let mut ordinary_row = StoredInputState::new_accepted(ordinary.id().clone());
        ordinary_row.state.persisted_input = Some(ordinary);
        let mut ordinary_json = serde_json::to_value(ordinary_row).expect("serialize fixture");
        ordinary_json["stored_input_state_version"] = serde_json::json!(4);
        let restored: StoredInputState =
            serde_json::from_value(ordinary_json).expect("ordinary v4 flow row remains valid");
        assert!(restored.state.directed_run_started_attribution.is_none());
    }

    #[test]
    fn compact_directed_attribution_must_match_retained_payload() {
        let stable = uuid::Uuid::from_u128(0x00000000000040008000000000000456);
        let input = crate::mob_adapter::create_tracked_flow_step_input(
            "step-1",
            meerkat_core::types::ContentInput::Text("directed".to_string()),
            "flow-1",
            None,
            &stable.to_string(),
        )
        .expect("directed fixture");
        let mut row = StoredInputState::new_accepted(input.id().clone());
        row.state.directed_run_started_attribution =
            DirectedRunStartedAttribution::from_input(&input)
                .expect("valid attribution derivation");
        row.state.persisted_input = Some(input);
        let mut json = serde_json::to_value(row).expect("serialize fixture");
        json["directed_run_started_attribution"]["content_digest"] =
            serde_json::json!("wrong-digest");

        let error = serde_json::from_value::<StoredInputState>(json)
            .expect_err("mismatched compact attribution must fail closed");
        assert!(
            error
                .to_string()
                .contains("disagrees with the retained replay payload")
        );
    }
    /// The expiry of an input a graceful stop kept queued is decided from the
    /// time since that stop against the stop's max age alone: exactly at the
    /// bound or just under it keeps the input, just over ends it, a negative
    /// age (the clock went back) keeps it, and an input without a mark is not
    /// a kept input and never expires.
    #[test]
    fn stop_requeue_expiry_is_the_time_since_the_stop_over_the_marks_max_age() {
        let stopped_at = DateTime::parse_from_rfc3339("2026-10-22T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mark = StopRequeueMark {
            stopped_at,
            max_age_ms: 60_000,
        };
        let at = |offset_ms: i64| stopped_at + chrono::Duration::milliseconds(offset_ms);
        assert!(!stop_requeue_expired(Some(&mark), at(60_000)));
        assert!(!stop_requeue_expired(Some(&mark), at(59_999)));
        assert!(stop_requeue_expired(Some(&mark), at(60_001)));
        assert!(!stop_requeue_expired(Some(&mark), at(-5_000)));
        assert!(!stop_requeue_expired(None, at(86_400_000)));
    }

    /// An input's expiry measures its age from its mark's `stopped_at`, the
    /// stop that kept it: neither the row's creation nor the payload's
    /// admission timestamp moves it, however long before the stop either
    /// lies. An unmarked row never expires. A run a graceful stop kept open
    /// is checked input by input through the same reading.
    #[test]
    fn an_inputs_stop_requeue_expiry_counts_from_the_stop_that_kept_it() {
        use crate::input::PromptInput;

        let mut state = InputState::new_accepted(InputId::new());
        let stopped_at = state.created_at + chrono::Duration::minutes(20);
        let at = |offset_ms: i64| stopped_at + chrono::Duration::milliseconds(offset_ms);
        assert!(
            !input_stop_requeue_expired(&state, at(86_400_000)),
            "an unmarked row never expires"
        );
        state.stop_requeue = Some(StopRequeueMark {
            stopped_at,
            max_age_ms: 60_000,
        });
        assert!(
            !input_stop_requeue_expired(&state, at(60_000)),
            "the row's creation, 20 minutes before the stop, is not the age's origin"
        );
        assert!(input_stop_requeue_expired(&state, at(60_001)));

        let mut prompt = PromptInput::new("kept across the stop", None);
        prompt.header.timestamp = stopped_at - chrono::Duration::hours(2);
        state.persisted_input = Some(Input::Prompt(prompt));
        assert!(
            !input_stop_requeue_expired(&state, at(60_000)),
            "nor is the payload's admission, two hours before the stop"
        );
        assert!(input_stop_requeue_expired(&state, at(60_001)));
    }

    /// A row carrying a requeue-across-stop fact (a stop's requeue mark or the
    /// requeue-expired abandon reason) is written as stored input state v8
    /// and round-trips byte for byte; every other row is written at the v7
    /// baseline. A row stamped before v8 cannot carry either fact.
    #[test]
    fn a_requeue_fact_is_written_at_v8_and_refused_in_an_older_row() {
        let mut row = StoredInputState::new_accepted(InputId::new());
        let plain = serde_json::to_value(&row).unwrap();
        assert_eq!(plain["stored_input_state_version"], 7);

        row.state.stop_requeue = Some(StopRequeueMark {
            stopped_at: Utc::now(),
            max_age_ms: 900_000,
        });
        let marked = serde_json::to_value(&row).unwrap();
        assert_eq!(marked["stored_input_state_version"], 8);
        let reread: StoredInputState = serde_json::from_value(marked.clone()).unwrap();
        assert_eq!(reread.state.stop_requeue, row.state.stop_requeue);
        assert_eq!(serde_json::to_value(&reread).unwrap(), marked);
        let mut older_mark = marked;
        older_mark["stored_input_state_version"] = serde_json::json!(7);
        let error = serde_json::from_value::<StoredInputState>(older_mark).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("stored input state before v8 cannot carry a stop requeue mark"),
            "{error}"
        );

        let mut expired = StoredInputState::new_accepted(InputId::new());
        expired.seed.phase = InputLifecycleState::Abandoned;
        expired.seed.terminal_outcome = Some(InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::RequeueExpired,
        });
        let expired_json = serde_json::to_value(&expired).unwrap();
        assert_eq!(expired_json["stored_input_state_version"], 8);
        assert_eq!(
            expired_json["terminal_outcome"]["reason"],
            serde_json::json!("requeue_expired")
        );
        let reread: StoredInputState = serde_json::from_value(expired_json.clone()).unwrap();
        assert_eq!(reread.seed.terminal_outcome, expired.seed.terminal_outcome);
        let mut older_expired = expired_json;
        older_expired["stored_input_state_version"] = serde_json::json!(7);
        let error = serde_json::from_value::<StoredInputState>(older_expired).unwrap_err();
        assert!(
            error.to_string().contains(
                "stored input state before v8 cannot carry the requeue-expired abandon reason"
            ),
            "{error}"
        );
    }

    // Byte-exact released v0.9.4 terminal-outcome enums, commit
    // e91835c5fea0170d0dfc1d297d70269234fd4a16, src/input_state.rs blob
    // 0240352c88556191e86567813bdce53249f8bf14, lines 47-92: what the 0.9.4
    // reader decodes a row's terminal outcome with, before its version gate.
    #[allow(dead_code)]
    mod released_v0_9_4_terminal_outcome {
        use meerkat_core::lifecycle::InputId;
        use serde::{Deserialize, Serialize};

        include!("../tests/fixtures/v0_9_4_input_terminal_outcome.rs.txt");
    }

    /// What the released 0.9.4 reader does with each requeue-across-stop fact.
    /// It decodes a row's whole helper, the terminal outcome included, before
    /// its version gate. A row that ended `RequeueExpired` therefore fails on
    /// the abandon reason 0.9.4 does not know: a decode failure, not the typed
    /// version error, and still fail-closed. A row with a stop mark carries no
    /// such terminal, and 0.9.4's helper ignores the mark field, so the row
    /// reaches the version gate, which refuses v8 typed (meerkat-core's
    /// `released_v0_9_4_version_gate_reads_baseline_rows_and_refuses_v8_typed`).
    /// The same 0.9.4 enums still decode an ordinary stopped row's terminal.
    #[test]
    fn a_released_v0_9_4_reader_fails_closed_on_both_requeue_facts() {
        use released_v0_9_4_terminal_outcome as released;

        let mut expired = StoredInputState::new_accepted(InputId::new());
        expired.seed.phase = InputLifecycleState::Abandoned;
        expired.seed.terminal_outcome = Some(InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::RequeueExpired,
        });
        let expired = serde_json::to_value(&expired).unwrap();
        assert_eq!(expired["stored_input_state_version"], 8);
        let error = serde_json::from_value::<released::InputTerminalOutcome>(
            expired["terminal_outcome"].clone(),
        )
        .expect_err("0.9.4 does not know the requeue-expired reason");
        assert!(
            error
                .to_string()
                .contains("unknown variant `requeue_expired`"),
            "{error}"
        );

        let mut marked = StoredInputState::new_accepted(InputId::new());
        marked.state.stop_requeue = Some(StopRequeueMark {
            stopped_at: Utc::now(),
            max_age_ms: 900_000,
        });
        let marked = serde_json::to_value(&marked).unwrap();
        assert_eq!(marked["stored_input_state_version"], 8);
        assert!(marked.get("terminal_outcome").is_none());
        assert!(marked.get("stop_requeue").is_some());

        let mut stopped = StoredInputState::new_accepted(InputId::new());
        stopped.seed.phase = InputLifecycleState::Abandoned;
        stopped.seed.terminal_outcome = Some(InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::Stopped,
        });
        let stopped = serde_json::to_value(&stopped).unwrap();
        assert_eq!(stopped["stored_input_state_version"], 7);
        assert_eq!(
            serde_json::from_value::<released::InputTerminalOutcome>(
                stopped["terminal_outcome"].clone()
            )
            .unwrap(),
            released::InputTerminalOutcome::Abandoned {
                reason: released::InputAbandonReason::Stopped
            }
        );
    }

    /// What a released reader does with a row that ended `ResumedRunFailed`.
    /// The row is written at the baseline version, as a row that ended
    /// `ResumeRefused` is, so no version gate refuses it: the released
    /// 0.9.4 enums fail on the abandon reason they do not know, a decode
    /// failure, and so fail closed. The reason says the input may have been
    /// carried out, so a reader that cannot read it must not conclude
    /// anything from the row; it cannot. This row pins the decode failure of
    /// the released enums; what a whole binary without the reason does at
    /// registration is a separate run (see the CHANGELOG entry of this
    /// change, which says what two probes of an earlier build showed).
    #[test]
    fn a_released_v0_9_4_reader_fails_closed_on_the_resumed_run_failed_reason() {
        use released_v0_9_4_terminal_outcome as released;

        let mut ended = StoredInputState::new_accepted(InputId::new());
        ended.seed.phase = InputLifecycleState::Abandoned;
        ended.seed.terminal_outcome = Some(InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::ResumedRunFailed,
        });
        let ended = serde_json::to_value(&ended).unwrap();
        assert_eq!(
            ended["terminal_outcome"],
            serde_json::json!({ "outcome_type": "abandoned", "reason": "resumed_run_failed" })
        );
        assert_eq!(
            ended["stored_input_state_version"],
            meerkat_core::generated::session_persistence_version_authority::stored_input_state_version_for_row(false),
            "the row is written at the baseline version"
        );
        let error = serde_json::from_value::<released::InputTerminalOutcome>(
            ended["terminal_outcome"].clone(),
        )
        .expect_err("0.9.4 does not know the resumed-run-failed reason");
        assert!(
            error
                .to_string()
                .contains("unknown variant `resumed_run_failed`"),
            "{error}"
        );
    }

    /// A queued scheduled event's row as a store holds it, built by hand:
    /// the event under its delivery key, with the keyed-event witness, on
    /// the queue lane; `turn_context` is the context its admission carried.
    fn queued_event_row(turn_context: Option<&str>) -> StoredInputState {
        let input = Input::ExternalEvent(crate::input::ExternalEventInput {
            objective_id: None,
            header: crate::input::InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: crate::input::InputOrigin::External {
                    source_name: "schedule:sched_1".into(),
                },
                durability: crate::input::InputDurability::Durable,
                visibility: crate::input::InputVisibility::default(),
                idempotency_key: Some(crate::identifiers::IdempotencyKey::new(
                    "schedule-delivery:sched_1:occ_1",
                )),
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            event_type: "schedule.fired".into(),
            payload: serde_json::json!({ "schedule_id": "sched_1" }),
            blocks: None,
            handling_mode: HandlingMode::Queue,
            render_metadata: None,
        });
        let mut row = StoredInputState::new_accepted(input.id().clone());
        row.seed.phase = InputLifecycleState::Queued;
        row.seed.admission_sequence = Some(1_000_000_000);
        row.seed.recovery_lane = Some(HandlingMode::Queue);
        row.state.durability = Some(crate::input::InputDurability::Durable);
        row.state.idempotency_key = input.header().idempotency_key.clone();
        row.state.external_event_replay_identity =
            ExternalEventReplayIdentity::from_input(&input).unwrap();
        row.state.scoped_destination = ScopedDestinationWitness::NeverScoped;
        row.state.persisted_input = Some(input);
        row.state.admitted_turn_context = turn_context.map(|context| {
            meerkat_core::lifecycle::run_primitive::TurnRequestContext::new(context).unwrap()
        });
        row
    }

    const WAKE_LINE: &str =
        "Scheduled wake: {\"schedule_id\":\"sched_1\",\"occurrence_id\":\"occ_1\",\"revision\":2}";

    /// The context an admission carried is one key of the queued row's
    /// stored form, `admitted_turn_context`, a plain string, and reads back.
    /// A row admitted without one has no such key. A row that is terminal,
    /// or whose payload retired, writes none whatever its shell still holds,
    /// and a stored key on such a row is not read.
    #[test]
    fn only_a_waiting_row_with_its_payload_holds_the_turn_context_key() {
        let with = queued_event_row(Some(WAKE_LINE));
        let stored = serde_json::to_value(&with).unwrap();
        assert_eq!(
            stored["admitted_turn_context"],
            serde_json::json!(WAKE_LINE)
        );
        let reread: StoredInputState = serde_json::from_value(stored.clone()).unwrap();
        assert_eq!(
            reread
                .state
                .admitted_turn_context
                .as_ref()
                .map(|context| context.as_str()),
            Some(WAKE_LINE)
        );
        assert_eq!(serde_json::to_value(&reread).unwrap(), stored);

        let without = serde_json::to_value(queued_event_row(None)).unwrap();
        assert!(without.get("admitted_turn_context").is_none(), "{without}");

        let mut terminal = with.clone();
        terminal.seed.phase = InputLifecycleState::Consumed;
        terminal.seed.terminal_outcome = Some(InputTerminalOutcome::Consumed);
        terminal.seed.recovery_lane = None;
        let mut retired = with.clone();
        retired.state.persisted_input = None;
        for (shape, row) in [("terminal", terminal), ("payload-retired", retired)] {
            let mut stored = serde_json::to_value(&row).unwrap();
            assert!(
                stored.get("admitted_turn_context").is_none(),
                "a {shape} row writes no context: {stored}"
            );
            stored
                .as_object_mut()
                .unwrap()
                .insert("admitted_turn_context".into(), serde_json::json!(WAKE_LINE));
            let reread: StoredInputState = serde_json::from_value(stored).unwrap();
            assert!(
                reread.state.admitted_turn_context.is_none(),
                "a {shape} row reads no context"
            );
        }

        // A store record is made from a machine snapshot: a retired payload
        // takes the context with it there too.
        let mut retired = with;
        retired.state.persisted_input = None;
        let record = InputStatePersistenceRecord::from_machine_snapshot(retired).unwrap();
        assert!(record.as_stored().state.admitted_turn_context.is_none());
    }

    /// A stored value that is no turn context (an empty string, or anything
    /// that is not a string) is dropped: the row reads, holds no context,
    /// and every other key of it is as stored. The control is the same row
    /// with a context under the key, which is read.
    #[test]
    fn an_invalid_stored_turn_context_is_dropped_and_the_row_still_reads() {
        let expected = serde_json::to_value(queued_event_row(None)).unwrap();
        let mut valid = expected.clone();
        valid
            .as_object_mut()
            .unwrap()
            .insert("admitted_turn_context".into(), serde_json::json!(WAKE_LINE));
        let control: StoredInputState = serde_json::from_value(valid).unwrap();
        assert_eq!(
            control
                .state
                .admitted_turn_context
                .as_ref()
                .map(|context| context.as_str()),
            Some(WAKE_LINE),
            "the key is read when it holds a context"
        );
        for invalid in [
            serde_json::json!(""),
            serde_json::json!(7),
            serde_json::json!({ "text": WAKE_LINE }),
            serde_json::json!([WAKE_LINE]),
            serde_json::Value::Null,
        ] {
            let mut stored = expected.clone();
            stored
                .as_object_mut()
                .unwrap()
                .insert("admitted_turn_context".into(), invalid.clone());
            let row: StoredInputState = serde_json::from_value(stored)
                .unwrap_or_else(|error| panic!("the row with {invalid} is not corrupt: {error}"));
            assert!(
                row.state.admitted_turn_context.is_none(),
                "{invalid} is no turn context"
            );
            assert_eq!(serde_json::to_value(&row).unwrap(), expected, "{invalid}");
        }
    }

    /// A queued scheduled event's row in the released v0.9.19 stored form,
    /// which has no `admitted_turn_context` key: the members that form writes
    /// for such a row (the member list of its `InputStateSerde`, see
    /// `released_v0_9_19_stored_row`), each in the shape its own type writes.
    /// Written by hand from that list; no 0.9.19 binary wrote it.
    const RELEASED_QUEUED_EVENT_ROW: &str = r#"{
        "stored_input_state_version": 7,
        "input_id": "01a1e37a-df9a-72d2-b85a-7321e2d4c323",
        "current_state": "queued",
        "policy": {
            "version": 1,
            "decision": {
                "apply_mode": "stage_run_start",
                "wake_mode": "wake_if_idle",
                "queue_mode": "fifo",
                "consume_point": "on_run_complete",
                "drain_policy": "queue_next_turn",
                "routing_disposition": "queue",
                "record_transcript": true,
                "emit_operator_content": true,
                "policy_version": 1
            }
        },
        "runtime_semantics": {
            "boundary": "run_start",
            "execution_handling_mode": null,
            "execution_kind": "content_turn",
            "live_interrupt_required": false,
            "peer_response_terminal_apply_intent": null
        },
        "durability": "durable",
        "idempotency_key": "schedule-delivery:sched_1:occ_1",
        "external_event_replay_identity": [
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
            17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32
        ],
        "attempt_count": 0,
        "recovery_count": 0,
        "history": [
            {
                "timestamp": "2026-11-16T08:30:43.100022622Z",
                "from": "accepted",
                "to": "queued",
                "reason": "QueueAccepted"
            }
        ],
        "scoped_destination": { "kind": "never_scoped" },
        "persisted_input": {
            "input_type": "external_event",
            "header": {
                "id": "01a1e37a-df9a-72d2-b85a-7321e2d4c323",
                "timestamp": "2026-11-16T08:30:43.098558456Z",
                "source": { "type": "external", "source_name": "schedule:sched_1" },
                "durability": "durable",
                "visibility": { "transcript_eligible": true, "operator_eligible": true },
                "idempotency_key": "schedule-delivery:sched_1:occ_1",
                "correlation_id": "01a1e37a-df9a-72d2-b85a-7321e2d4c324"
            },
            "event_type": "schedule.fired",
            "payload": { "schedule_id": "sched_1" },
            "handling_mode": "queue"
        },
        "admission_sequence": 1000000000,
        "recovery_lane": "queue",
        "created_at": "2026-11-16T08:30:43.099867590Z",
        "updated_at": "2026-11-16T08:30:43.100022622Z"
    }"#;

    /// A row without the key, as 0.9.19 writes a queued scheduled event,
    /// reads as it did before the key existed: this build reads it, finds no
    /// context, and writes it again exactly as the released row form does,
    /// key for key, with no `admitted_turn_context`.
    ///
    /// Nothing here was red before a change: the row pins the reading of a
    /// released literal. It turns red when this build stops reading the
    /// literal, reads a context out of it, or writes a key the released form
    /// does not write.
    #[test]
    fn a_released_v0_9_19_row_without_the_turn_context_key_reads_and_writes_as_released() {
        use super::released_v0_9_19_stored_row as released;
        assert_eq!(released::fixture_sha256(), released::FIXTURE_SHA256);

        let row: StoredInputState = serde_json::from_str(RELEASED_QUEUED_EVENT_ROW)
            .expect("this build reads the released row");
        assert!(row.state.admitted_turn_context.is_none());
        assert_eq!(row.seed.phase, InputLifecycleState::Queued);
        assert_eq!(row.seed.recovery_lane, Some(HandlingMode::Queue));
        assert!(
            matches!(
                row.state.persisted_input.as_ref(),
                Some(Input::ExternalEvent(event))
                    if event.event_type == "schedule.fired"
                        && event.handling_mode == HandlingMode::Queue
            ),
            "the row's payload is the queued event"
        );
        let written = serde_json::to_value(&row).unwrap();
        assert!(written.get("admitted_turn_context").is_none(), "{written}");
        let as_released: serde_json::Value = serde_json::from_slice(
            &released::rewrite(RELEASED_QUEUED_EVENT_ROW.as_bytes())
                .expect("the released form reads its own row"),
        )
        .unwrap();
        assert_eq!(
            written, as_released,
            "this build writes the row as the released form writes it"
        );
    }

    /// What a released v0.9.19 runtime does with a queued event's row that
    /// holds the key, after a step back to that release.
    ///
    /// It reads past the key: the released row form names no such member and
    /// refuses no unknown one. Its exact compare of a stored row, which cold
    /// recovery of every waiting row and a held tail's repair run before they
    /// write (src/driver/persistent.rs lines 394-422 and src/recovery.rs
    /// lines 3969 and 4462 at the released commit), is taken over the stored
    /// bytes at the observation and again at the compare, so a row that
    /// holds the key matches itself. What it then writes is the released
    /// form built anew: the same row without the key, every other key equal.
    /// This release reads that row and finds no context.
    ///
    /// What stands in for what: see `released_v0_9_19_stored_row`. No 0.9.19
    /// binary or store runs here.
    #[test]
    fn a_released_v0_9_19_rewrite_drops_the_turn_context_key_and_keeps_every_other_key() {
        use super::released_v0_9_19_stored_row as released;
        assert_eq!(
            released::fixture_sha256(),
            released::FIXTURE_SHA256,
            "the fixture is lines 2649-2716 of src/input_state.rs at v0.9.19, byte for byte"
        );

        let stored = serde_json::to_vec(&queued_event_row(Some(WAKE_LINE))).unwrap();
        let stored_value: serde_json::Value = serde_json::from_slice(&stored).unwrap();
        assert_eq!(
            stored_value["admitted_turn_context"],
            serde_json::json!(WAKE_LINE),
            "this build wrote the key into the row"
        );

        // The released exact compare: the token of the observation and the
        // token of the compare are both of the stored bytes.
        let observed = released::row_version_digest(&stored);
        let current = stored.clone();
        assert_eq!(released::row_version_digest(&current), observed);

        let rewritten = released::rewrite(&stored).expect("0.9.19 reads past the key");
        assert_ne!(
            rewritten, current,
            "the released writer's row differs from the stored one, so it is written"
        );
        let mut expected = stored_value;
        expected
            .as_object_mut()
            .unwrap()
            .remove("admitted_turn_context");
        let rewritten_value: serde_json::Value = serde_json::from_slice(&rewritten).unwrap();
        assert_eq!(
            rewritten_value, expected,
            "the key is gone and every other key is as it was"
        );

        let reread: StoredInputState =
            serde_json::from_slice(&rewritten).expect("this release reads the rewritten row");
        assert!(reread.state.admitted_turn_context.is_none());
        assert_eq!(serde_json::to_value(&reread).unwrap(), expected);
    }

    // Byte-exact released v0.9.19 terminal-outcome enums, commit
    // 36533a7c8a5f7d12875c1fe512daf56a5332fe44, src/input_state.rs blob
    // bce082f55be24c2e429b9a2b079f4ceddc9d8960, lines 47-122: what the 0.9.19
    // reader decodes a row's terminal outcome with.
    #[allow(dead_code)]
    mod released_v0_9_19_terminal_outcome {
        use meerkat_core::lifecycle::InputId;
        use serde::{Deserialize, Serialize};

        include!("../tests/fixtures/v0_9_19_input_terminal_outcome.rs.txt");

        /// Stands in for the 0.9.19 row decoder (its `InputStateSerde`,
        /// lines 2649-2716 of the same blob). It names four of that
        /// decoder's members under their released names: the version stamp,
        /// the input id and the lifecycle state, all three required there
        /// as here, and the terminal outcome, optional there as here and
        /// read with the released enums above. The lifecycle state is
        /// taken as its stored word. Every other member of a row is left
        /// unread, so a refusal of this type is a refusal of one of these
        /// four members.
        #[derive(Debug, Deserialize)]
        pub(super) struct StoredRow {
            pub(super) stored_input_state_version: u32,
            pub(super) input_id: InputId,
            pub(super) current_state: String,
            pub(super) terminal_outcome: Option<InputTerminalOutcome>,
        }

        /// Stands in for the 0.9.19 body import of a runtime scope by the
        /// host store adapter's in-memory store (the loop over a scope's
        /// entries, src/store/memory/journal_image.rs lines 746-759 at the
        /// same commit): every entry of the group `is` is decoded with the
        /// row decoder, and the import returns its error, with the released
        /// error's prefix, at the first it cannot decode. One difference:
        /// the released loop places each row in its store as it decodes
        /// it, so a row decoded before the refused one is already placed
        /// when the error returns; this stand-in returns no rows with an
        /// error. Entries of the other groups are not read here.
        pub(super) fn import_body(
            image: &std::collections::BTreeMap<String, std::sync::Arc<Vec<u8>>>,
        ) -> Result<Vec<StoredRow>, String> {
            let mut rows = Vec::new();
            for (entry, bytes) in image {
                let group = entry
                    .split_once('/')
                    .map_or(entry.as_str(), |(group, _)| group);
                if group == "is" {
                    rows.push(
                        serde_json::from_slice::<StoredRow>(bytes)
                            .map_err(|error| format!("host store input state: {error}"))?,
                    );
                }
            }
            Ok(rows)
        }
    }

    /// One abandoned input row whose run failed, built by hand in the two
    /// shapes a store can hold after the failure's commit. Settled: the
    /// row's completion is finalized with the failed run's receipt.
    /// Pending: the completion is still pending, so the row is a pending
    /// terminal owner. The completion carrier is a valid one of a failed
    /// run (the candidate `pending_terminal_completion_batch_fixture`
    /// uses); no run wrote these rows.
    fn abandoned_row_of_a_failed_run(
        reason: InputAbandonReason,
        pending: bool,
    ) -> StoredInputState {
        let input_id = InputId::new();
        let error = meerkat_core::TurnErrorMetadata::runtime_apply_failure(
            "the resumed run failed ahead of the session service",
        );
        let candidate = InteractionTerminalCandidate::MachineTerminalFailure {
            error: error.clone(),
        };
        let input_ids = vec![input_id.clone()];
        let (outcome, phase) = if pending {
            (None, InputTerminalCompletionPhase::Pending)
        } else {
            let outcome = crate::completion::CompletionOutcome::AbandonedWithError {
                reason: "the resumed run failed".to_string(),
                error,
            };
            let finalization = InputTerminalCompletionFinalizationVerdict::Failed;
            let receipt_digest =
                interaction_terminal_payload_digest(&(&outcome, &finalization)).unwrap();
            (
                Some(outcome),
                InputTerminalCompletionPhase::Finalized {
                    receipt_digest,
                    finalization,
                },
            )
        };
        let mut row = StoredInputState::new_accepted(input_id.clone());
        row.seed.phase = InputLifecycleState::Abandoned;
        row.seed.terminal_outcome = Some(InputTerminalOutcome::Abandoned { reason });
        row.state.terminal_completion = Some(InputTerminalCompletion {
            input_id: input_id.clone(),
            batch_ordinal: 0,
            batch_key: InputTerminalCompletionBatchKey::Run {
                run_id: RunId::new(),
            },
            owner_input_id: input_id,
            candidate_digest: interaction_terminal_payload_digest(&candidate).unwrap(),
            completion_input_ids_digest: interaction_terminal_payload_digest(&input_ids).unwrap(),
            requires_session_checkpoint: true,
            candidate: Some(candidate),
            completion_input_ids: Some(input_ids),
            outcome,
            phase,
        });
        row
    }

    /// What the released 0.9.19 decode does with a stored input row that
    /// ended `ResumedRunFailed`, in the two shapes a store can hold: a
    /// settled row, and a pending terminal owner row.
    ///
    /// What stands in for what. The rows are this build's own stored form,
    /// built by hand (`abandoned_row_of_a_failed_run`) and serialized as a
    /// store writes them. The reader is `released_v0_9_19_terminal_outcome`:
    /// the 0.9.19 terminal-outcome enums, byte for byte (the fixture's
    /// digest is asserted first), behind a stand-in
    /// for the 0.9.19 row decoder that reads four of its members and no
    /// other (see `StoredRow`). The same rows with a reason 0.9.19 knows
    /// (`ResumeRefused`) are the control: the stand-in reads them, so the
    /// refusal is the new reason's and not the shape's or the version
    /// stamp's, which is the baseline one in every row here.
    ///
    /// What this shows: each shape is refused by the released enums with
    /// `unknown variant`. What it does not show: what a published 0.9.19
    /// binary does with a session that holds such a row. No 0.9.19 binary,
    /// store or registration runs here, and the stand-in is not the
    /// released decoder: a member it does not read is not judged.
    ///
    /// Nothing here was red before a change: the row judges copies of
    /// released types. It turns red when the fixture's `InputAbandonReason`
    /// is given a `ResumedRunFailed` variant (the digest assert fails; past
    /// it both refusals would decode, as the row below then shows),
    /// and when this build stops writing the reason as `resumed_run_failed`.
    #[test]
    fn a_released_v0_9_19_decode_refuses_a_settled_and_a_pending_resumed_run_failed_row() {
        use released_v0_9_19_terminal_outcome as released;

        assert_eq!(
            format!(
                "{:x}",
                Sha256::digest(include_bytes!(
                    "../tests/fixtures/v0_9_19_input_terminal_outcome.rs.txt"
                ))
            ),
            "04599a626855352a51a461810a0f1fbe338af6d7b2db35eb83537eae29fe928b",
            "the fixture is lines 47-122 of src/input_state.rs at v0.9.19, byte for byte"
        );

        let baseline_version =
            meerkat_core::generated::session_persistence_version_authority::stored_input_state_version_for_row(false);
        for (shape, pending) in [("settled", false), ("pending terminal owner", true)] {
            let row = abandoned_row_of_a_failed_run(InputAbandonReason::ResumedRunFailed, pending);
            assert_eq!(
                row.state
                    .terminal_completion
                    .as_ref()
                    .map(InputTerminalCompletion::validate_row),
                Some(Ok(())),
                "the {shape} row's completion carrier is valid"
            );
            assert!(
                !crate::store::input_state_is_recovery_nonterminal(&row),
                "the {shape} row is terminal"
            );
            assert_eq!(
                crate::store::input_state_is_pending_terminal_owner(&row.state),
                pending,
                "only the pending row is a pending terminal owner"
            );

            let stored = serde_json::to_vec(&row).unwrap();
            let reread: StoredInputState = serde_json::from_slice(&stored).unwrap();
            assert_eq!(
                reread.seed.terminal_outcome, row.seed.terminal_outcome,
                "this build reads the {shape} row back"
            );
            let stored_value: serde_json::Value = serde_json::from_slice(&stored).unwrap();
            assert_eq!(
                (
                    stored_value["current_state"].clone(),
                    stored_value["terminal_outcome"].clone(),
                    stored_value["stored_input_state_version"].clone(),
                ),
                (
                    serde_json::json!("abandoned"),
                    serde_json::json!({ "outcome_type": "abandoned", "reason": "resumed_run_failed" }),
                    serde_json::json!(baseline_version),
                ),
                "the {shape} row's stored form"
            );

            let error = serde_json::from_slice::<released::StoredRow>(&stored)
                .expect_err("0.9.19 does not know the resumed-run-failed reason");
            assert!(
                error
                    .to_string()
                    .contains("unknown variant `resumed_run_failed`"),
                "the {shape} row: {error}"
            );

            let known = abandoned_row_of_a_failed_run(InputAbandonReason::ResumeRefused, pending);
            assert_eq!(
                crate::store::input_state_is_pending_terminal_owner(&known.state),
                pending
            );
            let read: released::StoredRow =
                serde_json::from_slice(&serde_json::to_vec(&known).unwrap())
                    .expect("0.9.19 reads the same shape with a reason it knows");
            assert_eq!(
                (
                    read.input_id,
                    read.current_state.as_str(),
                    read.stored_input_state_version,
                    read.terminal_outcome,
                ),
                (
                    known.state.input_id.clone(),
                    "abandoned",
                    baseline_version,
                    Some(released::InputTerminalOutcome::Abandoned {
                        reason: released::InputAbandonReason::ResumeRefused,
                    }),
                ),
                "the {shape} control row"
            );
        }
    }

    /// The third shape: a journal image of one runtime scope that holds a
    /// `ResumedRunFailed` row beside a row 0.9.19 reads, as the host store
    /// adapter keeps a session's input rows (one entry `is/<input id>` per
    /// row). The 0.9.19 body import returns its error at the first input
    /// entry it cannot decode; rows decoded before it are already placed,
    /// and what the host store does after the error is not shown here.
    ///
    /// What stands in for what. The image is this build's: the two rows are
    /// imported into this build's journaled in-memory store and the scope
    /// is exported whole, and the exported input entries are the rows'
    /// stored bytes. The reader is `import_body` of
    /// `released_v0_9_19_terminal_outcome`: a stand-in for the released
    /// import's loop over input entries, over the stand-in row decoder and
    /// the byte-exact 0.9.19 enums. The control image holds two rows with
    /// a reason 0.9.19 knows and imports.
    ///
    /// What this shows: the decode of such an image is refused with
    /// `unknown variant`, for a settled row and for a pending terminal
    /// owner row. What it does not show: what a published 0.9.19 binary
    /// does with a realm that holds such an image. No 0.9.19 binary, host
    /// store, realm open or body load runs here, and an entry or a member
    /// the stand-ins do not read is not judged.
    ///
    /// Nothing here was red before a change. It turns red with the row
    /// above: when the fixture's `InputAbandonReason` is given a
    /// `ResumedRunFailed` variant, and when this build stops writing the
    /// reason as `resumed_run_failed`.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_released_v0_9_19_body_import_refuses_a_journal_image_that_holds_a_resumed_run_failed_row()
     {
        use crate::store::memory::journal::TouchScope;
        use released_v0_9_19_terminal_outcome as released;
        use std::collections::BTreeMap;
        use std::sync::Arc;

        let entry = |row: &StoredInputState| {
            (
                format!("is/{}", row.state.input_id.0),
                Arc::new(serde_json::to_vec(row).unwrap()),
            )
        };
        let exported_image = |rows: [StoredInputState; 2]| async move {
            let scope = TouchScope::Runtime("runtime-of-the-session".to_string());
            let written: BTreeMap<String, Arc<Vec<u8>>> = rows.iter().map(entry).collect();
            let store = crate::store::InMemoryRuntimeStore::new_journaled();
            store.journal_import(&scope, &written).await.unwrap();
            let image = store.journal_export_full(&scope).await.unwrap();
            for (key, bytes) in &written {
                assert_eq!(
                    image.get(key),
                    Some(bytes),
                    "this build exports the row it imported under {key}, byte for byte"
                );
            }
            image
        };

        for (shape, pending) in [("settled", false), ("pending terminal owner", true)] {
            let image = exported_image([
                abandoned_row_of_a_failed_run(InputAbandonReason::ResumeRefused, false),
                abandoned_row_of_a_failed_run(InputAbandonReason::ResumedRunFailed, pending),
            ])
            .await;
            let error = released::import_body(&image)
                .expect_err("0.9.19 does not know the resumed-run-failed reason");
            assert!(
                error.starts_with("host store input state: ")
                    && error.contains("unknown variant `resumed_run_failed`"),
                "the image with a {shape} row: {error}"
            );

            let known = [
                abandoned_row_of_a_failed_run(InputAbandonReason::ResumeRefused, false),
                abandoned_row_of_a_failed_run(InputAbandonReason::ResumeRefused, pending),
            ];
            let mut known_ids: Vec<InputId> =
                known.iter().map(|row| row.state.input_id.clone()).collect();
            known_ids.sort_by_key(|input_id| input_id.0);
            let mut read_ids: Vec<InputId> = released::import_body(&exported_image(known).await)
                .expect("0.9.19 imports an image whose rows it knows")
                .into_iter()
                .map(|row| row.input_id)
                .collect();
            read_ids.sort_by_key(|input_id| input_id.0);
            assert_eq!(read_ids, known_ids, "the {shape} control image");
        }
    }

    /// A row whose authority association bounds its resource domains by owner
    /// is written as stored input state v7. Stamped with an older version it
    /// is refused, wherever the bound sits: either ceiling, of the persisted
    /// input or of a retained contributor. The same rows with exact domains
    /// still decode at v6.
    #[test]
    fn an_owner_scoped_resource_restriction_needs_stored_input_state_v7() {
        use meerkat_authorization_contracts::constraints::DomainRestriction;
        use meerkat_authorization_contracts::work_association::InputAuthorityAssociation;
        use meerkat_core::{PrincipalKind, PrincipalRef, TrustDomainId};

        let owner = PrincipalRef::in_domain(
            PrincipalKind::ServiceAccount,
            "application",
            TrustDomainId::new("native-test").expect("domain"),
        )
        .expect("owner");
        let row = |domains: &DomainRestriction, admitted_ceiling: bool, in_input: bool| {
            let mut input = crate::input_authority::tests::input("requester");
            let header = input.header_mut();
            let mut claims = header
                .authority_association
                .as_ref()
                .expect("governed fixture")
                .candidate()
                .clone();
            if admitted_ceiling {
                claims.admitted_ceiling.resource_domains = domains.clone();
            } else {
                claims.controller_ceiling.resource_domains = domains.clone();
            }
            header.authority_association =
                Some(InputAuthorityAssociation::new(claims).expect("well-formed claims"));
            let mut stored = StoredInputState::accepted_for_test(&input).expect("row");
            if in_input {
                stored.state.authority_contributors.clear();
                stored.state.persisted_input = Some(input);
            } else {
                assert_eq!(stored.state.authority_contributors.len(), 1);
            }
            serde_json::to_value(stored).expect("serialize fixture")
        };
        let owned = DomainRestriction::owned_by([owner]);
        let exact = DomainRestriction::exact([]);
        for admitted_ceiling in [false, true] {
            for in_input in [false, true] {
                let case = format!("admitted_ceiling={admitted_ceiling} in_input={in_input}");
                let current = row(&owned, admitted_ceiling, in_input);
                assert_eq!(current["stored_input_state_version"], 7, "{case}");
                let reread: StoredInputState =
                    serde_json::from_value(current.clone()).expect("a v7 row decodes");
                assert_eq!(
                    serde_json::to_value(&reread).expect("encode"),
                    current,
                    "{case}"
                );

                let mut older = current;
                older["stored_input_state_version"] = serde_json::json!(6);
                let error = serde_json::from_value::<StoredInputState>(older)
                    .expect_err("a pre-v7 row cannot carry an owner-scoped restriction");
                assert!(
                    error
                        .to_string()
                        .contains("before v7 cannot carry an owner-scoped resource restriction"),
                    "{case}: {error}"
                );

                let mut exact_v6 = row(&exact, admitted_ceiling, in_input);
                exact_v6["stored_input_state_version"] = serde_json::json!(6);
                serde_json::from_value::<StoredInputState>(exact_v6)
                    .unwrap_or_else(|error| panic!("{case}: exact domains decode at v6: {error}"));
            }
        }
    }

    /// v0.8.7 regression witness (release-bricking class): a stored-input-state
    /// v4 row whose interaction terminal outbox carries the
    /// pre-durable-callback `callback_pending` candidate shape (no
    /// `tool_use_id`) must decode AND keep verifying against its stored
    /// candidate digest — v0.8.7 computed that digest over exactly these
    /// bytes, so the decoded candidate must re-serialize byte-identically.
    #[test]
    fn stored_input_state_v087_callback_pending_row_still_decodes() {
        let candidate_json =
            r#"{"candidate_type":"callback_pending","tool_name":"external","args":{"value":1}}"#;
        let completion_ids_json = r#"["00000000-0000-0000-0000-0000000000aa"]"#;
        let candidate_digest = format!("{:x}", Sha256::digest(candidate_json.as_bytes()));
        let completion_ids_digest = format!("{:x}", Sha256::digest(completion_ids_json.as_bytes()));
        let row = format!(
            r#"{{
                "stored_input_state_version": 4,
                "input_id": "00000000-0000-0000-0000-0000000000aa",
                "current_state": "applied",
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-01T00:00:00Z",
                "interaction_terminal_outbox": {{
                    "interaction_id": "00000000-0000-0000-0000-0000000000aa",
                    "input_id": "00000000-0000-0000-0000-0000000000aa",
                    "batch_ordinal": 0,
                    "batch_key": {{"scope":"run","run_id":"00000000-0000-0000-0000-0000000000bb"}},
                    "owner_session_id": "00000000-0000-0000-0000-0000000000cc",
                    "owner_agent_runtime_id": "runtime-a",
                    "owner_fence_token": 7,
                    "owner_runtime_generation": 3,
                    "owner_runtime_epoch_id": "epoch-3",
                    "candidate_owner_input_id": "00000000-0000-0000-0000-0000000000aa",
                    "candidate": {candidate_json},
                    "candidate_digest": "{candidate_digest}",
                    "completion_input_ids": {completion_ids_json},
                    "completion_input_ids_digest": "{completion_ids_digest}",
                    "phase": {{"phase":"candidate"}}
                }}
            }}"#
        );

        let restored: StoredInputState =
            serde_json::from_str(&row).expect("v0.8.7 callback-pending row must decode");
        let outbox = restored
            .state
            .interaction_terminal_outbox
            .as_ref()
            .expect("outbox survives decode");
        let candidate = outbox
            .released_0831_candidate
            .as_ref()
            .expect("released duplicate candidate is read back for repair");
        assert!(matches!(
            candidate,
            InteractionTerminalCandidate::CallbackPending {
                tool_use_id: None,
                ..
            }
        ));
        assert_eq!(
            interaction_terminal_payload_digest(candidate).unwrap(),
            outbox.candidate_digest,
            "legacy candidate must re-serialize byte-identically under its stored digest"
        );
        // Recovery projects the unknown identity as empty, never a fabricated id.
        assert!(matches!(
            candidate.core_apply_terminal(),
            Some(meerkat_core::lifecycle::core_executor::CoreApplyTerminal::CallbackPending {
                tool_use_id,
                ..
            }) if tool_use_id.is_empty()
        ));
    }

    /// The legacy (identity-less) callback candidate pairs with both event
    /// shapes it can durably meet: a v0.8.7-finalized event (no pending set)
    /// and an event this binary finalizes from the same legacy candidate.
    /// A candidate WITH identity still demands the exact pending set.
    #[test]
    fn legacy_callback_candidate_matches_legacy_and_reprojected_events() {
        let interaction_id = InteractionId(uuid::Uuid::new_v4());
        let args = serde_json::json!({"value": 1});
        let legacy_candidate = InteractionTerminalCandidate::CallbackPending {
            tool_use_id: None,
            tool_name: "external".to_string(),
            args: args.clone(),
            dedupe_key: None,
        };
        let event = |pending_tool_calls| AgentEvent::InteractionCallbackPending {
            interaction_id,
            tool_name: "external".to_string(),
            args: args.clone(),
            pending_tool_calls,
        };

        let legacy_event = event(Vec::new());
        let reprojected_event = event(vec![meerkat_core::error::PendingCallbackToolCall {
            tool_use_id: String::new(),
            tool_name: "external".to_string(),
            args: args.clone(),
            settlement_failures: Vec::new(),
            dedupe_key: None,
        }]);
        assert!(interaction_terminal_candidate_matches_event(
            &legacy_candidate,
            interaction_id,
            &legacy_event,
            false,
        ));
        assert!(interaction_terminal_candidate_matches_event(
            &legacy_candidate,
            interaction_id,
            &reprojected_event,
            false,
        ));

        let modern_candidate = InteractionTerminalCandidate::CallbackPending {
            tool_use_id: Some("call-9".to_string()),
            tool_name: "external".to_string(),
            args: args.clone(),
            dedupe_key: None,
        };
        assert!(!interaction_terminal_candidate_matches_event(
            &modern_candidate,
            interaction_id,
            &legacy_event,
            false,
        ));
        let exact_event = event(vec![meerkat_core::error::PendingCallbackToolCall {
            tool_use_id: "call-9".to_string(),
            tool_name: "external".to_string(),
            args: args.clone(),
            settlement_failures: Vec::new(),
            dedupe_key: None,
        }]);
        assert!(interaction_terminal_candidate_matches_event(
            &modern_candidate,
            interaction_id,
            &exact_event,
            false,
        ));
    }

    /// A candidate whose call has a dedupe key keeps it through the durable
    /// row (it re-serializes byte-identically under its digest and projects
    /// back to the same core terminal) and pairs only with an event whose
    /// pending call carries the same key. (Unrun until the candidate's
    /// validation.)
    #[test]
    fn keyed_callback_candidate_keeps_its_dedupe_key_and_pairs_only_with_it() {
        let interaction_id = InteractionId(uuid::Uuid::new_v4());
        let args = serde_json::json!({"value": 1});
        let raw_args = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
        let key = meerkat_core::ToolCallDedupeKey::new(
            meerkat_core::RunId::new(),
            2,
            "call-9",
            "external",
            &raw_args,
        )
        .unwrap();
        let candidate = InteractionTerminalCandidate::CallbackPending {
            tool_use_id: Some("call-9".to_string()),
            tool_name: "external".to_string(),
            args: args.clone(),
            dedupe_key: Some(key.clone()),
        };

        let encoded = serde_json::to_vec(&candidate).unwrap();
        let decoded: InteractionTerminalCandidate = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(
            interaction_terminal_payload_digest(&decoded).unwrap(),
            interaction_terminal_payload_digest(&candidate).unwrap(),
        );
        assert!(matches!(
            decoded.core_apply_terminal(),
            Some(meerkat_core::lifecycle::core_executor::CoreApplyTerminal::CallbackPending {
                dedupe_key: Some(ref restored),
                ..
            }) if *restored == key
        ));

        let event = |dedupe_key| AgentEvent::InteractionCallbackPending {
            interaction_id,
            tool_name: "external".to_string(),
            args: args.clone(),
            pending_tool_calls: vec![meerkat_core::error::PendingCallbackToolCall {
                tool_use_id: "call-9".to_string(),
                tool_name: "external".to_string(),
                args: args.clone(),
                settlement_failures: Vec::new(),
                dedupe_key,
            }],
        };
        assert!(interaction_terminal_candidate_matches_event(
            &candidate,
            interaction_id,
            &event(Some(key)),
            false,
        ));
        assert!(!interaction_terminal_candidate_matches_event(
            &candidate,
            interaction_id,
            &event(None),
            false,
        ));
    }

    #[test]
    fn stored_input_state_unknown_versions_still_fail_closed() {
        let mut fixture =
            serde_json::to_value(StoredInputState::new_accepted(InputId::new())).unwrap();
        for rejected in [2, 9] {
            fixture["stored_input_state_version"] = serde_json::json!(rejected);
            let error = serde_json::from_value::<StoredInputState>(fixture.clone())
                .expect_err("unknown historical and future versions must fail closed");
            assert!(error.to_string().contains("expected current 8"));
        }

        // 0.8.10 accepted still-retained v3 input rows lazily, so a supported
        // 0.8.10 deployment may legitimately present that exact row version.
        fixture["stored_input_state_version"] = serde_json::json!(3);
        serde_json::from_value::<StoredInputState>(fixture)
            .expect("released v3 row retained by 0.8.10 remains supported");
    }

    #[test]
    fn stored_input_state_v4_migrates_to_v5_without_inventing_a_completion_receipt() {
        let mut fixture =
            serde_json::to_value(StoredInputState::new_accepted(InputId::new())).unwrap();
        fixture["stored_input_state_version"] = serde_json::json!(4);
        fixture
            .as_object_mut()
            .expect("stored input state fixture is an object")
            .remove("terminal_completion");

        let restored: StoredInputState =
            serde_json::from_value(fixture).expect("0.8.10 v4 input state must migrate");
        assert!(restored.state.terminal_completion.is_none());

        // The migrated row carries no requeue fact, so it is written at the
        // baseline version.
        let migrated = serde_json::to_value(restored).unwrap();
        assert_eq!(
            migrated["stored_input_state_version"],
            meerkat_core::generated::session_persistence_version_authority::stored_input_state_version_for_row(false),
        );

        let mut terminal_fixture =
            serde_json::to_value(StoredInputState::new_accepted(InputId::new())).unwrap();
        terminal_fixture["stored_input_state_version"] = serde_json::json!(4);
        terminal_fixture["current_state"] = serde_json::json!("consumed");
        terminal_fixture["terminal_outcome"] = serde_json::json!({ "outcome_type": "consumed" });
        let restored_terminal: StoredInputState = serde_json::from_value(terminal_fixture)
            .expect("0.8.10 terminal row must retain an explicit evidence-gap marker");
        assert!(restored_terminal.state.terminal_completion_unavailable);
        assert!(matches!(
            input_terminal_completion_outcome(
                std::slice::from_ref(&restored_terminal),
                &restored_terminal.state.input_id,
            ),
            Err(InputTerminalCompletionReadError::MigratedReceiptUnavailable)
        ));
        let migrated_terminal = serde_json::to_value(restored_terminal).unwrap();
        assert_eq!(
            migrated_terminal["terminal_completion_unavailable"],
            serde_json::json!(true)
        );
    }

    #[test]
    fn stored_input_state_rejects_legacy_persisted_input_tags() {
        // Pre-rename `system_generated` / `projected` persisted input tags are
        // retired shapes: a stored row carrying them must fail closed instead
        // of being folded into the canonical `continuation` / `operation` tags.
        let continuation_bundle = StoredInputState {
            state: InputState {
                persisted_input: Some(Input::Continuation(
                    crate::input::ContinuationInput::detached_background_op_completed(),
                )),
                ..InputState::new_accepted(InputId::new())
            },
            seed: InputStateSeed::new_accepted(),
        };
        let mut continuation_json = serde_json::to_value(&continuation_bundle).unwrap();
        continuation_json["persisted_input"]["input_type"] =
            serde_json::Value::String("system_generated".into());
        serde_json::from_value::<StoredInputState>(continuation_json)
            .expect_err("legacy system_generated persisted input tag must be rejected");

        let operation_bundle = StoredInputState {
            state: InputState {
                persisted_input: Some(Input::Operation(crate::input::OperationInput {
                    header: crate::input::InputHeader {
                        ingress_context: None,
                        retained_resume: None,
                        authority_association: None,
                        id: InputId::new(),
                        timestamp: Utc::now(),
                        source: crate::input::InputOrigin::System,
                        durability: crate::input::InputDurability::Derived,
                        visibility: crate::input::InputVisibility::default(),
                        idempotency_key: None,
                        supersession_key: None,
                        correlation_id: None,
                        requester: None,
                    },
                    operation_id: OperationId::new(),
                    event: OpEvent::Cancelled {
                        id: OperationId::new(),
                    },
                })),
                ..InputState::new_accepted(InputId::new())
            },
            seed: InputStateSeed::new_accepted(),
        };
        let mut operation_json = serde_json::to_value(&operation_bundle).unwrap();
        operation_json["persisted_input"]["input_type"] =
            serde_json::Value::String("projected".into());
        serde_json::from_value::<StoredInputState>(operation_json)
            .expect_err("legacy projected persisted input tag must be rejected");
    }

    #[test]
    fn stored_input_state_rejects_legacy_dual_carrier_persisted_input_shape() {
        // The retired persisted prompt shape carried `text` + optional
        // `blocks`; the single typed `content` owner replaced both. A stored
        // row holding the old shape must fail closed.
        let bundle = StoredInputState {
            state: InputState {
                persisted_input: Some(Input::Prompt(crate::input::PromptInput::new("hello", None))),
                ..InputState::new_accepted(InputId::new())
            },
            seed: InputStateSeed::new_accepted(),
        };
        let mut json = serde_json::to_value(&bundle).unwrap();
        let persisted = json["persisted_input"]
            .as_object_mut()
            .expect("persisted_input object");
        persisted.remove("content");
        persisted.insert("text".into(), serde_json::Value::String("hello".into()));
        persisted.insert("blocks".into(), serde_json::Value::Null);
        serde_json::from_value::<StoredInputState>(json)
            .expect_err("legacy text+blocks persisted prompt shape must be rejected");
    }

    #[test]
    fn abandon_reason_serde() {
        for reason in [
            InputAbandonReason::Retired,
            InputAbandonReason::Reset,
            InputAbandonReason::Destroyed,
            InputAbandonReason::Cancelled,
            InputAbandonReason::NeverExecuted,
        ] {
            let json = serde_json::to_value(&reason).unwrap();
            let parsed: InputAbandonReason = serde_json::from_value(json).unwrap();
            assert_eq!(reason, parsed);
        }
    }

    /// The durable wire string a host reads. `never_executed` must not collide
    /// with `cancelled`: an operator cancellation and a run the runtime refused
    /// are different facts, and this row is where a reader tells them apart.
    #[test]
    fn never_executed_is_a_distinct_wire_reason_from_cancelled() {
        assert_eq!(
            serde_json::to_value(InputAbandonReason::NeverExecuted).unwrap(),
            serde_json::Value::String("never_executed".into())
        );
        assert_ne!(
            serde_json::to_value(InputAbandonReason::NeverExecuted).unwrap(),
            serde_json::to_value(InputAbandonReason::Cancelled).unwrap()
        );
    }

    #[test]
    fn terminal_outcome_consumed_serde() {
        let outcome = InputTerminalOutcome::Consumed;
        let json = serde_json::to_value(&outcome).unwrap();
        assert_eq!(json["outcome_type"], "consumed");
        let parsed: InputTerminalOutcome = serde_json::from_value(json).unwrap();
        assert_eq!(outcome, parsed);
    }

    #[test]
    fn terminal_outcome_superseded_serde() {
        let outcome = InputTerminalOutcome::Superseded {
            superseded_by: InputId::new(),
        };
        let json = serde_json::to_value(&outcome).unwrap();
        assert_eq!(json["outcome_type"], "superseded");
        let parsed: InputTerminalOutcome = serde_json::from_value(json).unwrap();
        assert!(matches!(parsed, InputTerminalOutcome::Superseded { .. }));
    }

    #[test]
    fn terminal_outcome_abandoned_serde() {
        let outcome = InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::Retired,
        };
        let json = serde_json::to_value(&outcome).unwrap();
        let parsed: InputTerminalOutcome = serde_json::from_value(json).unwrap();
        assert!(matches!(
            parsed,
            InputTerminalOutcome::Abandoned {
                reason: InputAbandonReason::Retired,
            }
        ));
    }

    #[test]
    fn callback_batch_candidate_accepts_abandoned_projection_on_finalization_failure() {
        let interaction_id = InteractionId(uuid::Uuid::new_v4());
        let candidate = InteractionTerminalCandidate::CallbackBatchPending {
            pending_tool_calls: vec![meerkat_core::error::PendingCallbackToolCall {
                tool_use_id: "call-1".to_string(),
                tool_name: "external".to_string(),
                args: serde_json::json!({"value": 1}),
                settlement_failures: Vec::new(),
                dedupe_key: None,
            }],
        };
        let event = AgentEvent::InteractionFailed {
            interaction_id,
            reason: meerkat_core::event::InteractionFailureReason::abandoned(
                "terminal publication failed",
            ),
        };

        assert!(interaction_terminal_candidate_matches_event(
            &candidate,
            interaction_id,
            &event,
            true,
        ));
    }

    #[test]
    fn reconstruction_source_serde() {
        let sources = vec![
            ReconstructionSource::Projection {
                rule_id: "rule-1".into(),
                source_event_id: "evt-1".into(),
            },
            ReconstructionSource::Coalescing {
                source_input_ids: vec![InputId::new(), InputId::new()],
            },
        ];
        for source in sources {
            let json = serde_json::to_value(&source).unwrap();
            assert!(json["source_type"].is_string());
            let parsed: ReconstructionSource = serde_json::from_value(json).unwrap();
            let _ = parsed;
        }
    }

    #[test]
    fn input_state_event_serde() {
        let event = InputStateEvent {
            timestamp: Utc::now(),
            state: InputLifecycleState::Queued,
            detail: Some("queued for processing".into()),
        };
        let json = serde_json::to_value(&event).unwrap();
        let parsed: InputStateEvent = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.state, InputLifecycleState::Queued);
    }
}
