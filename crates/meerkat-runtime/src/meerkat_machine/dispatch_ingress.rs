use super::*;
use meerkat_core::time_compat::Instant;

use crate::accept::AdmissionRequirement;

impl SessionMutationGate {
    /// Only a committed build handoff changes the ingress contract. Leave
    /// ordinary cancellation, operation settlement and queue processing on
    /// their own paths. Neither the hook nor the shell infers a replay:
    /// the driver proves it under the live and durable idempotency locks.
    pub(super) fn build_release_requires_replay(
        &self,
        input: &Input,
    ) -> Result<bool, RuntimeDriverError> {
        self.build_release_requires_replay_for(
            input.kind().into(),
            (&input.header().source).into(),
            input.header().correlation_id.is_some(),
            input.continuation_kind().into(),
        )
    }

    pub(super) fn build_release_requires_replay_for(
        &self,
        input_kind: dsl::AdmissionInputKind,
        input_origin: dsl::AdmissionInputOriginKind,
        has_correlation: bool,
        continuation_kind: dsl::AdmissionContinuationKind,
    ) -> Result<bool, RuntimeDriverError> {
        if !self.has_committed_build_release() {
            return Ok(false);
        }
        let transition = dsl::MeerkatMachineMutator::apply(
            &mut projection_authority(),
            dsl::MeerkatMachineInput::ClassifyBuildReleaseIngress {
                input_kind,
                input_origin,
                has_correlation,
                continuation_kind,
            },
        )
        .map_err(|error| {
            RuntimeDriverError::Internal(format!("build release ingress classification: {error}"))
        })?;
        match transition.effects() {
            [dsl::MeerkatMachineEffect::BuildReleaseIngressClassified { existing_only }] => {
                Ok(*existing_only)
            }
            _ => Err(RuntimeDriverError::Internal(
                "missing build release ingress classification".into(),
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiveBoundaryAttachmentRevalidation {
    CurrentRun,
    RunAdvancedQueued,
    RunAdvancedClaimed { wake_needed: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LiveBoundaryInputDisposition {
    QueuedFallback,
    ExactInjected,
    /// A durable-class input joined the running run as a late contributor and
    /// its payload was published to the parked runner. The run terminal
    /// consumes it (or returns it to its lane if the append did not survive).
    DurableJoined,
    SuccessorClaimed {
        wake_needed: bool,
    },
}

impl LiveBoundaryInputDisposition {
    pub(super) fn suppress_cancel(self) -> bool {
        matches!(
            self,
            Self::ExactInjected | Self::DurableJoined | Self::SuccessorClaimed { .. }
        )
    }

    pub(super) fn suppress_wake(self) -> bool {
        matches!(
            self,
            Self::ExactInjected
                | Self::DurableJoined
                | Self::SuccessorClaimed { wake_needed: false }
        )
    }
}

/// What one live-boundary attempt offers the parked runner.
enum LiveBoundaryDeliveryPlan {
    RequestOnly(Vec<meerkat_core::lifecycle::run_primitive::TurnRequestContext>),
    Durable(meerkat_core::DurableTurnBoundaryAppends),
}

fn semantics_class_is_durable(
    semantics: Option<crate::ingress_types::RuntimeInputSemantics>,
) -> bool {
    semantics.and_then(|semantics| semantics.live_boundary_delivery())
        == Some(crate::ingress_types::LiveBoundaryDeliveryClass::DurableAppend)
}

/// The disposition of a durable steer that is no longer in the steer lane
/// once its wait for an earlier durable steer ends, read from the generated
/// phase as revalidation reads it after a preparation: still queued (in
/// another lane) takes the queued fallback; staged into or applied by the
/// current run, consumed by a later one, or resolved without a run is machine
/// progress that already owns it.
fn waited_durable_steer_disposition(
    driver: &DriverEntry,
    input_id: &InputId,
) -> Result<LiveBoundaryInputDisposition, RuntimeDriverError> {
    let current_run_id = driver.current_run_id();
    let wake_needed = || {
        current_run_id.is_none() && driver.has_queued_input_outside(std::slice::from_ref(input_id))
    };
    let Some(phase) = driver
        .as_driver()
        .stored_input_state(input_id)
        .map(|stored| stored.seed.phase)
    else {
        return Ok(LiveBoundaryInputDisposition::SuccessorClaimed {
            wake_needed: wake_needed(),
        });
    };
    let current_run_owns_input =
        || current_run_id.is_some() && driver.input_last_run_id(input_id) == current_run_id;
    match phase {
        InputLifecycleState::Queued => Ok(LiveBoundaryInputDisposition::QueuedFallback),
        InputLifecycleState::Staged
        | InputLifecycleState::Applied
        | InputLifecycleState::AppliedPendingConsumption
            if current_run_owns_input() =>
        {
            Ok(LiveBoundaryInputDisposition::SuccessorClaimed { wake_needed: false })
        }
        InputLifecycleState::Consumed
        | InputLifecycleState::Superseded
        | InputLifecycleState::Coalesced
        | InputLifecycleState::Abandoned => Ok(LiveBoundaryInputDisposition::SuccessorClaimed {
            wake_needed: wake_needed(),
        }),
        InputLifecycleState::Accepted
        | InputLifecycleState::Staged
        | InputLifecycleState::Applied
        | InputLifecycleState::AppliedPendingConsumption => {
            Err(RuntimeDriverError::StaleAuthority {
                reason: format!(
                    "durable steer {input_id} left the steer lane while it waited and reached {phase:?} without current-run ownership"
                ),
            })
        }
    }
}

/// The durable boundary delivery of one durable-class steer: exactly the
/// appends its fallback follow-up turn would write, lowered with the input's
/// own transcript identity so both paths produce the same rows. A peer
/// message keeps the reply capability its follow-up turn would carry, so
/// `reply_to_peer` can answer it in the run it joins, and the input's
/// request-only context (held in this process only) joins the running turn's
/// requests.
fn durable_live_boundary_appends(
    driver: &DriverEntry,
    input_id: &InputId,
    projection: &crate::ingress_types::RuntimeInputProjection,
    semantics: crate::ingress_types::RuntimeInputSemantics,
) -> Result<
    meerkat_core::DurableTurnBoundaryAppends,
    meerkat_core::lifecycle::DurableTurnBoundaryAppendsError,
> {
    let persisted_input = driver
        .as_driver()
        .input_state(input_id)
        .and_then(|state| state.persisted_input.as_ref());
    let stamped = persisted_input.map(|input| crate::runtime_loop::for_input(input, semantics));
    let transcript_identity = stamped
        .as_ref()
        .map(|metadata| metadata.transcript_identity.clone());
    let request_only_context = stamped
        .map(|metadata| metadata.request_only_context)
        .unwrap_or_default();
    let reply_capabilities = persisted_input
        .and_then(crate::input::peer_reply_capability)
        .into_iter()
        .collect::<Vec<_>>();
    meerkat_core::DurableTurnBoundaryAppends::try_new(
        input_id.clone(),
        crate::input::projection_durable_boundary_appends(projection),
        transcript_identity,
    )
    .map(|appends| {
        appends
            .with_peer_reply_capabilities(reply_capabilities)
            .with_request_only_context(request_only_context)
    })
}

enum RetryableLiveBoundaryPreparation {
    Prepared(meerkat_core::lifecycle::CoreBoundaryStageOutput),
    Unavailable { reason: String },
    Stale { reason: String },
}

/// The durability reload cause of an input admission whose store write
/// reported no durable outcome within the store's commit outcome deadline.
const RUNTIME_ADMISSION_DEADLINE: &str = "runtime_admission_deadline";

/// An input admission's store write that answered: the session's mutation
/// gate (M) and driver guard it held, handed back with the write's outcome.
/// Dropped whole (a write past its deadline whose store answered late), it
/// releases the driver before M, the reverse of the order they were taken.
struct AnsweredAdmissionWrite {
    driver: crate::tokio::sync::OwnedMutexGuard<super::driver::DriverEntry>,
    held_mutation_gate: crate::tokio::sync::OwnedMutexGuard<()>,
    result: Result<AcceptOutcome, RuntimeDriverError>,
}

/// The typed, retryable refusal of an input admission whose store write
/// passed its commit outcome deadline without an answer. The write may still
/// land, so the input may be admitted once the store answers.
fn admission_outcome_unknown_refusal(input_id: &InputId) -> RuntimeDriverError {
    RuntimeDriverError::RecoveryRepairBlocked {
        evidence_digest: None,
        reason: format!(
            "input {input_id}: its admission has not reported its durable outcome; resubmit it with the same idempotency key, or read the input after the session reloads"
        ),
    }
}

impl MeerkatMachine {
    /// Write an input admission through the session driver, owning M and the
    /// driver guard, within the store's declared commit outcome deadline.
    ///
    /// A driver whose store declares a deadline, with durability health,
    /// writes in an owned child task that owns `held_mutation_gate` and
    /// `driver` (taken in that order) and hands both back with the outcome.
    /// The caller waits for it as long as the store declares a commit may
    /// take, and warns at half of it. Past the deadline the write counts as
    /// past it until the store answers (the reload-required discard refuses
    /// typed meanwhile), the session needs a reload
    /// (`runtime_admission_deadline`), its degraded gate settlement is handed
    /// off as a waiter that left on the degradation would, and the caller
    /// answers a typed, retryable refusal. The child is never aborted: it
    /// keeps M and the driver until the store answers, since a store may
    /// commit on a blocking worker that dropping an await cannot stop, and
    /// the reload reads the durable truth once it has. Other drivers write
    /// inline, as before.
    ///
    /// A write that answers with an error and leaves the session needing a
    /// reload (a commit whose acknowledgement was lost, for example) hands
    /// off the same degraded gate settlement before it hands M back (see
    /// [`Self::hand_off_degraded_gate_settlement_after_failed_write`]).
    #[allow(clippy::too_many_arguments)]
    async fn write_admission_within_commit_deadline(
        &self,
        session_id: &SessionId,
        gate: &SessionMutationGate,
        held_mutation_gate: crate::tokio::sync::OwnedMutexGuard<()>,
        mut driver: crate::tokio::sync::OwnedMutexGuard<super::driver::DriverEntry>,
        input: Input,
        resolved: crate::accept::ResolvedAdmission,
        credential_custody: &Arc<super::credential_custody::NativeCredentialCustody>,
    ) -> Result<AnsweredAdmissionWrite, RuntimeDriverError> {
        let durability_health = driver.durability_health_handle();
        let commit_deadline = driver.runtime_loop_commit_deadline();
        #[cfg(any(test, feature = "test-support"))]
        let commit_deadline = commit_deadline
            .map(|commit_deadline| self.runtime_commit_deadline_for_test(commit_deadline));
        let Some(commit_deadline) = commit_deadline else {
            let result = driver
                .accept_resolved_input_with_credential(input, resolved, credential_custody)
                .await;
            if result.is_err() {
                self.hand_off_degraded_gate_settlement_after_failed_write(
                    session_id,
                    gate,
                    durability_health.as_ref(),
                );
            }
            return Ok(AnsweredAdmissionWrite {
                driver,
                held_mutation_gate,
                result,
            });
        };
        let input_id = input.id().clone();
        let write = commit_deadline
            .durability_health()
            .begin_owned_store_write();
        let child_write = write.clone();
        let child_custody = Arc::clone(credential_custody);
        let task = crate::tokio::spawn(async move {
            let answered = child_write.answer_on_drop();
            let result = driver
                .accept_resolved_input_with_credential(input, resolved, &child_custody)
                .await;
            // Settled before M and the driver go back (or, past the
            // deadline, are released).
            drop(answered);
            AnsweredAdmissionWrite {
                driver,
                held_mutation_gate,
                result,
            }
        });
        let mut task = std::pin::pin!(task);
        let deadline = commit_deadline.deadline();
        let warn_after = deadline / 2;
        let joined = match crate::tokio::time::timeout(warn_after, task.as_mut()).await {
            Ok(joined) => Some(joined),
            Err(_) => {
                tracing::warn!(
                    %session_id,
                    %input_id,
                    waited = ?warn_after,
                    deadline = ?deadline,
                    "runtime input admission has not reported its durable outcome yet"
                );
                crate::tokio::time::timeout(deadline.saturating_sub(warn_after), task.as_mut())
                    .await
                    .ok()
            }
        };
        let joined = match joined {
            Some(joined) => joined,
            None => {
                if write.mark_past_deadline(
                    RUNTIME_ADMISSION_DEADLINE,
                    format!(
                        "input {input_id}: the store reported no durable outcome for its admission within {deadline:?}; the admission may still land"
                    ),
                ) {
                    self.hand_off_degraded_gate_settlement(session_id, gate.clone());
                    // Returning drops the join handle, which detaches the
                    // write: it keeps M and the driver until the store
                    // answers.
                    return Err(admission_outcome_unknown_refusal(&input_id));
                }
                // The store answered as the deadline passed: the write is
                // about to hand M and the driver back.
                task.as_mut().await
            }
        };
        let answered = joined.map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "owned runtime input admission write ended without a result: {error}"
            ))
        });
        if !matches!(&answered, Ok(answer) if answer.result.is_ok()) {
            self.hand_off_degraded_gate_settlement_after_failed_write(
                session_id,
                gate,
                durability_health.as_ref(),
            );
        }
        answered
    }

    /// Hand off the session's degraded gate settlement after an admission
    /// write that failed and left the session needing a durability reload:
    /// one whose store committed and then lost the acknowledgement, for
    /// example. As for a write past its deadline, nothing else may come to
    /// settle the session: a retry can be refused before it reaches the
    /// runtime, and an unregister refuses at its first durable write, before
    /// it detaches anything. Once the caller releases M, the settlement
    /// detaches the runtime loop, so the loop exits and publishes the
    /// teardown handoff the reload's discard waits for. A failure that left
    /// the session durability-ready hands nothing off.
    fn hand_off_degraded_gate_settlement_after_failed_write(
        &self,
        session_id: &SessionId,
        gate: &SessionMutationGate,
        durability_health: Option<&DurabilityHealthHandle>,
    ) {
        if durability_health.is_some_and(|health| health.require_ready().is_err()) {
            self.hand_off_degraded_gate_settlement(session_id, gate.clone());
        }
    }

    /// Select whether generated admission should attempt exact live-boundary
    /// staging. The machine-owned current run plus the exact captured
    /// attachment capabilities are sufficient to select the plan; the
    /// capability may still report `Unavailable`, and the post-admission
    /// transaction revalidates attachment, run, and queued input before any
    /// append is committed.
    pub(super) async fn active_turn_boundary_candidate_available(
        driver: &SharedDriver,
        has_boundary_handle: bool,
        has_live_attachment: bool,
    ) -> bool {
        has_boundary_handle && has_live_attachment && driver.lock().await.current_run_id().is_some()
    }

    async fn commit_failed_accepted_input_terminal(
        &self,
        driver: &SharedDriver,
        input_id: &InputId,
        reason: &str,
    ) -> Result<Option<InputId>, RuntimeDriverError> {
        let candidate_owner_input_id = {
            let mut driver = driver.lock().await;
            let phase = driver
                .as_driver()
                .stored_input_state(input_id)
                .map(|stored| stored.seed.phase)
                .ok_or_else(|| RuntimeDriverError::StaleAuthority {
                    reason: format!(
                        "accepted input {input_id} disappeared before failure terminalization"
                    ),
                })?;
            if phase != InputLifecycleState::Queued {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: format!(
                        "accepted input {input_id} reached {phase:?} before failure terminalization"
                    ),
                });
            }
            let prepared =
                driver.prepare_sole_runless_runtime_termination(input_id, reason.to_string())?;
            match driver
                .abandon_queued_input(input_id, InputAbandonReason::Cancelled)
                .await
            {
                Ok(true) => {}
                Ok(false) => {
                    driver.rollback_prepared_sole_runless_termination(prepared);
                    return Err(RuntimeDriverError::StaleAuthority {
                        reason: format!(
                            "accepted input {input_id} was no longer queued at failure commit"
                        ),
                    });
                }
                Err(error) => {
                    driver.rollback_prepared_sole_runless_termination(prepared);
                    return Err(error);
                }
            }
            DriverEntry::commit_prepared_sole_runless_termination(prepared)
        };
        Ok(candidate_owner_input_id)
    }

    /// The session still holds exactly the executor attachment `witness`
    /// was taken from, and its durability is ready.
    async fn require_exact_live_boundary_attachment(
        &self,
        session_id: &SessionId,
        witness: &RuntimeLiveBoundaryAttachmentWitness,
    ) -> Result<(), RuntimeDriverError> {
        {
            let sessions = self.sessions.read().await;
            let entry =
                sessions
                    .get(session_id)
                    .ok_or_else(|| RuntimeDriverError::StaleAuthority {
                        reason: format!(
                            "live-boundary attachment disappeared for session '{session_id}'"
                        ),
                    })?;
            let exact_boundary_handle = entry
                .boundary_handle()
                .is_some_and(|handle| Arc::ptr_eq(&handle, &witness.boundary_handle));
            if !entry.mutation_gate.same_gate(&witness.mutation_gate)
                || !Arc::ptr_eq(&entry.driver, &witness.driver)
                || !Arc::ptr_eq(&entry.dsl_authority, &witness.dsl_authority)
                || entry.live_attachment_id() != Some(witness.attachment_id)
                || !exact_boundary_handle
            {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: format!(
                        "live-boundary executor attachment changed for session '{session_id}'"
                    ),
                });
            }
            entry.require_durability_ready().map_err(|required| {
                RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: required.to_string(),
                }
            })?;
        }
        Ok(())
    }

    /// Whether the durable claim that `input_id`'s work holds on a parked
    /// boundary of `run_id` is still exact although the input itself can no
    /// longer join: the attachment and the run are unchanged, and the input
    /// left `Queued` for a terminal phase while it waited (a recall abandoned
    /// it, or a later admission superseded or coalesced it), or its terminal
    /// row already left the driver. The claim then
    /// stays with the steer lane: the steers behind that input still join
    /// this boundary.
    async fn durable_claim_outlived_its_input(
        &self,
        session_id: &SessionId,
        witness: &RuntimeLiveBoundaryAttachmentWitness,
        run_id: &RunId,
        input_id: &InputId,
    ) -> bool {
        if self
            .require_exact_live_boundary_attachment(session_id, witness)
            .await
            .is_err()
        {
            return false;
        }
        let driver = witness.driver.lock().await;
        // A terminal row may already have left the driver's live ledger (the
        // persistent driver archives it): it is as gone as a terminal one.
        driver.current_run_id().as_ref() == Some(run_id)
            && matches!(
                driver
                    .as_driver()
                    .stored_input_state(input_id)
                    .map(|stored| stored.seed.phase),
                None | Some(
                    InputLifecycleState::Abandoned
                        | InputLifecycleState::Superseded
                        | InputLifecycleState::Coalesced
                )
            )
    }

    async fn revalidate_live_boundary_attachment(
        &self,
        session_id: &SessionId,
        witness: &RuntimeLiveBoundaryAttachmentWitness,
        expected_run_id: &RunId,
        input_id: &InputId,
    ) -> Result<LiveBoundaryAttachmentRevalidation, RuntimeDriverError> {
        self.require_exact_live_boundary_attachment(session_id, witness)
            .await?;

        let driver = witness.driver.lock().await;
        let current_run_id = driver.current_run_id();
        let Some(phase) = driver
            .as_driver()
            .stored_input_state(input_id)
            .map(|stored| stored.seed.phase)
        else {
            if current_run_id.as_ref() != Some(expected_run_id) {
                // Terminal successor progress may retire the input before this
                // stale preparation reacquires M. The old run no longer owns
                // it, so preserve that completed machine transition. Retain
                // the outer wake only when other queued work still needs it.
                let wake_needed = current_run_id.is_none()
                    && driver.has_queued_input_outside(std::slice::from_ref(input_id));
                return Ok(LiveBoundaryAttachmentRevalidation::RunAdvancedClaimed { wake_needed });
            }
            return Err(RuntimeDriverError::StaleAuthority {
                reason: format!(
                    "accepted live-boundary input {input_id} disappeared during its original run"
                ),
            });
        };
        if current_run_id.as_ref() == Some(expected_run_id) {
            if phase == InputLifecycleState::Queued {
                return Ok(LiveBoundaryAttachmentRevalidation::CurrentRun);
            }
            return Err(RuntimeDriverError::StaleAuthority {
                reason: format!(
                    "accepted live-boundary input {input_id} changed phase during its original run before commit: {phase:?}"
                ),
            });
        }

        if phase == InputLifecycleState::Queued {
            return Ok(LiveBoundaryAttachmentRevalidation::RunAdvancedQueued);
        }

        // M is intentionally released while the actor prepares the transient
        // boundary. During that window the old run may finish and the ordinary
        // queued path may claim this exact input for a successor run. Accept
        // only machine-owned progress: active phases must belong to the exact
        // current successor, Consumed must name a successor, and runless
        // terminal phases are already resolved by their generated transition.
        let last_run_id = driver.input_last_run_id(input_id);
        let successor_owns_input = match phase {
            InputLifecycleState::Staged
            | InputLifecycleState::Applied
            | InputLifecycleState::AppliedPendingConsumption => current_run_id
                .as_ref()
                .is_some_and(|current_run_id| last_run_id.as_ref() == Some(current_run_id)),
            InputLifecycleState::Consumed => last_run_id
                .as_ref()
                .is_some_and(|last_run_id| last_run_id != expected_run_id),
            InputLifecycleState::Superseded
            | InputLifecycleState::Coalesced
            | InputLifecycleState::Abandoned => true,
            InputLifecycleState::Accepted | InputLifecycleState::Queued => false,
        };
        if successor_owns_input {
            let wake_needed = current_run_id.is_none()
                && driver.has_queued_input_outside(std::slice::from_ref(input_id));
            return Ok(LiveBoundaryAttachmentRevalidation::RunAdvancedClaimed { wake_needed });
        }

        Err(RuntimeDriverError::StaleAuthority {
            reason: format!(
                "accepted live-boundary input {input_id} reached {phase:?} without successor-run ownership"
            ),
        })
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "terminalization keeps every exact driver, mutation-gate, publication, and completion authority explicit"
    )]
    async fn terminalize_failed_accepted_input(
        &self,
        session_id: &SessionId,
        driver: &SharedDriver,
        completions: &SharedCompletionRegistry,
        publication_handle: Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>>,
        mutation_gate: &SessionMutationGate,
        held_mutation_gate: crate::tokio::sync::OwnedMutexGuard<()>,
        input_id: &InputId,
        reason: String,
    ) -> Result<(), RuntimeDriverError> {
        let mut runless_terminal = self.runless_terminal_announcement();
        let candidate_owner_input_id = self
            .commit_failed_accepted_input_terminal(driver, input_id, &reason)
            .await?;
        runless_terminal.owe();
        let dispatch = match (
            candidate_owner_input_id.as_ref(),
            publication_handle.clone(),
        ) {
            (Some(_), Some(publication_handle)) => {
                match self.prepare_runless_terminal_publication_dispatch(
                    driver,
                    completions,
                    mutation_gate,
                    publication_handle,
                ) {
                    Ok(dispatch) => Some(dispatch),
                    Err(error) => {
                        // The abandoned input is told after M is released.
                        drop(held_mutation_gate);
                        return Err(error);
                    }
                }
            }
            _ => None,
        };
        drop(held_mutation_gate);
        // The abandoned input's terminal is durable and M is released: tell
        // the host before publication, whose failure leaves it terminal all
        // the same.
        runless_terminal.release();
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        let result = if let Some((result_rx, start_tx)) = dispatch {
            if let Some(start_tx) = start_tx {
                let _ = start_tx.send(());
            }
            self.await_runless_terminal_publication_dispatch(
                &LogicalRuntimeId::for_session(session_id),
                result_rx,
                Some(deadline),
            )
            .await
        } else if candidate_owner_input_id.is_some() {
            crate::control_plane::converge_known_committed_runless_runtime_terminations_before(
                driver,
                Some(completions),
                None,
                Some(deadline),
            )
            .await
        } else {
            crate::control_plane::publish_and_resolve_runless_runtime_termination_before(
                driver,
                Some(completions),
                publication_handle.as_deref(),
                std::slice::from_ref(input_id),
                None,
                &reason,
                Some(deadline),
            )
            .await
        };
        result.map_err(|error| {
            tracing::error!(
                %session_id,
                %input_id,
                %error,
                "durable accepted-input failure terminal remains recoverable from its outbox"
            );
            error
        })
    }

    // Keep the exact attachment, completion, publication, and fallback-wake
    // owners explicit; grouping them would mint a second transaction shape.
    #[allow(clippy::too_many_arguments)]
    async fn finish_live_boundary_failure(
        &self,
        session_id: &SessionId,
        witness: &RuntimeLiveBoundaryAttachmentWitness,
        completions: &SharedCompletionRegistry,
        publication_handle: Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>>,
        held_mutation_gate: crate::tokio::sync::OwnedMutexGuard<()>,
        input_id: &InputId,
        primary: RuntimeDriverError,
        fallback_wake: &mut AcceptedIngressFallbackWakeGuard,
    ) -> RuntimeDriverError {
        let reason = primary.to_string();
        match self
            .terminalize_failed_accepted_input(
                session_id,
                &witness.driver,
                completions,
                publication_handle,
                &witness.mutation_gate,
                held_mutation_gate,
                input_id,
                reason.clone(),
            )
            .await
        {
            Ok(()) => {
                fallback_wake.disarm();
                primary
            }
            Err(terminalization_error) => {
                let remains_queued = witness
                    .driver
                    .lock()
                    .await
                    .as_driver()
                    .stored_input_state(input_id)
                    .is_some_and(|stored| stored.seed.phase == InputLifecycleState::Queued);
                if !remains_queued {
                    fallback_wake.disarm();
                }
                RuntimeDriverError::Internal(format!(
                    "{reason}; exact accepted-input terminalization also failed: {terminalization_error}"
                ))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn normalize_live_boundary_queued_fallback(
        &self,
        session_id: &SessionId,
        witness: &RuntimeLiveBoundaryAttachmentWitness,
        completions: &SharedCompletionRegistry,
        publication_handle: Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>>,
        held_mutation_gate: crate::tokio::sync::OwnedMutexGuard<()>,
        input_id: &InputId,
        fallback_wake: &mut AcceptedIngressFallbackWakeGuard,
    ) -> Result<crate::tokio::sync::OwnedMutexGuard<()>, RuntimeDriverError> {
        if let Err(error) = witness
            .driver
            .lock()
            .await
            .machine_normalize_live_boundary_unavailable(input_id)
            .await
        {
            return Err(self
                .finish_live_boundary_failure(
                    session_id,
                    witness,
                    completions,
                    publication_handle,
                    held_mutation_gate,
                    input_id,
                    error,
                    fallback_wake,
                )
                .await);
        }
        Ok(held_mutation_gate)
    }

    /// Attempt one exact active-turn context injection.
    ///
    /// The caller enters with M. Preparation runs without M so the session actor
    /// can park and call back into runtime mechanics. The same exact attachment
    /// is then revalidated under M before the durable driver/store commit. If
    /// no run is active yet, the input remains queued for the outer runtime wake.
    /// `Unavailable`, `Stale`, and a run advancing during preparation invalidate
    /// only the transient delivery attempt, so the durably accepted input remains
    /// queued. `Fault` still converges the exact accepted input to a durable
    /// terminal before surfacing failure.
    pub(crate) async fn finalize_live_boundary_completion_owned(
        driver: &SharedDriver,
        completions: Option<&SharedCompletionRegistry>,
        input_id: InputId,
        run_id: RunId,
        finalization: crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation,
        finalization_error: Option<meerkat_core::TurnErrorMetadata>,
    ) -> Result<(), RuntimeDriverError> {
        let driver = Arc::clone(driver);
        let completions = completions.cloned();
        crate::tokio::spawn(async move {
            let mut driver_guard = driver.lock_owned().await;
            let terminal_completion_witness = driver_guard
                .input_terminal_completion_authorization_witness(std::slice::from_ref(&input_id))?;
            let authority =
                crate::meerkat_machine::driver::machine_resolve_runtime_completion_result_for_batch(
                    &driver_guard,
                    &terminal_completion_witness,
                    Some(&run_id),
                    crate::meerkat_machine::dsl::RuntimeCompletionTerminalObservation::NoResult,
                    finalization,
                )?;
            let bundle = crate::completion::authorize_runtime_terminal_bundle(
                &[],
                None,
                authority,
                terminal_completion_witness,
                finalization_error,
                None,
            )
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "live-boundary completion projection failed: {error}"
                ))
            })?;
            driver_guard
                .finalize_input_terminal_completion_batch(bundle.terminal_completion())
                .await?;
            let _driver_guard = driver_guard;
            if let Some(completions) = completions {
                completions
                    .lock_owned()
                    .await
                    .resolve_authorized_runtime_terminal_bundle([input_id], bundle);
            }
            Ok::<(), RuntimeDriverError>(())
        })
        .await
        .map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "owned live-boundary completion task ended before publishing its outcome: {error}"
            ))
        })?
    }

    /// Deliver owner request-only context (not a runtime input: no ledger
    /// row, no queue, no follow-up turn) into the session's running turn at
    /// its next exact model boundary, waiting across a closed window.
    ///
    /// Linearization mirrors the input path: prepare parks the runner without
    /// the mutation gate; the attachment and run are revalidated under it; the
    /// runtime stamps `ResolveLiveBoundaryOwnerContextReceipt` into the run's
    /// dense boundary sequence and (persistent drivers) commits that receipt
    /// durably; only then is the context published to the runner. No active
    /// run, a run that ends first, or a replaced attachment is `NotDelivered`
    /// with nothing recorded.
    pub async fn deliver_live_owner_request_context(
        &self,
        session_id: &SessionId,
        contribution_id: &str,
        contexts: Vec<meerkat_core::lifecycle::TurnRequestContext>,
    ) -> Result<crate::live_execution::LiveOwnerContextDelivery, RuntimeDriverError> {
        self.deliver_live_owner_request_context_inner(session_id, None, contribution_id, contexts)
            .await
    }

    /// The run currently active on `session_id`, if any: the run an owner
    /// context delivered now would reach.
    pub async fn live_owner_current_run_id(
        &self,
        session_id: &SessionId,
    ) -> Option<meerkat_core::lifecycle::RunId> {
        let driver = {
            let sessions = self.sessions.read().await;
            Arc::clone(&sessions.get(session_id)?.driver)
        };
        driver.lock().await.current_run_id()
    }

    /// [`Self::deliver_live_owner_request_context`] bound to one exact run:
    /// `NotDelivered` unless `run_id` is still the session's active run, so a
    /// context authorized for one run never reaches a later one.
    pub async fn deliver_live_owner_request_context_into_run(
        &self,
        session_id: &SessionId,
        run_id: &meerkat_core::lifecycle::RunId,
        contribution_id: &str,
        contexts: Vec<meerkat_core::lifecycle::TurnRequestContext>,
    ) -> Result<crate::live_execution::LiveOwnerContextDelivery, RuntimeDriverError> {
        self.deliver_live_owner_request_context_inner(
            session_id,
            Some(run_id),
            contribution_id,
            contexts,
        )
        .await
    }

    async fn deliver_live_owner_request_context_inner(
        &self,
        session_id: &SessionId,
        expected_run_id: Option<&meerkat_core::lifecycle::RunId>,
        contribution_id: &str,
        contexts: Vec<meerkat_core::lifecycle::TurnRequestContext>,
    ) -> Result<crate::live_execution::LiveOwnerContextDelivery, RuntimeDriverError> {
        use crate::live_execution::LiveOwnerContextDelivery;
        let (gate, driver, boundary_handle, attachment_id) = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(LiveOwnerContextDelivery::NotDelivered);
            };
            let (Some(handle), Some(attachment)) =
                (entry.boundary_handle(), entry.live_attachment_id())
            else {
                return Ok(LiveOwnerContextDelivery::NotDelivered);
            };
            (
                entry.mutation_gate.clone(),
                Arc::clone(&entry.driver),
                handle,
                attachment,
            )
        };
        let Some(run_id) = driver.lock().await.current_run_id() else {
            return Ok(LiveOwnerContextDelivery::NotDelivered);
        };
        if expected_run_id.is_some_and(|expected| expected != &run_id) {
            return Ok(LiveOwnerContextDelivery::NotDelivered);
        }
        // The boundary callback may re-enter MeerkatMachine: prepare without M.
        let prepared = boundary_handle
            .prepare_turn_boundary_delivery(
                &run_id,
                meerkat_core::TurnBoundaryDelivery::RequestOnlyAtNextBoundary(contexts),
            )
            .await;
        let _held_mutation_gate = self
            .lock_live_session_mutation_gate(session_id, &gate)
            .await
            .map_err(degraded_gate_wait_refusal)?;
        let still_exact = {
            let sessions = self.sessions.read().await;
            sessions.get(session_id).is_some_and(|entry| {
                entry.mutation_gate.same_gate(&gate)
                    && Arc::ptr_eq(&entry.driver, &driver)
                    && entry.live_attachment_id() == Some(attachment_id)
                    && entry
                        .boundary_handle()
                        .is_some_and(|handle| Arc::ptr_eq(&handle, &boundary_handle))
            })
        } && driver.lock().await.current_run_id().as_ref() == Some(&run_id);
        let prepared = match prepared {
            Ok(prepared) if still_exact => prepared,
            Ok(prepared) => {
                drop(prepared);
                return Ok(LiveOwnerContextDelivery::NotDelivered);
            }
            Err(
                meerkat_core::lifecycle::CoreBoundaryStageError::Unavailable { .. }
                | meerkat_core::lifecycle::CoreBoundaryStageError::Stale { .. },
            ) => {
                return Ok(LiveOwnerContextDelivery::NotDelivered);
            }
            Err(meerkat_core::lifecycle::CoreBoundaryStageError::Fault { reason }) => {
                return Err(RuntimeDriverError::Internal(format!(
                    "owner boundary context preparation failed for {contribution_id}: {reason}"
                )));
            }
        };
        let receipt = driver
            .lock()
            .await
            .machine_realize_live_boundary_owner_context(&run_id, contribution_id, session_id)
            .await;
        let receipt = match receipt {
            Ok(receipt) => receipt,
            Err(error) => {
                drop(prepared);
                return Err(error);
            }
        };
        // The session-side publication linearization point, after the
        // durable receipt. Under the exact parked witness it is infallible.
        prepared.commit().map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "owner boundary context {contribution_id} lost its exact session publication authority after its receipt: {error}"
            ))
        })?;
        Ok(LiveOwnerContextDelivery::Delivered {
            run_id,
            boundary_sequence: receipt.sequence,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn commit_live_boundary_input_if_available(
        &self,
        session_id: &SessionId,
        witness: &RuntimeLiveBoundaryAttachmentWitness,
        mut held_mutation_gate: crate::tokio::sync::OwnedMutexGuard<()>,
        input_id: &InputId,
        completions: &SharedCompletionRegistry,
        publication_handle: Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>>,
        fallback_wake: &mut AcceptedIngressFallbackWakeGuard,
    ) -> Result<
        (
            crate::tokio::sync::OwnedMutexGuard<()>,
            LiveBoundaryInputDisposition,
        ),
        RuntimeDriverError,
    > {
        // Held until this function returns: a durable Steer's place in the
        // session's durable Steer order (`DurableSteerOrder`).
        let mut durable_work = None;
        let live_boundary_plan = loop {
            let driver = witness.driver.lock().await;
            if durable_work.is_some()
                && !driver
                    .driver_ingress()
                    .steer_queue()
                    .iter()
                    .any(|candidate| candidate == input_id)
            {
                // It waited for an earlier durable steer with M released, and
                // the lane moved on meanwhile: its run ended and the runtime
                // loop took it into the follow-up run (the loop serves the
                // steer lane first), or it was queued elsewhere. No boundary
                // of the run it waited in can take it any more, so it
                // prepares nothing; the generated phase says who owns it.
                let disposition = waited_durable_steer_disposition(&driver, input_id)?;
                drop(driver);
                tracing::debug!(
                    session_id = %session_id,
                    input_id = %input_id,
                    ?disposition,
                    "durable steer left the steer lane while it waited; preparing nothing"
                );
                return Ok((held_mutation_gate, disposition));
            }
            let Some(run_id) = driver.current_run_id() else {
                tracing::debug!(
                    session_id = %session_id,
                    input_id = %input_id,
                    "no active run is available for exact live-boundary context; retaining same-boundary Steer batching for the fresh runtime turn"
                );
                return Ok((
                    held_mutation_gate,
                    LiveBoundaryInputDisposition::QueuedFallback,
                ));
            };
            // Inputs of different requesters never share a run, and the
            // Steer lane is first in, first out across requesters: the
            // machine decides which input may join this run. An input of
            // another requester than the run's batch (or with a requester
            // while the run has none, or the reverse), or one behind an
            // earlier steer of another requester that waits for a run of its
            // own, keeps its admitted state, Queued in the Steer lane with
            // its delivery class, and the runtime loop serves it in admission
            // order after this run: no generated transition runs here, and
            // the `LiveBoundaryUnavailable` normalization (to the Queue lane)
            // is never applied, so no later steer overtakes it. Every earlier
            // steer the predicate lets this one pass has this one's key or is
            // held (the runtime loop's plan passes a held steer over too).
            if !driver
                .driver_ingress()
                .live_boundary_joins_run_batch(input_id, &run_id)
            {
                drop(driver);
                tracing::debug!(
                    session_id = %session_id,
                    input_id = %input_id,
                    run_id = %run_id,
                    "live-boundary candidate keeps its Steer-lane place for a run of its own"
                );
                return Ok((
                    held_mutation_gate,
                    LiveBoundaryInputDisposition::QueuedFallback,
                ));
            }
            // Arbitrate only an actual active-run boundary. Before a run has
            // acquired queue authority, multiple Steer inputs intentionally
            // remain eligible for one generated same-boundary batch.
            //
            // Within one requester, FIFO is per machine-owned delivery class
            // (across requesters the machine's predicate above keeps every
            // earlier steer ahead): a durable delivery
            // occupies its own boundary slot (and may wait across a closed
            // window), so it never pushes a later request-only steer to a
            // follow-up turn, and vice versa. Within the request-only class
            // the earliest admission keeps the head. Within the durable class
            // the oldest steer in the lane holds the boundary's one claim and,
            // once the runner has parked, joins every durable steer waiting
            // behind it to that same boundary, in lane order. A later durable
            // steer waits for the holder's work to settle and then finds
            // itself joined, or prepares for the following boundary, or
            // follows an older steer to its follow-up turn.
            let ingress = driver.driver_ingress();
            let candidate_is_durable =
                semantics_class_is_durable(ingress.runtime_semantics(input_id));
            let steer_queue = ingress.steer_queue();
            let class_head = steer_queue.iter().find(|candidate| {
                semantics_class_is_durable(ingress.runtime_semantics(candidate))
                    == candidate_is_durable
            });
            let in_steer_lane = steer_queue.iter().any(|candidate| candidate == input_id);
            if in_steer_lane && candidate_is_durable {
                let work = durable_work
                    .get_or_insert_with(|| ingress.durable_steer_order().begin(input_id));
                let mut settled = std::pin::pin!(work.settled().notified());
                settled.as_mut().enable();
                match work.turn(class_head) {
                    crate::driver::ephemeral::DurableSteerTurn::Prepare => {}
                    crate::driver::ephemeral::DurableSteerTurn::Wait => {
                        drop(driver);
                        drop(held_mutation_gate);
                        settled.await;
                        #[cfg(test)]
                        {
                            let test_gate = self
                                .test_durable_steer_relock_hold
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .take();
                            if let Some((reached, release)) = test_gate {
                                let _ = reached.send(());
                                let _ = release.await;
                            }
                        }
                        held_mutation_gate = self
                            .lock_live_session_mutation_gate(session_id, &witness.mutation_gate)
                            .await
                            .map_err(degraded_gate_wait_refusal)?;
                        continue;
                    }
                    crate::driver::ephemeral::DurableSteerTurn::FollowUp => {
                        // It keeps its steer-lane state behind the earlier
                        // one, so the follow-up turn delivers both in order.
                        drop(driver);
                        return Ok(Self::durable_live_boundary_fallback(
                            session_id,
                            input_id,
                            held_mutation_gate,
                            &"an earlier durable steer in the lane takes its follow-up turn",
                        ));
                    }
                }
            } else if in_steer_lane && class_head != Some(input_id) {
                drop(driver);
                held_mutation_gate = self
                    .normalize_live_boundary_queued_fallback(
                        session_id,
                        witness,
                        completions,
                        publication_handle.clone(),
                        held_mutation_gate,
                        input_id,
                        fallback_wake,
                    )
                    .await?;
                tracing::debug!(
                    session_id = %session_id,
                    input_id = %input_id,
                    "later request-only live-boundary candidate retained FIFO behind earlier active-run admission"
                );
                return Ok((
                    held_mutation_gate,
                    LiveBoundaryInputDisposition::QueuedFallback,
                ));
            }
            let Some(projection) = driver.driver_ingress().primitive_projection(input_id) else {
                let error = RuntimeDriverError::Internal(format!(
                    "accepted live-boundary input {input_id} has no primitive projection"
                ));
                drop(driver);
                let error = self
                    .finish_live_boundary_failure(
                        session_id,
                        witness,
                        completions,
                        publication_handle,
                        held_mutation_gate,
                        input_id,
                        error,
                        fallback_wake,
                    )
                    .await;
                return Err(error);
            };
            let Some(semantics) = driver.driver_ingress().runtime_semantics(input_id) else {
                let error = RuntimeDriverError::Internal(format!(
                    "accepted live-boundary input {input_id} has no runtime semantics"
                ));
                drop(driver);
                let error = self
                    .finish_live_boundary_failure(
                        session_id,
                        witness,
                        completions,
                        publication_handle,
                        held_mutation_gate,
                        input_id,
                        error,
                        fallback_wake,
                    )
                    .await;
                return Err(error);
            };
            break if semantics.live_boundary_delivery()
                == Some(crate::ingress_types::LiveBoundaryDeliveryClass::DurableAppend)
            {
                match durable_live_boundary_appends(&driver, input_id, &projection, semantics) {
                    Ok(appends) => (run_id, LiveBoundaryDeliveryPlan::Durable(appends)),
                    Err(error) => {
                        // A payload the runner could not write never joins
                        // the run and is never abandoned: it takes the
                        // unchanged queued fallback.
                        drop(driver);
                        tracing::warn!(
                            session_id = %session_id,
                            input_id = %input_id,
                            %error,
                            "durable live-boundary payload is not deliverable in-turn; taking the queued follow-up"
                        );
                        return Ok(Self::durable_live_boundary_fallback(
                            session_id,
                            input_id,
                            held_mutation_gate,
                            &error,
                        ));
                    }
                }
            } else {
                let contexts =
                    crate::input::projection_to_transient_turn_context(&projection, semantics)
                        .into_iter()
                        .collect::<Vec<_>>();
                if contexts.is_empty() {
                    // Idle-normalized steers, peer-terminal facts and
                    // follow-up-only typed prompts are ordinary queued
                    // transcript work. Leave the fallback armed so the runtime
                    // loop realizes that durable path.
                    return Ok((
                        held_mutation_gate,
                        LiveBoundaryInputDisposition::QueuedFallback,
                    ));
                }
                (run_id, LiveBoundaryDeliveryPlan::RequestOnly(contexts))
            };
        };
        let (run_id, contexts) = match live_boundary_plan {
            (run_id, LiveBoundaryDeliveryPlan::RequestOnly(contexts)) => (run_id, contexts),
            (run_id, LiveBoundaryDeliveryPlan::Durable(appends)) => {
                return self
                    .commit_durable_live_boundary_input(
                        session_id,
                        witness,
                        held_mutation_gate,
                        input_id,
                        run_id,
                        appends,
                        fallback_wake,
                    )
                    .await;
            }
        };

        tracing::debug!(
            session_id = %session_id,
            run_id = %run_id,
            input_id = %input_id,
            context_count = contexts.len(),
            "preparing exact parked live-boundary request context"
        );

        // The boundary callback may re-enter MeerkatMachine. Drop M before its
        // first poll; the process-owned outer ingress task retains all witnesses.
        drop(held_mutation_gate);
        let prepared = witness
            .boundary_handle
            .prepare_turn_boundary_delivery(
                &run_id,
                meerkat_core::TurnBoundaryDelivery::RequestOnly(contexts),
            )
            .await;
        let mut held_mutation_gate = self
            .lock_live_session_mutation_gate(session_id, &witness.mutation_gate)
            .await
            .map_err(degraded_gate_wait_refusal)?;

        let revalidation = match self
            .revalidate_live_boundary_attachment(session_id, witness, &run_id, input_id)
            .await
        {
            Ok(revalidation) => revalidation,
            Err(error) => {
                drop(prepared);
                let error = self
                    .finish_live_boundary_failure(
                        session_id,
                        witness,
                        completions,
                        publication_handle,
                        held_mutation_gate,
                        input_id,
                        error,
                        fallback_wake,
                    )
                    .await;
                return Err(error);
            }
        };

        match revalidation {
            LiveBoundaryAttachmentRevalidation::RunAdvancedQueued => {
                drop(prepared);
                held_mutation_gate = self
                    .normalize_live_boundary_queued_fallback(
                        session_id,
                        witness,
                        completions,
                        publication_handle.clone(),
                        held_mutation_gate,
                        input_id,
                        fallback_wake,
                    )
                    .await?;
                tracing::debug!(
                    session_id = %session_id,
                    run_id = %run_id,
                    input_id = %input_id,
                    "live-boundary run advanced during preparation; normalized durable queued fallback"
                );
                return Ok((
                    held_mutation_gate,
                    LiveBoundaryInputDisposition::QueuedFallback,
                ));
            }
            LiveBoundaryAttachmentRevalidation::RunAdvancedClaimed { wake_needed } => {
                if let Ok(prepared) = prepared
                    && let Err(error) = prepared.abort()
                {
                    tracing::warn!(
                        session_id = %session_id,
                        run_id = %run_id,
                        input_id = %input_id,
                        error = %error,
                        "failed to abort stale parked boundary after successor claim"
                    );
                }
                tracing::debug!(
                    session_id = %session_id,
                    run_id = %run_id,
                    input_id = %input_id,
                    wake_needed,
                    "live-boundary run advanced during preparation; successor run already owns accepted input"
                );
                // The successor owns the input, so the old-run cancel must not
                // race it. A currently active successor already owns its
                // executor wake. Once the successor has retired, retain the
                // outer wake only when other queued work still needs it.
                return Ok((
                    held_mutation_gate,
                    LiveBoundaryInputDisposition::SuccessorClaimed { wake_needed },
                ));
            }
            LiveBoundaryAttachmentRevalidation::CurrentRun => {}
        }

        let prepared = match prepared {
            Ok(prepared) => RetryableLiveBoundaryPreparation::Prepared(prepared),
            Err(meerkat_core::lifecycle::CoreBoundaryStageError::Unavailable { reason }) => {
                RetryableLiveBoundaryPreparation::Unavailable { reason }
            }
            Err(meerkat_core::lifecycle::CoreBoundaryStageError::Stale { reason }) => {
                RetryableLiveBoundaryPreparation::Stale { reason }
            }
            Err(meerkat_core::lifecycle::CoreBoundaryStageError::Fault { reason }) => {
                let error = RuntimeDriverError::Internal(format!(
                    "live-boundary preparation failed for input {input_id}: {reason}"
                ));
                let error = self
                    .finish_live_boundary_failure(
                        session_id,
                        witness,
                        completions,
                        publication_handle,
                        held_mutation_gate,
                        input_id,
                        error,
                        fallback_wake,
                    )
                    .await;
                return Err(error);
            }
        };

        let prepared = match prepared {
            RetryableLiveBoundaryPreparation::Prepared(prepared) => prepared,
            RetryableLiveBoundaryPreparation::Unavailable { reason } => {
                held_mutation_gate = self
                    .normalize_live_boundary_queued_fallback(
                        session_id,
                        witness,
                        completions,
                        publication_handle.clone(),
                        held_mutation_gate,
                        input_id,
                        fallback_wake,
                    )
                    .await?;
                tracing::debug!(
                    session_id = %session_id,
                    run_id = %run_id,
                    input_id = %input_id,
                    reason = %reason,
                    "exact live boundary unavailable; normalized durable queued fallback"
                );
                return Ok((
                    held_mutation_gate,
                    LiveBoundaryInputDisposition::QueuedFallback,
                ));
            }
            RetryableLiveBoundaryPreparation::Stale { reason } => {
                held_mutation_gate = self
                    .normalize_live_boundary_queued_fallback(
                        session_id,
                        witness,
                        completions,
                        publication_handle.clone(),
                        held_mutation_gate,
                        input_id,
                        fallback_wake,
                    )
                    .await?;
                tracing::debug!(
                    session_id = %session_id,
                    run_id = %run_id,
                    input_id = %input_id,
                    reason = %reason,
                    "exact live boundary became stale; normalized durable queued fallback"
                );
                return Ok((
                    held_mutation_gate,
                    LiveBoundaryInputDisposition::QueuedFallback,
                ));
            }
        };

        let session_snapshot = prepared.session_snapshot().map(|snapshot| {
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::untyped(snapshot.to_vec())
        });
        let realization = {
            let mut driver = witness.driver.lock().await;
            // The machine decides again, under M, whether the input may join:
            // an input admitted ahead of it with another key while its
            // context was prepared (a prioritized one, or one a run returned
            // to the Steer lane) keeps it behind, in the Steer lane.
            if driver
                .driver_ingress()
                .live_boundary_joins_run_batch(input_id, &run_id)
            {
                Some(
                    driver
                        .machine_realize_live_boundary_context_injected(
                            &run_id,
                            std::slice::from_ref(input_id),
                            session_snapshot,
                            session_id,
                        )
                        .await,
                )
            } else {
                None
            }
        };
        let Some(realization) = realization else {
            drop(prepared);
            tracing::debug!(
                session_id = %session_id,
                run_id = %run_id,
                input_id = %input_id,
                "live-boundary context keeps its Steer-lane place behind an earlier steer of another requester"
            );
            return Ok((
                held_mutation_gate,
                LiveBoundaryInputDisposition::QueuedFallback,
            ));
        };
        if let Err(error) = realization {
            // Driver implementations roll this atomic realization back to the
            // queued checkpoint on failure. Abort the parked session candidate
            // before terminalizing the exact accepted input; a store/driver
            // fault must never be laundered into the wake-and-replay path.
            drop(prepared);
            let error = self
                .finish_live_boundary_failure(
                    session_id,
                    witness,
                    completions,
                    publication_handle,
                    held_mutation_gate,
                    input_id,
                    error,
                    fallback_wake,
                )
                .await;
            return Err(error);
        }

        // This synchronous call is the session-side publication linearization
        // point. Nothing fallible may intervene after the durable machine/store
        // commit above. Under the exact parked witness it is invariant-infallible.
        if let Err(error) = prepared.commit() {
            // The durable realization already consumed the input. A wake can
            // no longer recover it and must not be mistaken for queued
            // fallback. Persist the exact finalization-failure result before
            // returning the violated-witness error.
            fallback_wake.disarm();
            let detail = format!(
                "durable live-boundary commit for input {input_id} lost its exact session publication authority: {error}"
            );
            let finalization_error =
                meerkat_core::TurnErrorMetadata::runtime_apply_failure(detail.clone());
            return match Self::finalize_live_boundary_completion_owned(
                &witness.driver,
                Some(completions),
                input_id.clone(),
                run_id,
                crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Failed,
                Some(finalization_error),
            )
            .await
            {
                Ok(()) => Err(RuntimeDriverError::Internal(detail)),
                Err(receipt_error) => Err(RuntimeDriverError::Internal(format!(
                    "{detail}; exact completion receipt finalization also failed: {receipt_error}"
                ))),
            };
        }
        fallback_wake.disarm();

        Self::finalize_live_boundary_completion_owned(
            &witness.driver,
            Some(completions),
            input_id.clone(),
            run_id,
            crate::meerkat_machine::dsl::RuntimeCompletionFinalizationObservation::Succeeded,
            None,
        )
        .await?;
        Ok((
            held_mutation_gate,
            LiveBoundaryInputDisposition::ExactInjected,
        ))
    }

    /// A durable-class input that did not join the running turn takes its
    /// follow-up exactly as it did before durable in-turn delivery existed: its
    /// admitted state is left untouched (Queued in the Steer lane, recovery
    /// lane Steer, delivery class kept), so the runtime loop serves it steer
    /// lane first as one follow-up turn after the current run, ahead of later
    /// queue-lane work and of later durable steers of the same run.
    ///
    /// No generated transition runs here. In particular the
    /// `LiveBoundaryUnavailable` normalization (which exists only in the
    /// Attached and Running phases, and moves the input to the Queue lane) is
    /// never applied: a durable delivery may wait across a closed window until
    /// the run ends, and the run may have moved the lifecycle to Idle,
    /// Retired or Stopped by the time this fallback runs. The armed fallback
    /// wake stays armed for the caller.
    fn durable_live_boundary_fallback(
        session_id: &SessionId,
        input_id: &InputId,
        held_mutation_gate: crate::tokio::sync::OwnedMutexGuard<()>,
        reason: &dyn std::fmt::Display,
    ) -> (
        crate::tokio::sync::OwnedMutexGuard<()>,
        LiveBoundaryInputDisposition,
    ) {
        tracing::debug!(
            session_id = %session_id,
            input_id = %input_id,
            %reason,
            "durable live-boundary delivery did not join the running turn; the input keeps its steer-lane follow-up"
        );
        (
            held_mutation_gate,
            LiveBoundaryInputDisposition::QueuedFallback,
        )
    }

    /// Deliver the durable-class Steer inputs that wait in the steer lane into
    /// the running turn at one model boundary.
    ///
    /// `input_id` is the oldest durable steer in the lane: its work holds the
    /// boundary's one durable claim (`appends` is its own delivery) and is
    /// the boundary's one publication authority.
    ///
    /// Linearization, in order:
    /// 1. prepare parks the exact runner at its next `CallingLlm` boundary
    ///    (waiting across a closed window for the next boundary of the run);
    /// 2. the attachment, run, and queued input are revalidated under M;
    /// 3. `JoinLiveBoundaryDurableAppend` binds the input to the run as a late
    ///    contributor and the persistent driver makes that binding durable;
    /// 4. still under M, every durable steer queued behind it in the steer
    ///    lane is joined the same way, in lane order, each with its own
    ///    delivery and witness attached to the parked claim
    ///    ([`Self::join_durable_steers_waiting_behind_the_claim`]);
    /// 5. only then is the payload published to the runner (one `commit`),
    ///    which applies the deliveries in that order before it builds the
    ///    next model request.
    ///
    /// Step 5 is the cutoff of that request. Admission and recall both hold
    /// M, so each is ordered before or after it: a steer admitted before it
    /// (even after the runner parked) is in the lane at step 4 and joins this
    /// request; one admitted after it finds the boundary claimed, registers
    /// for the next boundary of the run, and joins the request after this
    /// one. A steer recalled before step 4 is no longer in the lane and
    /// reaches no request.
    ///
    /// No input is consumed here and no completion is resolved: the run
    /// terminal resolves each join from its core delivery witness. Every
    /// refusal of the claim holder before step 5 takes the unchanged queued
    /// fallback and never abandons the input.
    ///
    /// A holder whose own input left `Queued` while it waited (a recall
    /// abandoned it, or a later admission superseded or coalesced it) keeps
    /// the claim for the lane: its own delivery is withdrawn and steps 4 and
    /// 5 still run, so the steers behind it join this boundary. Dropping the
    /// preparation instead would abort a boundary the runner has already
    /// parked at, and that request would carry nothing.
    #[allow(clippy::too_many_arguments)]
    async fn commit_durable_live_boundary_input(
        &self,
        session_id: &SessionId,
        witness: &RuntimeLiveBoundaryAttachmentWitness,
        held_mutation_gate: crate::tokio::sync::OwnedMutexGuard<()>,
        input_id: &InputId,
        run_id: RunId,
        appends: meerkat_core::DurableTurnBoundaryAppends,
        fallback_wake: &mut AcceptedIngressFallbackWakeGuard,
    ) -> Result<
        (
            crate::tokio::sync::OwnedMutexGuard<()>,
            LiveBoundaryInputDisposition,
        ),
        RuntimeDriverError,
    > {
        tracing::debug!(
            session_id = %session_id,
            run_id = %run_id,
            input_id = %input_id,
            append_count = appends.messages().len(),
            "preparing durable in-turn live-boundary delivery"
        );
        // The boundary callback may re-enter MeerkatMachine. Drop M before its
        // first poll; the process-owned outer ingress task retains all witnesses.
        drop(held_mutation_gate);
        let prepared = witness
            .boundary_handle
            .prepare_turn_boundary_delivery(
                &run_id,
                meerkat_core::TurnBoundaryDelivery::DurableAppends(appends),
            )
            .await;
        let held_mutation_gate = self
            .lock_live_session_mutation_gate(session_id, &witness.mutation_gate)
            .await
            .map_err(degraded_gate_wait_refusal)?;

        // Whether the claim holder's own input still joins. When it left
        // `Queued` for a terminal phase while it waited, the claim stays
        // exact for the steers behind it.
        let holder_joins = match self
            .revalidate_live_boundary_attachment(session_id, witness, &run_id, input_id)
            .await
        {
            Ok(LiveBoundaryAttachmentRevalidation::CurrentRun) => true,
            Ok(LiveBoundaryAttachmentRevalidation::RunAdvancedQueued) => {
                drop(prepared);
                return Ok(Self::durable_live_boundary_fallback(
                    session_id,
                    input_id,
                    held_mutation_gate,
                    &format_args!("run {run_id} ended before a boundary accepted the delivery"),
                ));
            }
            Ok(LiveBoundaryAttachmentRevalidation::RunAdvancedClaimed { wake_needed }) => {
                if let Ok(prepared) = prepared
                    && let Err(error) = prepared.abort()
                {
                    tracing::warn!(
                        session_id = %session_id,
                        run_id = %run_id,
                        input_id = %input_id,
                        error = %error,
                        "failed to abort stale parked durable boundary after successor claim"
                    );
                }
                return Ok((
                    held_mutation_gate,
                    LiveBoundaryInputDisposition::SuccessorClaimed { wake_needed },
                ));
            }
            Err(error) => {
                if !self
                    .durable_claim_outlived_its_input(session_id, witness, &run_id, input_id)
                    .await
                {
                    drop(prepared);
                    tracing::warn!(
                        session_id = %session_id,
                        run_id = %run_id,
                        input_id = %input_id,
                        %error,
                        "durable live-boundary attachment could not be revalidated; the input stays queued"
                    );
                    return Err(error);
                }
                false
            }
        };

        let mut prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) if holder_joins => {
                // Unavailable (no boundary opened before the run ended, or an
                // extraction/noncommitting boundary refused it), Stale, or a
                // Fault: the durable input never joined the run, so it takes
                // its queued follow-up turn unchanged.
                return Ok(Self::durable_live_boundary_fallback(
                    session_id,
                    input_id,
                    held_mutation_gate,
                    &error,
                ));
            }
            Err(error) => {
                // The holder's input is gone and no boundary took its claim.
                let disposition =
                    waited_durable_steer_disposition(&*witness.driver.lock().await, input_id)?;
                tracing::debug!(
                    session_id = %session_id,
                    run_id = %run_id,
                    input_id = %input_id,
                    %error,
                    ?disposition,
                    "durable steer left the lane before a boundary took its claim"
                );
                return Ok((held_mutation_gate, disposition));
            }
        };
        let Some(delivery_witness) = prepared.delivery_witness().cloned() else {
            drop(prepared);
            tracing::error!(
                session_id = %session_id,
                run_id = %run_id,
                input_id = %input_id,
                "durable live-boundary preparation carried no delivery witness; taking the queued follow-up"
            );
            return Ok(Self::durable_live_boundary_fallback(
                session_id,
                input_id,
                held_mutation_gate,
                &"the preparation carried no delivery witness",
            ));
        };

        if holder_joins {
            let join = witness
                .driver
                .lock()
                .await
                .machine_realize_live_boundary_durable_append_joined(
                    &run_id,
                    input_id,
                    delivery_witness,
                )
                .await;
            match join {
                Ok(crate::meerkat_machine::driver::LiveBoundaryJoinOutcome::Joined) => {}
                Ok(crate::meerkat_machine::driver::LiveBoundaryJoinOutcome::Refused { reason }) => {
                    // The oldest steer keeps its steer-lane place, so nothing
                    // behind it joins this boundary either.
                    drop(prepared);
                    return Ok(Self::durable_live_boundary_fallback(
                        session_id,
                        input_id,
                        held_mutation_gate,
                        &format_args!("generated authority refused the join: {reason}"),
                    ));
                }
                Err(error) => {
                    // The driver restored the Queued checkpoint (compatibility
                    // profile) or requires a reload from the store, where the row
                    // is still Queued. Never abandon the durable input.
                    drop(prepared);
                    tracing::warn!(
                        session_id = %session_id,
                        run_id = %run_id,
                        input_id = %input_id,
                        %error,
                        "durable live-boundary join could not be persisted; the input stays queued"
                    );
                    return Err(error);
                }
            }
        } else if let Err(error) = prepared.withdraw_durable_delivery(&delivery_witness) {
            // The claim is no longer this work's: nothing can be published.
            drop(prepared);
            let disposition =
                waited_durable_steer_disposition(&*witness.driver.lock().await, input_id)?;
            tracing::debug!(
                session_id = %session_id,
                run_id = %run_id,
                input_id = %input_id,
                %error,
                ?disposition,
                "durable steer left the lane and its parked claim is gone"
            );
            return Ok((held_mutation_gate, disposition));
        }

        let joined_behind = self
            .join_durable_steers_waiting_behind_the_claim(
                session_id,
                witness,
                &run_id,
                input_id,
                &mut prepared,
            )
            .await;

        if !holder_joins {
            // Recalled (or superseded) while it waited: the abandon is
            // committed, so no boundary can join this input. Its claim served
            // the steers behind it.
            if joined_behind == 0 {
                drop(prepared);
            } else if let Err(error) = prepared.commit() {
                tracing::warn!(
                    session_id = %session_id,
                    run_id = %run_id,
                    input_id = %input_id,
                    %error,
                    "durable live-boundary publication lost its parked runner; the run terminal requeues the joined inputs"
                );
            }
            let disposition =
                waited_durable_steer_disposition(&*witness.driver.lock().await, input_id)?;
            tracing::debug!(
                session_id = %session_id,
                run_id = %run_id,
                input_id = %input_id,
                joined_behind,
                ?disposition,
                "durable steer left the lane before its boundary; its claim served the steers behind it"
            );
            return Ok((held_mutation_gate, disposition));
        }

        // Publication linearization point: the cutoff of the next model
        // request. Every join is already durable, so a failure here (the
        // runner left, or the actor was revoked) leaves the witnesses
        // Withdrawn and the run terminal returns the inputs to their lane.
        if let Err(error) = prepared.commit() {
            tracing::warn!(
                session_id = %session_id,
                run_id = %run_id,
                input_id = %input_id,
                joined_behind,
                %error,
                "durable live-boundary publication lost its parked runner; the run terminal requeues the joined inputs"
            );
        }
        fallback_wake.disarm();
        Ok((
            held_mutation_gate,
            LiveBoundaryInputDisposition::DurableJoined,
        ))
    }

    /// Join every durable-class Steer input that waits in the steer lane
    /// behind the claim holder to `run_id` at the boundary `prepared` parked,
    /// in lane order, and attach each one's delivery to that claim. Returns
    /// how many joined. The caller holds M and publishes the claim after.
    ///
    /// The lane is the machine's and is read once, under M and the driver
    /// lock: it holds every durable steer admitted so far that no run has
    /// taken and no recall has abandoned. Per input, in order: the machine
    /// decides whether it may join this run's batch; its delivery is built
    /// exactly as its own work would build it and attached to the parked
    /// claim, which yields its witness; `JoinLiveBoundaryDurableAppend` binds
    /// it to the run with that witness (durable on a persistent driver)
    /// before anything is published.
    ///
    /// The walk stops at the first durable steer that does not join (another
    /// requester's, one the run's contributor bound refuses, a payload that
    /// cannot be written in-turn, a join that could not be persisted): it
    /// keeps its steer-lane place, and no steer behind it overtakes it. A
    /// delivery attached for a join that then did not happen is withdrawn
    /// from the claim. Request-only steers in the lane are passed over: that
    /// class has its own first-in, first-out order and its own boundary slot.
    ///
    /// The joined inputs' own live-boundary work, which waits for the
    /// holder's work to settle, then finds them out of the steer lane and
    /// staged into the current run, and prepares nothing.
    async fn join_durable_steers_waiting_behind_the_claim(
        &self,
        session_id: &SessionId,
        witness: &RuntimeLiveBoundaryAttachmentWitness,
        run_id: &RunId,
        holder: &InputId,
        prepared: &mut meerkat_core::lifecycle::CoreBoundaryStageOutput,
    ) -> usize {
        let mut joined = 0;
        let mut driver = witness.driver.lock().await;
        for candidate in driver.driver_ingress().steer_queue() {
            if &candidate == holder {
                continue;
            }
            let ingress = driver.driver_ingress();
            let Some(semantics) = ingress.runtime_semantics(&candidate) else {
                break;
            };
            if semantics.live_boundary_delivery()
                != Some(crate::ingress_types::LiveBoundaryDeliveryClass::DurableAppend)
            {
                continue;
            }
            if !ingress.live_boundary_joins_run_batch(&candidate, run_id) {
                break;
            }
            let Some(projection) = ingress.primitive_projection(&candidate) else {
                break;
            };
            let appends = match durable_live_boundary_appends(
                &driver,
                &candidate,
                &projection,
                semantics,
            ) {
                Ok(appends) => appends,
                Err(error) => {
                    tracing::debug!(
                        session_id = %session_id,
                        run_id = %run_id,
                        input_id = %candidate,
                        %error,
                        "durable steer behind the claim is not deliverable in-turn; it and the steers behind it keep the follow-up"
                    );
                    break;
                }
            };
            let delivery_witness = match prepared.attach_durable_delivery(appends) {
                Ok(delivery_witness) => delivery_witness,
                Err(error) => {
                    tracing::warn!(
                        session_id = %session_id,
                        run_id = %run_id,
                        input_id = %candidate,
                        %error,
                        "the parked durable claim took no further delivery"
                    );
                    break;
                }
            };
            let refusal = match driver
                .machine_realize_live_boundary_durable_append_joined(
                    run_id,
                    &candidate,
                    delivery_witness.clone(),
                )
                .await
            {
                Ok(crate::meerkat_machine::driver::LiveBoundaryJoinOutcome::Joined) => {
                    joined += 1;
                    continue;
                }
                Ok(crate::meerkat_machine::driver::LiveBoundaryJoinOutcome::Refused { reason }) => {
                    reason
                }
                // The driver restored the Queued checkpoint or requires a
                // reload from the store, where the row is still Queued. A
                // store failure is not a guard refusal: it is reported.
                Err(error) => {
                    tracing::warn!(
                        session_id = %session_id,
                        run_id = %run_id,
                        input_id = %candidate,
                        %error,
                        "durable live-boundary join behind the claim could not be persisted; the input stays queued"
                    );
                    error.to_string()
                }
            };
            if let Err(error) = prepared.withdraw_durable_delivery(&delivery_witness) {
                tracing::warn!(
                    session_id = %session_id,
                    run_id = %run_id,
                    input_id = %candidate,
                    %error,
                    "an unjoined delivery could not be taken back from the parked durable claim"
                );
            }
            tracing::debug!(
                session_id = %session_id,
                run_id = %run_id,
                input_id = %candidate,
                %refusal,
                "durable steer behind the claim did not join; it and the steers behind it keep their steer-lane place"
            );
            break;
        }
        joined
    }

    async fn require_directed_terminal_publication_capability(
        &self,
        session_id: &SessionId,
        input: &Input,
    ) -> Result<(), RuntimeDriverError> {
        let directed = crate::input::validated_directed_interaction_id(input)
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?
            .is_some();
        if !directed {
            return Ok(());
        }
        let (publication_available, placement_bound) = {
            let sessions = self.sessions.read().await;
            match sessions.get(session_id) {
                Some(entry) => {
                    // A directed terminal's outbox names the runtime placement
                    // that owns it; its runless termination cannot stage one
                    // without it, and that failure lands after the
                    // termination's checkpoint.
                    let placement_bound = {
                        let authority = entry
                            .dsl_authority
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let state = authority.state();
                        state.active_runtime_id.is_some()
                            && state.active_fence_token.is_some()
                            && state.active_runtime_generation.is_some()
                    };
                    (entry.publication_handle().is_some(), placement_bound)
                }
                None => (false, false),
            }
        };
        if !publication_available {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "session {session_id} cannot accept directed input without a terminal publication capability"
                ),
            });
        }
        if !placement_bound {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "session {session_id} cannot accept directed input without a runtime placement binding; prepare its bindings first"
                ),
            });
        }
        Ok(())
    }

    /// Wake terminal-receipt waiters parked on the queued input this committed
    /// admission's generated plan coalesced or superseded, answer a
    /// superseded input's completion waiters, and owe `runless_terminal` its
    /// terminal.
    ///
    /// Neither transition stages a terminal-completion receipt, so this
    /// commit is the only boundary that can reach those waiters. A superseded
    /// input's completion waiters are answered here with the typed
    /// supersession, which names the admitted input; a coalesced input's
    /// completion waiters are not resolved. The wake carries no fact and
    /// decides nothing: a woken wait re-reads the machine-owned lifecycle.
    /// Callers hold (or have released) the driver lock the commit took,
    /// keeping the driver-then-registry order, and took `runless_terminal`
    /// before their native locks, so that it tells the host only after them.
    pub(super) async fn wake_displaced_input_observers(
        completions: &SharedCompletionRegistry,
        displaced: Option<crate::accept::DisplacedQueuedInput>,
        outcome: &AcceptOutcome,
        runless_terminal: &mut super::RunlessTerminalAnnouncement,
    ) {
        if let (
            Some(displaced),
            AcceptOutcome::Accepted {
                input_id: admitted_input_id,
                ..
            },
        ) = (displaced, outcome)
        {
            {
                let mut registry = completions.lock().await;
                if let crate::accept::DisplacedQueuedInput::Superseded(superseded_input_id) =
                    &displaced
                {
                    registry.fail_inputs(
                        [superseded_input_id.clone()],
                        crate::completion::CompletionWaitError::Superseded {
                            superseded_by: admitted_input_id.clone(),
                        },
                    );
                }
                registry.wake_receipt_less_terminal_observers([displaced.input_id().clone()]);
            }
            // The admission that superseded or coalesced it is committed, so
            // the displaced input's terminal is readable.
            runless_terminal.owe();
        }
    }

    fn classify_ingress_dsl_rejection(state: RuntimeState, reason: String) -> RuntimeDriverError {
        match crate::meerkat_machine::classify_runtime_lifecycle_state(state) {
            Ok(facts) => match facts.ingress_admission {
                crate::meerkat_machine::dsl::RuntimeIngressAdmission::Destroyed => {
                    RuntimeDriverError::Destroyed
                }
                crate::meerkat_machine::dsl::RuntimeIngressAdmission::NotReady => {
                    RuntimeDriverError::NotReady { state }
                }
                crate::meerkat_machine::dsl::RuntimeIngressAdmission::Open => {
                    RuntimeDriverError::ValidationFailed { reason }
                }
            },
            Err(error) => RuntimeDriverError::Internal(error),
        }
    }

    fn reject_visible_terminal_ingress(state: RuntimeState) -> Result<(), RuntimeDriverError> {
        let facts =
            crate::meerkat_machine::classify_runtime_lifecycle_state(state).map_err(|reason| {
                RuntimeDriverError::Internal(format!(
                    "generated runtime ingress admission classification failed for {state}: {reason}"
                ))
            })?;
        match facts.ingress_admission {
            crate::meerkat_machine::dsl::RuntimeIngressAdmission::Destroyed => {
                Err(RuntimeDriverError::Destroyed)
            }
            crate::meerkat_machine::dsl::RuntimeIngressAdmission::NotReady => {
                Err(RuntimeDriverError::NotReady { state })
            }
            crate::meerkat_machine::dsl::RuntimeIngressAdmission::Open => Ok(()),
        }
    }

    pub(super) async fn reject_unregistration_drain_ingress(
        &self,
        session_id: &SessionId,
        state: RuntimeState,
    ) -> Result<(), RuntimeDriverError> {
        let dsl_state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::Internal(format!(
                "failed to read generated registration phase for ingress admission: {reason}"
            ))
        })?;
        if dsl_state.registration_phase == crate::meerkat_machine::dsl::RegistrationPhase::Draining
        {
            return Err(RuntimeDriverError::NotReady { state });
        }
        Ok(())
    }

    /// Preview generated admission feedback for shell capacity mechanics.
    ///
    /// The caller does not classify policy/defaults itself; it only observes
    /// whether generated `ResolveAdmissionPlan` would ask the runtime to wake,
    /// interrupt, or process immediately.
    pub async fn input_requires_active_pre_admission(
        &self,
        session_id: &SessionId,
        input: &Input,
    ) -> Result<bool, RuntimeDriverError> {
        self.input_requires_active_pre_admission_with_wake_policy(session_id, input, false)
            .await
    }

    /// Preview generated admission feedback for no-wake shell capacity mechanics.
    ///
    /// This mirrors `accept_input_without_wake`: the shell supplies only the
    /// command mode, while generated `ResolveAdmissionPlan` owns the semantic
    /// pre-admission answer.
    pub async fn input_requires_active_pre_admission_without_wake(
        &self,
        session_id: &SessionId,
        input: &Input,
    ) -> Result<bool, RuntimeDriverError> {
        self.input_requires_active_pre_admission_with_wake_policy(session_id, input, true)
            .await
    }

    async fn input_requires_active_pre_admission_with_wake_policy(
        &self,
        session_id: &SessionId,
        input: &Input,
        without_wake: bool,
    ) -> Result<bool, RuntimeDriverError> {
        let driver = {
            let sessions = self.sessions.read().await;
            let entry = sessions
                .get(session_id)
                .ok_or(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                })?;
            entry.driver.clone()
        };
        let gate_guard = self
            .lock_current_session_driver_gate(session_id, &driver)
            .await?;

        let visible_state = self
            .existing_session_visible_runtime_state(session_id)
            .await
            .unwrap_or(RuntimeState::Destroyed);
        Self::reject_visible_terminal_ingress(visible_state)?;
        let _gate_guard = gate_guard;

        let driver = driver.lock().await;
        let resolved = if without_wake {
            driver.resolve_admission_without_wake_with_active_turn_boundary(input, false)?
        } else {
            driver.resolve_admission_with_active_turn_boundary(input, false)?
        };
        Ok(resolved.requires_active_runtime_pre_admission())
    }

    /// Prepare existing credentials and obtain final custody in the caller.
    /// Dropping this wait creates no accepted work. Once final custody is acquired,
    /// driver admission, completion registration, generated DSL publication,
    /// effect convergence, and wake finish as one process-owned transaction;
    /// dropping the caller then discards only its acknowledgement.
    pub(super) async fn execute_meerkat_machine_ingress_command(
        &self,
        command: MeerkatMachineCommand,
    ) -> Result<MeerkatMachineCommandResult, RuntimeDriverError> {
        self.execute_meerkat_machine_ingress_command_with_custody(command, None)
            .await
    }

    /// The ingress command door of every caller that reads a result or an
    /// error and nothing beside it. An accept whose input was admitted
    /// before a later step failed answers the error here, as it always
    /// has; the completion registered for the input goes with it. A caller
    /// inside this crate that can use that completion asks for the
    /// command's end instead ([`Self::accept_command_end`]).
    pub(super) async fn execute_meerkat_machine_ingress_command_with_custody(
        &self,
        command: MeerkatMachineCommand,
        admission_custody: Option<crate::input_admission_custody::NativeInputAdmissionGuard>,
    ) -> Result<MeerkatMachineCommandResult, RuntimeDriverError> {
        match self
            .execute_meerkat_machine_ingress_command_unflattened(command, admission_custody, None)
            .await
        {
            Ok(MeerkatMachineCommandResult::AcceptAdmittedThenFailed(failed)) => Err(failed.error),
            other => other,
        }
    }

    /// The ingress command for an input admitted beside request-only turn
    /// context: the context rides the admission to the row it writes and is
    /// no part of the command or of the input. Its caller reads a result or
    /// an error and nothing beside it, as the callers of
    /// [`Self::execute_meerkat_machine_ingress_command_with_custody`] do.
    pub(super) async fn execute_meerkat_machine_ingress_command_with_turn_context(
        &self,
        command: MeerkatMachineCommand,
        admitted_turn_context: meerkat_core::lifecycle::run_primitive::TurnRequestContext,
    ) -> Result<MeerkatMachineCommandResult, RuntimeDriverError> {
        match self
            .execute_meerkat_machine_ingress_command_unflattened(
                command,
                None,
                Some(admitted_turn_context),
            )
            .await
        {
            Ok(MeerkatMachineCommandResult::AcceptAdmittedThenFailed(failed)) => Err(failed.error),
            other => other,
        }
    }

    /// How an accept command ended, with the admission and the completion
    /// of an input that was admitted before a later step failed
    /// ([`AcceptCommandEnd`]). `caller` names the accept for the internal
    /// error of a result that is no accept's.
    pub(super) async fn accept_command_end(
        &self,
        command: MeerkatMachineCommand,
        admission_custody: Option<crate::input_admission_custody::NativeInputAdmissionGuard>,
        caller: &str,
    ) -> AcceptCommandEnd {
        AcceptCommandEnd::from_command_result(
            self.execute_meerkat_machine_ingress_command_unflattened(
                command,
                admission_custody,
                None,
            )
            .await,
            caller,
        )
    }

    /// The answer of an accept command whose input stands admitted and
    /// whose later step failed with `error`: the admission and the
    /// completion registered for the input (where one was) beside the
    /// error. Every return after the admission write answered `Accepted`
    /// or `Deduplicated` goes through here.
    fn admitted_then_failed(
        outcome: AcceptOutcome,
        completion: Option<crate::completion::CompletionHandle>,
        error: RuntimeDriverError,
    ) -> Result<MeerkatMachineCommandResult, RuntimeDriverError> {
        Ok(MeerkatMachineCommandResult::AcceptAdmittedThenFailed(
            AdmittedThenFailed {
                outcome,
                completion,
                error,
                stored_end: None,
            },
        ))
    }

    /// For an `end` whose delivery is a duplicate, ask the machine what it
    /// holds for the end of the input it duplicates, and record it on the
    /// end ([`AcceptCommandEnd::Answered`]'s `stored_end`).
    ///
    /// Only a delivery that is a duplicate and was answered no completion
    /// is asked for: its input has ended, or, where the accept failed at
    /// the read of the existing seed's terminality, may have. The reader is
    /// [`SessionServiceRuntimeExt::input_terminal_completion`] (the live
    /// row or the store, the batch validated, scoped disclosure applied).
    /// Where it answers no outcome nothing is recorded and nothing is
    /// guessed: an input that ended without a receipt, a terminal whose
    /// receipt is not committed yet, a session whose terminal is not
    /// readable yet, an outcome the reader does not release to this
    /// caller, or a read that failed. A stored `OutcomeUnknown`, and the
    /// termination stored for an input that ended without a run, are
    /// recorded as they are.
    ///
    /// Called after the accept command has returned, so it holds none of
    /// the command's guards.
    pub(crate) async fn read_stored_end_of_duplicate(
        &self,
        session_id: &SessionId,
        mut end: AcceptCommandEnd,
    ) -> AcceptCommandEnd {
        let Some(existing_id) = end.duplicate_without_completion().cloned() else {
            return end;
        };
        match self
            .input_terminal_completion(session_id, &existing_id)
            .await
        {
            Ok(Some(stored)) => end.set_stored_end(stored),
            Ok(None) => {}
            Err(error) => {
                tracing::debug!(
                    %session_id,
                    input_id = %existing_id,
                    %error,
                    "the stored end of a duplicate delivery's input was not read; none is answered"
                );
            }
        }
        end
    }

    /// Arm the one-shot test fault for `step` of the next accept command
    /// that reaches it.
    #[cfg(test)]
    pub(crate) fn arm_test_accept_fault_after_admission(
        &self,
        step: TestAcceptFaultAfterAdmission,
    ) {
        *self
            .test_fail_next_accept_after_admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(step);
    }

    /// The reason of the one-shot test fault armed for `step` of the accept
    /// command, taken when it is the armed one.
    #[cfg(test)]
    fn take_test_accept_fault_after_admission(
        &self,
        step: TestAcceptFaultAfterAdmission,
    ) -> Option<String> {
        let mut armed = self
            .test_fail_next_accept_after_admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *armed == Some(step) {
            *armed = None;
            Some(format!(
                "injected accept failure after admission at {step:?}"
            ))
        } else {
            None
        }
    }

    async fn execute_meerkat_machine_ingress_command_unflattened(
        &self,
        command: MeerkatMachineCommand,
        admission_custody: Option<crate::input_admission_custody::NativeInputAdmissionGuard>,
        admitted_turn_context: Option<meerkat_core::lifecycle::run_primitive::TurnRequestContext>,
    ) -> Result<MeerkatMachineCommandResult, RuntimeDriverError> {
        let spawner = MachineCleanupTaskSpawner::acquire()?;
        let (session_id, input) = match &command {
            MeerkatMachineCommand::AcceptWithCompletion {
                session_id,
                input,
                expected_attachment,
                ..
            } => {
                if let Some(expected_attachment) = expected_attachment.as_ref()
                    && (!expected_attachment.belongs_to(self)
                        || expected_attachment.session_id() != session_id)
                {
                    return Err(RuntimeDriverError::StaleAuthority {
                        reason: format!(
                            "input admission attachment witness does not belong to runtime session '{session_id}'"
                        ),
                    });
                }
                (session_id, input)
            }
            MeerkatMachineCommand::AcceptWithoutWake {
                session_id, input, ..
            } => (session_id, input),
            _ => {
                return Err(RuntimeDriverError::Internal(
                    "non-ingress command reached credential admission".into(),
                ));
            }
        };
        let credential_custody = self
            .acquire_prepared_input_credential(session_id, input, &spawner)
            .await?;
        // There is no suspension between acquiring custody and transferring it
        // into the existing process-owned transaction.
        let machine = self.clone();
        spawner
            .spawn(async move {
                machine
                    .execute_meerkat_machine_ingress_command_owned(
                        command,
                        credential_custody,
                        admission_custody,
                        admitted_turn_context,
                    )
                    .await
            })
            .await
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "process-owned ingress transaction ended without a result: {error}"
                ))
            })?
    }

    async fn execute_meerkat_machine_ingress_command_owned(
        &self,
        command: MeerkatMachineCommand,
        credential_custody: super::credential_custody::NativeCredentialCustody,
        mut admission_custody: Option<crate::input_admission_custody::NativeInputAdmissionGuard>,
        mut admitted_turn_context: Option<
            meerkat_core::lifecycle::run_primitive::TurnRequestContext,
        >,
    ) -> Result<MeerkatMachineCommandResult, RuntimeDriverError> {
        // Shared with the owned admission write, which keeps its copy until
        // the store answers.
        let credential_custody = Arc::new(credential_custody);
        match command {
            MeerkatMachineCommand::AcceptWithCompletion {
                session_id,
                input,
                register_completion,
                replay_policy,
                admission_requirement,
                member_residency,
                expected_attachment,
                peer_message_marks,
                operator_notice,
            } => {
                // Bound before every native guard of this admission so that it
                // drops after them: a queued input this admission coalesces or
                // supersedes is told once they are released, or, when M moves
                // into the accepted boundary work, by that work once it has
                // released M.
                let mut runless_terminal = self.runless_terminal_announcement();
                let _member_residency_lease = match &member_residency {
                    MemberResidencyExpectation::Unfenced => None,
                    MemberResidencyExpectation::PeerOnly => Some(
                        self.acquire_member_effect_authority_lease(&session_id, None)
                            .await?,
                    ),
                    MemberResidencyExpectation::Placed(expected) => Some(
                        self.acquire_member_effect_authority_lease(&session_id, Some(expected))
                            .await?,
                    ),
                };
                tracing::debug!(
                    session_id = %session_id,
                    input_id = %input.id(),
                    register_completion,
                    "MeerkatMachine::AcceptWithCompletion loading session entry"
                );
                let (driver, completions) = {
                    let sessions = self.sessions.read().await;
                    let entry = sessions
                        .get(&session_id)
                        .ok_or(RuntimeDriverError::NotReady {
                            state: RuntimeState::Destroyed,
                        })?;
                    (entry.driver.clone(), entry.completions.clone())
                };
                tracing::debug!(
                    session_id = %session_id,
                    input_id = %input.id(),
                    "MeerkatMachine::AcceptWithCompletion loaded session entry"
                );

                tracing::debug!(
                    session_id = %session_id,
                    input_id = %input.id(),
                    "MeerkatMachine::AcceptWithCompletion resolving mutation gate"
                );
                let (gate, preacquired_gate_guard) = match &_member_residency_lease {
                    Some(lease) => (lease.session_mutation_gate.clone(), None),
                    None => {
                        let guard = self
                            .lock_current_durability_ready_session_mutation_gate(&session_id)
                            .await?;
                        let gate = {
                            let sessions = self.sessions.read().await;
                            let entry =
                                sessions
                                    .get(&session_id)
                                    .ok_or(RuntimeDriverError::NotReady {
                                        state: RuntimeState::Destroyed,
                                    })?;
                            entry.mutation_gate.clone()
                        };
                        (gate, Some(guard))
                    }
                };
                #[cfg(test)]
                if _member_residency_lease.is_some() {
                    let test_gate = self
                        .test_fenced_accept_after_lease
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .take();
                    if let Some((acquired, release)) = test_gate {
                        let _ = acquired.send(());
                        let _ = release.await;
                    }
                }
                tracing::debug!(
                    session_id = %session_id,
                    input_id = %input.id(),
                    has_gate = true,
                    "MeerkatMachine::AcceptWithCompletion resolved mutation gate"
                );
                let mut gate_guard = match preacquired_gate_guard {
                    Some(guard) => Some(guard),
                    None => Some(
                        self.lock_live_session_mutation_gate(&session_id, &gate)
                            .await
                            .map_err(degraded_gate_wait_refusal)?,
                    ),
                };
                let hook_input = crate::hook_observation::RuntimeInputHookFacts::from_input(&input);
                let (
                    wake_tx,
                    effect_tx,
                    boundary_handle,
                    attachment_id,
                    dsl_authority,
                    publication_handle,
                    post_commit_hooks,
                ) = {
                    let sessions = self.sessions.read().await;
                    let entry =
                        sessions
                            .get(&session_id)
                            .ok_or(RuntimeDriverError::StaleAuthority {
                                reason: format!(
                                    "fenced input admission lost runtime session '{session_id}'"
                                ),
                            })?;
                    if !entry.mutation_gate.same_gate(&gate) || !Arc::ptr_eq(&entry.driver, &driver)
                    {
                        return Err(RuntimeDriverError::StaleAuthority {
                            reason: format!(
                                "fenced input admission runtime session '{session_id}' was replaced"
                            ),
                        });
                    }
                    // A predecessor settlement's internal registration admits
                    // nothing: refused before the admission writes its row.
                    if entry.is_predecessor_settlement() {
                        return Err(RuntimeDriverError::UnregisterInProgress {
                            runtime_id: entry.runtime_id.clone(),
                        });
                    }
                    entry.require_durability_ready().map_err(|required| {
                        RuntimeDriverError::RecoveryRepairBlocked {
                            evidence_digest: None,
                            reason: required.to_string(),
                        }
                    })?;
                    if let Some(expected_attachment) = expected_attachment.as_ref() {
                        let exact_attachment = entry.epoch_id == expected_attachment.epoch_id
                            && matches!(
                                &entry.attachment_slot,
                                RuntimeLoopAttachmentSlot::Attached(attachment)
                                    if attachment.id == expected_attachment.attachment_id
                                        && !attachment.wake_tx.is_closed()
                                        && !attachment.effect_tx.is_closed()
                            );
                        if !exact_attachment {
                            return Err(RuntimeDriverError::StaleAuthority {
                                reason: format!(
                                    "runtime executor attachment changed before input admission for session '{session_id}'"
                                ),
                            });
                        }
                    }
                    (
                        entry.wake_sender(),
                        entry.effect_sender(),
                        entry.boundary_handle(),
                        entry.live_attachment_id(),
                        Arc::clone(&entry.dsl_authority),
                        entry.publication_handle(),
                        Arc::clone(&entry.post_commit_hooks),
                    )
                };
                tracing::debug!(
                    session_id = %session_id,
                    input_id = %input.id(),
                    "MeerkatMachine::AcceptWithCompletion acquired mutation gate"
                );

                tracing::debug!(
                    session_id = %session_id,
                    input_id = %input.id(),
                    "MeerkatMachine::AcceptWithCompletion reading runtime state"
                );
                let state = self
                    .existing_session_runtime_state(&session_id)
                    .await
                    .unwrap_or(RuntimeState::Destroyed);
                let visible_state = self
                    .existing_session_visible_runtime_state(&session_id)
                    .await
                    .unwrap_or(RuntimeState::Destroyed);
                tracing::debug!(
                    session_id = %session_id,
                    input_id = %input.id(),
                    runtime_state = ?state,
                    visible_state = ?visible_state,
                    "MeerkatMachine::AcceptWithCompletion read runtime state"
                );
                if let Err(error) = Self::reject_visible_terminal_ingress(visible_state) {
                    crate::hook_observation::dispatch_runtime_input_error(
                        &post_commit_hooks,
                        &hook_input,
                        &error,
                    );
                    return Err(error);
                }
                if let Err(error) = self
                    .reject_unregistration_drain_ingress(&session_id, state)
                    .await
                {
                    crate::hook_observation::dispatch_runtime_input_error(
                        &post_commit_hooks,
                        &hook_input,
                        &error,
                    );
                    return Err(error);
                }
                if let Err(error) = self
                    .require_directed_terminal_publication_capability(&session_id, &input)
                    .await
                {
                    crate::hook_observation::dispatch_runtime_input_error(
                        &post_commit_hooks,
                        &hook_input,
                        &error,
                    );
                    return Err(error);
                }
                // Acquire process-owned execution before mutating either the
                // driver or generated DSL. Once admission commits, handing
                // actor-bound work off must be infallible.
                let cleanup_spawner = MachineCleanupTaskSpawner::acquire()?;

                // This observation selects the generated live-boundary plan;
                // it is not authority to publish. The exact post-admission
                // transaction below revalidates the attachment, run, and
                // queued input before committing request-only turn context.
                let active_turn_boundary_available =
                    Self::active_turn_boundary_candidate_available(
                        &driver,
                        boundary_handle.is_some(),
                        attachment_id.is_some(),
                    )
                    .await;

                let (
                    flags,
                    stages_run_boundary,
                    outcome,
                    handle,
                    accepted_input_id,
                    signal,
                    mut fallback_wake,
                ) = {
                    let driver = Arc::clone(&driver).lock_owned().await;
                    // origin/main observability: surface the idle/running
                    // disposition (idle, attached non-steer, or attached peer)
                    // for ingress-admission diagnostics, including the
                    // remote-comms / paired-TCP peer admission path. The
                    // semantic decision itself is NOT taken here: it flows
                    // through the canonical machine seam
                    // (resolve_admission_with_active_turn_boundary), which
                    // derives idle vs running internally from the recovered
                    // authority plus active_turn_boundary_available (P0
                    // Invariant 1 — no handwritten admission resolution).
                    let input_kind = input.kind();
                    let runtime_idle = !active_turn_boundary_available
                        && (state == RuntimeState::Idle
                            || (state == RuntimeState::Attached
                                && !matches!(
                                    input.handling_mode(),
                                    Some(meerkat_core::types::HandlingMode::Steer)
                                ))
                            || (state == RuntimeState::Attached
                                && matches!(input, Input::Peer(_))));
                    tracing::debug!(
                        session_id = %session_id,
                        input_kind = ?input_kind,
                        runtime_state = ?state,
                        visible_state = ?visible_state,
                        runtime_idle,
                        active_turn_boundary_available,
                        "resolving runtime ingress admission via canonical machine seam"
                    );
                    driver.authenticate_work_with_credential(&input, &credential_custody)?;
                    let resolved = match driver.resolve_admission_with_active_turn_boundary(
                        &input,
                        active_turn_boundary_available,
                    ) {
                        Ok(resolved) => resolved,
                        Err(error) => {
                            crate::hook_observation::dispatch_runtime_input_error(
                                &post_commit_hooks,
                                &hook_input,
                                &error,
                            );
                            return Err(error);
                        }
                    };
                    let build_replay = admission_requirement == AdmissionRequirement::Any
                        && gate.build_release_requires_replay(&input)?;
                    let admission_requirement = if build_replay {
                        AdmissionRequirement::ExistingOnly
                    } else {
                        admission_requirement
                    };
                    let resolved = resolved
                        .with_replay_policy(replay_policy)
                        .with_admission_requirement(admission_requirement)
                        .with_peer_message_marks(peer_message_marks)
                        .with_admitted_turn_context(admitted_turn_context.take());
                    // An urgent operator notice: the host's entry handed the
                    // mark beside the input, and the resolution carries it to
                    // the driver. It is refused here on an input that cannot
                    // be a notice.
                    let resolved = match operator_notice {
                        Some(mark) => match resolved.with_operator_notice(&input, mark) {
                            Ok(resolved) => resolved,
                            Err(error) => {
                                crate::hook_observation::dispatch_runtime_input_error(
                                    &post_commit_hooks,
                                    &hook_input,
                                    &error,
                                );
                                return Err(error);
                            }
                        },
                        None => resolved,
                    };
                    let flags = resolved.coarse_flags();
                    let stages_run_boundary = resolved.stages_run_boundary();
                    self.preview_session_dsl_input(
                        &session_id,
                        crate::meerkat_machine::dsl::MeerkatMachineInput::AcceptWithCompletion {
                            input_id: crate::meerkat_machine::dsl::InputId::from_domain(
                                &InputId::new(),
                            ),
                            request_immediate_processing: flags.request_immediate_processing,
                            interrupt_yielding: flags.interrupt_yielding,
                            wake_if_idle: flags.wake_if_idle,
                        },
                        "AcceptWithCompletion",
                    )
                    .await
                    .map_err(|reason| {
                        let reason = format!(
                            "{reason}; input_kind={}; immediate={}; interrupt_yielding={}; wake_if_idle={}",
                            input.kind(),
                            flags.request_immediate_processing,
                            flags.interrupt_yielding,
                            flags.wake_if_idle,
                        );
                        Self::classify_ingress_dsl_rejection(state, reason)
                    })?;
                    let displaced_input = resolved.displaced_queued_input();
                    if let Some(custody) = admission_custody.as_mut() {
                        custody.begin_admission_attempt();
                    }
                    let held_mutation_gate = gate_guard.take().ok_or_else(|| {
                        RuntimeDriverError::Internal(
                            "AcceptWithCompletion lost its held session mutation gate before its admission write"
                                .to_string(),
                        )
                    })?;
                    // A refusal past the store's commit outcome deadline
                    // leaves the admission custody unsettled, as any error
                    // that may follow a committed write does.
                    let answered = self
                        .write_admission_within_commit_deadline(
                            &session_id,
                            &gate,
                            held_mutation_gate,
                            driver,
                            input,
                            resolved,
                            &credential_custody,
                        )
                        .await?;
                    gate_guard = Some(answered.held_mutation_gate);
                    let _driver_guard = answered.driver;
                    let write_result = answered.result;
                    #[cfg(test)]
                    let write_result = match self.take_test_accept_fault_after_admission(
                        TestAcceptFaultAfterAdmission::WriteAnswer,
                    ) {
                        Some(reason) => Err(RuntimeDriverError::Internal(reason)),
                        None => write_result,
                    };
                    let result = match write_result.map_err(Self::normalize_destroyed_error) {
                        Ok(r) => r,
                        Err(err) => {
                            // These typed failures are defined before acceptance.
                            // Other errors may follow a committed persistent write.
                            if matches!(
                                &err,
                                RuntimeDriverError::InputRefused { .. }
                                    | RuntimeDriverError::ControllerReadinessUnavailable { .. }
                                    | RuntimeDriverError::NoExistingAdmission { .. }
                            ) && let Some(custody) = admission_custody.as_mut()
                            {
                                custody.settle(crate::input_admission_custody::NativeInputAdmissionSettlement::NotAdmitted);
                            }
                            if build_replay
                                && matches!(err, RuntimeDriverError::NoExistingAdmission { .. })
                            {
                                let error = RuntimeDriverError::BuildReleasePending { state };
                                crate::hook_observation::dispatch_runtime_input_error(
                                    &post_commit_hooks,
                                    &hook_input,
                                    &error,
                                );
                                return Err(error);
                            }
                            return Err(err);
                        }
                    };
                    if let Some(custody) = admission_custody.as_mut() {
                        use crate::input_admission_custody::NativeInputAdmissionSettlement;
                        let settlement = match &result {
                            AcceptOutcome::Accepted { .. } => {
                                NativeInputAdmissionSettlement::Admitted
                            }
                            AcceptOutcome::Deduplicated { .. }
                                if replay_policy
                                    == crate::accept::InputReplayPolicy::ExactPrompt =>
                            {
                                NativeInputAdmissionSettlement::Admitted
                            }
                            AcceptOutcome::Deduplicated { .. } => {
                                NativeInputAdmissionSettlement::Uncertain
                            }
                            AcceptOutcome::Rejected { .. } => {
                                NativeInputAdmissionSettlement::NotAdmitted
                            }
                        };
                        // Commit custody before the next await, completion registration,
                        // fallible DSL publication, or construction of a fallback wake.
                        custody.settle(settlement);
                    }
                    Self::wake_displaced_input_observers(
                        &completions,
                        displaced_input,
                        &result,
                        &mut runless_terminal,
                    )
                    .await;

                    match &result {
                        AcceptOutcome::Accepted { input_id, seed, .. } => {
                            let accepted_input_id = input_id.clone();
                            let fallback_wake = AcceptedIngressFallbackWakeGuard::new(
                                wake_tx.clone(),
                                flags.request_immediate_processing
                                    || flags.interrupt_yielding
                                    || flags.wake_if_idle,
                            );
                            #[cfg(test)]
                            let injected_seed_failure = self
                                .take_test_accept_fault_after_admission(
                                    TestAcceptFaultAfterAdmission::SeedTerminality,
                                );
                            #[cfg(not(test))]
                            let injected_seed_failure: Option<String> = None;
                            let is_terminal = match injected_seed_failure {
                                Some(reason) => Err(reason),
                                None => crate::meerkat_machine::input_seed_behavioral_terminality_via_authority(
                                    &accepted_input_id,
                                    seed,
                                ),
                            };
                            let is_terminal = match is_terminal {
                                Ok(is_terminal) => is_terminal,
                                // The input stands admitted. No completion is
                                // registered yet and none is registered for
                                // this error: whether the input can still end
                                // is what was not read.
                                Err(reason) => {
                                    return Self::admitted_then_failed(
                                        result,
                                        None,
                                        RuntimeDriverError::Internal(reason),
                                    );
                                }
                            };
                            let handle = if is_terminal || !register_completion {
                                None
                            } else {
                                let handle = {
                                    let mut completions = completions.lock().await;
                                    completions.register(accepted_input_id.clone())
                                };
                                Some(match admission_custody.as_mut() {
                                    Some(custody) => custody.bind_completion(handle),
                                    None => handle,
                                })
                            };
                            (
                                flags,
                                stages_run_boundary,
                                result,
                                handle,
                                Some(accepted_input_id),
                                crate::driver::ephemeral::PostAdmissionSignal::None,
                                fallback_wake,
                            )
                        }
                        AcceptOutcome::Deduplicated {
                            existing_id,
                            existing_seed,
                            ..
                        } => {
                            #[cfg(test)]
                            let injected_seed_failure = self
                                .take_test_accept_fault_after_admission(
                                    TestAcceptFaultAfterAdmission::SeedTerminality,
                                );
                            #[cfg(not(test))]
                            let injected_seed_failure: Option<String> = None;
                            let is_terminal = match injected_seed_failure {
                                Some(reason) => Err(reason),
                                None => crate::meerkat_machine::input_seed_behavioral_terminality_via_authority(
                                    existing_id,
                                    existing_seed,
                                ),
                            };
                            let is_terminal = match is_terminal {
                                Ok(is_terminal) => is_terminal,
                                // The delivery's input was admitted before.
                                // No completion is registered for this
                                // error, as for a new admission's.
                                Err(reason) => {
                                    return Self::admitted_then_failed(
                                        result,
                                        None,
                                        RuntimeDriverError::Internal(reason),
                                    );
                                }
                            };

                            if is_terminal || !register_completion {
                                (
                                    flags,
                                    stages_run_boundary,
                                    result,
                                    None,
                                    None,
                                    crate::driver::ephemeral::PostAdmissionSignal::None,
                                    AcceptedIngressFallbackWakeGuard::new(None, false),
                                )
                            } else {
                                let handle = {
                                    let mut completions = completions.lock().await;
                                    completions.register(existing_id.clone())
                                };
                                let handle = match admission_custody.as_mut() {
                                    Some(custody) => custody.bind_completion(handle),
                                    None => handle,
                                };
                                (
                                    flags,
                                    stages_run_boundary,
                                    result,
                                    Some(handle),
                                    None,
                                    crate::driver::ephemeral::PostAdmissionSignal::None,
                                    AcceptedIngressFallbackWakeGuard::new(None, false),
                                )
                            }
                        }
                        AcceptOutcome::Rejected { reason } => {
                            crate::hook_observation::dispatch_runtime_input_outcome(
                                &post_commit_hooks,
                                &hook_input,
                                &result,
                            );
                            return Err(RuntimeDriverError::ValidationFailed {
                                reason: reason.to_string(),
                            });
                        }
                    }
                };
                let (signal, cancel_plan) = if let Some(input_id) = accepted_input_id.clone() {
                    // Every error from here to the end of the command
                    // follows an admitted input: the command answers the
                    // admission and the completion beside the error.
                    #[cfg(test)]
                    let injected_stage_failure = self.take_test_accept_fault_after_admission(
                        TestAcceptFaultAfterAdmission::Stage,
                    );
                    #[cfg(not(test))]
                    let injected_stage_failure: Option<String> = None;
                    let staged = match injected_stage_failure {
                        Some(reason) => Err(reason),
                        None => {
                            self.stage_session_dsl_transition(
                                &session_id,
                                crate::meerkat_machine::dsl::MeerkatMachineInput::AcceptWithCompletion {
                                    input_id: crate::meerkat_machine::dsl::InputId::from_domain(
                                        &input_id,
                                    ),
                                    request_immediate_processing: flags
                                        .request_immediate_processing,
                                    interrupt_yielding: flags.interrupt_yielding,
                                    wake_if_idle: flags.wake_if_idle,
                                },
                                "AcceptWithCompletion",
                            )
                            .await
                        }
                    };
                    let staged = match staged {
                        Ok(staged) => staged,
                        Err(reason) => {
                            return Self::admitted_then_failed(
                                outcome,
                                handle,
                                RuntimeDriverError::Internal(format!(
                                    "canonical AcceptWithCompletion stage failed after admission: {reason}"
                                )),
                            );
                        }
                    };
                    let effects = staged.effects.clone();
                    let signal = Self::post_admission_signal_from_effects(&effects);
                    let runtime_effect =
                        crate::effect::boundary_cancel_dispatch_optional_from_dsl_effects(&effects);
                    #[cfg(test)]
                    let runtime_effect = match self.take_test_accept_fault_after_admission(
                        TestAcceptFaultAfterAdmission::EffectFacts,
                    ) {
                        Some(reason) => Err(reason),
                        None => runtime_effect,
                    };
                    let runtime_effect = match runtime_effect {
                        Ok(runtime_effect) => runtime_effect,
                        Err(reason) => {
                            return Self::admitted_then_failed(
                                outcome,
                                handle,
                                RuntimeDriverError::Internal(format!(
                                    "canonical AcceptWithCompletion emitted invalid runtime effect facts: {reason}"
                                )),
                            );
                        }
                    };
                    // Build the exact abort guard before the first await after
                    // the DSL transition minted its pending dispatch fact.
                    let cancel_plan = runtime_effect
                        .map(|dispatch| {
                            let committed_state = staged.committed_snapshot.state();
                            if dispatch.run_id().is_none() {
                                return Err(RuntimeDriverError::Internal(
                                    "AcceptWithCompletion emitted boundary cancel without a valid exact active run id"
                                        .to_string(),
                                ));
                            }
                            let dispatch_generation =
                                committed_state.boundary_cancel_dispatch_generation;
                            let dispatch_lifecycle_phase = committed_state.lifecycle_phase;
                            let pending_dispatch = PendingBoundaryCancelDispatchGuard::new(
                                Arc::clone(&dsl_authority),
                                dispatch_generation,
                            );
                            let effect_tx = effect_tx.clone().ok_or(
                                RuntimeDriverError::NotReady {
                                    state: RuntimeState::Destroyed,
                                },
                            )?;
                            let attachment_id = attachment_id.ok_or_else(|| {
                                RuntimeDriverError::StaleAuthority {
                                    reason: format!(
                                        "AcceptWithCompletion lost the runtime attachment for session '{session_id}'"
                                    ),
                                }
                            })?;
                            Ok::<_, RuntimeDriverError>(RuntimeAcceptedBoundaryCancelPlan {
                                witness: RuntimeEffectDispatchAttachmentWitness {
                                    mutation_gate: gate.clone(),
                                    driver: driver.clone(),
                                    dsl_authority: Arc::clone(&dsl_authority),
                                    attachment_id,
                                    effect_tx,
                                },
                                boundary_handle: boundary_handle.clone(),
                                pending_dispatch,
                                dispatch,
                                dispatch_generation,
                                dispatch_lifecycle_phase,
                            })
                        })
                        .transpose();
                    let cancel_plan = match cancel_plan {
                        Ok(cancel_plan) => cancel_plan,
                        Err(error) => {
                            return Self::admitted_then_failed(outcome, handle, error);
                        }
                    };
                    let committed = self
                        .commit_session_dsl_transition(&session_id, staged, "AcceptWithCompletion")
                        .await;
                    #[cfg(test)]
                    let committed = match self.take_test_accept_fault_after_admission(
                        TestAcceptFaultAfterAdmission::Commit,
                    ) {
                        Some(reason) => Err(reason),
                        None => committed,
                    };
                    if let Err(reason) = committed {
                        return Self::admitted_then_failed(
                            outcome,
                            handle,
                            RuntimeDriverError::Internal(format!(
                                "canonical AcceptWithCompletion effect dispatch failed after admission: {reason}"
                            )),
                        );
                    }
                    {
                        let mut driver = driver.lock().await;
                        driver.absorb_post_admission_effects(&effects);
                    }
                    (signal, cancel_plan)
                } else {
                    (signal, None)
                };
                #[cfg(not(target_arch = "wasm32"))]
                drop(credential_custody);
                crate::hook_observation::dispatch_runtime_input_outcome(
                    &post_commit_hooks,
                    &hook_input,
                    &outcome,
                );

                let live_boundary_plan = if signal.should_interrupt_yielding()
                    && stages_run_boundary
                    && let (Some(input_id), Some(boundary_handle), Some(attachment_id)) = (
                        accepted_input_id.as_ref(),
                        boundary_handle.clone(),
                        attachment_id,
                    ) {
                    Some(RuntimeAcceptedLiveBoundaryPlan {
                        pending_admission:
                            RuntimeAcceptedLiveBoundaryPlan::announce_pending_boundary_admission(
                                &gate, &driver, input_id,
                            )
                            .await,
                        witness: RuntimeLiveBoundaryAttachmentWitness {
                            mutation_gate: gate.clone(),
                            driver: driver.clone(),
                            dsl_authority: Arc::clone(&dsl_authority),
                            attachment_id,
                            boundary_handle,
                        },
                        input_id: input_id.clone(),
                        publication_handle: publication_handle.clone(),
                    })
                } else {
                    None
                };

                if accepted_input_id.is_some() {
                    let Some(held_mutation_gate) = gate_guard.take() else {
                        return Self::admitted_then_failed(
                            outcome,
                            handle,
                            RuntimeDriverError::Internal(
                                "AcceptWithCompletion lost its held session mutation gate before asynchronous boundary work"
                                    .to_string(),
                            ),
                        );
                    };
                    self.spawn_accepted_ingress_boundary_work(
                        cleanup_spawner,
                        &session_id,
                        held_mutation_gate,
                        live_boundary_plan,
                        cancel_plan,
                        completions.clone(),
                        wake_tx,
                        signal.should_wake(),
                        fallback_wake,
                        runless_terminal,
                    );
                } else {
                    fallback_wake.disarm();
                    drop(gate_guard.take());
                }

                Ok(MeerkatMachineCommandResult::AcceptWithCompletion {
                    outcome,
                    handle,
                    admission_signal: signal,
                })
            }
            MeerkatMachineCommand::AcceptWithoutWake { session_id, input } => {
                // Bound before this admission's gate and driver guards so that
                // it drops after them (see AcceptWithCompletion).
                let mut runless_terminal = self.runless_terminal_announcement();
                let (driver, completions, mutation_gate, publication_handle, post_commit_hooks) = {
                    let sessions = self.sessions.read().await;
                    let entry = sessions
                        .get(&session_id)
                        .ok_or(RuntimeDriverError::NotReady {
                            state: RuntimeState::Destroyed,
                        })?;
                    (
                        entry.driver.clone(),
                        entry.completions.clone(),
                        entry.mutation_gate.clone(),
                        entry.publication_handle(),
                        Arc::clone(&entry.post_commit_hooks),
                    )
                };
                let hook_input = crate::hook_observation::RuntimeInputHookFacts::from_input(&input);
                let gate_guard = self
                    .lock_current_session_driver_gate(&session_id, &driver)
                    .await?;

                let state = self
                    .existing_session_runtime_state(&session_id)
                    .await
                    .unwrap_or(RuntimeState::Destroyed);
                let visible_state = self
                    .existing_session_visible_runtime_state(&session_id)
                    .await
                    .unwrap_or(RuntimeState::Destroyed);
                if let Err(error) = Self::reject_visible_terminal_ingress(visible_state) {
                    crate::hook_observation::dispatch_runtime_input_error(
                        &post_commit_hooks,
                        &hook_input,
                        &error,
                    );
                    return Err(error);
                }
                if let Err(error) = self
                    .reject_unregistration_drain_ingress(&session_id, state)
                    .await
                {
                    crate::hook_observation::dispatch_runtime_input_error(
                        &post_commit_hooks,
                        &hook_input,
                        &error,
                    );
                    return Err(error);
                }
                if let Err(error) = self
                    .require_directed_terminal_publication_capability(&session_id, &input)
                    .await
                {
                    crate::hook_observation::dispatch_runtime_input_error(
                        &post_commit_hooks,
                        &hook_input,
                        &error,
                    );
                    return Err(error);
                }
                let (outcome, accepted_input_id, gate_guard) = {
                    let driver = Arc::clone(&driver).lock_owned().await;
                    driver.authenticate_work_with_credential(&input, &credential_custody)?;
                    let resolved = match driver
                        .resolve_admission_without_wake_with_active_turn_boundary(&input, false)
                    {
                        Ok(resolved) => resolved,
                        Err(error) => {
                            crate::hook_observation::dispatch_runtime_input_error(
                                &post_commit_hooks,
                                &hook_input,
                                &error,
                            );
                            return Err(error);
                        }
                    };
                    let build_replay = mutation_gate.build_release_requires_replay(&input)?;
                    let resolved = if build_replay {
                        resolved.with_admission_requirement(AdmissionRequirement::ExistingOnly)
                    } else {
                        resolved
                    };
                    let preview = self
                        .preview_session_dsl_input(
                            &session_id,
                            crate::meerkat_machine::dsl::MeerkatMachineInput::AcceptWithoutWake {
                                input_id: crate::meerkat_machine::dsl::InputId::from_domain(
                                    &InputId::new(),
                                ),
                            },
                            "AcceptWithoutWake",
                        )
                        .await
                        .map_err(|reason| Self::classify_ingress_dsl_rejection(state, reason));
                    if let Err(error) = preview {
                        crate::hook_observation::dispatch_runtime_input_error(
                            &post_commit_hooks,
                            &hook_input,
                            &error,
                        );
                        return Err(error);
                    }
                    let displaced_input = resolved.displaced_queued_input();
                    let answered = self
                        .write_admission_within_commit_deadline(
                            &session_id,
                            &mutation_gate,
                            gate_guard,
                            driver,
                            input,
                            resolved,
                            &credential_custody,
                        )
                        .await?;
                    let gate_guard = answered.held_mutation_gate;
                    let _driver_guard = answered.driver;
                    let result = match answered.result.map_err(Self::normalize_destroyed_error) {
                        Ok(r) => r,
                        Err(RuntimeDriverError::NoExistingAdmission { .. }) if build_replay => {
                            let error = RuntimeDriverError::BuildReleasePending { state };
                            crate::hook_observation::dispatch_runtime_input_error(
                                &post_commit_hooks,
                                &hook_input,
                                &error,
                            );
                            return Err(error);
                        }
                        Err(err) => return Err(err),
                    };
                    Self::wake_displaced_input_observers(
                        &completions,
                        displaced_input,
                        &result,
                        &mut runless_terminal,
                    )
                    .await;
                    if let AcceptOutcome::Rejected { reason } = &result {
                        crate::hook_observation::dispatch_runtime_input_outcome(
                            &post_commit_hooks,
                            &hook_input,
                            &result,
                        );
                        return Err(RuntimeDriverError::ValidationFailed {
                            reason: reason.to_string(),
                        });
                    }
                    let accepted_input_id = match &result {
                        AcceptOutcome::Accepted { input_id, .. } => Some(input_id.clone()),
                        AcceptOutcome::Deduplicated { .. } => None,
                        AcceptOutcome::Rejected { .. } => unreachable!("handled above"),
                    };
                    (result, accepted_input_id, gate_guard)
                };
                if let Some(input_id) = accepted_input_id {
                    let effects = match self
                        .apply_session_dsl_input(
                            &session_id,
                            crate::meerkat_machine::dsl::MeerkatMachineInput::AcceptWithoutWake {
                                input_id: crate::meerkat_machine::dsl::InputId::from_domain(
                                    &input_id,
                                ),
                            },
                            "AcceptWithoutWake",
                        )
                        .await
                    {
                        Ok((_, effects)) => effects,
                        Err(reason) => {
                            let primary = RuntimeDriverError::Internal(format!(
                                "canonical AcceptWithoutWake apply failed after admission: {reason}"
                            ));
                            let primary_reason = primary.to_string();
                            match self
                                .terminalize_failed_accepted_input(
                                    &session_id,
                                    &driver,
                                    &completions,
                                    publication_handle,
                                    &mutation_gate,
                                    gate_guard,
                                    &input_id,
                                    primary_reason.clone(),
                                )
                                .await
                            {
                                Ok(()) => return Err(primary),
                                Err(terminalization_error) => {
                                    let remains_queued = driver
                                        .lock()
                                        .await
                                        .as_driver()
                                        .stored_input_state(&input_id)
                                        .is_some_and(|stored| {
                                            stored.seed.phase == InputLifecycleState::Queued
                                        });
                                    if remains_queued {
                                        // The durable admission still belongs
                                        // to the caller. Returning its exact
                                        // accepted outcome is the only safe
                                        // no-wake fallback when terminal
                                        // transfer itself could not commit.
                                        tracing::error!(
                                            %session_id,
                                            %input_id,
                                            %terminalization_error,
                                            "AcceptWithoutWake DSL publication failed and exact terminal transfer failed; returning accepted authority"
                                        );
                                        crate::hook_observation::dispatch_runtime_input_outcome(
                                            &post_commit_hooks,
                                            &hook_input,
                                            &outcome,
                                        );
                                        return Ok(MeerkatMachineCommandResult::AcceptOutcome(
                                            outcome,
                                        ));
                                    }
                                    return Err(RuntimeDriverError::Internal(format!(
                                        "{primary_reason}; exact accepted-input terminalization also failed: {terminalization_error}"
                                    )));
                                }
                            }
                        }
                    };
                    {
                        let mut driver = driver.lock().await;
                        driver.absorb_post_admission_effects(&effects);
                    }
                    let signal = Self::post_admission_signal_from_effects(&effects);
                    debug_assert!(
                        !signal.should_wake()
                            && !signal.should_interrupt_yielding()
                            && !signal.should_process_immediately(),
                        "AcceptWithoutWake unexpectedly emitted a post-admission signal"
                    );
                }

                crate::hook_observation::dispatch_runtime_input_outcome(
                    &post_commit_hooks,
                    &hook_input,
                    &outcome,
                );
                Ok(MeerkatMachineCommandResult::AcceptOutcome(outcome))
            }
            _ => unreachable!("non-ingress command routed to ingress handler"),
        }
    }
}
