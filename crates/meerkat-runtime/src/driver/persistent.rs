//! PersistentRuntimeDriver — wraps EphemeralRuntimeDriver + RuntimeStore.
//!
//! Provides durable-before-ack guarantee: InputState is persisted via
//! RuntimeStore BEFORE returning AcceptOutcome. Delegates state machine
//! logic to the ephemeral driver.

use std::sync::Arc;
use std::sync::RwLock as StdRwLock;

use meerkat_core::BlobStore;
use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
use meerkat_core::lifecycle::{InputId, RunBoundaryReceipt, RunId};

use crate::accept::AcceptOutcome;
use crate::identifiers::LogicalRuntimeId;
use crate::input::{Input, externalize_input_images};
use crate::input_state::{
    InputAbandonReason, InputLifecycleState, InputState, InputStatePersistenceRecord,
    InputStateSeed, StoredInputState,
};
use crate::runtime_event::RuntimeEventEnvelope;
use crate::runtime_state::RuntimeState;
use crate::store::{
    FencedInputStateBatchCasOutcome, InputStateBatchCasImplementationProfile,
    InputStateBatchCasOutcome, MachineLifecycleCommit, PreparedHeadCanonicalProvisionalPromotion,
    PreparedRuntimeSessionCommit, PreparedRuntimeSessionCommitResult,
    PreparedWholeBlobProvisionalPromotion, RecoveryInputStateMutation,
    RuntimeSessionPersistenceProfile, RuntimeStore, RuntimeStoreError, RuntimeStoreWriteFence,
};
use crate::traits::{DestroyReport, RecoveryReport, RuntimeDriver, RuntimeDriverError};

use super::ephemeral::{
    CommittedAuditArchive, EphemeralDriverRollbackSnapshot, EphemeralRuntimeDriver,
    SharedIngressDslAuthority,
};

/// What stopped the archive that follows a native commit which made rows
/// terminal ([`PersistentRuntimeDriver::archive_terminal_inputs_with_staged_audit`]).
enum TerminalArchiveFailure {
    /// The commit of the rows' staged audit records failed or was refused.
    AuditCommit(RuntimeDriverError),
    /// The archive itself failed.
    Archive(RuntimeDriverError),
}

impl TerminalArchiveFailure {
    fn into_error(self) -> RuntimeDriverError {
        match self {
            Self::AuditCommit(error) | Self::Archive(error) => error,
        }
    }
}

/// Persistent runtime driver — durable InputState via RuntimeStore.
pub struct PersistentRuntimeDriver {
    /// Underlying ephemeral driver for state machine logic.
    inner: EphemeralRuntimeDriver,
    /// Durable store for InputState + receipts.
    store: Arc<dyn RuntimeStore>,
    /// Blob store used to externalize durable input payloads.
    blob_store: Arc<dyn BlobStore>,
    /// Runtime ID for store operations.
    runtime_id: LogicalRuntimeId,
    /// Shared session-entry durability gate. Production registration always
    /// supplies this handle; direct constructor users retain compatibility
    /// rollback behavior but cannot participate in fail-stop rehydration.
    durability_health: Option<crate::meerkat_machine::DurabilityHealthHandle>,
    // Retain the machine's exact backend lifetime claim, or this direct
    // driver's independently acquired ordinary claim.
    execution_custody: Result<
        Option<Arc<crate::store::RuntimeStoreExecutionClaim>>,
        crate::store::RuntimeStoreExecutionCustodyError,
    >,
    /// Exact durable writer epoch retained from conditional registration.
    ///
    /// Multi-writer stores never consume this capability. An
    /// `ExclusiveWriterFenced` store must validate this same guard inside each
    /// complete exact-batch write.
    input_state_write_fence: Option<Arc<dyn RuntimeStoreWriteFence>>,
    /// Test-only fault injection: forces the input-state snapshot step of
    /// [`Self::commit_lifecycle_with_rollback`] to fail so tests can pin the
    /// checkpoint-restore contract for that arm.
    #[cfg(test)]
    pub(crate) force_input_snapshot_failure_for_test: bool,
    /// Test-only fault injection: fails the archival that follows the durable
    /// commit of the next [`Self::abandon_queued_input`], so tests can pin
    /// what a caller does with an abandonment that may have committed before
    /// a later step failed.
    #[cfg(test)]
    pub(crate) force_queued_abandon_archive_failure_for_test: bool,
    /// Test-only failure: the next archival of terminal inputs that follows
    /// a durable commit of this driver fails
    /// ([`Self::archive_archivable_terminal_inputs_with_staged_audit`]).
    /// Tests use it to pin what an end does when a step after its commit
    /// fails.
    #[cfg(test)]
    pub(crate) force_lifecycle_archive_failure_for_test: bool,
    /// Test-only staging: the next [`Self::abandon_queued_input`] first steps
    /// its input out of the queue (applied, with no run), so the machine
    /// answers that the input is not queued to a caller that read it as
    /// queued under the same hold of this driver. No production path can
    /// step an input between that read and the abandon; tests use this to
    /// pin what a caller does with the machine's answer.
    #[cfg(test)]
    pub(crate) step_input_out_of_queue_before_next_abandon_for_test: bool,
    /// Test-only typed pause just before an admission's durable commit: the
    /// driver signals the first half, then waits for the second.
    #[cfg(test)]
    pub(crate) admission_commit_gate_for_test: Option<(
        crate::tokio::sync::oneshot::Sender<()>,
        crate::tokio::sync::oneshot::Receiver<()>,
    )>,
}

enum PreparedProvisionalPromotion {
    WholeBlob(PreparedWholeBlobProvisionalPromotion),
    HeadCanonical(PreparedHeadCanonicalProvisionalPromotion),
}

#[must_use = "prepared unstageable-input resolution must be committed or explicitly aborted"]
pub(crate) struct PreparedUnstageableQueuedResolution {
    checkpoint: Option<EphemeralDriverRollbackSnapshot>,
    changed_input_ids: Vec<InputId>,
    abandoned_input_ids: Vec<InputId>,
    cancellation_guard:
        Option<crate::meerkat_machine::driver::PersistentTerminalTransitionCancellationGuard>,
}

impl PreparedUnstageableQueuedResolution {
    pub(crate) fn abandoned_input_ids(&self) -> &[InputId] {
        &self.abandoned_input_ids
    }

    fn disarm(&mut self) {
        if let Some(mut guard) = self.cancellation_guard.take() {
            guard.disarm();
        }
    }
}

/// Row sha256 token of exact WholeBlob bytes, hashed on the blocking pool
/// rather than on an async worker (inline on wasm32, which has no blocking
/// pool).
async fn whole_blob_row_sha256_off_worker(
    bytes: Arc<Vec<u8>>,
) -> Result<String, RuntimeDriverError> {
    fn token(bytes: &[u8]) -> String {
        use sha2::Digest as _;
        format!("row-sha256:{:x}", sha2::Sha256::digest(bytes))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::tokio::task::spawn_blocking(move || token(bytes.as_slice()))
            .await
            .map_err(|error| {
                RuntimeDriverError::Internal(format!("WholeBlob row digest task failed: {error}"))
            })
    }
    #[cfg(target_arch = "wasm32")]
    {
        Ok(token(bytes.as_slice()))
    }
}

/// The failure of a cold recovery's input write, for the start that asked
/// for it. A store failure is tried again later (the store may be busy or
/// briefly unavailable), with one exception: a delete the store refuses for
/// a row it keeps ([`crate::store::RuntimeStoreError::RecoveryInputDeleteRefused`]).
/// Trying again cannot clear that: the same row is refused every time. The
/// recovery's own classification never produces such a delete, so it is
/// durable recovery state that cannot be replayed through the runtime's
/// authority, and the start fails closed with the row and the reason named.
fn recovery_input_write_error(
    context: &str,
    error: crate::store::RuntimeStoreError,
) -> RuntimeDriverError {
    match error {
        refused @ crate::store::RuntimeStoreError::RecoveryInputDeleteRefused { .. } => {
            RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "cold recovery asked the store to delete an input row the store keeps: \
                     {refused}"
                ),
            }
        }
        other => RuntimeDriverError::RecoveryBackoff {
            reason: format!("{context}: {other}"),
        },
    }
}

impl PersistentRuntimeDriver {
    fn prepare_provisional_promotion(
        &self,
        checkpoint: &meerkat_core::RunCheckpointReceipt,
        receipt: &RunBoundaryReceipt,
        owner_session_id: &meerkat_core::types::SessionId,
    ) -> Result<PreparedProvisionalPromotion, RuntimeStoreError> {
        if checkpoint.session_id() != owner_session_id {
            return Err(RuntimeStoreError::SessionKeyMismatch {
                expected: checkpoint.session_id().clone(),
                actual: owner_session_id.clone(),
            });
        }
        if checkpoint.run_id() != &receipt.run_id {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: self.runtime_id.to_string(),
                detail: "provisional promotion receipt run differs from terminal boundary run"
                    .to_string(),
            });
        }
        match self.store.session_persistence_profile() {
            RuntimeSessionPersistenceProfile::WholeBlobV1 if checkpoint.whole_blob().is_some() => {
                PreparedWholeBlobProvisionalPromotion::prepare(checkpoint.clone(), &receipt.run_id)
                    .map(PreparedProvisionalPromotion::WholeBlob)
            }
            RuntimeSessionPersistenceProfile::HeadCanonicalV1
                if checkpoint.head_canonical().is_some() =>
            {
                PreparedHeadCanonicalProvisionalPromotion::prepare(
                    checkpoint.clone(),
                    &receipt.run_id,
                )
                .map(PreparedProvisionalPromotion::HeadCanonical)
            }
            profile => Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: self.runtime_id.to_string(),
                detail: format!(
                    "provisional promotion receipt profile {checkpoint:?} cannot commit through {profile}"
                ),
            }),
        }
    }

    fn prepare_success_boundary(
        &self,
        session: Option<BoundSessionCommit>,
        receipt: RunBoundaryReceipt,
        input_updates: Vec<InputStatePersistenceRecord>,
        owner_session_id: meerkat_core::types::SessionId,
    ) -> Result<PreparedRuntimeSessionCommit, RuntimeStoreError> {
        let Some(session) = session else {
            return Ok(PreparedRuntimeSessionCommit::success(
                None,
                receipt,
                input_updates,
                Some(owner_session_id),
            ));
        };
        let Some(checkpoint_receipt) = session.provisional_promotion_receipt().cloned() else {
            return Ok(PreparedRuntimeSessionCommit::success(
                Some(session),
                receipt,
                input_updates,
                Some(owner_session_id),
            ));
        };
        match self.prepare_provisional_promotion(
            &checkpoint_receipt,
            &receipt,
            &owner_session_id,
        )? {
            PreparedProvisionalPromotion::WholeBlob(promotion) => {
                PreparedRuntimeSessionCommit::promote_whole_blob_success(
                    promotion,
                    receipt,
                    input_updates,
                    owner_session_id,
                )
            }
            PreparedProvisionalPromotion::HeadCanonical(promotion) => {
                PreparedRuntimeSessionCommit::promote_head_canonical_success(
                    promotion.with_deferred_transcript_retirement(
                        session.deferred_transcript_retirement(),
                    ),
                    receipt,
                    input_updates,
                    owner_session_id,
                )
            }
        }
    }

    fn prepare_machine_terminal_boundary(
        &self,
        session: BoundSessionCommit,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        owner_session_id: meerkat_core::types::SessionId,
    ) -> Result<PreparedRuntimeSessionCommit, RuntimeStoreError> {
        let Some(checkpoint_receipt) = session.provisional_promotion_receipt().cloned() else {
            return Ok(PreparedRuntimeSessionCommit::machine_terminal(
                session,
                receipt,
                machine_lifecycle,
                input_updates,
                owner_session_id,
            ));
        };
        match self.prepare_provisional_promotion(
            &checkpoint_receipt,
            &receipt,
            &owner_session_id,
        )? {
            PreparedProvisionalPromotion::WholeBlob(promotion) => {
                PreparedRuntimeSessionCommit::promote_whole_blob_machine_terminal(
                    promotion,
                    receipt,
                    machine_lifecycle,
                    input_updates,
                    owner_session_id,
                )
            }
            PreparedProvisionalPromotion::HeadCanonical(promotion) => {
                PreparedRuntimeSessionCommit::promote_head_canonical_machine_terminal(
                    promotion.with_deferred_transcript_retirement(
                        session.deferred_transcript_retirement(),
                    ),
                    receipt,
                    machine_lifecycle,
                    input_updates,
                    owner_session_id,
                )
            }
        }
    }

    async fn recover_and_prepare_input_mutations(
        &mut self,
        recovered_unregister_progress: Option<&crate::store::MachineUnregisterProgressSnapshot>,
        resumable_run: Option<&crate::recovery::ResumableRunObservation>,
    ) -> Result<
        (
            RecoveryReport,
            crate::store::RecoveryInputSetRevision,
            Vec<RecoveryInputStateMutation>,
        ),
        RuntimeDriverError,
    > {
        let snapshot = self
            .store
            .load_input_states_with_versions(&self.runtime_id)
            .await
            .map_err(|error| match error {
                crate::store::RuntimeStoreError::Unsupported(reason) => {
                    RuntimeDriverError::RecoveryRepairBlocked {
                        evidence_digest: None,
                        reason: format!(
                            "runtime store cannot produce an exact recovery input-set witness: \
                             {reason}"
                        ),
                    }
                }
                other => RuntimeDriverError::RecoveryBackoff {
                    reason: format!("failed to observe durable inputs for recovery: {other}"),
                },
            })?;
        if snapshot.runtime_id() != &self.runtime_id {
            return Err(RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "runtime store prepared recovery input-set evidence for `{}` while \
                     recovering `{}`",
                    snapshot.runtime_id(),
                    self.runtime_id
                ),
            });
        }
        let (rows, input_set_revision, exact_set_token) = snapshot.into_parts();
        let mut observed = Vec::with_capacity(rows.len());
        let mut exact_observations = Vec::with_capacity(rows.len());
        for (bundle, row_digest) in rows {
            // A row of the nonterminal set is unfinished work, never a
            // pending terminal carrier.
            let disposition =
                crate::meerkat_machine::driver::machine_classify_recovered_input_durability(
                    &bundle.state,
                    false,
                )?;
            exact_observations.push((bundle.state.input_id.clone(), row_digest, disposition));
            observed.push(bundle);
        }
        // Terminal rows are outside the recovery nonterminal set by design,
        // but unfinished completion/publication carriers must still be
        // rehydrated so their exact durable saga can converge after restart.
        // The store-owned input-set revision advances for every input-row
        // mutation, including these terminal rows, so the final recovery CAS
        // still fences this second indexed observation without hashing or
        // rescanning historical terminal rows.
        //
        // Every row of this observation is a pending terminal carrier: the
        // generated durability classification is told so and keeps it
        // whatever its durability, so the store's pending terminal owners
        // and the recovered driver agree and a batch one run consumed is
        // never split.
        let pending_terminal = self.durable_pending_terminal_input_states().await?;
        let mut observed_ids = observed
            .iter()
            .map(|stored| stored.state.input_id.clone())
            .collect::<std::collections::HashSet<_>>();
        let mut pending_terminal_carriers =
            std::collections::HashSet::with_capacity(pending_terminal.len());
        for stored in pending_terminal {
            if !observed_ids.insert(stored.state.input_id.clone()) {
                return Err(RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "input {} appeared in both nonterminal recovery and pending-terminal \
                         observations",
                        stored.state.input_id
                    ),
                });
            }
            pending_terminal_carriers.insert(stored.state.input_id.clone());
            observed.push(stored);
        }

        let report = crate::meerkat_machine::machine_recover_persistent_inputs_from_observed(
            self.store.as_ref(),
            &self.runtime_id,
            &mut self.inner,
            observed,
            &pending_terminal_carriers,
            recovered_unregister_progress,
            resumable_run,
        )
        .await?;

        let mut mutations = Vec::with_capacity(exact_observations.len());
        for (input_id, row_digest, disposition) in exact_observations {
            if matches!(
                disposition,
                crate::meerkat_machine::dsl::RecoveredInputRecoveryDisposition::Discard
            ) {
                mutations.push(
                    RecoveryInputStateMutation::delete(input_id, row_digest).map_err(|error| {
                        RuntimeDriverError::RecoveryCorruption {
                            reason: format!(
                                "machine-authorized recovery delete lost its exact row witness: \
                                 {error}"
                            ),
                        }
                    })?,
                );
                continue;
            }

            let record = self
                .inner
                .authorized_stored_input_state(&input_id)?
                .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "recovered durable input {input_id} is absent from machine authority"
                    ),
                })?
                .with_expected_row_digest(row_digest);
            mutations.push(RecoveryInputStateMutation::Upsert(record));
        }
        tracing::debug!(
            runtime_id = %self.runtime_id,
            recovery_input_set_token = %exact_set_token,
            recovery_input_mutations = mutations.len(),
            "prepared exact revision-fenced cold input recovery"
        );
        Ok((report, input_set_revision, mutations))
    }

    /// Recover durable input work into this driver's live authority.
    ///
    /// `resumable_run` is the registration's observation of a continuable
    /// durable tail (`crate::recovery::observe_resumable_run`): the run its
    /// cursor names is marked resumable before any input is normalized, and
    /// the inputs the cursor keeps bound stay Staged or Applied instead of
    /// requeueing. `None` recovers every input as today.
    pub(crate) async fn recover_inputs_after_runtime_authority(
        &mut self,
        recovered_unregister_progress: Option<&crate::store::MachineUnregisterProgressSnapshot>,
        resumable_run: Option<&crate::recovery::ResumableRunObservation>,
    ) -> Result<RecoveryReport, RuntimeDriverError> {
        match self.store.input_state_batch_cas_implementation_profile() {
            InputStateBatchCasImplementationProfile::MultiWriter => {}
            InputStateBatchCasImplementationProfile::ExclusiveWriterFenced => {
                return Err(RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: "exclusive-writer input recovery requires conditional registration \
                             with a durable write fence"
                        .to_string(),
                });
            }
            InputStateBatchCasImplementationProfile::Unsupported => {
                return Err(RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: "runtime store does not implement exact input-state batch CAS"
                        .to_string(),
                });
            }
        }

        let (report, input_set_revision, mutations) = self
            .recover_and_prepare_input_mutations(recovered_unregister_progress, resumable_run)
            .await?;

        match self
            .store
            .compare_and_swap_recovery_input_states_atomically(
                &self.runtime_id,
                input_set_revision,
                &mutations,
            )
            .await
            .map_err(|error| {
                recovery_input_write_error("recovered input exact-batch CAS failed", error)
            })? {
            InputStateBatchCasOutcome::Swapped => Ok(report),
            InputStateBatchCasOutcome::Stale => Err(RuntimeDriverError::RecoveryBackoff {
                reason: "durable input state changed while cold recovery was preparing".to_string(),
            }),
        }
    }

    /// Recover durable input work and publish the normalized target image only
    /// while both the original input rows and the caller's external authority
    /// fence remain current. A store failure of that write is classified by
    /// [`recovery_input_write_error`].
    pub(crate) async fn recover_inputs_after_runtime_authority_with_fence(
        &mut self,
        recovered_unregister_progress: Option<&crate::store::MachineUnregisterProgressSnapshot>,
        write_fence: Arc<dyn RuntimeStoreWriteFence>,
        resumable_run: Option<&crate::recovery::ResumableRunObservation>,
    ) -> Result<RecoveryReport, RuntimeDriverError> {
        let (report, input_set_revision, mutations) = self
            .recover_and_prepare_input_mutations(recovered_unregister_progress, resumable_run)
            .await?;

        match self.store.input_state_batch_cas_implementation_profile() {
            InputStateBatchCasImplementationProfile::MultiWriter => {
                match self
                    .store
                    .compare_and_swap_recovery_input_states_atomically(
                        &self.runtime_id,
                        input_set_revision,
                        &mutations,
                    )
                    .await
                    .map_err(|error| {
                        recovery_input_write_error("recovered input exact-batch CAS failed", error)
                    })? {
                    InputStateBatchCasOutcome::Swapped => Ok(report),
                    InputStateBatchCasOutcome::Stale => Err(RuntimeDriverError::RecoveryBackoff {
                        reason: "durable input state changed while cold recovery was preparing"
                            .to_string(),
                    }),
                }
            }
            InputStateBatchCasImplementationProfile::ExclusiveWriterFenced => {
                match self
                    .store
                    .compare_and_swap_recovery_input_states_atomically_with_fence(
                        &self.runtime_id,
                        input_set_revision,
                        &mutations,
                        write_fence,
                    )
                    .await
                    .map_err(|error| match error {
                        crate::store::RuntimeStoreError::Unsupported(reason) => {
                            RuntimeDriverError::RecoveryRepairBlocked {
                                evidence_digest: None,
                                reason: format!(
                                    "runtime store lacks fenced input recovery capability: {reason}"
                                ),
                            }
                        }
                        other => recovery_input_write_error(
                            "fenced recovered input persistence failed",
                            other,
                        ),
                    })? {
                    FencedInputStateBatchCasOutcome::Swapped => Ok(report),
                    FencedInputStateBatchCasOutcome::Stale => {
                        Err(RuntimeDriverError::StaleAuthority {
                            reason: "durable input state changed while cold recovery was preparing"
                                .to_string(),
                        })
                    }
                    FencedInputStateBatchCasOutcome::FenceConflict { reason } => {
                        Err(RuntimeDriverError::StaleAuthority { reason })
                    }
                    FencedInputStateBatchCasOutcome::FenceBackoff { reason } => {
                        Err(RuntimeDriverError::RecoveryBackoff { reason })
                    }
                }
            }
            InputStateBatchCasImplementationProfile::Unsupported => {
                Err(RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: "runtime store does not implement exact input-state batch CAS"
                        .to_string(),
                })
            }
        }
    }

    /// Create a new persistent runtime driver.
    pub fn new(
        runtime_id: LogicalRuntimeId,
        store: Arc<dyn RuntimeStore>,
        blob_store: Arc<dyn BlobStore>,
    ) -> Self {
        Self::new_with_control(
            runtime_id,
            store,
            blob_store,
            Arc::new(StdRwLock::new(
                crate::driver::ephemeral::RuntimeControlProjection::default(),
            )),
            crate::driver::ephemeral::new_ingress_dsl_authority(),
            // A driver built outside a session entry counts for itself.
            crate::session_quiescence::SessionQuiescenceCounter::new(),
        )
    }

    pub(crate) fn new_with_control(
        runtime_id: LogicalRuntimeId,
        store: Arc<dyn RuntimeStore>,
        blob_store: Arc<dyn BlobStore>,
        control: Arc<StdRwLock<crate::driver::ephemeral::RuntimeControlProjection>>,
        dsl: SharedIngressDslAuthority,
        quiescence: crate::session_quiescence::SessionQuiescenceCounter,
    ) -> Self {
        let execution_custody = store
            .execution_custody()
            .map(|owner| owner.try_acquire_shared().map(Arc::new))
            .transpose();
        let mut inner = EphemeralRuntimeDriver::new_with_control_and_dsl(
            runtime_id.clone(),
            control,
            dsl,
            quiescence,
        );
        inner.set_durable_replay_authority();
        inner.set_consent_scope_domain(store.hosting_capability().domain_ref());
        Self {
            inner,
            store,
            blob_store,
            runtime_id,
            execution_custody,
            durability_health: None,
            input_state_write_fence: None,
            #[cfg(test)]
            force_input_snapshot_failure_for_test: false,
            #[cfg(test)]
            force_queued_abandon_archive_failure_for_test: false,
            #[cfg(test)]
            force_lifecycle_archive_failure_for_test: false,
            #[cfg(test)]
            step_input_out_of_queue_before_next_abandon_for_test: false,
            #[cfg(test)]
            admission_commit_gate_for_test: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn new_with_control_and_durability_health(
        runtime_id: LogicalRuntimeId,
        store: Arc<dyn RuntimeStore>,
        blob_store: Arc<dyn BlobStore>,
        control: Arc<StdRwLock<crate::driver::ephemeral::RuntimeControlProjection>>,
        dsl: SharedIngressDslAuthority,
        durability_health: crate::meerkat_machine::DurabilityHealthHandle,
    ) -> Self {
        let custody = store
            .execution_custody()
            .map(|owner| owner.try_acquire_shared().map(Arc::new))
            .transpose();
        Self::new_with_control_health_and_execution_custody(
            runtime_id,
            store,
            blob_store,
            control,
            dsl,
            // A driver built outside a session entry counts for itself.
            crate::session_quiescence::SessionQuiescenceCounter::new(),
            durability_health,
            custody,
        )
    }

    /// `quiescence` is the counter created with `dsl`: the session entry's
    /// own for a session's driver.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_with_control_health_and_execution_custody(
        runtime_id: LogicalRuntimeId,
        store: Arc<dyn RuntimeStore>,
        blob_store: Arc<dyn BlobStore>,
        control: Arc<StdRwLock<crate::driver::ephemeral::RuntimeControlProjection>>,
        dsl: SharedIngressDslAuthority,
        quiescence: crate::session_quiescence::SessionQuiescenceCounter,
        durability_health: crate::meerkat_machine::DurabilityHealthHandle,
        execution_custody: Result<
            Option<Arc<crate::store::RuntimeStoreExecutionClaim>>,
            crate::store::RuntimeStoreExecutionCustodyError,
        >,
    ) -> Self {
        let mut inner = EphemeralRuntimeDriver::new_with_control_and_dsl(
            runtime_id.clone(),
            control,
            dsl,
            quiescence,
        );
        inner.set_work_durability_health(durability_health.clone());
        inner.set_durable_replay_authority();
        inner.set_consent_scope_domain(store.hosting_capability().domain_ref());
        Self {
            inner,
            execution_custody,
            store,
            blob_store,
            runtime_id,
            durability_health: Some(durability_health),
            input_state_write_fence: None,
            #[cfg(test)]
            force_input_snapshot_failure_for_test: false,
            #[cfg(test)]
            force_queued_abandon_archive_failure_for_test: false,
            #[cfg(test)]
            force_lifecycle_archive_failure_for_test: false,
            #[cfg(test)]
            step_input_out_of_queue_before_next_abandon_for_test: false,
            #[cfg(test)]
            admission_commit_gate_for_test: None,
        }
    }

    pub(crate) fn set_input_state_write_fence(
        &mut self,
        write_fence: Arc<dyn RuntimeStoreWriteFence>,
    ) {
        self.input_state_write_fence = Some(write_fence);
    }

    /// Give this driver the blob store of its session: the store the
    /// session's owner resolved from the session's member binding
    /// ([`meerkat_core::blob_store_of_member`]), which is the one the
    /// session's agent reads its inputs' images back from. Until it is
    /// given one the driver keeps the store it was made with, its machine's.
    pub(crate) fn bind_blob_store(&mut self, blob_store: Arc<dyn BlobStore>) {
        self.blob_store = blob_store;
    }

    pub(crate) fn require_durability_ready(&self) -> Result<(), RuntimeDriverError> {
        self.execution_custody
            .as_ref()
            .map_err(|error| crate::meerkat_machine::execution_custody_error(*error))?;
        match self.durability_health.as_ref() {
            Some(health) => health.require_ready().map_err(|required| {
                RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: required.to_string(),
                }
            }),
            None => Ok(()),
        }
    }

    /// Whether the session was marked as needing a durability reload while
    /// a write of this driver is in flight. A write starts only on a ready
    /// session, and while it runs it holds the session's gate and this
    /// driver, so the one mark that can appear is its own commit outcome
    /// deadline passing: the caller was answered then.
    fn marked_while_writing(&self) -> bool {
        self.durability_health
            .as_ref()
            .is_some_and(|health| health.require_ready().is_err())
    }

    /// Clone the shared fail-closed handle for a cancellation guard that must
    /// outlive a borrow of this driver across an async durable commit.
    pub(crate) fn durability_health_handle(
        &self,
    ) -> Option<crate::meerkat_machine::DurabilityHealthHandle> {
        self.durability_health.clone()
    }

    /// The store's declared commit outcome deadline with this shell's
    /// durability health, for the runtime loop that commits through it.
    pub(crate) fn runtime_loop_commit_deadline(
        &self,
    ) -> Option<crate::runtime_loop::RuntimeLoopCommitDeadline> {
        let durability_health = self.durability_health.clone()?;
        let deadline = self.store.commit_outcome_deadline()?;
        Some(crate::runtime_loop::RuntimeLoopCommitDeadline::new(
            deadline,
            durability_health,
        ))
    }

    /// Degrade this production persistent shell after a transition or durable
    /// commit can no longer be reconciled in place. The shared session gate
    /// retains the first failure and refuses every later ordinary mutation
    /// until registration cold-loads a fresh driver.
    pub(crate) fn mark_durability_reload_required(
        &self,
        operation: &'static str,
        reason: impl Into<String>,
    ) -> RuntimeDriverError {
        let reason = reason.into();
        if let Some(health) = self.durability_health.as_ref() {
            health.mark_reload_required(operation, reason.clone());
            RuntimeDriverError::RecoveryRepairBlocked {
                evidence_digest: None,
                reason: format!(
                    "durable state may differ from the live runtime after `{operation}`; \
                     registration-authorized cold reload is required: {reason}"
                ),
            }
        } else {
            RuntimeDriverError::Internal(reason)
        }
    }

    /// [`Self::mark_durability_reload_required`] for a failure that followed
    /// the durable commit of an end of the session: the archival of the
    /// inputs that end swept. Its callers are the destroy
    /// (`destroy_terminal_archive`), the stop of the runtime and the
    /// unregister of the session, which share one archival
    /// (`stop_terminal_archive`), and the committing abandonment
    /// (`abandon_pending_inputs_archive`), which serves a retire of a
    /// runtime with no loop attached, the sweep of a retired runtime, the
    /// sweep an executor attachment makes of the attachment it replaces,
    /// the abandonment of a recovered predecessor's inputs, and a
    /// predecessor settlement's abandonment with its terminal rows. The
    /// end is in the store, so a
    /// shell that was a verified image until then degrades to the state that
    /// still lets the answers it owes for peer inputs be claimed and sent
    /// (`DurabilityHealthState::ReloadRequiredAfterCommittedEnd`);
    /// one that was degraded already stays as it was.
    fn committed_end_failure(
        &self,
        operation: &'static str,
        reason: impl Into<String>,
    ) -> RuntimeDriverError {
        let reason = reason.into();
        if let Some(health) = self.durability_health.as_ref() {
            health.mark_reload_required_after_committed_end(operation, reason.clone());
            RuntimeDriverError::RecoveryRepairBlocked {
                evidence_digest: None,
                reason: format!(
                    "durable state may differ from the live runtime after `{operation}`; \
                     registration-authorized cold reload is required: {reason}"
                ),
            }
        } else {
            RuntimeDriverError::Internal(reason)
        }
    }

    fn persistence_rollback_checkpoint(&self) -> Option<EphemeralDriverRollbackSnapshot> {
        self.durability_health
            .is_none()
            .then(|| self.inner.rollback_snapshot())
    }

    fn restore_compatibility_checkpoint(
        &mut self,
        checkpoint: Option<EphemeralDriverRollbackSnapshot>,
    ) {
        if let Some(checkpoint) = checkpoint {
            self.inner.restore_rollback_snapshot(checkpoint);
        }
    }

    fn post_transition_failure(
        &mut self,
        checkpoint: Option<EphemeralDriverRollbackSnapshot>,
        operation: &'static str,
        reason: impl Into<String>,
    ) -> RuntimeDriverError {
        let reason = reason.into();
        if self.durability_health.is_some() {
            self.mark_durability_reload_required(operation, reason)
        } else {
            self.restore_compatibility_checkpoint(checkpoint);
            RuntimeDriverError::Internal(reason)
        }
    }

    pub(crate) fn input_state_batch_cas_implementation_profile(
        &self,
    ) -> InputStateBatchCasImplementationProfile {
        self.store.input_state_batch_cas_implementation_profile()
    }

    pub(crate) fn input_state_write_fence(&self) -> Option<Arc<dyn RuntimeStoreWriteFence>> {
        self.input_state_write_fence.clone()
    }

    async fn durable_idempotency_duplicate(
        &self,
        input: &Input,
        operator_notice: Option<crate::input::OperatorNoticeMark>,
        replay_policy: crate::accept::InputReplayPolicy,
    ) -> Result<Option<(InputId, InputStateSeed)>, RuntimeDriverError> {
        use crate::input_authority::NativeReplayLookup;
        // The durable lookup runs before authentication, so the installed host
        // learns whether this is a first authentication or an exact retained
        // replay from the store that actually holds idempotency.
        let qualified_key = crate::input_authority::qualified_idempotency_key(input)?;
        // A governed input whose id names a row the store already holds under
        // another qualified key is a replay conflict, whatever phase that row
        // reached. A governed peer delivery keeps one id across every
        // redelivery (`crate::input_authority::delivery_input_id`), so a
        // re-bind that changed the requester, target or namespace of an
        // admitted delivery is refused here instead of admitted a second time
        // under a key nothing else indexes. An exact re-bind keeps the key
        // and reaches the ordinary replay lookup below.
        if input.header().authority_association.is_some()
            && let Some(stored) = self
                .store
                .load_input_state(&self.runtime_id, input.id())
                .await
                .map_err(|error| {
                    RuntimeDriverError::Internal(format!(
                        "persistent governed admission could not read its input row: {error}"
                    ))
                })?
            && stored.state.idempotency_key.as_ref() != qualified_key.as_ref()
        {
            return Err(RuntimeDriverError::InputIdempotencyConflict {
                existing_id: stored.state.input_id,
            });
        }
        let Some(key) = qualified_key.as_ref() else {
            self.inner.authenticate_work_with_replay(
                input,
                Some(NativeReplayLookup::FirstAuthentication),
            )?;
            return Ok(None);
        };
        let observation = self
            .store
            .load_input_state_by_idempotency_key(&self.runtime_id, key)
            .await
            .map_err(|error| match error {
                crate::store::RuntimeStoreError::Unsupported(reason) => {
                    RuntimeDriverError::RecoveryRepairBlocked {
                        evidence_digest: None,
                        reason: format!(
                            "persistent idempotency admission requires the exact store-owned \
                             index: {reason}"
                        ),
                    }
                }
                error @ crate::store::RuntimeStoreError::InputIdempotencyIndexUncertain {
                    ..
                } => RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: format!(
                        "persistent idempotency admission found durable index corruption: {error}"
                    ),
                },
                other => RuntimeDriverError::Internal(format!(
                    "persistent idempotency admission lookup failed: {other}"
                )),
            })?;
        let Some(observation) = observation else {
            self.inner.authenticate_work_with_replay(
                input,
                Some(NativeReplayLookup::FirstAuthentication),
            )?;
            return Ok(None);
        };
        let (stored, _exact_row_digest) = observation.into_parts();
        if stored.state.idempotency_key.as_ref() != Some(key) {
            return Err(RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "store idempotency index for key `{key}` returned input {} with a different \
                     key",
                    stored.state.input_id
                ),
            });
        }
        crate::input_authority::verify_retained_replay(&stored.state, input)?;
        self.inner.authenticate_work_with_replay(
            input,
            Some(NativeReplayLookup::RetainedReplay {
                existing_id: stored.state.input_id.clone(),
            }),
        )?;
        crate::input_state::PromptReplayIdentity::verify_admission_replay(
            &stored.state,
            input,
            operator_notice,
            replay_policy,
        )?;
        // The store never holds an ephemeral input as bound to its run
        // (`input_rows_for_store_write`), so while this process runs such an
        // input its stored seed is the admission's. The duplicate is told
        // what a status read answers: the live driver's seed.
        let existing_seed = if stored.seed.terminal_outcome.is_none()
            && crate::meerkat_machine::driver::machine_classify_recovered_input_durability(
                &stored.state,
                false,
            )? == crate::meerkat_machine::dsl::RecoveredInputRecoveryDisposition::Discard
        {
            self.inner
                .stored_input_state(&stored.state.input_id)
                .map_or(stored.seed, |live| live.seed)
        } else {
            stored.seed
        };
        Ok(Some((stored.state.input_id, existing_seed)))
    }

    /// Get immutable reference to the inner ephemeral driver.
    pub fn inner_ref(&self) -> &EphemeralRuntimeDriver {
        &self.inner
    }

    pub(crate) fn inner_mut(&mut self) -> &mut EphemeralRuntimeDriver {
        &mut self.inner
    }

    #[cfg(test)]
    pub(crate) async fn compare_and_swap_interaction_terminal_outbox_inputs(
        &self,
        expected: &[StoredInputState],
        input_ids: &[InputId],
    ) -> Result<InputStateBatchCasOutcome, RuntimeDriverError> {
        let mut replacements = Vec::with_capacity(input_ids.len());
        for input_id in input_ids {
            let replacement = self
                .inner
                .authorized_stored_input_state(input_id)?
                .ok_or_else(|| {
                    RuntimeDriverError::Internal(format!(
                        "interaction terminal outbox input {input_id} disappeared before compare-and-swap"
                    ))
                })?;
            replacements.push(replacement);
        }
        self.compare_and_swap_interaction_terminal_outbox_replacements(expected, &replacements)
            .await
    }

    /// The exact CAS of every terminal rewrite of input rows. Each row is
    /// expected as it was last written (`committed_input_row_images`). A
    /// stale outcome gets one more compare, from the replacements as a store
    /// that committed them already holds them after operations staged more
    /// observations (`committed_replacement_images`): such a stored row is
    /// the committed rewrite, so the CAS writes the replacement over it,
    /// which commits those observations. Any other difference stays stale.
    pub(crate) async fn compare_and_swap_interaction_terminal_outbox_replacements(
        &self,
        expected: &[StoredInputState],
        replacements: &[crate::input_state::InputStatePersistenceRecord],
    ) -> Result<InputStateBatchCasOutcome, RuntimeDriverError> {
        self.require_durability_ready()?;
        let expected = self.committed_input_row_images(expected).await?;
        let outcome = self
            .compare_and_swap_input_state_batch(&expected, replacements)
            .await?;
        if outcome != InputStateBatchCasOutcome::Stale {
            return Ok(outcome);
        }
        match self.committed_replacement_images(replacements).await? {
            Some(committed) => {
                self.compare_and_swap_input_state_batch(&committed, replacements)
                    .await
            }
            None => Ok(outcome),
        }
    }

    /// One exact compare-and-swap of input-state rows through the store's
    /// realization profile.
    async fn compare_and_swap_input_state_batch(
        &self,
        expected: &[StoredInputState],
        replacements: &[crate::input_state::InputStatePersistenceRecord],
    ) -> Result<InputStateBatchCasOutcome, RuntimeDriverError> {
        match self.store.input_state_batch_cas_implementation_profile() {
            InputStateBatchCasImplementationProfile::MultiWriter => self
                .store
                .compare_and_swap_input_states_atomically(&self.runtime_id, expected, replacements)
                .await
                .map_err(|error| {
                    self.mark_durability_reload_required(
                        "interaction_terminal_batch_cas",
                        format!(
                            "multi-writer input-state batch compare-and-swap outcome is unknown: \
                             {error}"
                        ),
                    )
                }),
            InputStateBatchCasImplementationProfile::ExclusiveWriterFenced => {
                let write_fence = self.input_state_write_fence.clone().ok_or_else(|| {
                    self.mark_durability_reload_required(
                        "interaction_terminal_batch_cas_fence",
                        "exclusive-writer input-state CAS has no durable registration fence",
                    )
                })?;
                match self
                    .store
                    .compare_and_swap_input_states_atomically_with_fence(
                        &self.runtime_id,
                        expected,
                        replacements,
                        write_fence,
                    )
                    .await
                    .map_err(|error| {
                        self.mark_durability_reload_required(
                            "interaction_terminal_fenced_batch_cas",
                            format!(
                                "fenced input-state batch compare-and-swap outcome is unknown: \
                                 {error}"
                            ),
                        )
                    })? {
                    FencedInputStateBatchCasOutcome::Swapped => {
                        Ok(InputStateBatchCasOutcome::Swapped)
                    }
                    FencedInputStateBatchCasOutcome::Stale => Ok(InputStateBatchCasOutcome::Stale),
                    FencedInputStateBatchCasOutcome::FenceConflict { reason } => Err(self
                        .mark_durability_reload_required(
                            "interaction_terminal_batch_cas_fence_conflict",
                            reason,
                        )),
                    FencedInputStateBatchCasOutcome::FenceBackoff { reason } => {
                        Err(RuntimeDriverError::RecoveryBackoff { reason })
                    }
                }
            }
            InputStateBatchCasImplementationProfile::Unsupported => {
                Err(RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: "runtime store does not implement exact input-state batch CAS"
                        .to_string(),
                })
            }
        }
    }

    /// The exact pre-image of a terminal input-state CAS: each live row as it
    /// was last durably written. A row write freezes the row's authorization
    /// audit; an operation of the row's run can stage a later observation on
    /// the live row, where it waits for the row's next update. The terminal
    /// replacement is that update, frozen from the live row, so it carries the
    /// observation, and the stored row is the live row without it. Each live
    /// row is therefore expected with the audit records its stored row holds
    /// (`InputAuthorizationAudit::committed_image`); the store's exact compare
    /// still refuses every other difference. Each row's live audit is frozen
    /// once, first: the store serializes the pre-image only later, and an
    /// observation staged in between waits for the row's next write like any
    /// other instead of reaching the expected bytes. A row whose snapshot holds
    /// no record cannot be ahead of its stored row and needs no read.
    async fn committed_input_row_images(
        &self,
        live_rows: &[StoredInputState],
    ) -> Result<Vec<StoredInputState>, RuntimeDriverError> {
        let mut images = Vec::with_capacity(live_rows.len());
        for live in live_rows {
            let mut image = live.clone();
            image.state.authorization_audit = live
                .state
                .authorization_audit
                .freeze_for_persistence()
                .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                    reason: error.to_string(),
                })?;
            if !image.state.authorization_audit.is_empty() {
                let stored = self
                    .stored_input_row_for_terminal_cas(&live.state.input_id)
                    .await?;
                if let Some(stored) = stored {
                    image.state.authorization_audit = image
                        .state
                        .authorization_audit
                        .committed_image(&stored.state.authorization_audit)
                        .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                            reason: error.to_string(),
                        })?;
                }
            }
            images.push(image);
        }
        Ok(images)
    }

    /// The replacements of a terminal input-state CAS as a store that
    /// already committed them holds them once operations staged more
    /// observations: each with its audit cut to the stored strict prefix
    /// (the same `InputAuthorizationAudit::committed_image` rule). A caller
    /// dropped after the store committed its CAS leaves the stored rows at
    /// the replacement and the shell at the rows it replaced. The retry
    /// rebuilds the replacement from the shell, so it also carries every
    /// observation staged on the live rows since; the stored row is then
    /// neither the retry's pre-image nor its replacement, only this image of
    /// it. `None` when no stored audit cuts a replacement: the store has
    /// compared each row with its replacement already.
    async fn committed_replacement_images(
        &self,
        replacements: &[crate::input_state::InputStatePersistenceRecord],
    ) -> Result<Option<Vec<StoredInputState>>, RuntimeDriverError> {
        let mut images = Vec::with_capacity(replacements.len());
        let mut cut = false;
        for replacement in replacements {
            let mut image = replacement.clone_stored();
            if !image.state.authorization_audit.is_empty()
                && let Some(stored) = self
                    .stored_input_row_for_terminal_cas(&image.state.input_id)
                    .await?
            {
                let committed = image
                    .state
                    .authorization_audit
                    .committed_image(&stored.state.authorization_audit)
                    .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                        reason: error.to_string(),
                    })?;
                if !committed
                    .has_same_records(&image.state.authorization_audit)
                    .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                        reason: error.to_string(),
                    })?
                {
                    cut = true;
                    image.state.authorization_audit = committed;
                }
            }
            images.push(image);
        }
        Ok(cut.then_some(images))
    }

    /// The stored row of `input_id`, read to choose a terminal input-state
    /// CAS's expected bytes. A failed read changes nothing durable.
    async fn stored_input_row_for_terminal_cas(
        &self,
        input_id: &InputId,
    ) -> Result<Option<StoredInputState>, RuntimeDriverError> {
        self.store
            .load_input_state(&self.runtime_id, input_id)
            .await
            .map_err(|error| RuntimeDriverError::RecoveryBackoff {
                reason: format!(
                    "terminal input compare-and-swap could not read the stored row of input \
                     {input_id}: {error}"
                ),
            })
    }

    /// Release terminal live state after its exact completion/publication CAS
    /// has committed. The ephemeral helper rechecks that every named row is
    /// terminal and carries no open durable obligation; any archive mismatch
    /// degrades the shared shell rather than continuing with split authority.
    /// The audit records operations staged on the rows since their last
    /// write are committed first (`archive_terminal_inputs_with_staged_audit`).
    pub(crate) async fn archive_terminal_inputs_after_durable_obligations(
        &mut self,
        input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        self.require_durability_ready()?;
        let archivable = match self.inner.archivable_terminal_input_ids_in(input_ids) {
            Ok(archivable) if archivable.len() == input_ids.len() => archivable,
            Ok(archivable) => {
                return Err(self.post_transition_failure(
                    None,
                    "terminal_obligation_archive_classification",
                    format!(
                        "only {} of {} exact terminal-obligation inputs were durably quiescent",
                        archivable.len(),
                        input_ids.len()
                    ),
                ));
            }
            Err(error) => {
                return Err(self.post_transition_failure(
                    None,
                    "terminal_obligation_archive_classification",
                    error.to_string(),
                ));
            }
        };
        match self
            .archive_terminal_inputs_with_staged_audit(&archivable)
            .await
        {
            Ok(()) => Ok(()),
            Err(TerminalArchiveFailure::AuditCommit(error)) => Err(error),
            Err(TerminalArchiveFailure::Archive(error)) => Err(self.post_transition_failure(
                None,
                "terminal_obligation_archive",
                error.to_string(),
            )),
        }
    }

    /// [`Self::archive_terminal_inputs_after_durable_obligations`] for rows
    /// whose terminal receipt is durable and realized. The receipt is final,
    /// so the archive cannot fail its caller: a failure, a refused or failed
    /// commit of the rows' staged audit records included, marks this session
    /// for a cold reload with its reason and leaves the rows live and
    /// unarchived until that reload. Nothing more is written, and no row is
    /// archived over a refusal.
    pub(crate) async fn archive_terminal_inputs_after_durable_receipt(
        &mut self,
        input_ids: &[InputId],
    ) {
        if let Err(error) = self
            .archive_terminal_inputs_after_durable_obligations(input_ids)
            .await
        {
            tracing::error!(
                %error,
                "terminal inputs stay live after their durable receipt: their archive failed"
            );
            self.mark_durability_reload_required("terminal_receipt_archive", error.to_string());
        }
    }

    /// Archive `archivable`, terminal rows with no open durable obligation,
    /// after committing every authorization audit record an operation staged
    /// on them since their last durable write: such a record waits on the
    /// live row for the row's next write, and an archived row has none. Each
    /// row's stored audit is read once (a row whose live snapshot holds no
    /// record needs no read). Then the archive's last check, the generated
    /// archive and the closed mark on each archived row's audit buffer run in
    /// one synchronous step
    /// ([`EphemeralRuntimeDriver::archive_terminal_inputs_with_committed_audit`]),
    /// so no record can be appended between that check and the archive, nor
    /// after it; a row whose live records ran ahead is first rewritten
    /// through the terminal input CAS with its live records, every other byte
    /// as stored (the exact compare refuses any other difference), and the
    /// step runs again.
    async fn archive_terminal_inputs_with_staged_audit(
        &mut self,
        archivable: &[InputId],
    ) -> Result<(), TerminalArchiveFailure> {
        if archivable.is_empty() {
            return Ok(());
        }
        let mut committed = self
            .stored_terminal_audits(archivable)
            .await
            .map_err(TerminalArchiveFailure::AuditCommit)?;
        loop {
            match self
                .inner
                .archive_terminal_inputs_with_committed_audit(&committed)
                .map_err(TerminalArchiveFailure::Archive)?
            {
                CommittedAuditArchive::Archived => return Ok(()),
                CommittedAuditArchive::AuditAhead => self
                    .commit_staged_audit(&mut committed)
                    .await
                    .map_err(TerminalArchiveFailure::AuditCommit)?,
            }
        }
    }

    /// The archive that follows a native commit which made rows terminal:
    /// the archivable rows among `input_ids`
    /// ([`EphemeralRuntimeDriver::archivable_terminal_input_ids_in`]),
    /// archived after their staged audit records are committed
    /// ([`Self::archive_terminal_inputs_with_staged_audit`]).
    async fn archive_archivable_terminal_inputs_with_staged_audit(
        &mut self,
        input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        #[cfg(test)]
        if std::mem::take(&mut self.force_lifecycle_archive_failure_for_test) {
            return Err(RuntimeDriverError::Internal(
                "forced terminal-input archive failure after the durable commit".to_string(),
            ));
        }
        let archivable = self.inner.archivable_terminal_input_ids_in(input_ids)?;
        self.archive_terminal_inputs_with_staged_audit(&archivable)
            .await
            .map_err(TerminalArchiveFailure::into_error)
    }

    /// Each row of `input_ids` with the audit records its stored row holds,
    /// frozen; a row whose live snapshot holds no record cannot be ahead of
    /// its stored row and keeps that empty snapshot, unread.
    async fn stored_terminal_audits(
        &self,
        input_ids: &[InputId],
    ) -> Result<Vec<(InputId, crate::input_audit::InputAuthorizationAudit)>, RuntimeDriverError>
    {
        let audit_corruption = |error: meerkat_core::authorization::OperationObservationError| {
            RuntimeDriverError::RecoveryCorruption {
                reason: error.to_string(),
            }
        };
        let mut committed = Vec::with_capacity(input_ids.len());
        for input_id in input_ids {
            let live = self
                .terminal_archive_live_row(input_id)?
                .state
                .authorization_audit
                .freeze_for_persistence()
                .map_err(audit_corruption)?;
            let stored = if live.is_empty() {
                live
            } else {
                self.stored_input_row_for_terminal_cas(input_id)
                    .await?
                    .map(|stored| stored.state.authorization_audit)
                    .unwrap_or_default()
                    .freeze_for_persistence()
                    .map_err(audit_corruption)?
            };
            committed.push((input_id.clone(), stored));
        }
        Ok(committed)
    }

    /// Rewrite every row of `committed` whose live records differ from its
    /// committed ones through the terminal input CAS, with its live records
    /// and every other byte as stored; `committed` then names the records
    /// written. A stale CAS writes nothing and refuses.
    async fn commit_staged_audit(
        &self,
        committed: &mut [(InputId, crate::input_audit::InputAuthorizationAudit)],
    ) -> Result<(), RuntimeDriverError> {
        let mut expected = Vec::new();
        let mut replacements = Vec::new();
        for (input_id, stored) in committed.iter() {
            let live = self.terminal_archive_live_row(input_id)?;
            if live
                .state
                .authorization_audit
                .has_same_records(stored)
                .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                    reason: error.to_string(),
                })?
            {
                continue;
            }
            replacements.push(
                crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(
                    live.clone(),
                )
                .map_err(RuntimeDriverError::Internal)?,
            );
            expected.push(live);
        }
        if expected.is_empty() {
            return Ok(());
        }
        if self
            .compare_and_swap_interaction_terminal_outbox_replacements(&expected, &replacements)
            .await?
            == InputStateBatchCasOutcome::Stale
        {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: "terminal input archive lost the exact durable CAS of its staged \
                         audit records"
                    .to_string(),
            });
        }
        for replacement in &replacements {
            let written = &replacement.as_stored().state;
            if let Some((_, stored)) = committed
                .iter_mut()
                .find(|(input_id, _)| *input_id == written.input_id)
            {
                stored.clone_from(&written.authorization_audit);
            }
        }
        Ok(())
    }

    fn terminal_archive_live_row(
        &self,
        input_id: &InputId,
    ) -> Result<StoredInputState, RuntimeDriverError> {
        self.inner.stored_input_state(input_id).ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "terminal input archive references missing live input {input_id}"
            ))
        })
    }

    pub(crate) async fn committed_session_snapshot_for_terminal_recovery(
        &self,
    ) -> Result<Option<Arc<Vec<u8>>>, RuntimeDriverError> {
        self.store
            .load_session_snapshot(&self.runtime_id)
            .await
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "interaction terminal recovery failed to load committed session snapshot: {error}"
                ))
            })
    }

    pub(crate) async fn pending_terminal_owner_ids(
        &self,
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        let mut owners = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .store
                .load_pending_terminal_owner_ids_page(
                    &self.runtime_id,
                    after.as_ref(),
                    crate::store::MAX_PENDING_TERMINAL_OWNER_PAGE,
                )
                .await
                .map_err(|error| match error {
                    crate::store::RuntimeStoreError::Unsupported(reason) => {
                        RuntimeDriverError::RecoveryRepairBlocked {
                            evidence_digest: None,
                            reason: format!(
                                "runtime store cannot discover pending terminal owners: {reason}"
                            ),
                        }
                    }
                    other => RuntimeDriverError::Internal(format!(
                        "pending terminal owner discovery failed: {other}"
                    )),
                })?;
            crate::store::validate_pending_terminal_owner_page(
                after.as_ref(),
                crate::store::MAX_PENDING_TERMINAL_OWNER_PAGE,
                &page,
            )
            .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                reason: error.to_string(),
            })?;
            let short = page.len() < crate::store::MAX_PENDING_TERMINAL_OWNER_PAGE;
            after = page.last().cloned();
            owners.extend(page);
            if short {
                return Ok(owners);
            }
        }
    }

    pub(crate) async fn completion_boundary_receipt(
        &self,
        run_id: &RunId,
        sequence: u64,
    ) -> Result<Option<RunBoundaryReceipt>, RuntimeDriverError> {
        self.store
            .load_boundary_receipt(&self.runtime_id, run_id, sequence)
            .await
            .map_err(|error| RuntimeDriverError::RecoveryBackoff {
                reason: format!("completion boundary receipt observation failed: {error}"),
            })
    }

    pub(crate) async fn durable_pending_terminal_input_states(
        &self,
    ) -> Result<Vec<StoredInputState>, RuntimeDriverError> {
        let owners = self.pending_terminal_owner_ids().await?;
        let mut rows = std::collections::HashMap::<InputId, StoredInputState>::new();
        for owner_input_id in owners {
            let mut owner_rows = self
                .store
                .load_input_states_by_ids(&self.runtime_id, std::slice::from_ref(&owner_input_id))
                .await
                .map_err(|error| {
                    RuntimeDriverError::Internal(format!(
                        "pending terminal owner row read failed: {error}"
                    ))
                })?;
            let owner = owner_rows
                .pop()
                .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                    reason: "pending terminal owner read returned the wrong cardinality"
                        .to_string(),
                })?
                .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "pending terminal owner index points to missing input {owner_input_id}"
                    ),
                })?;
            if !crate::store::input_state_is_pending_terminal_owner(&owner.state) {
                return Err(RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "pending terminal owner index points to non-owner input {owner_input_id}"
                    ),
                });
            }

            let mut recipient_ids = Vec::new();
            if let Some(completion) = owner.state.terminal_completion.as_ref() {
                let completion_owner = if completion.owner_input_id == owner_input_id {
                    owner.clone()
                } else {
                    self.store
                        .load_input_state(&self.runtime_id, &completion.owner_input_id)
                        .await
                        .map_err(|error| {
                            RuntimeDriverError::Internal(format!(
                                "pending terminal completion owner read failed: {error}"
                            ))
                        })?
                        .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                            reason: format!(
                                "pending terminal owner {owner_input_id} points to missing completion owner {}",
                                completion.owner_input_id
                            ),
                        })?
                };
                recipient_ids.extend(
                    completion_owner
                        .state
                        .terminal_completion
                        .as_ref()
                        .ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                            reason: format!(
                                "pending terminal completion owner {} lost its completion row",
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
            let recipient_rows = self
                .store
                .load_input_states_by_ids(&self.runtime_id, &recipient_ids)
                .await
                .map_err(|error| {
                    RuntimeDriverError::Internal(format!(
                        "pending terminal recipient batch read failed: {error}"
                    ))
                })?;
            if recipient_rows.len() != recipient_ids.len() {
                return Err(RuntimeDriverError::RecoveryCorruption {
                    reason: "pending terminal recipient read returned the wrong cardinality"
                        .to_string(),
                });
            }
            for (input_id, row) in recipient_ids.into_iter().zip(recipient_rows) {
                let row = row.ok_or_else(|| RuntimeDriverError::RecoveryCorruption {
                    reason: format!(
                        "pending terminal owner {owner_input_id} points to missing recipient {input_id}"
                    ),
                })?;
                rows.insert(input_id, row);
            }
        }
        let mut rows = rows.into_values().collect::<Vec<_>>();
        rows.sort_by_key(|row| row.state.input_id.0);
        Ok(rows)
    }

    /// Get the logical runtime ID for this driver.
    pub fn runtime_id(&self) -> &LogicalRuntimeId {
        &self.runtime_id
    }

    pub(crate) fn session_persistence_profile(
        &self,
    ) -> crate::store::RuntimeSessionPersistenceProfile {
        self.store.session_persistence_profile()
    }

    pub(crate) async fn load_pending_compaction_projections(
        &self,
    ) -> Result<Vec<meerkat_core::CompactionProjectionIntent>, RuntimeDriverError> {
        self.store
            .load_pending_compaction_projections(&self.runtime_id)
            .await
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "failed to load compaction projection outbox: {error}"
                ))
            })
    }

    pub(crate) async fn mark_compaction_projection_finalized(
        &self,
        projection: &meerkat_core::CompactionProjectionId,
    ) -> Result<(), RuntimeDriverError> {
        self.store
            .mark_compaction_projection_finalized(&self.runtime_id, projection)
            .await
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "failed to finalize compaction projection outbox: {error}"
                ))
            })
    }

    /// The run whose provisional (uncommitted) tail the store holds for this
    /// runtime, if any. While one stands, the committed base must not be
    /// rewritten or re-issued under it.
    pub(crate) async fn provisional_tail_run(
        &self,
    ) -> Result<Option<meerkat_core::lifecycle::RunId>, RuntimeDriverError> {
        let store_error = |error: crate::store::RuntimeStoreError| {
            RuntimeDriverError::Internal(format!(
                "provisional tail lookup for {} failed: {error}",
                self.runtime_id
            ))
        };
        match self.store.session_persistence_profile() {
            crate::store::RuntimeSessionPersistenceProfile::WholeBlobV1 => Ok(self
                .store
                .load_whole_blob_provisional_tail(&self.runtime_id)
                .await
                .map_err(store_error)?
                .map(|tail| tail.authority().run_id().clone())),
            crate::store::RuntimeSessionPersistenceProfile::HeadCanonicalV1 => Ok(self
                .store
                .load_head_canonical_provisional_tail(&self.runtime_id)
                .await
                .map_err(store_error)?
                .map(|authority| authority.run_id().clone())),
        }
    }

    /// The runtime store this driver commits to.
    pub(crate) fn store_ref(&self) -> &dyn RuntimeStore {
        self.store.as_ref()
    }

    /// Discard `run_id`'s provisional tail from the store by the tail's own
    /// exact authority, if the store holds that run's tail. `Ok(true)`: no
    /// tail of `run_id` stands any more (discarded now, or none was there).
    /// `Ok(false)`: another run's tail stands, or the exact discard lost its
    /// race, so a tail is still in the store.
    pub(crate) async fn discard_run_provisional_tail(
        &self,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> Result<bool, RuntimeDriverError> {
        let store_error = |error: crate::store::RuntimeStoreError| {
            RuntimeDriverError::Internal(format!(
                "provisional tail discard of run {run_id} for {} failed: {error}",
                self.runtime_id
            ))
        };
        match self.store.session_persistence_profile() {
            crate::store::RuntimeSessionPersistenceProfile::WholeBlobV1 => {
                match self
                    .store
                    .load_whole_blob_provisional_tail(&self.runtime_id)
                    .await
                    .map_err(store_error)?
                {
                    None => Ok(true),
                    Some(tail) if tail.authority().run_id() == run_id => self
                        .store
                        .discard_whole_blob_provisional_tail(&self.runtime_id, tail.authority())
                        .await
                        .map_err(store_error),
                    Some(_) => Ok(false),
                }
            }
            crate::store::RuntimeSessionPersistenceProfile::HeadCanonicalV1 => {
                match self
                    .store
                    .load_head_canonical_provisional_tail(&self.runtime_id)
                    .await
                    .map_err(store_error)?
                {
                    None => Ok(true),
                    Some(authority) if authority.run_id() == run_id => self
                        .store
                        .discard_head_canonical_provisional_tail(&self.runtime_id, &authority)
                        .await
                        .map_err(store_error),
                    Some(_) => Ok(false),
                }
            }
        }
    }

    /// Whether `run_id`'s WholeBlob provisional tail records that the run
    /// re-based, so the run's inputs are already in the committed body: the
    /// tail's run cursor names the run and carries the re-base. A tail
    /// document or cursor that does not decode, or a cursor of another run,
    /// counts as recording it (fail closed). False when the store holds no
    /// tail of the run, for a tail without a cursor, and on a HeadCanonical
    /// store, which never re-bases.
    pub(crate) async fn run_tail_records_rebase(
        &self,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> Result<bool, RuntimeDriverError> {
        if self.store.session_persistence_profile()
            != crate::store::RuntimeSessionPersistenceProfile::WholeBlobV1
        {
            return Ok(false);
        }
        let tail = self
            .store
            .load_whole_blob_provisional_tail(&self.runtime_id)
            .await
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "provisional tail read of run {run_id} for {} failed: {error}",
                    self.runtime_id
                ))
            })?;
        let Some(tail) = tail.filter(|tail| tail.authority().run_id() == run_id) else {
            return Ok(false);
        };
        let Ok(document) =
            meerkat_core::Session::decode_whole_blob_document(tail.candidate_bytes())
        else {
            return Ok(true);
        };
        Ok(match document.session().try_run_cursor() {
            Ok(None) => false,
            Ok(Some(cursor)) => cursor.run_id != *run_id || cursor.rebased,
            Err(_) => true,
        })
    }

    pub(crate) async fn load_compaction_checkpoint_snapshot(
        &self,
    ) -> Result<Option<Arc<Vec<u8>>>, RuntimeDriverError> {
        // The checkpoint refresh only re-commits these bytes (after clearing
        // finalized intents); the store's commit decodes and validates them
        // as a Session. A WholeBlob store can serve the committed bytes raw,
        // so they are verified here against the digest the store authority
        // binds them to instead of being decoded, rewrite graph and all, a
        // second time just to be handed back as bytes.
        if self.store.session_persistence_profile()
            == crate::store::RuntimeSessionPersistenceProfile::WholeBlobV1
        {
            match self
                .store
                .session_authority_ops()
                .load_committed_whole_blob_bytes(&self.runtime_id)
                .await
            {
                Ok(None) => return Ok(None),
                Ok(Some((bytes, authority))) => {
                    let observed = whole_blob_row_sha256_off_worker(Arc::clone(&bytes)).await?;
                    if observed != authority.blob_sha256() {
                        return Err(RuntimeDriverError::Internal(format!(
                            "authoritative compaction checkpoint bytes for {} do not match their \
                             store authority",
                            self.runtime_id
                        )));
                    }
                    return Ok(Some(bytes));
                }
                Err(crate::store::RuntimeStoreError::Unsupported(_)) => {}
                Err(error) => {
                    return Err(RuntimeDriverError::Internal(format!(
                        "failed to load authoritative compaction checkpoint snapshot: {error}"
                    )));
                }
            }
        }
        self.store
            .load_session_snapshot(&self.runtime_id)
            .await
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "failed to load authoritative compaction checkpoint snapshot: {error}"
                ))
            })
    }

    /// The committed HeadCanonical head this runtime's store holds, as the
    /// bounded authority an executor acknowledges: after a compaction-outbox
    /// finalization it names the store-owned, metadata-only head commit the
    /// live actor must adopt.
    pub(crate) async fn committed_head_canonical_authority(
        &self,
    ) -> Result<meerkat_core::CommittedSessionBoundaryAuthority, RuntimeDriverError> {
        let authority = self
            .store
            .load_session_boundary_authority(&self.runtime_id)
            .await
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "failed to load the committed HeadCanonical authority of {}: {error}",
                    self.runtime_id
                ))
            })?
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "{} holds no committed session authority after a compaction finalization",
                    self.runtime_id
                ))
            })?;
        let head = authority.head_canonical().ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "{} holds a WholeBlob authority where a HeadCanonical compaction finalization committed",
                self.runtime_id
            ))
        })?;
        Ok(
            meerkat_core::CommittedSessionBoundaryAuthority::HeadCanonical {
                session_id: head.session_id().clone(),
                committed_head_token: head.committed_head_token().to_string(),
            },
        )
    }

    pub(crate) async fn commit_compaction_checkpoint_snapshot(
        &self,
        session_snapshot: Arc<Vec<u8>>,
    ) -> Result<(), RuntimeDriverError> {
        self.store
            .commit_session_snapshot(
                &self.runtime_id,
                crate::store::SerializedSessionSnapshot { session_snapshot },
            )
            .await
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "failed to prepare authoritative compaction checkpoint snapshot: {error}"
                ))
            })
    }

    pub fn silent_comms_intents(&self) -> Vec<String> {
        self.inner.silent_comms_intents()
    }

    /// Check if the runtime is idle (delegates to inner).
    pub fn is_idle(&self) -> bool {
        self.inner.is_idle()
    }

    /// The rows of `input_ids` a store write carries: every row of the
    /// change set as the live driver materializes it
    /// ([`EphemeralRuntimeDriver::authorized_stored_input_states_for_ids`]),
    /// except the row that binds to a run an input cold recovery discards.
    ///
    /// A row binds its input to a run when it is Staged, Applied or
    /// AppliedPendingConsumption with a last run. Recovery discards an
    /// unfinished input by the generated durability classification
    /// ([`crate::meerkat_machine::driver::machine_classify_recovered_input_durability`],
    /// asked here as recovery asks it for a row of the nonterminal set): an
    /// ephemeral one. Such an input is never stored as bound. Its stored row
    /// stays the row its admission wrote (Queued, no run) until its terminal
    /// row, so for that time the stored row and the live row differ in
    /// phase, on purpose and for this class only; the live driver holds the
    /// input's real phase and run, and every status read answers from it.
    ///
    /// The reason is what a restart reads. A run's provisional tail names
    /// the run's inputs, and a host continues that run only when the store
    /// holds every one of them bound to it. With no bound row, a host that
    /// restarts finds the tail naming an input that is not bound: it closes
    /// the tail as an interrupted run's and discards the queued row. A host
    /// that counted the bound row and then discarded it, as 0.9.19 does,
    /// kept the run marked resumable with nothing left to resume it with.
    ///
    /// A row whose durability is unsaid is kept by recovery and written as
    /// before, like every durable or derived row and every terminal row.
    fn input_rows_for_store_write(
        &self,
        input_ids: &[InputId],
    ) -> Result<Vec<InputStatePersistenceRecord>, RuntimeDriverError> {
        let records = self
            .inner
            .authorized_stored_input_states_for_ids(input_ids)?;
        let mut rows = Vec::with_capacity(records.len());
        for record in records {
            let stored = record.as_stored();
            let binds_a_run = stored.seed.last_run_id.is_some()
                && matches!(
                    stored.seed.phase,
                    InputLifecycleState::Staged
                        | InputLifecycleState::Applied
                        | InputLifecycleState::AppliedPendingConsumption
                );
            if binds_a_run
                && crate::meerkat_machine::driver::machine_classify_recovered_input_durability(
                    &stored.state,
                    false,
                )? == crate::meerkat_machine::dsl::RecoveredInputRecoveryDisposition::Discard
            {
                continue;
            }
            rows.push(record);
        }
        Ok(rows)
    }

    /// Ask generated MeerkatMachine authority for the store-visible lifecycle.
    fn runtime_state_for_persistence(&self) -> Result<RuntimeState, RuntimeDriverError> {
        Self::runtime_state_for_persistence_from_inner(&self.inner)
    }

    fn runtime_state_for_persistence_from_inner(
        inner: &EphemeralRuntimeDriver,
    ) -> Result<RuntimeState, RuntimeDriverError> {
        crate::meerkat_machine::classify_runtime_lifecycle_durable_state_with_pre_run_phase(
            inner.runtime_state(),
            inner.pre_run_phase(),
        )
        .map_err(|err| {
            RuntimeDriverError::Internal(format!(
                "generated runtime lifecycle durability classification failed: {err}"
            ))
        })
    }

    fn lifecycle_commit_for_persistence(
        &self,
    ) -> Result<MachineLifecycleCommit, RuntimeDriverError> {
        Self::lifecycle_commit_for_persistence_from_inner(&self.inner)
    }

    fn lifecycle_commit_for_persistence_with_supervisor_authority(
        &self,
        supervisor_authority: crate::store::SupervisorAuthoritySnapshot,
    ) -> Result<MachineLifecycleCommit, RuntimeDriverError> {
        Ok(
            MachineLifecycleCommit::new_with_binding_run_unregister_progress_and_live_bridge(
                Self::runtime_state_for_persistence_from_inner(&self.inner)?,
                self.inner.machine_lifecycle_binding_facts(),
                crate::store::MachineLifecycleRunFacts::default(),
                supervisor_authority,
                Self::unregister_progress_for_persistence_from_inner(&self.inner),
                Self::live_bridge_recovery_for_persistence_from_inner(&self.inner)?,
            ),
        )
    }

    fn lifecycle_commit_for_persistence_from_inner(
        inner: &EphemeralRuntimeDriver,
    ) -> Result<MachineLifecycleCommit, RuntimeDriverError> {
        Ok(
            MachineLifecycleCommit::new_with_binding_run_unregister_progress_and_live_bridge(
                Self::runtime_state_for_persistence_from_inner(inner)?,
                inner.machine_lifecycle_binding_facts(),
                crate::store::MachineLifecycleRunFacts::default(),
                inner.supervisor_authority_snapshot(),
                Self::unregister_progress_for_persistence_from_inner(inner),
                Self::live_bridge_recovery_for_persistence_from_inner(inner)?,
            ),
        )
    }

    /// Project a committed final `UnregisterSession` for durable storage.
    ///
    /// The live entry deliberately keeps `registration_phase = Draining` as a
    /// same-process rematerialization tombstone until exact entry removal. That
    /// mechanical fence is not durable unregister progress: final generated
    /// authority has cleared the session binding and all drain obligations, so
    /// persisting a progress row would make a later process replay a completed
    /// teardown and reject fresh registration.
    fn lifecycle_commit_for_completed_unregister(
        &self,
    ) -> Result<MachineLifecycleCommit, RuntimeDriverError> {
        let completed = {
            let authority = self.inner.shared_dsl_authority();
            let authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = authority.state();
            state.registration_phase == crate::meerkat_machine::dsl::RegistrationPhase::Draining
                && state.session_id.is_none()
                && state.active_runtime_id.is_none()
                && state.active_fence_token.is_none()
                && state.active_runtime_generation.is_none()
                && state.active_runtime_epoch_id.is_none()
                && !state.unregister_runtime_loop_drain_pending
                && !state.unregister_comms_drain_exit_pending
                && !state.unregister_completion_waiter_drain_pending
        };
        if !completed {
            return Err(RuntimeDriverError::Internal(
                "completed unregister persistence requires the generated final lifecycle image"
                    .to_string(),
            ));
        }
        Ok(
            MachineLifecycleCommit::new_with_binding_unregister_progress_and_live_bridge(
                Self::runtime_state_for_persistence_from_inner(&self.inner)?,
                self.inner.machine_lifecycle_binding_facts(),
                self.inner.supervisor_authority_snapshot(),
                None,
                Self::live_bridge_recovery_for_persistence_from_inner(&self.inner)?,
            ),
        )
    }

    fn unregister_progress_for_persistence_from_inner(
        inner: &EphemeralRuntimeDriver,
    ) -> Option<crate::store::MachineUnregisterProgressSnapshot> {
        let authority = inner.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = authority.state();
        (state.registration_phase == crate::meerkat_machine::dsl::RegistrationPhase::Draining).then(
            || {
                crate::store::MachineUnregisterProgressSnapshot::new(
                    state.unregister_runtime_loop_drain_pending,
                    state.unregister_comms_drain_exit_pending,
                    state.unregister_completion_waiter_drain_pending,
                    state.unregister_runtime_loop_forced_abort,
                    state.unregister_comms_drain_forced_abort,
                )
                .with_requeue_max_age_ms(
                    (state.unregister_queued_inputs
                        == crate::meerkat_machine::dsl::UnregisterQueuedInputsDisposition::Requeue)
                        .then_some(state.unregister_requeue_max_age_ms),
                )
                .with_keeps_recovered_inputs(
                    state.unregister_queued_inputs
                        == crate::meerkat_machine::dsl::UnregisterQueuedInputsDisposition::Keep,
                )
            },
        )
    }

    fn live_bridge_recovery_for_persistence_from_inner(
        inner: &EphemeralRuntimeDriver,
    ) -> Result<crate::live_execution::LiveBridgeRecoveryImage, RuntimeDriverError> {
        let authority = inner.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::live_execution::LiveBridgeRecoveryImage::capture(authority.state()).map_err(
            |reason| {
                RuntimeDriverError::Internal(format!(
                    "generated live bridge recovery image is invalid: {reason}"
                ))
            },
        )
    }

    /// Snapshot + classify the lifecycle persistence payload, restoring the
    /// caller's checkpoint on failure.
    ///
    /// Contract (Dogma K11): every fallible step between a staged `&mut` DSL
    /// transition and the rollback-guarded durable commit restores the
    /// caller's checkpoint. A bare `?` here would leave the staged lifecycle
    /// live in driver state while reporting failure to the caller. The
    /// checkpoint is returned on success so the durable commit arm can keep
    /// using it.
    fn lifecycle_persistence_payload_with_rollback(
        &mut self,
        checkpoint: Option<super::ephemeral::EphemeralDriverRollbackSnapshot>,
        changed_input_ids: &[InputId],
        context: &str,
    ) -> Result<
        (
            Option<super::ephemeral::EphemeralDriverRollbackSnapshot>,
            Vec<InputStatePersistenceRecord>,
            MachineLifecycleCommit,
        ),
        RuntimeDriverError,
    > {
        if let Err(err) = self
            .inner
            .retire_durably_quiescent_terminal_payloads_in(changed_input_ids)
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "terminal_payload_retirement",
                format!("{context} terminal payload retirement failed: {err}"),
            ));
        }
        let input_states_result = self.input_rows_for_store_write(changed_input_ids);
        #[cfg(test)]
        let input_states_result = if self.force_input_snapshot_failure_for_test {
            Err(RuntimeDriverError::Internal(
                "forced input-state snapshot failure for checkpoint-restore contract test"
                    .to_string(),
            ))
        } else {
            input_states_result
        };
        let input_states = match input_states_result {
            Ok(input_states) => input_states,
            Err(err) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "input_state_materialization",
                    format!("{context} input-state snapshot failed: {err}"),
                ));
            }
        };
        let commit = match self.lifecycle_commit_for_persistence() {
            Ok(commit) => commit,
            Err(err) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "lifecycle_commit_classification",
                    format!("{context} lifecycle commit classification failed: {err}"),
                ));
            }
        };
        Ok((checkpoint, input_states, commit))
    }

    async fn commit_lifecycle_with_rollback(
        &mut self,
        checkpoint: Option<super::ephemeral::EphemeralDriverRollbackSnapshot>,
        changed_input_ids: &[InputId],
        target_state: RuntimeState,
        context: &str,
    ) -> Result<(), RuntimeDriverError> {
        // Contract: every fallible step between the staged DSL transition and
        // the durable commit restores the caller's checkpoint on failure. A
        // bare `?` here would leave the staged lifecycle (e.g. Destroy) live
        // in driver state while reporting failure to the caller.
        let (checkpoint, input_states, commit) = self.lifecycle_persistence_payload_with_rollback(
            checkpoint,
            changed_input_ids,
            context,
        )?;
        let target_durable_state =
            match crate::meerkat_machine::classify_runtime_lifecycle_durable_state_with_pre_run_phase(
                target_state,
                self.inner.pre_run_phase(),
            ) {
                Ok(target_durable_state) => target_durable_state,
                Err(err) => {
                    return Err(self.post_transition_failure(
                        checkpoint,
                        "lifecycle_target_classification",
                        format!(
                            "{context} generated target lifecycle durability classification failed: {err}"
                        ),
                    ));
                }
            };
        if commit.runtime_state() != target_durable_state {
            return Err(self.post_transition_failure(
                checkpoint,
                "lifecycle_target_validation",
                format!(
                    "{context} durable persist target {target_durable_state:?} from live \
                     {target_state:?} disagreed with generated lifecycle commit {:?}",
                    commit.runtime_state()
                ),
            ));
        }
        if let Err(err) = self
            .store
            .commit_machine_lifecycle(&self.runtime_id, commit, &input_states)
            .await
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "lifecycle_commit",
                format!("{context} persist failed: {err}"),
            ));
        }
        Ok(())
    }

    pub(crate) async fn publish_service_turn_terminal(
        &mut self,
        checkpoint: Option<super::ephemeral::EphemeralDriverRollbackSnapshot>,
        target_state: RuntimeState,
        session: BoundSessionCommit,
        receipt: meerkat_core::lifecycle::RunBoundaryReceipt,
        owner_session_id: meerkat_core::types::SessionId,
    ) -> Result<PreparedRuntimeSessionCommitResult, RuntimeDriverError> {
        self.require_durability_ready()?;
        let commit = match self.lifecycle_commit_for_persistence() {
            Ok(commit) => commit,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "service_turn_terminal_lifecycle_classification",
                    format!(
                        "service turn terminal receipt lifecycle classification failed: {error}"
                    ),
                ));
            }
        };
        let target_durable_state =
            match crate::meerkat_machine::classify_runtime_lifecycle_durable_state(target_state) {
                Ok(target_durable_state) => target_durable_state,
                Err(error) => {
                    return Err(self.post_transition_failure(
                        checkpoint,
                        "service_turn_terminal_target_classification",
                        format!(
                            "service turn terminal receipt target classification failed: {error}"
                        ),
                    ));
                }
            };
        if commit.runtime_state() != target_durable_state {
            return Err(self.post_transition_failure(
                checkpoint,
                "service_turn_terminal_target_validation",
                format!(
                    "service turn terminal receipt durable target {target_durable_state:?} disagreed with generated lifecycle {:?}",
                    commit.runtime_state()
                ),
            ));
        }
        let promotion = session.provisional_promotion_receipt().cloned();
        let request = match promotion {
            Some(checkpoint_receipt) => {
                match self.prepare_provisional_promotion(
                    &checkpoint_receipt,
                    &receipt,
                    &owner_session_id,
                ) {
                    Ok(PreparedProvisionalPromotion::WholeBlob(promotion)) => {
                        PreparedRuntimeSessionCommit::promote_whole_blob_service_turn_terminal(
                            promotion,
                            receipt,
                            commit,
                            owner_session_id,
                        )
                    }
                    Ok(PreparedProvisionalPromotion::HeadCanonical(promotion)) => {
                        PreparedRuntimeSessionCommit::promote_head_canonical_service_turn_terminal(
                            promotion.with_deferred_transcript_retirement(
                                session.deferred_transcript_retirement(),
                            ),
                            receipt,
                            commit,
                            owner_session_id,
                        )
                    }
                    Err(error) => Err(error),
                }
            }
            None => Ok(PreparedRuntimeSessionCommit::service_turn_terminal(
                session,
                receipt,
                commit,
                owner_session_id,
            )),
        };
        let request = match request {
            Ok(request) => request,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "service_turn_terminal_promotion_validation",
                    format!("service turn terminal promotion is invalid: {error}"),
                ));
            }
        };
        let result = match self
            .store
            .commit_prepared_session_boundary(&self.runtime_id, request)
            .await
        {
            Ok(result) => result,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "service_turn_terminal_commit",
                    format!("service turn terminal receipt persist failed: {error}"),
                ));
            }
        };
        self.inner.sync_control_projection_from_dsl_authority();
        Ok(result)
    }

    pub(crate) fn set_control_projection(
        &mut self,
        next_phase: RuntimeState,
        current_run_id: Option<RunId>,
        pre_run_phase: Option<RuntimeState>,
    ) {
        self.inner
            .set_control_projection(next_phase, current_run_id, pre_run_phase);
    }

    /// Low-level control projection shim for external contract tests.
    ///
    /// This does not decide lifecycle legality; it only applies an already
    /// chosen MeerkatMachine control projection to the concrete driver shell.
    pub(crate) fn sync_control_projection_from_dsl_authority(&mut self) {
        self.inner.sync_control_projection_from_dsl_authority();
    }

    pub(crate) async fn persist_current_machine_lifecycle(
        &mut self,
        context: &str,
    ) -> Result<(), RuntimeDriverError> {
        self.require_durability_ready()?;
        let commit = match self.lifecycle_commit_for_persistence() {
            Ok(commit) => commit,
            Err(error) => {
                return Err(self.post_transition_failure(
                    None,
                    "ordinary_lifecycle_classification",
                    format!("{context} lifecycle classification failed: {error}"),
                ));
            }
        };
        if let Err(error) = self
            .store
            .commit_machine_lifecycle(&self.runtime_id, commit, &[])
            .await
        {
            return Err(self.post_transition_failure(
                None,
                "ordinary_lifecycle_commit",
                format!("{context} lifecycle persist failed: {error}"),
            ));
        }
        Ok(())
    }

    /// Explicit teardown/recovery write that is allowed to operate while an
    /// entry is not durability-ready. Callers must already hold the unregister
    /// recovery authority and must not roll a possibly-committed ordinary
    /// transition back through this seam.
    pub(crate) async fn persist_recovery_machine_lifecycle(
        &mut self,
        context: &str,
    ) -> Result<(), RuntimeDriverError> {
        let commit = self.lifecycle_commit_for_persistence()?;
        self.store
            .commit_machine_lifecycle(&self.runtime_id, commit, &[])
            .await
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "{context} recovery lifecycle persist failed: {error}"
                ))
            })
    }

    pub(crate) async fn commit_unregister_finalization(
        &mut self,
        context: &str,
        retired_ops_epoch: &meerkat_core::RuntimeEpochId,
        authority: crate::meerkat_machine::DeleteOpsFinalizationAuthority,
    ) -> Result<(), RuntimeDriverError> {
        let commit = self.lifecycle_commit_for_completed_unregister()?;
        let finalization = crate::store::UnregisterFinalizationCommit::new(
            commit,
            Vec::new(),
            retired_ops_epoch.clone(),
            authority,
        );
        self.store
            .commit_unregister_finalization(&self.runtime_id, finalization)
            .await
            .map_err(|err| match err {
                crate::store::RuntimeStoreError::UnregisterFinalizationOutcomeUnknown(reason) => {
                    RuntimeDriverError::UnregisterFinalizationOutcomeUnknown {
                        reason: format!("{context} lifecycle+ops finalization: {reason}"),
                    }
                }
                err => RuntimeDriverError::Internal(format!(
                    "{context} lifecycle+ops finalization failed: {err}"
                )),
            })
    }

    pub(crate) async fn persist_completed_unregister_machine_lifecycle(
        &mut self,
        context: &str,
        _authority: crate::meerkat_machine::RetainOpsFinalizationAuthority,
    ) -> Result<(), RuntimeDriverError> {
        let commit = self.lifecycle_commit_for_completed_unregister()?;
        self.store
            .commit_machine_lifecycle(&self.runtime_id, commit, &[])
            .await
            .map_err(|error| {
                // The generic lifecycle commit contract is atomic, but unlike
                // commit_unregister_finalization it does not distinguish a
                // definitely-uncommitted error from a lost acknowledgement.
                // RetainSnapshot finalization must therefore treat every
                // error as ambiguous: rolling local authority back to
                // Draining could overwrite a terminal image that already
                // committed durably.
                RuntimeDriverError::UnregisterFinalizationOutcomeUnknown {
                    reason: format!(
                        "{context} retained lifecycle finalization acknowledgement unavailable: {error}"
                    ),
                }
            })
    }

    /// Persist a previewed closed supervisor projection alongside the current
    /// machine lifecycle. This lets the supervisor saga commit durable truth
    /// before changing the shared live authority, avoiding a whole-authority
    /// rollback across asynchronous store I/O (peer ingress may concurrently
    /// mutate unrelated generated fields).
    pub(crate) async fn persist_current_machine_lifecycle_with_supervisor_authority(
        &mut self,
        context: &str,
        supervisor_authority: crate::store::SupervisorAuthoritySnapshot,
    ) -> Result<(), RuntimeDriverError> {
        self.require_durability_ready()?;
        let commit = match self
            .lifecycle_commit_for_persistence_with_supervisor_authority(supervisor_authority)
        {
            Ok(commit) => commit,
            Err(error) => {
                return Err(self.post_transition_failure(
                    None,
                    "supervisor_lifecycle_classification",
                    format!("{context} lifecycle classification failed: {error}"),
                ));
            }
        };
        if let Err(error) = self
            .store
            .commit_machine_lifecycle(&self.runtime_id, commit, &[])
            .await
        {
            return Err(self.post_transition_failure(
                None,
                "supervisor_lifecycle_commit",
                format!("{context} lifecycle persist failed: {error}"),
            ));
        }
        Ok(())
    }

    /// Contract helper for external tests that need to start a run through the
    /// same DSL authority used by the runtime loop.
    #[doc(hidden)]
    pub fn contract_begin_run_authority(
        &mut self,
        run_id: RunId,
    ) -> Result<(), RuntimeDriverError> {
        self.require_durability_ready()?;
        self.inner.contract_begin_run_authority(run_id)
    }

    /// Take the runtime events recorded since the last drain, oldest first
    /// (delegates to inner).
    ///
    /// The driver keeps at most the newest 256 undrained events: an event
    /// recorded while 256 are undrained drops the oldest of them, so a
    /// caller that drains less often than that receives the newest 256 and
    /// not the ones before them. A drain empties the record. See
    /// [`EphemeralRuntimeDriver::drain_events`].
    pub fn drain_events(&mut self) -> Vec<RuntimeEventEnvelope> {
        self.inner.drain_events()
    }

    /// Drain the typed post-admission signal (delegates to inner).
    pub fn take_post_admission_signal(&mut self) -> crate::driver::ephemeral::PostAdmissionSignal {
        self.inner.take_post_admission_signal()
    }

    /// Inspect the current typed post-admission signal without draining it.
    pub fn post_admission_signal(&self) -> crate::driver::ephemeral::PostAdmissionSignal {
        self.inner.post_admission_signal()
    }

    /// Check and clear wake flag (backward-compat, delegates to inner).
    pub fn take_wake_requested(&mut self) -> bool {
        self.inner.take_wake_requested()
    }

    /// Check and clear immediate processing flag (backward-compat, delegates to inner).
    pub fn take_process_requested(&mut self) -> bool {
        self.inner.take_process_requested()
    }

    /// Contract helper for recovery tests. Production runtime execution must
    /// hydrate payloads through generated batch authority.
    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    #[doc(hidden)]
    pub fn contract_peek_next_for_recovery_tests(&self) -> Option<(InputId, Input)> {
        self.inner.contract_peek_next_for_recovery_tests()
    }

    pub(crate) fn hydrate_authorized_batch(
        &self,
        batch: &crate::meerkat_machine::driver::AuthorizedRuntimeLoopBatch,
    ) -> Result<Vec<(InputId, Input)>, RuntimeDriverError> {
        self.inner.hydrate_authorized_batch(batch)
    }

    pub fn has_queued_input_outside(&self, excluded: &[InputId]) -> bool {
        self.inner.has_queued_input_outside(excluded)
    }

    pub(crate) fn has_queued_input_in_any_lane(&self) -> bool {
        self.inner.has_queued_input_in_any_lane()
    }

    pub(crate) fn defer_queued_inputs_behind_backlog(
        &mut self,
        input_ids: &[InputId],
        cancelled_run_id: Option<&RunId>,
    ) -> Result<(), RuntimeDriverError> {
        self.inner
            .defer_queued_inputs_behind_backlog(input_ids, cancelled_run_id)
    }

    pub(crate) fn absorb_post_admission_effects(
        &mut self,
        effects: &[crate::meerkat_machine::dsl::MeerkatMachineEffect],
    ) {
        self.inner.absorb_post_admission_effects(effects);
    }

    pub(crate) fn resolve_admission(
        &self,
        input: &Input,
    ) -> Result<crate::accept::ResolvedAdmission, RuntimeDriverError> {
        self.inner.resolve_admission(input)
    }

    pub(crate) fn resolve_admission_with_active_turn_boundary(
        &self,
        input: &Input,
        active_turn_boundary_available: bool,
    ) -> Result<crate::accept::ResolvedAdmission, RuntimeDriverError> {
        self.inner
            .resolve_admission_with_active_turn_boundary(input, active_turn_boundary_available)
    }

    pub(crate) fn resolve_admission_without_wake_with_active_turn_boundary(
        &self,
        input: &Input,
        active_turn_boundary_available: bool,
    ) -> Result<crate::accept::ResolvedAdmission, RuntimeDriverError> {
        self.inner
            .resolve_admission_without_wake_with_active_turn_boundary(
                input,
                active_turn_boundary_available,
            )
    }

    pub(crate) async fn accept_resolved_input(
        &mut self,
        input: Input,
        resolved: crate::accept::ResolvedAdmission,
    ) -> Result<AcceptOutcome, RuntimeDriverError> {
        self.require_durability_ready()?;
        let custody = self.inner.try_credential_custody(&input)?;
        self.accept_resolved_input_with_credential(input, resolved, &custody)
            .await
    }

    pub(crate) async fn accept_resolved_input_with_credential(
        &mut self,
        input: Input,
        resolved: crate::accept::ResolvedAdmission,
        custody: &crate::meerkat_machine::credential_custody::NativeCredentialCustody,
    ) -> Result<AcceptOutcome, RuntimeDriverError> {
        self.require_durability_ready()?;
        self.inner
            .authenticate_work_with_credential(&input, custody)?;
        self.inner.ensure_contract_session_authority()?;
        if let Some((existing_id, existing_seed)) = self
            .durable_idempotency_duplicate(
                &input,
                resolved.operator_notice(),
                resolved.replay_policy(),
            )
            .await?
        {
            let input_id = input.id().clone();
            // The machine judges the resubmission as the in-memory admission
            // does: waiting on an input this registration holds is live work,
            // so the registration's unregister keeps nothing.
            self.inner.resolve_durable_idempotency_duplicate(&input)?;
            self.inner
                .record_durable_idempotency_deduplication(input_id.clone(), existing_id.clone());
            return Ok(AcceptOutcome::Deduplicated {
                input_id,
                existing_id,
                existing_seed,
            });
        }
        let preview = self
            .inner
            .preview_accept_resolved_input_bounded(&input, &resolved)?;
        let AcceptOutcome::Accepted {
            input_id: expected_input_id,
            ..
        } = preview
        else {
            return self
                .inner
                .accept_resolved_input_with_credential(input, resolved, custody);
        };
        // An existing-only admission only deduplicates. The durable index
        // holds no earlier admission under the key and the live preview would
        // admit fresh, so it refuses here, under the driver lock and before
        // any write. Registration ran cold recovery first, so a binding that
        // recovery released is already gone.
        if resolved.admission_requirement() == crate::accept::AdmissionRequirement::ExistingOnly {
            return Err(crate::accept::no_existing_admission(&input));
        }

        let flags = resolved.coarse_flags();
        let changed_input_ids = resolved.persistence_changed_input_ids(&expected_input_id);
        // An urgent operator notice is stored as the prompt with its notice
        // line first, exactly as the in-memory admission keeps it.
        let mut input_for_recovery = match resolved.operator_notice() {
            Some(_) => crate::operator_notice::stored_notice_input(&input),
            None => input.clone(),
        };
        externalize_input_images(self.blob_store.as_ref(), &mut input_for_recovery)
            .await
            .map_err(|err| {
                RuntimeDriverError::Internal(format!(
                    "failed to externalize runtime input images: {err}"
                ))
            })?;

        // Production registrations carry no rollback image: mutate once, then
        // either commit the exact one/two-row admission delta or degrade the
        // shared entry to ReloadRequired. Direct/test constructors retain one
        // compatibility checkpoint. The durable lookup found no holder of this
        // input's key, so this decisive check is a first authentication.
        self.inner.authenticate_work_with_credential_replay(
            &input,
            custody,
            Some(crate::input_authority::NativeReplayLookup::FirstAuthentication),
        )?;
        let checkpoint = self.persistence_rollback_checkpoint();
        let mut outcome = match self
            .inner
            .accept_authenticated_resolved_input(input, resolved)
        {
            Ok(outcome) => outcome,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "admission_apply",
                    error.to_string(),
                ));
            }
        };
        let AcceptOutcome::Accepted {
            ref input_id,
            ref mut state,
            ref mut seed,
            ..
        } = outcome
        else {
            return Err(self.post_transition_failure(
                checkpoint,
                "admission_outcome_validation",
                format!(
                    "accepted admission preview for {expected_input_id} committed as {outcome:?}"
                ),
            ));
        };
        if input_id != &expected_input_id {
            return Err(self.post_transition_failure(
                checkpoint,
                "admission_identity_validation",
                format!(
                    "accepted admission preview named {expected_input_id} but committed {input_id}"
                ),
            ));
        }
        if let Err(error) = self
            .inner
            .machine_apply_accept_with_completion_signal(input_id, flags)
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "admission_completion_signal",
                error.to_string(),
            ));
        }
        let Some(mut bundle) = self.inner.stored_input_state(input_id) else {
            return Err(self.post_transition_failure(
                checkpoint,
                "admission_input_materialization",
                format!("generated input lifecycle phase missing for accepted input {input_id}"),
            ));
        };
        bundle.state.persisted_input = Some(input_for_recovery);
        self.inner.ledger_mut().accept(bundle.state.clone());
        *state = bundle.state;
        *seed = bundle.seed;

        // Admission may atomically supersede/coalesce an older queued row.
        // Retire that terminal row's payload in this same admission delta;
        // doing it after the write would strand one full historical prompt
        // per replacement even though the live row is immediately archived.
        if let Err(error) = self
            .inner
            .retire_durably_quiescent_terminal_payloads_in(&changed_input_ids)
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "admission_terminal_payload_retirement",
                error.to_string(),
            ));
        }
        let records = match self.input_rows_for_store_write(&changed_input_ids) {
            Ok(records) => records,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "admission_delta_materialization",
                    error.to_string(),
                ));
            }
        };
        #[cfg(test)]
        if let Some((reached, release)) = self.admission_commit_gate_for_test.take() {
            let _ = reached.send(());
            let _ = release.await;
        }
        // How many more times an admission's rows are written when the
        // store answers that their write did not begin.
        const ADMISSION_WRITE_FURTHER_ATTEMPTS: usize = 2;
        let mut written = self
            .store
            .persist_input_states_atomically(&self.runtime_id, &records)
            .await;
        // A write the store refused before it began wrote nothing, and
        // `records` is still the exact delta of this admission, so it is
        // written again in place: no rollback and no second authentication.
        // Each attempt is bounded by the store's own busy wait, and none is
        // started once this admission's commit outcome deadline has passed:
        // its caller was answered then, and a further attempt could only
        // admit the input late or fail later. Any other failure may have
        // reached the store and is never written again.
        let mut further_attempts = 0;
        while further_attempts < ADMISSION_WRITE_FURTHER_ATTEMPTS
            && matches!(
                written,
                Err(crate::store::RuntimeStoreError::WriteNotBegun { .. })
            )
            && !self.marked_while_writing()
        {
            further_attempts += 1;
            tracing::warn!(
                runtime_id = %self.runtime_id,
                further_attempt = further_attempts,
                "the store did not begin an admission's write; writing the same rows again"
            );
            written = self
                .store
                .persist_input_states_atomically(&self.runtime_id, &records)
                .await;
        }
        if let Err(error) = written {
            // A write that still did not begin is a failed write, and is
            // said with the backend's own answer as a failed write is.
            let error = match error {
                crate::store::RuntimeStoreError::WriteNotBegun { refusal } => *refusal,
                other => other,
            };
            // #1813 (ADR R6): the duplicate check above found no durable
            // holder of this key, and this driver admits serially, so a
            // conflict on the idempotency index after the transition is
            // another writer for this runtime: one that bypassed the
            // session's owner-scoped hosting claim. Fail closed exactly as any
            // failed admission commit, and name the broken invariant typed.
            if let crate::store::RuntimeStoreError::InputIdempotencyIndexConflict {
                runtime_id,
                input_id,
                idempotency_key,
                constraint,
            } = &error
            {
                let violation = RuntimeDriverError::HostingClaimInvariantViolated {
                    runtime_id: runtime_id.clone(),
                    input_id: input_id.clone(),
                    idempotency_key: idempotency_key.clone(),
                    constraint: *constraint,
                };
                tracing::error!(
                    runtime_id = %runtime_id,
                    input_id = %input_id,
                    idempotency_key = ?idempotency_key,
                    %constraint,
                    "admission met another writer on the input idempotency index: a session \
                     hosting claim was bypassed; the registration fails closed (reload required)"
                );
                let _reload_required = self.post_transition_failure(
                    checkpoint,
                    "admission_commit",
                    violation.to_string(),
                );
                return Err(violation);
            }
            return Err(self.post_transition_failure(
                checkpoint,
                "admission_commit",
                format!("atomic admission delta persist failed: {error}"),
            ));
        }
        let terminal_input_ids = match self
            .inner
            .archivable_terminal_input_ids_in(&changed_input_ids)
        {
            Ok(input_ids) => input_ids,
            Err(error) => {
                return Err(self.post_transition_failure(
                    None,
                    "admission_terminal_classification",
                    error.to_string(),
                ));
            }
        };
        if let Err(error) = self
            .archive_archivable_terminal_inputs_with_staged_audit(&terminal_input_ids)
            .await
        {
            return Err(self.post_transition_failure(
                None,
                "admission_terminal_archive",
                error.to_string(),
            ));
        }

        Ok(outcome)
    }

    pub(crate) async fn preview_accept_resolved_input(
        &self,
        input: Input,
        resolved: &crate::accept::ResolvedAdmission,
    ) -> Result<AcceptOutcome, RuntimeDriverError> {
        self.require_durability_ready()?;
        if let Some((existing_id, existing_seed)) = self
            .durable_idempotency_duplicate(
                &input,
                resolved.operator_notice(),
                resolved.replay_policy(),
            )
            .await?
        {
            return Ok(AcceptOutcome::Deduplicated {
                input_id: input.id().clone(),
                existing_id,
                existing_seed,
            });
        }
        self.inner
            .preview_accept_resolved_input_bounded(&input, resolved)
    }

    pub(crate) fn machine_realize_authorized_stage_batch(
        &mut self,
        authority: crate::meerkat_machine::driver::AuthorizedStageForRun,
    ) -> Result<(), crate::traits::RuntimeDriverError> {
        self.inner.machine_realize_authorized_stage_batch(authority)
    }

    pub(crate) async fn machine_normalize_live_boundary_unavailable(
        &mut self,
        input_id: &InputId,
    ) -> Result<(), RuntimeDriverError> {
        self.require_durability_ready()?;
        let checkpoint = self.persistence_rollback_checkpoint();
        if let Err(error) = self
            .inner
            .machine_normalize_live_boundary_unavailable(input_id)
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "live_boundary_unavailable_normalization",
                error.to_string(),
            ));
        }
        let records = match self.input_rows_for_store_write(std::slice::from_ref(input_id)) {
            Ok(records) => records,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "live_boundary_unavailable_materialization",
                    error.to_string(),
                ));
            }
        };
        if let Err(error) = self
            .store
            .persist_input_states_atomically(&self.runtime_id, &records)
            .await
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "live_boundary_unavailable_commit",
                format!("unavailable-boundary input normalization persist failed: {error}"),
            ));
        }
        Ok(())
    }

    /// Apply input (delegates to inner).
    pub fn apply_input(
        &mut self,
        input_id: &InputId,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> Result<(), crate::traits::RuntimeDriverError> {
        self.require_durability_ready()?;
        self.inner.apply_input(input_id, run_id)
    }

    pub(crate) fn machine_realize_terminal_failure_applied(
        &mut self,
        run_id: &meerkat_core::lifecycle::RunId,
        input_ids: &[InputId],
    ) -> Result<(), crate::traits::RuntimeDriverError> {
        self.inner
            .machine_realize_terminal_failure_applied(run_id, input_ids)
    }

    /// Roll back staged inputs (delegates to inner).
    pub fn rollback_staged(
        &mut self,
        input_ids: &[InputId],
    ) -> Result<(), crate::traits::RuntimeDriverError> {
        self.require_durability_ready()?;
        self.inner.rollback_staged(input_ids)
    }

    /// Resolve queued inputs the generated staging authority refused, making
    /// the machine's disposition durable before returning it.
    ///
    /// Unlike `rollback_staged` - whose mutation is persisted by its caller
    /// (`persist_machine_realized_run_failed`) - nothing downstream of a
    /// staging refusal persists: `prepare_runtime_loop_batch_start` returns a
    /// typed `StageRefused` outcome and the runtime loop simply keeps draining.
    /// So this wrapper owns the commit, exactly as `abandon_queued_input` does.
    ///
    /// BOTH dispositions are durable facts, not just the terminal one:
    /// - Abandoned: the terminal truth the caller's waiter was already failed
    ///   on. Without the commit the durable row still reads Queued with its
    ///   lane, recovery re-admits it, and work the caller was told was
    ///   abandoned executes after a restart.
    /// - Deferred: the incremented attempt count and the re-minted admission
    ///   sequence. Without the commit a restart restores the refused input as
    ///   the fifo head with its old attempt count, so the valve never advances
    ///   and the 0.8.22 wedge reconstitutes across the restart boundary.
    ///
    /// Fail-closed: every fallible step between the staged DSL transition and
    /// the durable commit restores the pre-transition checkpoint (K11).
    #[cfg(test)]
    pub(crate) async fn resolve_unstageable_queued_inputs(
        &mut self,
        input_ids: &[InputId],
    ) -> Result<Vec<InputId>, crate::traits::RuntimeDriverError> {
        let prepared = self.prepare_unstageable_queued_inputs(input_ids)?;
        self.commit_prepared_unstageable_queued_inputs(prepared)
            .await
    }

    pub(crate) fn prepare_unstageable_queued_inputs(
        &mut self,
        input_ids: &[InputId],
    ) -> Result<PreparedUnstageableQueuedResolution, crate::traits::RuntimeDriverError> {
        self.require_durability_ready()?;
        let checkpoint = self.persistence_rollback_checkpoint();
        // The change set mirrors the inner skip: the persistence helpers fail
        // closed on an untracked id, and the inner resolution deliberately
        // skips ids that own no queued state, so a batch member the driver does
        // not track must not turn the never-starve floor back into a hard
        // failure that drops the wake.
        let changed_input_ids = input_ids
            .iter()
            .filter(|input_id| self.inner.stored_input_state(input_id).is_some())
            .cloned()
            .collect::<Vec<_>>();
        let abandoned = match self.inner.resolve_unstageable_queued_inputs(input_ids) {
            Ok(abandoned) => abandoned,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "resolve_unstageable_queued_inputs",
                    error.to_string(),
                ));
            }
        };
        Ok(PreparedUnstageableQueuedResolution {
            checkpoint,
            changed_input_ids,
            abandoned_input_ids: abandoned,
            cancellation_guard: Some(
                crate::meerkat_machine::driver::PersistentTerminalTransitionCancellationGuard::new(
                    self.durability_health.clone(),
                    "unstageable_queued_resolution",
                ),
            ),
        })
    }

    pub(crate) fn abort_prepared_unstageable_queued_inputs(
        &mut self,
        mut prepared: PreparedUnstageableQueuedResolution,
        operation: &'static str,
        error: crate::traits::RuntimeDriverError,
    ) -> crate::traits::RuntimeDriverError {
        let checkpoint = prepared.checkpoint.take();
        prepared.disarm();
        self.post_transition_failure(checkpoint, operation, error.to_string())
    }

    pub(crate) async fn commit_prepared_unstageable_queued_inputs(
        &mut self,
        mut prepared: PreparedUnstageableQueuedResolution,
    ) -> Result<Vec<InputId>, crate::traits::RuntimeDriverError> {
        let checkpoint = prepared.checkpoint.take();
        let changed_input_ids = std::mem::take(&mut prepared.changed_input_ids);
        if changed_input_ids.is_empty() {
            prepared.disarm();
            return Ok(std::mem::take(&mut prepared.abandoned_input_ids));
        }
        let (checkpoint, input_states, commit) = self.lifecycle_persistence_payload_with_rollback(
            checkpoint,
            &changed_input_ids,
            "unstageable queued input resolution",
        )?;
        if let Err(error) = self
            .store
            .commit_machine_lifecycle(&self.runtime_id, commit, &input_states)
            .await
        {
            let error = self.post_transition_failure(
                checkpoint,
                "resolve_unstageable_queued_inputs_commit",
                format!("unstageable queued input resolution persist failed: {error}"),
            );
            prepared.disarm();
            return Err(error);
        }
        if let Err(error) = self
            .archive_archivable_terminal_inputs_with_staged_audit(&changed_input_ids)
            .await
        {
            let error = self.post_transition_failure(
                None,
                "resolve_unstageable_queued_inputs_archive",
                error.to_string(),
            );
            prepared.disarm();
            return Err(error);
        }
        prepared.disarm();
        Ok(std::mem::take(&mut prepared.abandoned_input_ids))
    }

    /// Persist the just-staged run bindings BEFORE the run executes.
    ///
    /// `StageForRun` binds each contributing input to the run inside the
    /// generated machine, but that fact was previously durable only with the
    /// boundary commit — so a crash mid-run left the executed turn's inputs
    /// durably unbound, indistinguishable by identity from freshly queued
    /// work. Recovery refuses to guess (text is content evidence, never
    /// identity) and would hold such a tail; making the binding durable at
    /// staging closes that window for every run started by this binary.
    /// The rows written are the staged inputs' whole rows, so a requeue mark
    /// the staging cleared is cleared durably with the binding.
    /// Fail-closed: a persist failure aborts the run start.
    pub(crate) async fn persist_staged_input_bindings(
        &self,
        input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        self.require_durability_ready()?;
        let records = self.input_rows_for_store_write(input_ids)?;
        if records.is_empty() {
            return Ok(());
        }
        match self
            .store
            .persist_input_states_atomically(&self.runtime_id, &records)
            .await
        {
            Ok(()) => Ok(()),
            Err(error) => Err(self.mark_durability_reload_required(
                "staged_input_binding_commit",
                format!("atomic staged input binding persist failed: {error}"),
            )),
        }
    }

    /// Clear the requeue marks a graceful stop left on a resumed run's
    /// inputs, durably, as the run starts and before it is dispatched: the
    /// run runs now, so a later crash of it is never read as an expired stop.
    /// Fail-closed like the staged-binding persist: a failed write requires a
    /// reload. Inputs without a mark write nothing.
    pub(crate) async fn clear_resumed_run_stop_marks(
        &mut self,
        input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        if !self.inner.any_stop_requeue_mark(input_ids) {
            return Ok(());
        }
        self.require_durability_ready()?;
        let cleared = self.inner.clear_stop_requeue_marks(input_ids);
        let records = self.input_rows_for_store_write(&cleared)?;
        if records.is_empty() {
            return Ok(());
        }
        match self
            .store
            .persist_input_states_atomically(&self.runtime_id, &records)
            .await
        {
            Ok(()) => Ok(()),
            Err(error) => Err(self.mark_durability_reload_required(
                "resumed_run_stop_mark_clear",
                format!("resumed run stop mark clearing persist failed: {error}"),
            )),
        }
    }

    pub(crate) async fn abandon_pending_inputs(
        &mut self,
        reason: InputAbandonReason,
    ) -> Result<usize, RuntimeDriverError> {
        self.abandon_pending_inputs_committing(reason, &[], None)
            .await
    }

    /// [`Self::abandon_pending_inputs`] for an end that owes a pass for the
    /// answers its sweep makes owed for peer inputs: `peer_end_answers` is
    /// owed once the abandonment is durably committed, before the archival
    /// that follows it.
    pub(crate) async fn abandon_pending_inputs_owing_peer_end_answers(
        &mut self,
        reason: InputAbandonReason,
        peer_end_answers: &mut crate::meerkat_machine::OwedPeerEndAnswerPass,
    ) -> Result<usize, RuntimeDriverError> {
        self.abandon_pending_inputs_committing(reason, &[], Some(peer_end_answers))
            .await
    }

    /// [`Self::abandon_pending_inputs`] whose one commit also writes the rows
    /// of `terminal_rows`: terminal inputs this driver holds with a terminal
    /// batch staged under the same checkpoint (a predecessor settlement's
    /// outcome-unknown answers), so the abandoned rows and those batches land
    /// together or not at all.
    pub(crate) async fn abandon_pending_inputs_with_terminal_rows(
        &mut self,
        reason: InputAbandonReason,
        terminal_rows: &[InputId],
    ) -> Result<usize, RuntimeDriverError> {
        self.abandon_pending_inputs_committing(reason, terminal_rows, None)
            .await
    }

    async fn abandon_pending_inputs_committing(
        &mut self,
        reason: InputAbandonReason,
        terminal_rows: &[InputId],
        peer_end_answers: Option<&mut crate::meerkat_machine::OwedPeerEndAnswerPass>,
    ) -> Result<usize, RuntimeDriverError> {
        self.require_durability_ready()?;
        let mut changed_input_ids = self.inner.active_input_ids();
        for input_id in terminal_rows {
            if !changed_input_ids.contains(input_id) {
                changed_input_ids.push(input_id.clone());
            }
        }
        let checkpoint = self.persistence_rollback_checkpoint();
        let abandoned = match self.inner.abandon_pending_inputs(reason) {
            Ok(abandoned) => abandoned,
            Err(err) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "abandon_pending_inputs",
                    err.to_string(),
                ));
            }
        };
        let (checkpoint, input_states, commit) = self.lifecycle_persistence_payload_with_rollback(
            checkpoint,
            &changed_input_ids,
            "pending input abandon",
        )?;
        if let Err(err) = self
            .store
            .commit_machine_lifecycle(&self.runtime_id, commit, &input_states)
            .await
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "abandon_pending_inputs_commit",
                format!("pending input abandon persist failed: {err}"),
            ));
        }
        // The abandonment is durably committed from here, whatever the
        // archival below does.
        if let Some(peer_end_answers) = peer_end_answers {
            peer_end_answers.owe();
        }
        if let Err(error) = self
            .archive_archivable_terminal_inputs_with_staged_audit(&changed_input_ids)
            .await
        {
            return Err(
                self.committed_end_failure("abandon_pending_inputs_archive", error.to_string())
            );
        }
        Ok(abandoned)
    }

    /// Abandon exactly `input_ids` with `reason` and commit them; see
    /// [`EphemeralRuntimeDriver::abandon_inputs`].
    pub(crate) async fn abandon_inputs(
        &mut self,
        input_ids: &[meerkat_core::lifecycle::InputId],
        reason: InputAbandonReason,
    ) -> Result<usize, RuntimeDriverError> {
        self.require_durability_ready()?;
        let checkpoint = self.persistence_rollback_checkpoint();
        let abandoned = match self.inner.abandon_inputs(input_ids, reason) {
            Ok(abandoned) => abandoned,
            Err(err) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "abandon_inputs",
                    err.to_string(),
                ));
            }
        };
        let (checkpoint, input_states, commit) = self.lifecycle_persistence_payload_with_rollback(
            checkpoint,
            input_ids,
            "input abandon",
        )?;
        if let Err(err) = self
            .store
            .commit_machine_lifecycle(&self.runtime_id, commit, &input_states)
            .await
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "abandon_inputs_commit",
                format!("input abandon persist failed: {err}"),
            ));
        }
        if let Err(error) = self
            .archive_archivable_terminal_inputs_with_staged_audit(input_ids)
            .await
        {
            return Err(self.post_transition_failure(
                None,
                "abandon_inputs_archive",
                error.to_string(),
            ));
        }
        Ok(abandoned)
    }

    /// Reload from the store the terminals a store-owned durable-tail
    /// recovery committed for inputs this driver still holds as non-terminal.
    /// The recovery consumes the rows bound to the run whose tail it commits,
    /// outside this driver (an archive's settle, an observation's settle of a
    /// hosted session, or a materialization's recovery after this
    /// registration recovered its inputs); each such input is adopted in
    /// memory through the generated authority
    /// ([`EphemeralRuntimeDriver::adopt_durable_terminal_input`]). Only the
    /// inputs this driver holds as active are read, one row each: the set
    /// every sweep names. Nothing is written, because the store already holds
    /// the terminal rows. Returns the adopted inputs. Every sweep of the
    /// pending inputs runs this first, so no sweep names an ended input in its
    /// batch or writes over its row.
    ///
    /// A reload that fails leaves this driver's view of those rows unknown, so
    /// it requires a registration-authorized cold reload: no later mutation
    /// through this driver can write over the ended rows.
    pub(crate) async fn adopt_durable_consumed_inputs(
        &mut self,
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        let active = self.inner.active_input_ids();
        self.adopt_durable_terminals_of(&active).await
    }

    /// [`Self::adopt_durable_consumed_inputs`] for exactly `input_ids`: the
    /// inputs a run start is about to stage, read again so that no run stages
    /// an input from this driver's row after the store ended it.
    pub(crate) async fn adopt_durable_terminals_of(
        &mut self,
        input_ids: &[InputId],
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        const OPERATION: &str = "reload of durable-tail recovery terminals";
        let mut adopted = Vec::new();
        for input_id in input_ids {
            let stored = match self
                .store
                .load_input_state(&self.runtime_id, input_id)
                .await
            {
                Ok(Some(stored)) => stored,
                Ok(None) => continue,
                Err(error) => {
                    return Err(self.mark_durability_reload_required(OPERATION, error.to_string()));
                }
            };
            match self.inner.adopt_durable_terminal_input(&stored) {
                Ok(true) => adopted.push(input_id.clone()),
                Ok(false) => {}
                Err(error) => {
                    return Err(self.mark_durability_reload_required(OPERATION, error.to_string()));
                }
            }
        }
        Ok(adopted)
    }

    /// Acknowledge `input_id` for the session's member and commit the row
    /// that now carries the time
    /// ([`EphemeralRuntimeDriver::acknowledge_input`]). Only the
    /// acknowledging arm writes; every other answer changes nothing.
    pub(crate) async fn acknowledge_input(
        &mut self,
        input_id: &meerkat_core::lifecycle::InputId,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Option<crate::input_acknowledgement::InputAcknowledgement>, RuntimeDriverError>
    {
        self.require_durability_ready()?;
        let checkpoint = self.persistence_rollback_checkpoint();
        let answer = match self.inner.acknowledge_input(input_id, now) {
            Ok(answer) => answer,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "acknowledge_input",
                    error.to_string(),
                ));
            }
        };
        if !matches!(
            answer,
            Some(crate::input_acknowledgement::InputAcknowledgement::Acknowledged { .. })
        ) {
            return Ok(answer);
        }
        let (checkpoint, input_states, commit) = self.lifecycle_persistence_payload_with_rollback(
            checkpoint,
            std::slice::from_ref(input_id),
            "input acknowledgement",
        )?;
        if let Err(error) = self
            .store
            .commit_machine_lifecycle(&self.runtime_id, commit, &input_states)
            .await
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "acknowledge_input_commit",
                format!("input acknowledgement persist failed: {error}"),
            ));
        }
        Ok(answer)
    }

    pub(crate) async fn abandon_queued_input(
        &mut self,
        input_id: &meerkat_core::lifecycle::InputId,
        reason: InputAbandonReason,
    ) -> Result<bool, RuntimeDriverError> {
        self.require_durability_ready()?;
        #[cfg(test)]
        if std::mem::take(&mut self.step_input_out_of_queue_before_next_abandon_for_test) {
            self.inner.apply_without_run_for_test(input_id)?;
        }
        let checkpoint = self.persistence_rollback_checkpoint();
        let abandoned = match self.inner.abandon_queued_input(input_id, reason) {
            Ok(abandoned) => abandoned,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "abandon_queued_input",
                    error.to_string(),
                ));
            }
        };
        if !abandoned {
            return Ok(false);
        }
        let (checkpoint, input_states, commit) = self.lifecycle_persistence_payload_with_rollback(
            checkpoint,
            std::slice::from_ref(input_id),
            "tracked input cancel",
        )?;
        if let Err(error) = self
            .store
            .commit_machine_lifecycle(&self.runtime_id, commit, &input_states)
            .await
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "abandon_queued_input_commit",
                format!("tracked input cancel persist failed: {error}"),
            ));
        }
        if let Err(error) = self
            .archive_queued_abandonment_after_durable_commit(input_id)
            .await
        {
            return Err(self.post_transition_failure(
                None,
                "abandon_queued_input_archive",
                error.to_string(),
            ));
        }
        Ok(true)
    }

    /// Release the resumable run `run_id` to ordinary requeue and commit the
    /// requeued inputs. See
    /// [`crate::driver::ephemeral::EphemeralRuntimeDriver::release_resumable_run_inputs`]
    /// for when releasing is safe.
    pub(crate) async fn release_resumable_run(
        &mut self,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> Result<Vec<meerkat_core::lifecycle::InputId>, RuntimeDriverError> {
        self.require_durability_ready()?;
        let checkpoint = self.persistence_rollback_checkpoint();
        let requeued = match self.inner.release_resumable_run_inputs(run_id) {
            Ok(requeued) => requeued,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "release_resumable_run",
                    error.to_string(),
                ));
            }
        };
        if requeued.is_empty() {
            return Ok(requeued);
        }
        let (checkpoint, input_states, commit) = self.lifecycle_persistence_payload_with_rollback(
            checkpoint,
            &requeued,
            "resumable run release",
        )?;
        if let Err(error) = self
            .store
            .commit_machine_lifecycle(&self.runtime_id, commit, &input_states)
            .await
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "release_resumable_run_commit",
                format!("resumable run release persist failed: {error}"),
            ));
        }
        Ok(requeued)
    }

    /// Settle the resumable run `run_id`, abandoning the inputs it still
    /// holds with `reason` (receipt-less reasons only), and commit them.
    pub(crate) async fn settle_resumable_run(
        &mut self,
        run_id: &meerkat_core::lifecycle::RunId,
        reason: InputAbandonReason,
    ) -> Result<Vec<meerkat_core::lifecycle::InputId>, RuntimeDriverError> {
        self.require_durability_ready()?;
        let checkpoint = self.persistence_rollback_checkpoint();
        let abandoned = match self.inner.settle_resumable_run_inputs(run_id, reason) {
            Ok(abandoned) => abandoned,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "settle_resumable_run",
                    error.to_string(),
                ));
            }
        };
        if abandoned.is_empty() {
            return Ok(abandoned);
        }
        let (checkpoint, input_states, commit) = self.lifecycle_persistence_payload_with_rollback(
            checkpoint,
            &abandoned,
            "resumable run settlement",
        )?;
        if let Err(error) = self
            .store
            .commit_machine_lifecycle(&self.runtime_id, commit, &input_states)
            .await
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "settle_resumable_run_commit",
                format!("resumable run settlement persist failed: {error}"),
            ));
        }
        if let Err(error) = self
            .archive_archivable_terminal_inputs_with_staged_audit(&abandoned)
            .await
        {
            return Err(self.post_transition_failure(
                None,
                "settle_resumable_run_archive",
                error.to_string(),
            ));
        }
        Ok(abandoned)
    }

    /// The archival that follows the durable commit of
    /// [`Self::abandon_queued_input`].
    async fn archive_queued_abandonment_after_durable_commit(
        &mut self,
        input_id: &meerkat_core::lifecycle::InputId,
    ) -> Result<(), RuntimeDriverError> {
        #[cfg(test)]
        if std::mem::take(&mut self.force_queued_abandon_archive_failure_for_test) {
            return Err(RuntimeDriverError::Internal(
                "forced terminal-input archive failure after the durable commit".to_string(),
            ));
        }
        self.archive_archivable_terminal_inputs_with_staged_audit(std::slice::from_ref(input_id))
            .await
    }

    /// Recycle the in-memory driver shell while preserving canonical pending
    /// work from durable runtime truth.
    ///
    /// Unlike `reset()`, this must not abandon queued/staged work.
    pub(crate) async fn recycle_preserving_work(&mut self) -> Result<usize, RuntimeDriverError> {
        self.require_durability_ready()?;
        let checkpoint = self.persistence_rollback_checkpoint();
        let transferred = match self.inner.recycle_preserving_work() {
            Ok(transferred) => transferred,
            Err(err) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "recycle_preserving_work",
                    err.to_string(),
                ));
            }
        };
        let (checkpoint, input_states, commit) =
            self.lifecycle_persistence_payload_with_rollback(checkpoint, &[], "recycle")?;
        if let Err(err) = self
            .store
            .commit_machine_lifecycle(&self.runtime_id, commit, &input_states)
            .await
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "recycle_commit",
                format!("recycle persist failed: {err}"),
            ));
        }

        self.inner.sync_control_projection_from_dsl_authority();
        Ok(transferred)
    }

    pub(crate) async fn realize_retire_lifecycle(
        &mut self,
    ) -> Result<crate::traits::RetireReport, RuntimeDriverError> {
        self.require_durability_ready()?;
        let checkpoint = self.persistence_rollback_checkpoint();
        let report = self.inner.finalize_retire();
        // Restore the checkpoint on classification failure: an early `?` here
        // would leave the finalized retire state live without rollback.
        let target_state = match self.runtime_state_for_persistence() {
            Ok(target_state) => target_state,
            Err(err) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "retire_lifecycle_classification",
                    err.to_string(),
                ));
            }
        };
        self.commit_lifecycle_with_rollback(checkpoint, &[], target_state, "retire")
            .await?;
        self.inner.sync_control_projection_from_dsl_authority();
        Ok(report)
    }

    pub(crate) async fn realize_reset_lifecycle(
        &mut self,
        runless_terminal: &mut crate::meerkat_machine::RunlessTerminalAnnouncement,
    ) -> Result<crate::traits::ResetReport, RuntimeDriverError> {
        self.require_durability_ready()?;
        let changed_input_ids = self.inner.active_input_ids();
        let checkpoint = self.persistence_rollback_checkpoint();
        let report = match self.inner.reset_cleanup() {
            Ok(report) => report,
            Err(err) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "reset_cleanup",
                    err.to_string(),
                ));
            }
        };
        // Restore the checkpoint on classification failure: an early `?` here
        // would leave the reset-cleaned state live without rollback.
        let target_state = match self.runtime_state_for_persistence() {
            Ok(target_state) => target_state,
            Err(err) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "reset_lifecycle_classification",
                    err.to_string(),
                ));
            }
        };
        self.commit_lifecycle_with_rollback(checkpoint, &changed_input_ids, target_state, "reset")
            .await?;
        // The abandoned inputs are durably terminal from here, whatever the
        // archival below does.
        if report.inputs_abandoned > 0 {
            runless_terminal.owe();
        }
        if let Err(error) = self
            .archive_archivable_terminal_inputs_with_staged_audit(&changed_input_ids)
            .await
        {
            return Err(self.post_transition_failure(
                None,
                "reset_terminal_archive",
                error.to_string(),
            ));
        }
        self.inner.sync_control_projection_from_dsl_authority();
        Ok(report)
    }

    pub(crate) fn prepare_destroy_lifecycle(
        &mut self,
    ) -> Result<(Vec<InputId>, DestroyReport), RuntimeDriverError> {
        self.require_durability_ready()?;
        let changed_input_ids = self.inner.active_input_ids();
        let abandoned = match self.inner.destroy_cleanup() {
            Ok(abandoned) => abandoned,
            Err(err) => {
                return Err(self.post_transition_failure(None, "destroy_cleanup", err.to_string()));
            }
        };
        Ok((
            changed_input_ids,
            DestroyReport {
                inputs_abandoned: abandoned,
            },
        ))
    }

    pub(crate) async fn commit_prepared_destroy_lifecycle(
        &mut self,
        changed_input_ids: Vec<InputId>,
        runless_terminal: &mut crate::meerkat_machine::RunlessTerminalAnnouncement,
        peer_end_answers: &mut crate::meerkat_machine::OwedPeerEndAnswerPass,
    ) -> Result<(), RuntimeDriverError> {
        self.require_durability_ready()?;
        let target_state = match self.runtime_state_for_persistence() {
            Ok(target_state) => target_state,
            Err(err) => {
                return Err(self.post_transition_failure(
                    None,
                    "destroy_lifecycle_classification",
                    err.to_string(),
                ));
            }
        };
        self.commit_lifecycle_with_rollback(None, &changed_input_ids, target_state, "destroy")
            .await?;
        // The destroy is durably committed from here, whatever the archival
        // below does: the answers its sweep made owed for peer inputs are
        // to be sent, also for a record the sweep ended with no input left
        // to abandon.
        peer_end_answers.owe();
        // The destroyed inputs are durably terminal from here as well.
        if !changed_input_ids.is_empty() {
            runless_terminal.owe();
        }
        if let Err(error) = self
            .archive_archivable_terminal_inputs_with_staged_audit(&changed_input_ids)
            .await
        {
            return Err(self.committed_end_failure("destroy_terminal_archive", error.to_string()));
        }
        self.inner.sync_control_projection_from_dsl_authority();
        Ok(())
    }

    pub(crate) fn rollback_prepared_destroy_lifecycle(&self) -> RuntimeDriverError {
        self.mark_durability_reload_required(
            "destroy_preparation_rollback",
            "prepared destroy could not reach its durable commit boundary",
        )
    }

    pub(crate) async fn finalize_runtime_executor_exit(
        &mut self,
        retained_before_exit: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        self.require_durability_ready()?;
        let changed_input_ids = self.inner.active_input_ids();
        let checkpoint = self.persistence_rollback_checkpoint();
        if let Err(err) = self.inner.apply_runtime_executor_exited_authority() {
            return Err(self.post_transition_failure(
                checkpoint,
                "runtime_executor_exit",
                err.to_string(),
            ));
        }
        if let Err(err) = self.inner.stop_runtime_cleanup(retained_before_exit) {
            return Err(self.post_transition_failure(
                checkpoint,
                "stop_runtime_cleanup",
                err.to_string(),
            ));
        }
        // Resolve the durable target BEFORE handing the checkpoint to the
        // commit helper, so a classification failure restores the staged
        // executor-exit state instead of leaving it live without rollback.
        let target_state = match self.runtime_state_for_persistence() {
            Ok(target_state) => target_state,
            Err(err) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "stop_lifecycle_classification",
                    err.to_string(),
                ));
            }
        };
        self.commit_lifecycle_with_rollback(checkpoint, &changed_input_ids, target_state, "stop")
            .await?;
        // The stop's sweep is durably committed from here: an archival
        // that fails below leaves the answers that sweep made owed for
        // peer inputs claimable.
        if let Err(error) = self
            .archive_archivable_terminal_inputs_with_staged_audit(&changed_input_ids)
            .await
        {
            return Err(self.committed_end_failure("stop_terminal_archive", error.to_string()));
        }
        self.inner.sync_control_projection_from_dsl_authority();
        Ok(())
    }

    pub(crate) fn machine_realize_boundary_applied_in_memory(
        &mut self,
        run_id: &RunId,
        receipt: &RunBoundaryReceipt,
    ) -> Result<(), RuntimeDriverError> {
        self.inner.machine_realize_boundary_applied(run_id, receipt)
    }

    pub(crate) fn machine_realize_run_completed_in_memory(
        &mut self,
        run_id: &RunId,
        consumed_input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        self.inner
            .machine_realize_run_completed(run_id, consumed_input_ids)
    }

    pub(crate) async fn machine_realize_live_boundary_context_injected(
        &mut self,
        run_id: &RunId,
        input_ids: &[InputId],
        stage_authority: crate::meerkat_machine::driver::AuthorizedStageForRun,
        session: Option<BoundSessionCommit>,
        owner_session_id: &meerkat_core::types::SessionId,
    ) -> Result<PreparedRuntimeSessionCommitResult, RuntimeDriverError> {
        self.require_durability_ready()?;
        let checkpoint = self.persistence_rollback_checkpoint();
        let receipt = match self.inner.machine_realize_live_boundary_context_injected(
            run_id,
            input_ids,
            stage_authority,
        ) {
            Ok(receipt) => receipt,
            Err(err) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "live_boundary_realization",
                    err.to_string(),
                ));
            }
        };
        let input_updates = match self.input_rows_for_store_write(input_ids) {
            Ok(input_updates) => input_updates,
            Err(err) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "live_boundary_input_materialization",
                    err.to_string(),
                ));
            }
        };
        // A context receipt that carries no session image is a mid-run
        // checkpoint of the run: it commits beside the provisional tail the
        // run's round commits keep standing.
        let request = match session {
            Some(session) => self.prepare_success_boundary(
                Some(session),
                receipt.clone(),
                input_updates,
                owner_session_id.clone(),
            ),
            None => PreparedRuntimeSessionCommit::run_checkpoint(
                receipt.clone(),
                input_updates,
                owner_session_id.clone(),
            ),
        };
        let request = match request {
            Ok(request) => request,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "live_boundary_promotion_validation",
                    format!("runtime live-boundary promotion is invalid: {error}"),
                ));
            }
        };
        let result = match self
            .store
            .commit_prepared_session_boundary(&self.runtime_id, request)
            .await
        {
            Ok(result) => result,
            Err(err) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "live_boundary_commit",
                    format!("runtime live-boundary context commit failed: {err}"),
                ));
            }
        };
        Ok(result)
    }

    /// Stamp one owner request-only contribution onto the run's next
    /// checkpoint receipt and make that receipt durable, before the caller
    /// publishes the parked context to the runner. The receipt is a mid-run
    /// checkpoint of the run, committed beside the provisional tail the run's
    /// round commits keep standing.
    pub(crate) async fn machine_realize_live_boundary_owner_context(
        &mut self,
        run_id: &RunId,
        contribution_id: &str,
        owner_session_id: &meerkat_core::types::SessionId,
    ) -> Result<RunBoundaryReceipt, RuntimeDriverError> {
        self.require_durability_ready()?;
        let checkpoint = self.persistence_rollback_checkpoint();
        let receipt = match self
            .inner
            .machine_resolve_live_boundary_owner_context_receipt(run_id, contribution_id)
        {
            Ok(receipt) => receipt,
            Err(err) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "live_boundary_owner_receipt",
                    err.to_string(),
                ));
            }
        };
        let request = match PreparedRuntimeSessionCommit::run_checkpoint(
            receipt.clone(),
            Vec::new(),
            owner_session_id.clone(),
        ) {
            Ok(request) => request,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "live_boundary_owner_receipt_validation",
                    format!("owner boundary receipt is invalid: {error}"),
                ));
            }
        };
        if let Err(err) = self
            .store
            .commit_prepared_session_boundary(&self.runtime_id, request)
            .await
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "live_boundary_owner_receipt_commit",
                format!("owner boundary receipt commit failed: {err}"),
            ));
        }
        Ok(receipt)
    }

    /// Join one durable-class Steer input to the current run and make its
    /// Staged binding (`last_run_id`) durable BEFORE the caller publishes the
    /// payload to the parked runner. A generated guard refusal changes
    /// nothing, in memory or in the store. A store failure never abandons the
    /// input: the compatibility profile restores the Queued checkpoint, and a
    /// durability-tracked profile requires a reload from the store, where the
    /// row is still Queued.
    pub(crate) async fn machine_join_live_boundary_durable_append(
        &mut self,
        run_id: &RunId,
        input_id: &InputId,
        witness: meerkat_core::CoreBoundaryDeliveryWitness,
    ) -> Result<crate::meerkat_machine::driver::LiveBoundaryJoinOutcome, RuntimeDriverError> {
        self.require_durability_ready()?;
        let checkpoint = self.persistence_rollback_checkpoint();
        if let Err(error) = self
            .inner
            .machine_join_live_boundary_durable_append(run_id, input_id, witness)
        {
            return Ok(
                crate::meerkat_machine::driver::LiveBoundaryJoinOutcome::Refused {
                    reason: error.to_string(),
                },
            );
        }
        let records = match self.input_rows_for_store_write(std::slice::from_ref(input_id)) {
            Ok(records) => records,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "live_boundary_join_materialization",
                    error.to_string(),
                ));
            }
        };
        if let Err(error) = self
            .store
            .persist_input_states_atomically(&self.runtime_id, &records)
            .await
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "live_boundary_join_commit",
                format!("durable live-boundary join persist failed: {error}"),
            ));
        }
        Ok(crate::meerkat_machine::driver::LiveBoundaryJoinOutcome::Joined)
    }

    /// Resolve every durable join of `run_id` and make the requeued rows
    /// durable. Retained rows stay Staged until the run's own terminal commit
    /// (or their checkpoint consumption) persists them.
    pub(crate) async fn machine_resolve_live_boundary_joins(
        &mut self,
        run_id: &RunId,
    ) -> Result<crate::meerkat_machine::driver::LiveBoundaryJoinResolution, RuntimeDriverError>
    {
        self.require_durability_ready()?;
        let checkpoint = self.persistence_rollback_checkpoint();
        let resolution = match self.inner.machine_resolve_live_boundary_joins(run_id) {
            Ok(resolution) => resolution,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "live_boundary_join_resolution",
                    error.to_string(),
                ));
            }
        };
        if resolution.requeued.is_empty() {
            return Ok(resolution);
        }
        let records = match self.input_rows_for_store_write(&resolution.requeued) {
            Ok(records) => records,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "live_boundary_join_requeue_materialization",
                    error.to_string(),
                ));
            }
        };
        if let Err(error) = self
            .store
            .persist_input_states_atomically(&self.runtime_id, &records)
            .await
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "live_boundary_join_requeue_commit",
                format!("durable live-boundary requeue persist failed: {error}"),
            ));
        }
        Ok(resolution)
    }

    /// Terminalize one unretained join of a stopped run as `Cancelled` and
    /// commit its row (with the completion batch the caller staged) before
    /// the run's terminal realization.
    pub(crate) async fn machine_cancel_stopped_live_boundary_join(
        &mut self,
        run_id: &RunId,
        input_id: &InputId,
    ) -> Result<(), RuntimeDriverError> {
        self.require_durability_ready()?;
        let checkpoint = self.persistence_rollback_checkpoint();
        if let Err(err) = self
            .inner
            .machine_cancel_stopped_live_boundary_join(run_id, input_id)
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "stopped_live_boundary_join_cancellation",
                err.to_string(),
            ));
        }
        let changed = std::slice::from_ref(input_id);
        let (checkpoint, input_states, commit) = self.lifecycle_persistence_payload_with_rollback(
            checkpoint,
            changed,
            "stopped-run live-boundary join cancellation",
        )?;
        if let Err(err) = self
            .store
            .commit_machine_lifecycle(&self.runtime_id, commit, &input_states)
            .await
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "stopped_live_boundary_join_commit",
                format!("stopped-run live-boundary join cancellation persist failed: {err}"),
            ));
        }
        if let Err(error) = self
            .archive_archivable_terminal_inputs_with_staged_audit(changed)
            .await
        {
            return Err(self.post_transition_failure(
                None,
                "stopped_live_boundary_join_archive",
                error.to_string(),
            ));
        }
        Ok(())
    }

    /// Consume one Retained durable join with a live-boundary checkpoint
    /// receipt committed together with its input row. The receipt is a
    /// checkpoint of the still-current run, committed beside the provisional
    /// tail its round commits left standing.
    pub(crate) async fn machine_consume_retained_live_boundary_join(
        &mut self,
        run_id: &RunId,
        input_id: &InputId,
        owner_session_id: &meerkat_core::types::SessionId,
    ) -> Result<PreparedRuntimeSessionCommitResult, RuntimeDriverError> {
        self.require_durability_ready()?;
        let checkpoint = self.persistence_rollback_checkpoint();
        let receipt = match self
            .inner
            .machine_consume_retained_live_boundary_join(run_id, input_id)
        {
            Ok(receipt) => receipt,
            Err(err) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "live_boundary_join_consumption",
                    err.to_string(),
                ));
            }
        };
        let input_updates = match self.input_rows_for_store_write(std::slice::from_ref(input_id)) {
            Ok(input_updates) => input_updates,
            Err(err) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "live_boundary_join_consumption_materialization",
                    err.to_string(),
                ));
            }
        };
        let request = match PreparedRuntimeSessionCommit::run_checkpoint(
            receipt,
            input_updates,
            owner_session_id.clone(),
        ) {
            Ok(request) => request,
            Err(error) => {
                return Err(self.post_transition_failure(
                    checkpoint,
                    "live_boundary_join_consumption_validation",
                    format!("durable live-boundary consumption is invalid: {error}"),
                ));
            }
        };
        match self
            .store
            .commit_prepared_session_boundary(&self.runtime_id, request)
            .await
        {
            Ok(result) => Ok(result),
            Err(err) => Err(self.post_transition_failure(
                checkpoint,
                "live_boundary_join_consumption_commit",
                format!("durable live-boundary consumption commit failed: {err}"),
            )),
        }
    }

    pub(crate) async fn machine_commit_completed_boundary_snapshot(
        &mut self,
        receipt: &RunBoundaryReceipt,
        session: Option<BoundSessionCommit>,
        owner_session_id: &meerkat_core::types::SessionId,
    ) -> Result<PreparedRuntimeSessionCommitResult, RuntimeDriverError> {
        self.require_durability_ready()?;
        let input_updates = self.input_rows_for_store_write(&receipt.contributing_input_ids)?;
        let request = self
            .prepare_success_boundary(
                session,
                receipt.clone(),
                input_updates,
                owner_session_id.clone(),
            )
            .map_err(|error| {
                self.post_transition_failure(
                    None,
                    "completed_boundary_promotion_validation",
                    format!("runtime completed-boundary promotion is invalid: {error}"),
                )
            })?;
        let result = self
            .store
            .commit_prepared_session_boundary(&self.runtime_id, request)
            .await
            .map_err(|e| {
                self.post_transition_failure(
                    None,
                    "completed_boundary_commit",
                    format!("runtime completed-boundary commit failed: {e}"),
                )
            })?;
        if let Err(error) = self
            .archive_archivable_terminal_inputs_with_staged_audit(&receipt.contributing_input_ids)
            .await
        {
            return Err(self.post_transition_failure(
                None,
                "completed_boundary_archive",
                error.to_string(),
            ));
        }
        Ok(result)
    }

    /// Persist a failed-run realization whose generated input transitions and
    /// directed terminal outboxes have already been staged in `inner` by the
    /// shared `DriverEntry` owner. Keeping this persistence step after the
    /// shared realization makes the queued/abandoned split and its exact
    /// terminal recipient batch one atomic store commit.
    pub(crate) async fn persist_machine_realized_run_failed(
        &mut self,
        realization: crate::meerkat_machine::driver::MachineRunFailureRealization,
    ) -> Result<Option<PreparedRuntimeSessionCommitResult>, RuntimeDriverError> {
        let crate::meerkat_machine::driver::MachineRunFailureRealization {
            run_id,
            contributing_input_ids,
            replay_plan,
            terminal_error,
            runtime_apply_failure,
            contributor_disposition,
            applied_commit,
        } = realization;
        self.require_durability_ready()?;
        let terminal_input_ids = self
            .inner
            .archivable_terminal_input_ids_in(&contributing_input_ids)?;
        let checkpoint = self.persistence_rollback_checkpoint();
        let failure_cause = runtime_apply_failure.as_ref().map(|failure| failure.kind);
        tracing::debug!(
            run_id = ?run_id,
            contributors = contributing_input_ids.len(),
            replay_kind = replay_plan.notice_kind,
            contributor_disposition = contributor_disposition.as_str(),
            error = terminal_error,
            failure_cause = ?failure_cause,
            "persistent driver realized machine-owned failed-run replay"
        );
        let (checkpoint, input_states, commit) = self.lifecycle_persistence_payload_with_rollback(
            checkpoint,
            &contributing_input_ids,
            "failed-run terminal event",
        )?;
        let persist_result = if let Some(applied_commit) = applied_commit {
            let request = self.prepare_machine_terminal_boundary(
                applied_commit.session,
                applied_commit.receipt,
                commit,
                input_states,
                applied_commit.owner_session_id,
            );
            match request {
                Ok(request) => self
                    .store
                    .commit_prepared_session_boundary(&self.runtime_id, request)
                    .await
                    .map(Some),
                Err(error) => Err(error),
            }
        } else {
            self.store
                .commit_machine_lifecycle(&self.runtime_id, commit, &input_states)
                .await
                .map(|()| None)
        };
        match persist_result {
            Ok(result) => {
                if let Err(error) = self
                    .archive_archivable_terminal_inputs_with_staged_audit(&terminal_input_ids)
                    .await
                {
                    return Err(self.post_transition_failure(
                        None,
                        "failed_run_terminal_archive",
                        error.to_string(),
                    ));
                }
                Ok(result)
            }
            Err(err) => Err(self.post_transition_failure(
                checkpoint,
                "failed_run_terminal_commit",
                format!("terminal event persist failed: {err}"),
            )),
        }
    }

    pub(crate) async fn machine_realize_run_cancelled(
        &mut self,
        run_id: &RunId,
        contributing_input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        self.require_durability_ready()?;
        let checkpoint = self.persistence_rollback_checkpoint();
        if let Err(err) = self
            .inner
            .machine_realize_run_cancelled(run_id, contributing_input_ids)
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "cancelled_run_realization",
                err.to_string(),
            ));
        }
        tracing::debug!(
            run_id = ?run_id,
            contributors = contributing_input_ids.len(),
            "persistent driver realized machine-owned cancelled run"
        );
        let (checkpoint, input_states, commit) = self.lifecycle_persistence_payload_with_rollback(
            checkpoint,
            contributing_input_ids,
            "cancelled-run terminal event",
        )?;
        if let Err(err) = self
            .store
            .commit_machine_lifecycle(&self.runtime_id, commit, &input_states)
            .await
        {
            return Err(self.post_transition_failure(
                checkpoint,
                "cancelled_run_terminal_commit",
                format!("terminal cancellation persist failed: {err}"),
            ));
        }
        if let Err(error) = self
            .archive_archivable_terminal_inputs_with_staged_audit(contributing_input_ids)
            .await
        {
            return Err(self.post_transition_failure(
                None,
                "cancelled_run_terminal_archive",
                error.to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl RuntimeDriver for PersistentRuntimeDriver {
    async fn accept_input(&mut self, input: Input) -> Result<AcceptOutcome, RuntimeDriverError> {
        self.require_durability_ready()?;
        let resolved = self.resolve_admission(&input)?;
        self.accept_resolved_input(input, resolved).await
    }

    async fn on_runtime_event(
        &mut self,
        event: RuntimeEventEnvelope,
    ) -> Result<(), RuntimeDriverError> {
        self.require_durability_ready()?;
        self.inner.on_runtime_event(event).await
    }

    async fn recover(&mut self) -> Result<RecoveryReport, RuntimeDriverError> {
        Err(RuntimeDriverError::RecoveryRepairBlocked {
            evidence_digest: None,
            reason: "persistent driver recovery requires registration-authorized lifecycle \
                     convergence and an exact store-owned input-set revision; direct compatibility \
                     recovery is no longer supported"
                .to_string(),
        })
    }

    fn runtime_state(&self) -> RuntimeState {
        self.inner.runtime_state()
    }

    fn input_state(&self, input_id: &InputId) -> Option<&InputState> {
        self.inner.input_state(input_id)
    }

    fn input_phase(&self, input_id: &InputId) -> Option<InputLifecycleState> {
        self.inner.input_phase(input_id)
    }

    fn input_last_run_id(&self, input_id: &InputId) -> Option<RunId> {
        self.inner.input_last_run_id(input_id)
    }

    fn input_last_boundary_sequence(&self, input_id: &InputId) -> Option<u64> {
        self.inner.input_last_boundary_sequence(input_id)
    }

    fn stored_input_state(&self, input_id: &InputId) -> Option<StoredInputState> {
        self.inner.stored_input_state(input_id)
    }

    fn stored_input_states_snapshot(&self) -> Result<Vec<StoredInputState>, RuntimeDriverError> {
        self.inner.stored_input_states_snapshot()
    }

    fn input_id_for_idempotency_key(&self, idempotency_key: &str) -> Option<InputId> {
        self.inner.input_id_for_idempotency_key(idempotency_key)
    }

    fn active_input_ids(&self) -> Vec<InputId> {
        self.inner.active_input_ids()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use chrono::Utc;
    use meerkat_core::lifecycle::InputId;
    use meerkat_core::types::SessionId;

    fn durable_live_bridge_evidence() -> crate::live_execution::LiveBridgeRecoveryImage {
        serde_json::from_value(serde_json::json!({
            "operations": [
                {
                    "operation_id": "op-in-flight",
                    "channel_id": "channel-in-flight",
                    "interaction_id": "interaction-in-flight",
                    "provider_turn_ref": "turn-in-flight",
                    "provider_delegation_ref": "delegation-in-flight",
                    "provider_call_ref": "call-in-flight",
                    "source_agent_identity": "executor-in-flight",
                    "canonical_context_revision": "context-in-flight",
                    "request_digest": "sha256:request-in-flight",
                    "phase": "execution_running",
                    "terminal": null,
                    "result_digest": null,
                    "cancellation_reason": "restart",
                    "submission_output_kind": null,
                    "submission_digest": null,
                    "submission_state": null,
                    "current_for_channel": false,
                    "channel_revoked": true
                },
                {
                    "operation_id": "op-ambiguous",
                    "channel_id": "channel-ambiguous",
                    "interaction_id": "interaction-ambiguous",
                    "provider_turn_ref": "turn-ambiguous",
                    "provider_delegation_ref": "delegation-ambiguous",
                    "provider_call_ref": "call-ambiguous",
                    "source_agent_identity": "executor-ambiguous",
                    "canonical_context_revision": "context-ambiguous",
                    "request_digest": "sha256:request-ambiguous",
                    "phase": "execution_terminal",
                    "terminal": "completed",
                    "result_digest": "sha256:result-ambiguous",
                    "cancellation_reason": "channel_close",
                    "submission_output_kind": "success",
                    "submission_digest": "sha256:submission-ambiguous",
                    "submission_state": "submission_ambiguous",
                    "current_for_channel": false,
                    "channel_revoked": true
                }
            ]
        }))
        .expect("valid durable live bridge test image")
    }

    fn apply_machine_input(
        driver: &mut PersistentRuntimeDriver,
        input: crate::meerkat_machine::dsl::MeerkatMachineInput,
    ) {
        let authority = driver.inner_ref().shared_dsl_authority();
        let mut authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(&mut *authority, input)
            .expect("generated test transition");
    }

    fn make_prompt(text: &str) -> Input {
        Input::Prompt(crate::input::PromptInput {
            injected_context: Vec::new(),
            header: crate::input::InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: crate::input::InputOrigin::Operator,
                durability: crate::input::InputDurability::Durable,
                visibility: crate::input::InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            content: text.into(),
            typed_turn_appends: Vec::new(),
            turn_metadata: None,
        })
    }

    /// A SQLite store with cross-process hosting claims, as a realm opens it.
    #[cfg(feature = "sqlite-store")]
    fn cross_process_sqlite_store(dir: &std::path::Path) -> Arc<dyn RuntimeStore> {
        let store: Arc<dyn RuntimeStore> = Arc::new(
            crate::store::SqliteRuntimeStore::new(dir.join("runtime.sqlite3"))
                .unwrap()
                .with_hosting_paths(crate::session_hosting::HostingPaths {
                    hosting_lock_dir: dir.join("hosting"),
                    cold_delivery_lock: dir.join("delivery").join("cold-delivery.lock"),
                    database: None,
                }),
        );
        assert!(store.hosting_capability().is_cross_process());
        store
    }

    /// A persistent driver over a store with cross-process hosting claims
    /// stages consent scope in that store's hosting domain, under every
    /// constructor; over a store without such claims it stages none.
    #[cfg(feature = "sqlite-store")]
    #[test]
    fn the_consent_scope_domain_is_the_store_hosting_domain() {
        let dir = tempfile::tempdir().unwrap();
        let store = cross_process_sqlite_store(dir.path());
        let blobs: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let runtime_id = LogicalRuntimeId::new("consent-scope-domain");
        let expected = store.hosting_capability().domain_ref();
        assert!(expected.is_some());
        let registered = registered_driver(&runtime_id, &store, &blobs);
        assert_eq!(registered.inner.consent_scope_domain(), expected.as_ref());
        let plain = PersistentRuntimeDriver::new(runtime_id.clone(), store, blobs.clone());
        assert_eq!(plain.inner.consent_scope_domain(), expected.as_ref());

        let claimless: Arc<dyn RuntimeStore> = Arc::new(
            crate::store::SqliteRuntimeStore::new(dir.path().join("claimless.sqlite3")).unwrap(),
        );
        assert!(!claimless.hosting_capability().is_cross_process());
        let unscoped = PersistentRuntimeDriver::new(runtime_id, claimless, blobs);
        assert_eq!(unscoped.inner.consent_scope_domain(), None);
    }

    /// A persistent driver as a registration builds it: with the shared
    /// durability health a failed commit degrades.
    #[cfg(feature = "sqlite-store")]
    fn registered_driver(
        runtime_id: &LogicalRuntimeId,
        store: &Arc<dyn RuntimeStore>,
        blobs: &Arc<dyn BlobStore>,
    ) -> PersistentRuntimeDriver {
        PersistentRuntimeDriver::new_with_control_and_durability_health(
            runtime_id.clone(),
            Arc::clone(store),
            Arc::clone(blobs),
            Arc::new(StdRwLock::new(
                crate::driver::ephemeral::RuntimeControlProjection::default(),
            )),
            crate::driver::ephemeral::new_ingress_dsl_authority(),
            crate::meerkat_machine::driver::ready_durability_health_for_test(),
        )
    }

    #[cfg(feature = "sqlite-store")]
    fn keyed_prompt(text: &str, key: &str) -> Input {
        let mut input = make_prompt(text);
        if let Input::Prompt(prompt) = &mut input {
            prompt.header.idempotency_key = Some(crate::identifiers::IdempotencyKey::new(key));
        }
        input
    }

    /// #1813 (ADR R6): an admission whose duplicate check found no holder of
    /// its key, then met another writer's mapping for it at its
    /// post-transition commit (a writer that bypassed the session's hosting
    /// claim), fails closed under either replay policy: the typed
    /// claim-invariant violation, the shared durability health
    /// reload-required, nothing of the admission written, and no
    /// Deduplicated answer manufactured from the race.
    #[cfg(feature = "sqlite-store")]
    #[tokio::test]
    async fn a_post_transition_idempotency_conflict_fails_closed_with_a_typed_claim_violation() {
        use crate::accept::InputReplayPolicy;

        for replay_policy in [InputReplayPolicy::KeyOnly, InputReplayPolicy::ExactPrompt] {
            let dir = tempfile::tempdir().unwrap();
            let store = cross_process_sqlite_store(dir.path());
            let blobs: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
            let runtime_id = LogicalRuntimeId::new("claim-invariant");
            let mut admitting = registered_driver(&runtime_id, &store, &blobs);
            let (reached_tx, reached_rx) = crate::tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = crate::tokio::sync::oneshot::channel();
            admitting.admission_commit_gate_for_test = Some((reached_tx, release_rx));
            let input = keyed_prompt("the admitted prompt", "raced-key");
            let input_id = input.id().clone();
            let admission = tokio::spawn(async move {
                let resolved = admitting
                    .resolve_admission(&input)
                    .unwrap()
                    .with_replay_policy(replay_policy);
                let outcome = admitting.accept_resolved_input(input, resolved).await;
                (outcome, admitting)
            });
            // Past its duplicate check and its transition, before its commit.
            reached_rx.await.unwrap();

            // A writer that bypassed the claim commits the same key first.
            let mut bypassing = PersistentRuntimeDriver::new(
                runtime_id.clone(),
                Arc::clone(&store),
                Arc::clone(&blobs),
            );
            let other = keyed_prompt("another writer's prompt", "raced-key");
            let other_id = other.id().clone();
            let resolved = bypassing.resolve_admission(&other).unwrap();
            assert!(
                bypassing
                    .accept_resolved_input(other, resolved)
                    .await
                    .unwrap()
                    .is_accepted()
            );
            release_tx.send(()).unwrap();

            let (outcome, admitting) = admission.await.unwrap();
            match outcome {
                Err(RuntimeDriverError::HostingClaimInvariantViolated {
                    runtime_id: violated_runtime,
                    input_id: violated_input,
                    idempotency_key,
                    constraint,
                }) => {
                    assert_eq!(violated_runtime, runtime_id.to_string());
                    assert_eq!(violated_input, input_id.to_string());
                    assert_eq!(idempotency_key.as_deref(), Some("raced-key"));
                    assert_eq!(
                        constraint,
                        crate::store::InputIdempotencyIndexConstraint::RuntimeKey
                    );
                }
                other => {
                    panic!("{replay_policy:?}: expected the typed claim violation, got {other:?}")
                }
            }
            assert!(
                matches!(
                    admitting.require_durability_ready(),
                    Err(RuntimeDriverError::RecoveryRepairBlocked { .. })
                ),
                "{replay_policy:?}: the registration fails closed (reload required)"
            );
            assert!(
                store
                    .load_input_state(&runtime_id, &input_id)
                    .await
                    .unwrap()
                    .is_none(),
                "{replay_policy:?}: nothing of the failed admission was written"
            );
            assert!(
                store
                    .load_input_state(&runtime_id, &other_id)
                    .await
                    .unwrap()
                    .is_some(),
                "{replay_policy:?}: the other writer's committed row stands"
            );
        }
    }

    /// #1813 (ADR R6 condition 4): ordinary authenticated durable replay is
    /// unchanged on a cross-process store. A key already durable is answered
    /// before the transition (Deduplicated under key-only replay,
    /// `InputIdempotencyConflict` under strict replay of different content)
    /// and never reaches the invariant path; the registration stays ready.
    #[cfg(feature = "sqlite-store")]
    #[tokio::test]
    async fn ordinary_durable_replay_is_unchanged_on_a_cross_process_store() {
        use crate::accept::InputReplayPolicy;

        let dir = tempfile::tempdir().unwrap();
        let store = cross_process_sqlite_store(dir.path());
        let blobs: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let runtime_id = LogicalRuntimeId::new("ordinary-replay");
        let mut driver = registered_driver(&runtime_id, &store, &blobs);
        let first = keyed_prompt("the human intent", "replayed-key");
        let first_id = first.id().clone();
        let resolved = driver
            .resolve_admission(&first)
            .unwrap()
            .with_replay_policy(InputReplayPolicy::ExactPrompt);
        assert!(
            driver
                .accept_resolved_input(first, resolved)
                .await
                .unwrap()
                .is_accepted()
        );

        let retry = keyed_prompt("the human intent", "replayed-key");
        let resolved = driver
            .resolve_admission(&retry)
            .unwrap()
            .with_replay_policy(InputReplayPolicy::KeyOnly);
        match driver.accept_resolved_input(retry, resolved).await {
            Ok(AcceptOutcome::Deduplicated { existing_id, .. }) => {
                assert_eq!(existing_id, first_id);
            }
            other => panic!("key-only replay deduplicates: {other:?}"),
        }
        let changed = keyed_prompt("a different intent", "replayed-key");
        let resolved = driver
            .resolve_admission(&changed)
            .unwrap()
            .with_replay_policy(InputReplayPolicy::ExactPrompt);
        assert!(matches!(
            driver.accept_resolved_input(changed, resolved).await,
            Err(RuntimeDriverError::InputIdempotencyConflict { existing_id }) if existing_id == first_id
        ));
        assert!(
            driver.require_durability_ready().is_ok(),
            "replay never degrades the registration"
        );
    }

    #[tokio::test]
    async fn strict_prompt_replay_uses_durable_witness_after_terminal_payload_retirement() {
        use crate::accept::InputReplayPolicy;
        use crate::identifiers::IdempotencyKey;
        use crate::input_state::InputAbandonReason;

        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let blobs: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let runtime_id = LogicalRuntimeId::new("strict-prompt-replay");
        let mut driver =
            PersistentRuntimeDriver::new(runtime_id.clone(), store.clone(), blobs.clone());
        let mut input = make_prompt("CURRENT_VALUE hazelpinedeltagold");
        if let Input::Prompt(prompt) = &mut input {
            prompt.header.idempotency_key = Some(IdempotencyKey::new("human-one"));
        }
        let input_id = input.id().clone();
        let resolved = driver
            .resolve_admission(&input)
            .unwrap()
            .with_replay_policy(InputReplayPolicy::ExactPrompt);
        assert!(
            driver
                .accept_resolved_input(input.clone(), resolved)
                .await
                .unwrap()
                .is_accepted()
        );
        assert!(
            driver
                .abandon_queued_input(&input_id, InputAbandonReason::Cancelled)
                .await
                .unwrap()
        );

        let stored = store
            .load_input_state(&runtime_id, &input_id)
            .await
            .unwrap()
            .unwrap();
        assert!(
            stored.state.persisted_input.is_none(),
            "terminal payload must really retire"
        );
        assert!(stored.state.prompt_replay_identity.is_some());
        let encoded = serde_json::to_vec(&stored).unwrap();
        let decoded: crate::input_state::StoredInputState =
            serde_json::from_slice(&encoded).unwrap();
        assert_eq!(
            stored.state.prompt_replay_identity,
            decoded.state.prompt_replay_identity
        );

        let cold = PersistentRuntimeDriver::new(runtime_id, store, blobs);
        assert_eq!(
            cold.durable_idempotency_duplicate(&input, None, InputReplayPolicy::ExactPrompt)
                .await
                .unwrap()
                .unwrap()
                .0,
            input_id,
        );
        if let Input::Prompt(prompt) = &mut input {
            prompt.header.id = InputId::new();
            prompt.content = "changed human intent".into();
        }
        assert!(matches!(
            cold.durable_idempotency_duplicate(&input, None, InputReplayPolicy::ExactPrompt).await,
            Err(RuntimeDriverError::InputIdempotencyConflict { existing_id }) if existing_id == input_id,
        ));
        assert!(
            cold.durable_idempotency_duplicate(&input, None, InputReplayPolicy::KeyOnly)
                .await
                .unwrap()
                .is_some(),
            "ordinary key-only replay must remain unchanged"
        );
    }

    async fn recover_after_registration_authority(
        store: &crate::store::InMemoryRuntimeStore,
        session_id: &SessionId,
        driver: &mut PersistentRuntimeDriver,
    ) -> RecoveryReport {
        let recovery =
            crate::meerkat_machine::driver::reconcile_runtime_authority_for_cold_recovery(
                store,
                &driver.runtime_id,
                session_id,
                &meerkat_core::RuntimeEpochId::new(),
            )
            .await
            .expect("registration must converge durable runtime authority");
        driver
            .inner_mut()
            .replace_runtime_authority(recovery.authority);
        driver
            .recover_inputs_after_runtime_authority(recovery.unregister_progress.as_ref(), None)
            .await
            .expect("registration-authorized input recovery must commit by exact batch CAS")
    }

    /// A process cut right after a requeue stop committed, before any waiter
    /// was answered, loses nothing the next start needs: the store holds the
    /// kept prompt queued, with its payload and the stop's mark and no
    /// terminal completion or carrier, and every other input stopped.
    #[tokio::test]
    async fn a_requeue_stop_commit_alone_carries_the_kept_input_across_a_process_cut() {
        use crate::input_state::{InputAbandonReason, InputLifecycleState, InputTerminalOutcome};
        use crate::meerkat_machine::dsl as mm_dsl;

        let store: Arc<dyn RuntimeStore> = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let blobs: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let runtime_id = LogicalRuntimeId::new("requeue-stop-process-cut");
        let mut driver = PersistentRuntimeDriver::new_with_control_and_durability_health(
            runtime_id.clone(),
            Arc::clone(&store),
            Arc::clone(&blobs),
            Arc::new(StdRwLock::new(
                crate::driver::ephemeral::RuntimeControlProjection::default(),
            )),
            crate::driver::ephemeral::new_ingress_dsl_authority(),
            crate::meerkat_machine::driver::ready_durability_health_for_test(),
        );
        driver
            .inner_mut()
            .ensure_contract_session_authority()
            .expect("contract session authority");
        let kept = make_prompt("queued when the stop committed");
        let kept_id = kept.id().clone();
        assert!(driver.accept_input(kept).await.unwrap().is_accepted());
        let mut ephemeral = make_prompt("queued and ephemeral");
        if let Input::Prompt(prompt) = &mut ephemeral {
            prompt.header.durability = crate::input::InputDurability::Ephemeral;
        }
        let ephemeral_id = ephemeral.id().clone();
        assert!(driver.accept_input(ephemeral).await.unwrap().is_accepted());
        {
            let authority = driver.inner_ref().shared_dsl_authority();
            let mut authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = authority.state().clone();
            mm_dsl::MeerkatMachineMutator::apply(
                &mut *authority,
                mm_dsl::MeerkatMachineInput::BeginUnregisterSession {
                    session_id: state
                        .session_id
                        .clone()
                        .expect("the contract session is registered"),
                    agent_runtime_id: state.active_runtime_id.clone(),
                    fence_token: state.active_fence_token,
                    generation: state.active_runtime_generation,
                    runtime_epoch_id: state.active_runtime_epoch_id.clone(),
                    queued_inputs: mm_dsl::UnregisterQueuedInputsDisposition::Requeue,
                    requeue_max_age_ms: 900_000,
                },
            )
            .expect("the unregister drain opens with the requeue disposition");
        }
        let active = driver.active_input_ids();
        let before_exit = driver.inner_mut().stop_retained_input_ids(&active).unwrap();
        driver
            .finalize_runtime_executor_exit(&before_exit)
            .await
            .expect("the requeue stop commits");
        // The process ends here: no waiter is answered and nothing else runs.
        drop(driver);

        let kept_row = store
            .load_input_state(&runtime_id, &kept_id)
            .await
            .unwrap()
            .expect("the kept row is durable");
        assert_eq!(kept_row.seed.phase, InputLifecycleState::Queued);
        assert!(kept_row.seed.terminal_outcome.is_none());
        assert!(kept_row.state.persisted_input.is_some());
        assert_eq!(
            kept_row.state.stop_requeue.map(|mark| mark.max_age_ms),
            Some(900_000)
        );
        assert!(kept_row.state.terminal_completion.is_none());
        assert!(kept_row.state.interaction_terminal_outbox.is_none());
        if let Some(stopped) = store
            .load_input_state(&runtime_id, &ephemeral_id)
            .await
            .unwrap()
        {
            assert_eq!(
                stopped.seed.terminal_outcome,
                Some(InputTerminalOutcome::Abandoned {
                    reason: InputAbandonReason::Stopped
                })
            );
        }
    }

    /// The unregister saga asks the executor to suspend an in-flight run only
    /// when the machine would admit the suspension now: never outside a
    /// requeue stop, and never for an ephemeral session, whose rounds are not
    /// durable; under a requeue stop on a persistent driver with the run
    /// current, it would. RED before: the saga asked whenever the stop
    /// requeued, and a refused suspension ended the run with no terminal on
    /// the session's stream. Unrun: written while Cargo is not run.
    #[tokio::test]
    async fn a_suspension_is_asked_only_when_the_machine_would_admit_it() {
        use crate::meerkat_machine::driver::DriverEntry;
        use crate::meerkat_machine::dsl as mm_dsl;

        let store: Arc<dyn RuntimeStore> = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let blobs: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let runtime_id = LogicalRuntimeId::new("suspension-admission-preview");
        let mut driver = PersistentRuntimeDriver::new_with_control_and_durability_health(
            runtime_id,
            Arc::clone(&store),
            Arc::clone(&blobs),
            Arc::new(StdRwLock::new(
                crate::driver::ephemeral::RuntimeControlProjection::default(),
            )),
            crate::driver::ephemeral::new_ingress_dsl_authority(),
            crate::meerkat_machine::driver::ready_durability_health_for_test(),
        );
        driver
            .inner_mut()
            .ensure_contract_session_authority()
            .expect("contract session authority");
        let run_id = meerkat_core::lifecycle::RunId::new();
        driver
            .inner_mut()
            .contract_begin_run_authority(run_id.clone())
            .expect("the run begins");
        let entry = DriverEntry::Persistent(driver);
        assert!(
            !entry.suspension_admissible(&run_id),
            "no requeue stop is draining"
        );
        let DriverEntry::Persistent(driver) = entry else {
            panic!("the entry stays persistent");
        };
        {
            let authority = driver.inner_ref().shared_dsl_authority();
            let mut authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = authority.state().clone();
            mm_dsl::MeerkatMachineMutator::apply(
                &mut *authority,
                mm_dsl::MeerkatMachineInput::BeginUnregisterSession {
                    session_id: state
                        .session_id
                        .clone()
                        .expect("the contract session is registered"),
                    agent_runtime_id: state.active_runtime_id.clone(),
                    fence_token: state.active_fence_token,
                    generation: state.active_runtime_generation,
                    runtime_epoch_id: state.active_runtime_epoch_id.clone(),
                    queued_inputs: mm_dsl::UnregisterQueuedInputsDisposition::Requeue,
                    requeue_max_age_ms: 900_000,
                },
            )
            .expect("the unregister drain opens with the requeue disposition");
        }
        let entry = DriverEntry::Persistent(driver);
        assert!(
            entry.suspension_admissible(&run_id),
            "a requeue stop on a durable session would suspend the current run"
        );
        assert!(
            !entry.suspension_admissible(&meerkat_core::lifecycle::RunId::new()),
            "never a run that is not current"
        );
        assert!(
            entry.resumable_run_id().is_none(),
            "the preview changes nothing"
        );
        let ephemeral = DriverEntry::Ephemeral(crate::driver::EphemeralRuntimeDriver::new(
            LogicalRuntimeId::new("suspension-admission-ephemeral"),
        ));
        assert!(
            !ephemeral.suspension_admissible(&run_id),
            "an ephemeral session's rounds are not durable"
        );
    }

    /// The requeue disposition an unregister begins with reaches the store with
    /// the unregister's progress, and cold recovery brings it back. A process
    /// cut after the begin committed and before the stop: the machine
    /// lifecycle record is version 6 and names the disposition and its max
    /// age, the next process's recovery replays it, and the recovered stop
    /// keeps the eligible queued prompt, marked with the same max age, exactly
    /// as the interrupted stop would have.
    #[tokio::test]
    async fn a_requeue_begin_reaches_the_store_and_its_recovery_keeps_the_same_inputs() {
        use crate::input_state::InputLifecycleState;
        use crate::meerkat_machine::dsl as mm_dsl;

        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let runtime_store: Arc<dyn RuntimeStore> = store.clone();
        let blobs: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let session_id = SessionId::new();
        let runtime_id = LogicalRuntimeId::for_session(&session_id);

        // The stopping process begins the requeue unregister and commits the
        // begin, as the unregister persists its progress, then is cut before
        // its stop.
        let mut stopping = PersistentRuntimeDriver::new(
            runtime_id.clone(),
            Arc::clone(&runtime_store),
            Arc::clone(&blobs),
        );
        recover_after_registration_authority(store.as_ref(), &session_id, &mut stopping).await;
        let kept = make_prompt("queued when the unregister began");
        let kept_id = kept.id().clone();
        assert!(stopping.accept_input(kept).await.unwrap().is_accepted());
        {
            let authority = stopping.inner_ref().shared_dsl_authority();
            let mut authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = authority.state().clone();
            mm_dsl::MeerkatMachineMutator::apply(
                &mut *authority,
                mm_dsl::MeerkatMachineInput::BeginUnregisterSession {
                    session_id: state.session_id.clone().expect("the session is registered"),
                    agent_runtime_id: state.active_runtime_id.clone(),
                    fence_token: state.active_fence_token,
                    generation: state.active_runtime_generation,
                    runtime_epoch_id: state.active_runtime_epoch_id.clone(),
                    queued_inputs: mm_dsl::UnregisterQueuedInputsDisposition::Requeue,
                    requeue_max_age_ms: 900_000,
                },
            )
            .expect("the unregister drain opens with the requeue disposition");
        }
        stopping.sync_control_projection_from_dsl_authority();
        stopping
            .persist_current_machine_lifecycle("requeue unregister begin")
            .await
            .expect("the begin commits");
        drop(stopping);

        // The stored record names the disposition and its max age.
        let bytes = runtime_store
            .load_machine_lifecycle_record(&runtime_id)
            .await
            .unwrap()
            .expect("the machine lifecycle record");
        let record: serde_json::Value = serde_json::from_slice(&bytes).expect("the record is JSON");
        assert_eq!(
            (
                record["record_version"].clone(),
                record["unregister_progress"]["queued_inputs"].clone(),
            ),
            (
                serde_json::json!(crate::store::REQUEUE_MACHINE_LIFECYCLE_STORE_RECORD_VERSION),
                serde_json::json!({ "disposition": "requeue", "max_age_ms": 900_000 }),
            ),
            "the begin's record carries the requeue disposition"
        );

        // The next process's cold recovery replays the recorded begin, and
        // its stop keeps the prompt exactly as the interrupted one would have.
        let mut next = PersistentRuntimeDriver::new(
            runtime_id.clone(),
            Arc::clone(&runtime_store),
            Arc::clone(&blobs),
        );
        recover_after_registration_authority(store.as_ref(), &session_id, &mut next).await;
        {
            let authority = next.inner_ref().shared_dsl_authority();
            let authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = authority.state();
            assert_eq!(
                (
                    state.unregister_queued_inputs,
                    state.unregister_requeue_max_age_ms,
                ),
                (mm_dsl::UnregisterQueuedInputsDisposition::Requeue, 900_000),
                "recovery replays the recorded disposition"
            );
        }
        let active = next.active_input_ids();
        let before_exit = next.inner_mut().stop_retained_input_ids(&active).unwrap();
        assert_eq!(before_exit, vec![kept_id.clone()]);
        next.finalize_runtime_executor_exit(&before_exit)
            .await
            .expect("the recovered stop commits");
        drop(next);
        let row = runtime_store
            .load_input_state(&runtime_id, &kept_id)
            .await
            .unwrap()
            .expect("the kept row stays");
        assert_eq!(
            (
                row.seed.phase,
                row.seed.terminal_outcome.is_none(),
                row.state.stop_requeue.map(|mark| mark.max_age_ms),
            ),
            (InputLifecycleState::Queued, true, Some(900_000)),
            "the recovered stop keeps the prompt queued and marked"
        );
    }

    /// A kept input stays a durable queued row until a start runs it. A
    /// session retired, archived or destroyed before then ends it terminal as
    /// any other queued input: retire and archive abandon their pending
    /// inputs as retired, destroy as destroyed. So it never runs: the row is
    /// terminal, and a later recovery finds nothing of it to serve.
    #[tokio::test]
    async fn a_kept_input_ends_terminal_when_its_session_retires_or_is_destroyed_before_it_runs() {
        use crate::input_state::{InputAbandonReason, InputLifecycleState, InputTerminalOutcome};
        use crate::meerkat_machine::dsl as mm_dsl;

        for destroy in [false, true] {
            let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
            let runtime_store: Arc<dyn RuntimeStore> = store.clone();
            let blobs: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
            let session_id = SessionId::new();
            let runtime_id = LogicalRuntimeId::for_session(&session_id);

            // The stopping process keeps the queued prompt.
            let mut stopping = PersistentRuntimeDriver::new(
                runtime_id.clone(),
                Arc::clone(&runtime_store),
                Arc::clone(&blobs),
            );
            recover_after_registration_authority(store.as_ref(), &session_id, &mut stopping).await;
            let kept = make_prompt("kept across the stop");
            let kept_id = kept.id().clone();
            assert!(stopping.accept_input(kept).await.unwrap().is_accepted());
            {
                let authority = stopping.inner_ref().shared_dsl_authority();
                let mut authority = authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let state = authority.state().clone();
                mm_dsl::MeerkatMachineMutator::apply(
                    &mut *authority,
                    mm_dsl::MeerkatMachineInput::BeginUnregisterSession {
                        session_id: state.session_id.clone().expect("the session is registered"),
                        agent_runtime_id: state.active_runtime_id.clone(),
                        fence_token: state.active_fence_token,
                        generation: state.active_runtime_generation,
                        runtime_epoch_id: state.active_runtime_epoch_id.clone(),
                        queued_inputs: mm_dsl::UnregisterQueuedInputsDisposition::Requeue,
                        requeue_max_age_ms: 900_000,
                    },
                )
                .expect("the unregister drain opens with the requeue disposition");
            }
            let active = stopping.active_input_ids();
            let before_exit = stopping
                .inner_mut()
                .stop_retained_input_ids(&active)
                .unwrap();
            stopping
                .finalize_runtime_executor_exit(&before_exit)
                .await
                .expect("the requeue stop commits");
            drop(stopping);

            // The next process recovers it queued and marked, and the session
            // retires or is destroyed before any start serves it.
            let mut next = PersistentRuntimeDriver::new(
                runtime_id.clone(),
                Arc::clone(&runtime_store),
                Arc::clone(&blobs),
            );
            recover_after_registration_authority(store.as_ref(), &session_id, &mut next).await;
            assert_eq!(
                next.input_phase(&kept_id),
                Some(InputLifecycleState::Queued),
                "destroy={destroy}"
            );
            let reason = if destroy {
                let (changed_input_ids, _report) = next
                    .prepare_destroy_lifecycle()
                    .expect("the destroy prepares");
                let mut runless_terminal =
                    crate::meerkat_machine::RunlessTerminalAnnouncement::default();
                let mut peer_end_answers = crate::meerkat_machine::OwedPeerEndAnswerPass::default();
                next.commit_prepared_destroy_lifecycle(
                    changed_input_ids,
                    &mut runless_terminal,
                    &mut peer_end_answers,
                )
                .await
                .expect("the destroy commits");
                InputAbandonReason::Destroyed
            } else {
                next.abandon_pending_inputs(InputAbandonReason::Retired)
                    .await
                    .expect("the retirement abandons its pending inputs");
                InputAbandonReason::Retired
            };
            drop(next);

            let row = store
                .load_input_state(&runtime_id, &kept_id)
                .await
                .unwrap()
                .expect("the row stays");
            assert_eq!(
                (row.seed.phase, row.seed.terminal_outcome),
                (
                    InputLifecycleState::Abandoned,
                    Some(InputTerminalOutcome::Abandoned { reason })
                ),
                "destroy={destroy}"
            );
            if !destroy {
                let mut later = PersistentRuntimeDriver::new(
                    runtime_id.clone(),
                    Arc::clone(&runtime_store),
                    Arc::clone(&blobs),
                );
                recover_after_registration_authority(store.as_ref(), &session_id, &mut later).await;
                assert!(
                    !later.active_input_ids().contains(&kept_id),
                    "a later recovery finds nothing of it to serve"
                );
            }
        }
    }

    #[test]
    fn completed_unregister_commit_preserves_captured_live_bridge_recovery_image() {
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let blob_store: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let mut driver = PersistentRuntimeDriver::new(
            LogicalRuntimeId::new("completed-unregister-live-bridge"),
            store,
            blob_store,
        );
        let session_id = crate::meerkat_machine::dsl::SessionId::from(
            "completed-unregister-live-bridge".to_string(),
        );
        driver
            .inner_mut()
            .install_registered_authority_for_test(
                session_id.clone(),
                None,
                None,
                None,
                None,
                crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
            )
            .expect("install registered test authority");

        let live_bridge_recovery = durable_live_bridge_evidence();
        let authority = driver.inner_ref().shared_dsl_authority();
        let mut recovered_state = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .state()
            .clone();
        live_bridge_recovery
            .restore_into(&mut recovered_state)
            .expect("restore durable bridge evidence into registered authority");
        let recovered = crate::meerkat_machine::dsl::MeerkatMachineAuthority::recover_from_state(
            recovered_state,
        )
        .expect("bridge evidence satisfies generated invariants");
        driver.inner_mut().replace_runtime_authority(recovered);
        let captured_live_bridge_recovery = {
            let authority = driver.inner_ref().shared_dsl_authority();
            let authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            crate::live_execution::LiveBridgeRecoveryImage::capture(authority.state())
                .expect("capture canonical bridge evidence before unregister")
        };

        let (agent_runtime_id, fence_token, generation, runtime_epoch_id) = {
            let authority = driver.inner_ref().shared_dsl_authority();
            let authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = authority.state();
            (
                state.active_runtime_id.clone(),
                state.active_fence_token,
                state.active_runtime_generation,
                state.active_runtime_epoch_id.clone(),
            )
        };
        apply_machine_input(
            &mut driver,
            crate::meerkat_machine::dsl::MeerkatMachineInput::BeginUnregisterSession {
                session_id: session_id.clone(),
                agent_runtime_id: agent_runtime_id.clone(),
                fence_token,
                generation,
                runtime_epoch_id: runtime_epoch_id.clone(),
                queued_inputs: crate::meerkat_machine::dsl::UnregisterQueuedInputsDisposition::Stop,
                requeue_max_age_ms: 0,
            },
        );
        let (runtime_pending, comms_pending, waiters_pending) = {
            let authority = driver.inner_ref().shared_dsl_authority();
            let authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = authority.state();
            (
                state.unregister_runtime_loop_drain_pending,
                state.unregister_comms_drain_exit_pending,
                state.unregister_completion_waiter_drain_pending,
            )
        };
        if runtime_pending {
            apply_machine_input(
                &mut driver,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RuntimeLoopStoppedForUnregister {
                    session_id: session_id.clone(),
                    forced_abort: false,
                },
            );
        }
        if comms_pending {
            apply_machine_input(
                &mut driver,
                crate::meerkat_machine::dsl::MeerkatMachineInput::CommsDrainExitedForUnregister {
                    session_id: session_id.clone(),
                    forced_abort: false,
                },
            );
        }
        if waiters_pending {
            apply_machine_input(
                &mut driver,
                crate::meerkat_machine::dsl::MeerkatMachineInput::CompletionWaitersResolvedForUnregister {
                    session_id: session_id.clone(),
                },
            );
        }
        apply_machine_input(
            &mut driver,
            crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveRuntimeOpsLifecycleDurability {
                session_id: session_id.clone(),
                agent_runtime_id: agent_runtime_id.clone(),
                fence_token,
                generation,
                runtime_epoch_id: runtime_epoch_id.clone(),
            },
        );
        apply_machine_input(
            &mut driver,
            crate::meerkat_machine::dsl::MeerkatMachineInput::UnregisterSession {
                session_id,
                agent_runtime_id,
                fence_token,
                generation,
                runtime_epoch_id,
            },
        );
        driver.sync_control_projection_from_dsl_authority();

        let commit = driver
            .lifecycle_commit_for_completed_unregister()
            .expect("completed unregister commit");

        assert_eq!(commit.runtime_state(), RuntimeState::Idle);
        assert_eq!(commit.snapshot().unregister_progress(), None);
        assert_eq!(
            commit.snapshot().live_bridge_recovery(),
            &captured_live_bridge_recovery,
            "completed unregister must retain in-flight and ambiguous executor evidence"
        );
    }

    #[test]
    fn provisional_promotion_is_bound_to_run_session_and_store_profile() {
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let blob_store: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let driver = PersistentRuntimeDriver::new(
            LogicalRuntimeId::new("provisional-promotion-profile"),
            store,
            blob_store,
        );
        let session_id = meerkat_core::Session::new().id().clone();
        let run_id = RunId::new();
        let receipt = RunBoundaryReceipt {
            run_id: run_id.clone(),
            boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary::Immediate,
            contributing_input_ids: Vec::new(),
            conversation_digest: Some("checkpoint-digest".to_string()),
            message_count: 1,
            sequence: 1,
            owner_contributions: Vec::new(),
        };
        let whole_blob = meerkat_core::RunCheckpointReceipt::issued(
            meerkat_core::RunCheckpointAuthority::WholeBlob(
                meerkat_core::WholeBlobProvisionalTailAuthority::issued(
                    session_id.clone(),
                    4,
                    "row-sha256:base".to_string(),
                    run_id.clone(),
                    "row-sha256:candidate".to_string(),
                    1,
                )
                .unwrap(),
            ),
            "checkpoint-digest".to_string(),
            1,
        )
        .unwrap();
        assert!(matches!(
            driver
                .prepare_provisional_promotion(&whole_blob, &receipt, &session_id)
                .unwrap(),
            PreparedProvisionalPromotion::WholeBlob(_)
        ));

        let wrong_run_receipt = RunBoundaryReceipt {
            run_id: RunId::new(),
            ..receipt.clone()
        };
        assert!(matches!(
            driver.prepare_provisional_promotion(&whole_blob, &wrong_run_receipt, &session_id),
            Err(RuntimeStoreError::SessionPersistenceAuthorityConflict { .. })
        ));

        let head_canonical = meerkat_core::RunCheckpointReceipt::issued(
            meerkat_core::RunCheckpointAuthority::HeadCanonical(
                meerkat_core::HeadCanonicalProvisionalTailAuthority::issued(
                    session_id.clone(),
                    4,
                    "head:base".to_string(),
                    5,
                    "head:candidate".to_string(),
                    run_id,
                    1,
                )
                .unwrap(),
            ),
            "checkpoint-digest".to_string(),
            1,
        )
        .unwrap();
        assert!(matches!(
            driver.prepare_provisional_promotion(&head_canonical, &receipt, &session_id),
            Err(RuntimeStoreError::SessionPersistenceAuthorityConflict { .. })
        ));
    }

    /// Dogma K11 (Persistent destroy / driver-side shadow truth): every
    /// fallible step of `commit_lifecycle_with_rollback` AFTER the caller has
    /// staged a DSL lifecycle transition must restore the caller's checkpoint.
    /// The input-state snapshot read used to escape with a bare `?`, leaving
    /// the staged lifecycle live in driver state while reporting failure.
    #[tokio::test]
    async fn commit_lifecycle_snapshot_failure_restores_checkpoint() {
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let blob_store: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let rid = LogicalRuntimeId::new("commit-lifecycle-rollback-contract");
        let mut driver = PersistentRuntimeDriver::new(rid, store, blob_store);

        // Checkpoint BEFORE any state mutation (the caller's pre-stage view).
        let checkpoint = driver.inner.rollback_snapshot();

        // Mutate driver state past the checkpoint (stands in for a staged
        // Destroy/lifecycle transition awaiting durable commit).
        let input = make_prompt("staged work");
        let input_id = input.id().clone();
        let outcome = driver.accept_input(input).await.unwrap();
        assert!(outcome.is_accepted());
        assert!(driver.input_phase(&input_id).is_some());

        // Inject a failure into the input-state snapshot step.
        driver.force_input_snapshot_failure_for_test = true;
        let target_state = driver.inner_ref().runtime_state();
        let result = driver
            .commit_lifecycle_with_rollback(Some(checkpoint), &[], target_state, "test destroy")
            .await;

        // The failure must propagate typed AND the staged driver state must be
        // rolled back to the checkpoint — no half-destroyed shadow truth.
        assert!(result.is_err(), "forced snapshot failure must propagate");
        assert!(
            driver.input_phase(&input_id).is_none(),
            "staged driver state must be restored to the pre-stage checkpoint"
        );
        assert!(driver.active_input_ids().is_empty());
    }

    /// Same K11 checkpoint-restore contract for `abandon_pending_inputs`: the
    /// input-state snapshot / lifecycle-commit classification steps between
    /// the staged `&mut` abandon and the durable commit used to escape with a
    /// bare `?`, leaving the abandon applied in memory while reporting
    /// failure (and never persisting it).
    #[tokio::test]
    async fn abandon_pending_inputs_snapshot_failure_restores_checkpoint() {
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let blob_store: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let rid = LogicalRuntimeId::new("abandon-rollback-contract");
        let mut driver = PersistentRuntimeDriver::new(rid, store, blob_store);

        // Accept a pending input so the abandon has staged work to mutate.
        let input = make_prompt("pending work");
        let input_id = input.id().clone();
        let outcome = driver.accept_input(input).await.unwrap();
        assert!(outcome.is_accepted());
        assert!(driver.input_phase(&input_id).is_some());

        // Inject a failure into the input-state snapshot step that runs after
        // the staged abandon mutation.
        driver.force_input_snapshot_failure_for_test = true;
        let result = driver
            .abandon_pending_inputs(InputAbandonReason::Reset)
            .await;

        assert!(result.is_err(), "forced snapshot failure must propagate");
        assert!(
            driver.input_phase(&input_id).is_some(),
            "staged abandon must be rolled back: the pending input must still be live"
        );
    }

    /// Both dispositions of a refused staging attempt must be DURABLE on a
    /// persistent runtime, not just in-memory.
    ///
    /// Nothing downstream of a staging refusal persists: unlike
    /// `rollback_staged` (whose mutation its caller commits through
    /// `persist_machine_realized_run_failed`),
    /// `prepare_runtime_loop_batch_start` returns a typed `StageRefused`
    /// outcome and the runtime loop just keeps draining. So an uncommitted
    /// resolution reconstitutes the 0.8.22 wedge across a restart:
    /// - Abandoned: the durable row still reads Queued with its lane, recovery
    ///   re-admits it, and work whose caller was already told "abandoned"
    ///   executes anyway.
    /// - Deferred: the durable row keeps its old admission sequence and attempt
    ///   count, so the refused input returns as the fifo head with the
    ///   max-attempts valve reset to zero progress.
    #[tokio::test]
    async fn resolve_unstageable_queued_inputs_commits_both_dispositions_durably() {
        async fn durable_seed(
            store: &crate::store::InMemoryRuntimeStore,
            runtime_id: &LogicalRuntimeId,
            input_id: &InputId,
        ) -> InputStateSeed {
            store
                .load_input_states_strict(runtime_id)
                .await
                .expect("durable input rows must decode")
                .into_iter()
                .find(|bundle| &bundle.state.input_id == input_id)
                .expect("a resolved input must keep a durable row")
                .seed
        }

        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let runtime_store: Arc<dyn RuntimeStore> = store.clone();
        let blob_store: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let runtime_id = LogicalRuntimeId::new("unstageable-queued-durability");
        let mut driver =
            PersistentRuntimeDriver::new(runtime_id.clone(), runtime_store, blob_store);

        let input = make_prompt("refused head");
        let input_id = input.id().clone();
        assert!(driver.accept_input(input).await.unwrap().is_accepted());
        assert_eq!(
            driver.input_phase(&input_id),
            Some(InputLifecycleState::Queued)
        );
        let queued_seed = durable_seed(&store, &runtime_id, &input_id).await;
        assert_eq!(queued_seed.phase, InputLifecycleState::Queued);
        assert_eq!(queued_seed.attempt_count, 0);

        // Deferral: attempt count and re-minted admission order are durable.
        assert!(
            driver
                .resolve_unstageable_queued_inputs(std::slice::from_ref(&input_id))
                .await
                .expect("machine resolves a refused queued input")
                .is_empty(),
            "attempts remain, so nothing terminalizes yet"
        );
        let deferred_seed = durable_seed(&store, &runtime_id, &input_id).await;
        assert_eq!(deferred_seed.phase, InputLifecycleState::Queued);
        assert_eq!(
            deferred_seed.attempt_count, 1,
            "the refusal must be durably counted; an in-memory-only count means a restart \
             resets the max-attempts valve and the refused head starves forever"
        );
        assert!(
            deferred_seed.admission_sequence > queued_seed.admission_sequence,
            "the deferral must durably re-mint the admission order: {:?} -> {:?}",
            queued_seed.admission_sequence,
            deferred_seed.admission_sequence
        );

        // Burn the remaining generated attempts.
        for _ in 0..2 {
            assert!(
                driver
                    .resolve_unstageable_queued_inputs(std::slice::from_ref(&input_id))
                    .await
                    .expect("machine resolves a refused queued input")
                    .is_empty(),
                "the retry cap is not reached yet"
            );
        }
        assert_eq!(
            driver
                .resolve_unstageable_queued_inputs(std::slice::from_ref(&input_id))
                .await
                .expect("machine resolves a refused queued input"),
            vec![input_id.clone()],
            "at the generated retry cap the refused input terminalizes"
        );

        let terminal_seed = durable_seed(&store, &runtime_id, &input_id).await;
        assert_eq!(
            terminal_seed.phase,
            InputLifecycleState::Abandoned,
            "the machine's terminal truth must be durable: a Queued row here means recovery \
             re-admits work whose caller was already told it was abandoned"
        );
        assert_eq!(
            terminal_seed.terminal_outcome,
            Some(crate::input_state::InputTerminalOutcome::Abandoned {
                reason: InputAbandonReason::MaxAttemptsExhausted { attempts: 3 }
            }),
            "the durable terminal outcome is the machine-owned typed class"
        );
        assert_eq!(
            terminal_seed.recovery_lane, None,
            "a terminalized row durably leaves the work lane"
        );
    }

    #[tokio::test]
    async fn retiring_active_run_persists_retired_while_retaining_live_witness() {
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let runtime_id = LogicalRuntimeId::new("retire-active-run-durability");
        let runtime_store: Arc<dyn RuntimeStore> = store.clone();
        let blob_store: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let mut driver =
            PersistentRuntimeDriver::new(runtime_id.clone(), runtime_store, blob_store);
        let run_id = RunId::new();

        driver
            .contract_begin_run_authority(run_id.clone())
            .expect("contract run admission");
        assert_eq!(driver.runtime_state(), RuntimeState::Running);
        assert_eq!(driver.inner_ref().current_run_id(), Some(run_id.clone()));
        assert!(driver.inner_ref().pre_run_phase().is_some());

        let session_id = driver.inner_ref().session_authority_id_for_recovery();
        {
            let authority = driver.inner_ref().shared_dsl_authority();
            let mut authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                &mut *authority,
                crate::meerkat_machine::dsl::MeerkatMachineInput::Retire { session_id },
            )
            .expect("machine-authorized mid-run retire transition");
        }
        driver.sync_control_projection_from_dsl_authority();
        assert_eq!(driver.runtime_state(), RuntimeState::Running);
        assert!(
            driver.inner_ref().pre_run_phase().is_some(),
            "Retire commits before the live run witness is dropped"
        );

        driver
            .realize_retire_lifecycle()
            .await
            .expect("mid-run retire must durably commit");

        assert_eq!(driver.runtime_state(), RuntimeState::Running);
        assert_eq!(driver.inner_ref().current_run_id(), Some(run_id));
        assert_eq!(
            driver.inner_ref().pre_run_phase(),
            Some(RuntimeState::Retired),
            "durable retirement must retain the live run's Retired terminal destination"
        );
        assert_eq!(
            crate::store::load_runtime_state(store.as_ref(), &runtime_id)
                .await
                .expect("reload durable lifecycle"),
            Some(RuntimeState::Retired)
        );
    }

    #[tokio::test]
    async fn interaction_terminal_outbox_delegator_swaps_exact_rows_and_reports_stale() {
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let store_trait: Arc<dyn RuntimeStore> = store.clone();
        let blob_store: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let rid = LogicalRuntimeId::new("interaction-outbox-cas-delegator");
        let mut driver = PersistentRuntimeDriver::new(rid.clone(), store_trait, blob_store);

        let mut input_ids = Vec::new();
        for text in ["first", "second"] {
            let input = make_prompt(text);
            input_ids.push(input.id().clone());
            assert!(driver.accept_input(input).await.unwrap().is_accepted());
        }
        // The persistent accept path intentionally previews and durably
        // commits an isolated staged driver before realizing the same
        // admission in the live driver.  Capture the CAS witness from the
        // durable store, as recovery adoption does, instead of assuming the
        // two independently timestamped admission shells are byte-identical.
        let expected = store.load_input_states_strict(&rid).await.unwrap();
        for input_id in &input_ids {
            driver
                .inner_mut()
                .ledger_mut()
                .get_mut(input_id)
                .unwrap()
                .recovery_count = 1;
        }

        assert_eq!(
            driver
                .compare_and_swap_interaction_terminal_outbox_inputs(&expected, &input_ids)
                .await
                .unwrap(),
            InputStateBatchCasOutcome::Swapped
        );
        assert!(
            store
                .load_input_states_strict(&rid)
                .await
                .unwrap()
                .iter()
                .all(|row| row.state.recovery_count == 1)
        );

        for input_id in &input_ids {
            driver
                .inner_mut()
                .ledger_mut()
                .get_mut(input_id)
                .unwrap()
                .recovery_count = 2;
        }
        assert_eq!(
            driver
                .compare_and_swap_interaction_terminal_outbox_inputs(&expected, &input_ids)
                .await
                .unwrap(),
            InputStateBatchCasOutcome::Stale
        );
        assert!(
            store
                .load_input_states_strict(&rid)
                .await
                .unwrap()
                .iter()
                .all(|row| row.state.recovery_count == 1),
            "a stale delegator CAS must not mutate any durable row"
        );
    }

    /// The pre-image of a terminal input CAS is a snapshot of each live row.
    /// The store serializes it only later (after the stored reads of the other
    /// rows it compares, and a host store's own gate and locks), and an
    /// operation of a row's run can stage an audit observation on the live row
    /// meanwhile. That observation waits for the row's next write; it must not
    /// reach the expected bytes, or the compare loses against the stored row.
    /// Both rows that skip the audit compare are covered: one with no audit
    /// record, and one whose stored row is absent.
    #[tokio::test]
    async fn terminal_cas_pre_image_is_a_snapshot_of_the_live_row() {
        let store: Arc<dyn RuntimeStore> = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let blob_store: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let rid = LogicalRuntimeId::new("terminal-cas-pre-image-snapshot");
        let driver = PersistentRuntimeDriver::new(rid, store, blob_store);
        let session = SessionId::new();
        let run = meerkat_core::lifecycle::RunId::new();
        let without_audit = StoredInputState::new_accepted(InputId::new());
        let without_stored_row = StoredInputState::new_accepted(InputId::new());
        crate::input_audit::tests::stage_refusal_after_row_write(
            &without_stored_row.state.authorization_audit,
            &without_stored_row.state.input_id,
            &session,
            &run,
        );
        let live_rows = [without_audit, without_stored_row];
        let images = driver.committed_input_row_images(&live_rows).await.unwrap();
        let before = images
            .iter()
            .map(|image| String::from_utf8(serde_json::to_vec(image).unwrap()).unwrap())
            .collect::<Vec<_>>();
        for live in &live_rows {
            crate::input_audit::tests::stage_refusal_after_row_write(
                &live.state.authorization_audit,
                &live.state.input_id,
                &session,
                &run,
            );
        }
        let after = images
            .iter()
            .map(|image| String::from_utf8(serde_json::to_vec(image).unwrap()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            before, after,
            "an observation staged after the pre-image was taken changed it"
        );
    }

    #[tokio::test]
    async fn recover_atomically_rewrites_cold_running_lifecycle_to_idle() {
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let session_id = SessionId::new();
        let runtime_id = LogicalRuntimeId::for_session(&session_id);
        store
            .commit_machine_lifecycle(
                &runtime_id,
                MachineLifecycleCommit::new_with_binding(
                    RuntimeState::Running,
                    crate::store::MachineLifecycleBindingFacts::new(
                        Some("rt:cold-running".to_string()),
                        Some(9),
                        Some(2),
                        Some("epoch-cold-running".to_string()),
                    ),
                    crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                ),
                &[],
            )
            .await
            .expect("seed torn cold Running lifecycle");

        let runtime_store: Arc<dyn RuntimeStore> = store.clone();
        let blob_store: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let mut driver =
            PersistentRuntimeDriver::new(runtime_id.clone(), runtime_store, blob_store);

        recover_after_registration_authority(store.as_ref(), &session_id, &mut driver).await;

        assert_eq!(driver.runtime_state(), RuntimeState::Idle);
        assert_eq!(
            crate::store::load_runtime_state(store.as_ref(), &runtime_id)
                .await
                .expect("reload durable lifecycle"),
            Some(RuntimeState::Idle),
            "recovery acknowledgement must mean the torn lifecycle row is repaired"
        );
    }

    #[tokio::test]
    async fn exact_batch_cas_fences_stale_two_handle_finalization_and_publication_writes() {
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let store_trait: Arc<dyn RuntimeStore> = store.clone();
        let blob_store: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
        let session_id = SessionId::new();
        let rid = LogicalRuntimeId::for_session(&session_id);
        let mut owner =
            PersistentRuntimeDriver::new(rid.clone(), store_trait.clone(), blob_store.clone());
        recover_after_registration_authority(store.as_ref(), &session_id, &mut owner).await;
        let mut input_ids = Vec::new();
        for text in ["first", "second"] {
            let input = make_prompt(text);
            input_ids.push(input.id().clone());
            assert!(owner.accept_input(input).await.unwrap().is_accepted());
        }

        // First owner acquires the durable batch witness.
        let initial = store.load_input_states_strict(&rid).await.unwrap();
        for input_id in &input_ids {
            owner
                .inner_mut()
                .ledger_mut()
                .get_mut(input_id)
                .unwrap()
                .recovery_count = 10;
        }
        assert_eq!(
            owner
                .compare_and_swap_interaction_terminal_outbox_inputs(&initial, &input_ids)
                .await
                .unwrap(),
            InputStateBatchCasOutcome::Swapped
        );
        let owner_witness = store.load_input_states_strict(&rid).await.unwrap();

        // A second store handle takes over before Candidate -> Finalized.
        let mut takeover =
            PersistentRuntimeDriver::new(rid.clone(), store_trait.clone(), blob_store.clone());
        recover_after_registration_authority(store.as_ref(), &session_id, &mut takeover).await;
        let takeover_expected = store.load_input_states_strict(&rid).await.unwrap();
        for input_id in &input_ids {
            takeover
                .inner_mut()
                .ledger_mut()
                .get_mut(input_id)
                .unwrap()
                .recovery_count = 20;
        }
        assert_eq!(
            takeover
                .compare_and_swap_interaction_terminal_outbox_inputs(
                    &takeover_expected,
                    &input_ids,
                )
                .await
                .unwrap(),
            InputStateBatchCasOutcome::Swapped
        );
        for input_id in &input_ids {
            owner
                .inner_mut()
                .ledger_mut()
                .get_mut(input_id)
                .unwrap()
                .recovery_count = 30;
        }
        assert_eq!(
            owner
                .compare_and_swap_interaction_terminal_outbox_inputs(&owner_witness, &input_ids)
                .await
                .unwrap(),
            InputStateBatchCasOutcome::Stale,
            "the superseded owner must not overwrite takeover at finalization"
        );
        assert!(
            store
                .load_input_states_strict(&rid)
                .await
                .unwrap()
                .iter()
                .all(|row| row.state.recovery_count == 20)
        );

        // The takeover owner finalizes, then a third handle takes ownership
        // before Finalized -> Published. The old finalizer's receipt write is
        // fenced by its exact pre-publication witness.
        let takeover_witness = store.load_input_states_strict(&rid).await.unwrap();
        for input_id in &input_ids {
            takeover
                .inner_mut()
                .ledger_mut()
                .get_mut(input_id)
                .unwrap()
                .recovery_count = 40;
        }
        assert_eq!(
            takeover
                .compare_and_swap_interaction_terminal_outbox_inputs(&takeover_witness, &input_ids,)
                .await
                .unwrap(),
            InputStateBatchCasOutcome::Swapped
        );
        let finalized_witness = store.load_input_states_strict(&rid).await.unwrap();
        let mut publisher = PersistentRuntimeDriver::new(rid.clone(), store_trait, blob_store);
        recover_after_registration_authority(store.as_ref(), &session_id, &mut publisher).await;
        let publisher_expected = store.load_input_states_strict(&rid).await.unwrap();
        for input_id in &input_ids {
            publisher
                .inner_mut()
                .ledger_mut()
                .get_mut(input_id)
                .unwrap()
                .recovery_count = 50;
        }
        assert_eq!(
            publisher
                .compare_and_swap_interaction_terminal_outbox_inputs(
                    &publisher_expected,
                    &input_ids,
                )
                .await
                .unwrap(),
            InputStateBatchCasOutcome::Swapped
        );
        for input_id in &input_ids {
            takeover
                .inner_mut()
                .ledger_mut()
                .get_mut(input_id)
                .unwrap()
                .recovery_count = 60;
        }
        assert_eq!(
            takeover
                .compare_and_swap_interaction_terminal_outbox_inputs(
                    &finalized_witness,
                    &input_ids,
                )
                .await
                .unwrap(),
            InputStateBatchCasOutcome::Stale,
            "the superseded finalizer must not overwrite takeover at publication"
        );
        assert!(
            store
                .load_input_states_strict(&rid)
                .await
                .unwrap()
                .iter()
                .all(|row| row.state.recovery_count == 50)
        );
    }

    /// A retry whose original row only the durable store holds: the live
    /// lookup alone is undecided, and the durable lookup hands the host the
    /// exact retained replay before it authenticates.
    #[tokio::test]
    async fn a_durable_only_retained_replay_reaches_the_host_as_retained() {
        use crate::input_authority::NativeReplayLookup;
        let owner = crate::meerkat_machine::MeerkatMachine::ephemeral();
        let host = Arc::new(crate::input_authority::tests::TestIngress::isolated(
            owner.generated_auth_lease_handle(),
        ));
        let slot = Arc::new(std::sync::OnceLock::new());
        assert!(
            slot.set(
                crate::meerkat_machine::credential_custody::NativeWorkAuthorizationAttachment::new(
                    host.clone(),
                    &owner,
                )
            )
            .is_ok()
        );
        let runtime_id = LogicalRuntimeId::new("native-test");
        let mut admitting = EphemeralRuntimeDriver::new(runtime_id.clone());
        admitting.set_work_authorization_host(Arc::clone(&slot));
        admitting.set_executor_work_authorization_support(true);
        let original = host.input("caller-a");
        let crate::accept::AcceptOutcome::Accepted { state, seed, .. } =
            admitting.accept_input(original.clone()).await.unwrap()
        else {
            panic!("first admission");
        };
        let existing_id = state.input_id.clone();
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        store
            .persist_input_state(
                &runtime_id,
                &crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(
                    crate::input_state::StoredInputState { state, seed },
                )
                .unwrap(),
            )
            .await
            .unwrap();

        let mut durable = PersistentRuntimeDriver::new(
            runtime_id,
            store,
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        );
        durable.inner.set_work_authorization_host(slot);
        durable.inner.set_executor_work_authorization_support(true);
        let mut retry = original;
        retry.header_mut().id = InputId::new();
        retry.header_mut().timestamp = Utc::now();
        retry.header_mut().ingress_context = None;
        let ingress = host
            .input("caller-a")
            .header()
            .ingress_context
            .clone()
            .unwrap();
        let fresh = crate::input_authority::NativeIngressContext::from_trusted_ingress(
            &retry,
            ingress.requester().clone(),
            ingress.ingress_actor().clone(),
            ingress.realm().clone(),
            ingress.authentication().clone(),
        )
        .unwrap()
        .with_controller_client(&retry, ingress.controller_client().unwrap().clone())
        .unwrap();
        let retry = retry.with_ingress_context(fresh).unwrap();
        let retry_id = retry.id().clone();

        durable
            .inner
            .authenticate_work(&retry)
            .expect("the undecided live check is permitted");
        assert_eq!(
            host.observed_replay(&retry_id),
            vec![None],
            "the live state alone cannot decide a durable-only replay"
        );
        let duplicate = durable
            .durable_idempotency_duplicate(
                &retry,
                None,
                crate::accept::InputReplayPolicy::default(),
            )
            .await
            .unwrap();
        assert_eq!(
            duplicate.map(|(id, _)| id),
            Some(existing_id.clone()),
            "the durable store holds the exact original"
        );
        assert_eq!(
            host.observed_replay(&retry_id),
            vec![
                None,
                Some(NativeReplayLookup::RetainedReplay { existing_id })
            ],
            "the host saw exactly the undecided live check, then the durable retained \
             replay; never a first authentication"
        );
    }

    /// An admission whose write did not begin is written again in place
    /// without another authentication: the installed host is handed for it
    /// exactly the lookups it is handed for an admission whose first write
    /// went through.
    #[tokio::test]
    async fn an_admission_written_again_is_not_authenticated_again() {
        use crate::input_authority::NativeReplayLookup;
        let owner = crate::meerkat_machine::MeerkatMachine::ephemeral();
        let host = Arc::new(crate::input_authority::tests::TestIngress::isolated(
            owner.generated_auth_lease_handle(),
        ));
        let slot = Arc::new(std::sync::OnceLock::new());
        assert!(
            slot.set(
                crate::meerkat_machine::credential_custody::NativeWorkAuthorizationAttachment::new(
                    host.clone(),
                    &owner,
                )
            )
            .is_ok()
        );
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let mut driver = PersistentRuntimeDriver::new(
            LogicalRuntimeId::new("native-test"),
            store.clone(),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        );
        driver.inner.set_work_authorization_host(slot);
        driver.inner.set_executor_work_authorization_support(true);

        let control = host.input("caller-a");
        let control_id = control.id().clone();
        let admitted = driver.accept_input(control).await.expect("the control");
        assert!(
            matches!(admitted, crate::accept::AcceptOutcome::Accepted { .. }),
            "the control is admitted: {admitted:?}"
        );
        let told_for_the_control = host.observed_replay(&control_id);
        assert!(
            told_for_the_control.contains(&Some(NativeReplayLookup::FirstAuthentication)),
            "the host authenticated the control as a first authentication: \
             {told_for_the_control:?}"
        );

        store.refuse_next_atomic_input_persists([crate::store::RuntimeStoreError::WriteNotBegun {
            refusal: Box::new(crate::store::RuntimeStoreError::WriteFailed(
                "the database stayed busy".into(),
            )),
        }]);
        let asked_before = store.atomic_input_persist_attempts();
        let written_again = host.input("caller-b");
        let written_again_id = written_again.id().clone();
        let admitted = driver
            .accept_input(written_again)
            .await
            .expect("the admission whose write began at the second attempt");
        assert!(
            matches!(admitted, crate::accept::AcceptOutcome::Accepted { .. }),
            "the admission is admitted: {admitted:?}"
        );
        assert_eq!(
            store.atomic_input_persist_attempts() - asked_before,
            2,
            "the store was asked twice for the one admission"
        );
        assert_eq!(
            host.observed_replay(&written_again_id),
            told_for_the_control,
            "the host is handed for it what it is handed for an admission whose first write \
             went through"
        );
    }

    /// A durable operation that fails and rolls back removes the events it
    /// recorded and keeps the ones recorded before it, through the
    /// persistent driver's own rollback checkpoint. The control: the same
    /// operation, committing, leaves more events to drain.
    #[tokio::test]
    async fn a_failed_durable_operation_removes_only_the_events_it_recorded() {
        async fn driver_with_one_pending_input(name: &str) -> PersistentRuntimeDriver {
            let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
            let blob_store: Arc<dyn BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
            let mut driver =
                PersistentRuntimeDriver::new(LogicalRuntimeId::new(name), store, blob_store);
            let outcome = driver
                .accept_input(make_prompt("pending work"))
                .await
                .unwrap();
            assert!(outcome.is_accepted());
            driver
        }

        // What the admission alone records.
        let mut admitted = driver_with_one_pending_input("event-record-admitted").await;
        let admission_events = admitted.drain_events().len();
        assert!(admission_events > 0, "the admission records events");

        // The control: an abandon that commits records more.
        let mut committed = driver_with_one_pending_input("event-record-committed").await;
        committed
            .abandon_pending_inputs(InputAbandonReason::Reset)
            .await
            .unwrap();
        let committed_events = committed.drain_events().len();
        assert!(
            committed_events > admission_events,
            "a committed abandon records events of its own: {committed_events} after \
             {admission_events}"
        );

        // The abandon that fails and rolls back leaves the admission's.
        let mut failed = driver_with_one_pending_input("event-record-failed").await;
        failed.force_input_snapshot_failure_for_test = true;
        let result = failed
            .abandon_pending_inputs(InputAbandonReason::Reset)
            .await;
        assert!(result.is_err(), "the forced failure propagates");
        assert_eq!(
            failed.drain_events().len(),
            admission_events,
            "the failed abandon's events are removed and the admission's stay"
        );

        // The same after a drain between the admission and the failed abandon.
        let mut drained = driver_with_one_pending_input("event-record-drained").await;
        assert_eq!(drained.drain_events().len(), admission_events);
        drained.force_input_snapshot_failure_for_test = true;
        let result = drained
            .abandon_pending_inputs(InputAbandonReason::Reset)
            .await;
        assert!(result.is_err(), "the forced failure propagates");
        assert_eq!(
            drained.drain_events().len(),
            0,
            "the failed abandon's events are removed"
        );
    }
}
