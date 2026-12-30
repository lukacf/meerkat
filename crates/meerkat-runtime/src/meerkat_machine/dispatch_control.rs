use super::*;

struct MutationGuardedControlEntry {
    driver: SharedDriver,
    completions: SharedCompletionRegistry,
    wake_tx: Option<mpsc::Sender<()>>,
    publication_handle: Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>>,
}

struct MutationGuardedResetCommit {
    report: ResetReport,
    terminal_batches: Vec<crate::meerkat_machine::driver::RunlessTerminalBatch>,
}

/// A Reset once its caller holds M: M and the current entry's handles, moved
/// into the task that finishes the reset.
struct MutationGuardedReset {
    runtime_id: LogicalRuntimeId,
    session_id: SessionId,
    gate_guard: crate::tokio::sync::OwnedMutexGuard<()>,
    driver: SharedDriver,
    completions: SharedCompletionRegistry,
    mutation_gate: SessionMutationGate,
    publication_handle: Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>>,
}

/// A Destroy once its caller holds M (after the live lifecycle lease, with
/// live), moved into the task that finishes the destroy.
struct MutationGuardedDestroy {
    runtime_id: LogicalRuntimeId,
    session_id: SessionId,
    #[cfg(feature = "live")]
    live_lifecycle_lease: crate::member_live::MemberLiveLifecycleLease,
    mutation_guard: crate::tokio::sync::OwnedMutexGuard<()>,
}

impl MeerkatMachine {
    async fn converge_pending_runless_terminals_before_control_mutation(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_id: &SessionId,
    ) -> Result<(), RuntimeControlPlaneError> {
        loop {
            let mutation_guard = self
                .lock_current_control_durability_ready_session_mutation_gate(session_id)
                .await?;
            let entry = self
                .capture_current_control_entry_under_mutation_guard(
                    runtime_id,
                    session_id,
                    &mutation_guard,
                )
                .await?;
            if !crate::control_plane::has_committed_runless_recovery_carrier(&entry.driver)
                .await
                .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?
            {
                return Ok(());
            }
            let publication_handle = entry.publication_handle.ok_or_else(|| {
                RuntimeControlPlaneError::Internal(format!(
                    "runtime {runtime_id} has a committed directed terminal without an exact publication capability"
                ))
            })?;
            let mutation_gate = self
                .session_mutation_gate(session_id)
                .await
                .ok_or_else(|| RuntimeControlPlaneError::NotFound(runtime_id.clone()))?;
            let (result_rx, start_tx) = self
                .prepare_runless_terminal_publication_dispatch(
                    &entry.driver,
                    &entry.completions,
                    &mutation_gate,
                    publication_handle,
                )
                .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
            drop(mutation_guard);
            if let Some(start_tx) = start_tx {
                let _ = start_tx.send(());
            }
            self.await_runless_terminal_publication_dispatch(runtime_id, result_rx, None)
                .await
                .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
        }
    }

    /// The current entry's mutation gate for a control command that serves a
    /// live session (see [`MeerkatMachine::lock_current_live_session_mutation_gate`]):
    /// `NotFound` once the session is not registered, and the repair-blocked
    /// refusal the ready-gated control wait reports once the session degrades
    /// while another holder keeps the gate.
    async fn lock_current_control_live_session_mutation_gate(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_id: &SessionId,
    ) -> Result<crate::tokio::sync::OwnedMutexGuard<()>, RuntimeControlPlaneError> {
        self.lock_current_live_session_mutation_gate(session_id)
            .await
            .map_err(|required| {
                RuntimeControlPlaneError::StoreError(
                    degraded_gate_wait_refusal(required).to_string(),
                )
            })?
            .ok_or_else(|| RuntimeControlPlaneError::NotFound(runtime_id.clone()))
    }

    async fn lock_current_control_durability_ready_session_mutation_gate(
        &self,
        session_id: &SessionId,
    ) -> Result<crate::tokio::sync::OwnedMutexGuard<()>, RuntimeControlPlaneError> {
        self.lock_current_durability_ready_session_mutation_gate(session_id)
            .await
            .map_err(|error| match error {
                RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                } => RuntimeControlPlaneError::NotFound(Self::logical_runtime_id(session_id)),
                error => RuntimeControlPlaneError::StoreError(error.to_string()),
            })
    }

    /// Capture every incarnation-local control handle from one current entry
    /// while its exact mutation gate is retained. Logical RuntimeControlPlane
    /// commands linearize at M acquisition: replacement may win before M, but
    /// no command may combine predecessor handles with successor DSL state.
    async fn capture_current_control_entry_under_mutation_guard(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_id: &SessionId,
        _mutation_guard: &crate::tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<MutationGuardedControlEntry, RuntimeControlPlaneError> {
        let sessions = self.sessions.read().await;
        let entry = sessions
            .get(session_id)
            .filter(|entry| &entry.runtime_id == runtime_id)
            .ok_or_else(|| RuntimeControlPlaneError::NotFound(runtime_id.clone()))?;
        // A predecessor settlement's internal registration is the
        // settlement's alone: no control command acts on it.
        if entry.is_predecessor_settlement() {
            return Err(RuntimeControlPlaneError::Internal(
                RuntimeDriverError::UnregisterInProgress {
                    runtime_id: entry.runtime_id.clone(),
                }
                .to_string(),
            ));
        }
        Ok(MutationGuardedControlEntry {
            driver: Arc::clone(&entry.driver),
            completions: Arc::clone(&entry.completions),
            wake_tx: entry.wake_sender(),
            publication_handle: entry.publication_handle(),
        })
    }

    /// Realize Reset under the caller's M, owing `runless_terminal` the
    /// inputs it abandons. The caller took the announcement before M.
    async fn realize_reset_under_mutation_guard(
        &self,
        session_id: &SessionId,
        driver: &SharedDriver,
        completions: &SharedCompletionRegistry,
        runless_terminal: &mut super::RunlessTerminalAnnouncement,
    ) -> Result<MutationGuardedResetCommit, RuntimeControlPlaneError> {
        let reason = "runtime reset";
        let (prepared_terminals, ended_run) = {
            let mut drv = driver.lock().await;
            // The machine admits Reset only from Initializing, Idle, Attached
            // and Retired. Ask it before anything is ended, prepared or
            // checkpointed: a reset it refuses is a typed refusal that left
            // the session as it was, never a rolled-back terminal
            // preparation, which fails a persistent session closed.
            if let Err(refusal) = Self::preview_dsl_input_on_shared_authority(
                &drv.shared_dsl_authority(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::Reset,
                "Reset",
            ) {
                let state = drv.runtime_state();
                return Err(match state {
                    RuntimeState::Initializing
                    | RuntimeState::Idle
                    | RuntimeState::Attached
                    | RuntimeState::Retired => RuntimeControlPlaneError::Internal(refusal),
                    _ => RuntimeControlPlaneError::InvalidState { state },
                });
            }
            // Inputs a store-owned durable-tail recovery consumed are not
            // pending: adopt them before this sweep names its batch.
            drv.adopt_durable_consumed_inputs(Some(completions))
                .await
                .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
            // A run the session left open never resumes past a reset: its
            // mark ends here, and the reset's sweep abandons its bound inputs
            // with every other non-terminal input. Every failure below marks
            // it again, so its inputs never stay bound without the mark.
            let ended_run = match drv.resumable_run_id() {
                Some(run_id) => {
                    drv.end_resumable_run(&run_id, &crate::input_state::InputAbandonReason::Reset)
                        .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
                    Some(run_id)
                }
                None => None,
            };
            let completion_input_ids = drv.as_driver().active_input_ids();
            let prepared_terminals = match drv
                .prepare_runless_runtime_terminated_interaction_outboxes(
                    &completion_input_ids,
                    reason.to_string(),
                ) {
                Ok(prepared) => prepared,
                Err(error) => {
                    if let Some(run_id) = &ended_run {
                        drv.restore_ended_resumable_run(run_id);
                    }
                    return Err(RuntimeControlPlaneError::Internal(error.to_string()));
                }
            };
            (prepared_terminals, ended_run)
        };

        if let Err(error) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::Reset,
                "Reset",
            )
            .await
        {
            let mut drv = driver.lock().await;
            drv.rollback_prepared_runless_interaction_terminal_outboxes(prepared_terminals);
            if let Some(run_id) = &ended_run {
                drv.restore_ended_resumable_run(run_id);
            }
            return Err(RuntimeControlPlaneError::Internal(error));
        }

        let mut drv = driver.lock().await;
        let report = match machine_reset(&mut drv, runless_terminal).await {
            Ok(report) => report,
            Err(err) => {
                drv.rollback_prepared_runless_interaction_terminal_outboxes(prepared_terminals);
                if let Some(run_id) = &ended_run {
                    drv.restore_ended_resumable_run(run_id);
                }
                drv.sync_control_projection_from_dsl_authority();
                return Err(RuntimeControlPlaneError::Internal(err.to_string()));
            }
        };
        let terminal_batches =
            crate::meerkat_machine::driver::DriverEntry::commit_prepared_runless_interaction_terminal_outboxes(prepared_terminals);
        drop(drv);

        Ok(MutationGuardedResetCommit {
            report,
            terminal_batches,
        })
    }

    /// The rest of a Reset once its caller holds M: realize it under M, then
    /// publish its terminal batches once M is released. Runs in the task the
    /// Reset command spawns, which owns M and the announcement, so a caller
    /// dropped mid-await cannot interrupt it.
    async fn realize_and_publish_reset(
        &self,
        reset: MutationGuardedReset,
        runless_terminal: &mut super::RunlessTerminalAnnouncement,
    ) -> Result<ResetReport, RuntimeControlPlaneError> {
        let MutationGuardedReset {
            runtime_id,
            session_id,
            gate_guard,
            driver,
            completions,
            mutation_gate,
            publication_handle,
        } = reset;
        let committed = self
            .realize_reset_under_mutation_guard(
                &session_id,
                &driver,
                &completions,
                runless_terminal,
            )
            .await?;
        let directed = committed
            .terminal_batches
            .iter()
            .any(crate::meerkat_machine::driver::RunlessTerminalBatch::is_directed);
        let dispatch = match (directed, publication_handle) {
            (true, Some(publication_handle)) => Some(
                self.prepare_runless_terminal_publication_dispatch(
                    &driver,
                    &completions,
                    &mutation_gate,
                    publication_handle,
                )
                .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?,
            ),
            (true, None) => {
                return Err(RuntimeControlPlaneError::Internal(
                    "runtime reset committed directed terminals without an exact publication capability"
                        .to_string(),
                ));
            }
            (false, _) => None,
        };
        drop(gate_guard);
        runless_terminal.release();
        // The dispatch publishes every committed directed batch with its
        // nondirected siblings. Its start permit is sent before anything is
        // awaited, so a dropped caller cannot strand it.
        let dispatch = dispatch.map(|(result_rx, start_tx)| {
            if let Some(start_tx) = start_tx {
                let _ = start_tx.send(());
            }
            result_rx
        });
        // A batch with no directed recipient resolves here.
        let nondirected = committed
            .terminal_batches
            .into_iter()
            .filter(|batch| !batch.is_directed())
            .collect::<Vec<_>>();
        let nondirected_result =
            crate::control_plane::publish_and_resolve_runless_runtime_terminations(
                &driver,
                Some(&completions),
                None,
                &nondirected,
                "runtime reset",
            )
            .await;
        if let Some(result_rx) = dispatch {
            self.await_runless_terminal_publication_dispatch(&runtime_id, result_rx, None)
                .await
                .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
        }
        nondirected_result
            .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
        Ok(committed.report)
    }

    /// The rest of a Destroy once its caller holds M: realize and commit it
    /// under M, then publish its terminal batches once M and the live
    /// lifecycle lease are released. Runs in the task the Destroy command
    /// spawns, which owns them and the announcements, so a caller dropped
    /// mid-await cannot interrupt it. `peer_end_answers` is owed at the
    /// destroy's commit; the task runs its pass once this returns, whatever
    /// it returns.
    async fn realize_and_publish_destroy(
        &self,
        destroy: MutationGuardedDestroy,
        runless_terminal: &mut super::RunlessTerminalAnnouncement,
        peer_end_answers: &mut super::OwedPeerEndAnswerPass,
    ) -> Result<DestroyReport, RuntimeControlPlaneError> {
        let MutationGuardedDestroy {
            runtime_id,
            session_id,
            #[cfg(feature = "live")]
            live_lifecycle_lease,
            mutation_guard,
        } = destroy;
        let MutationGuardedControlEntry {
            driver,
            completions,
            publication_handle,
            ..
        } = self
            .capture_current_control_entry_under_mutation_guard(
                &runtime_id,
                &session_id,
                &mutation_guard,
            )
            .await?;
        let mutation_gate = self
            .session_mutation_gate(&session_id)
            .await
            .ok_or_else(|| RuntimeControlPlaneError::NotFound(runtime_id.clone()))?;
        let mutation_blocked = {
            let sessions = self.sessions.read().await;
            sessions
                .get(&session_id)
                .and_then(|entry| entry.dsl_mutation_blocked_by_unregister(&session_id))
        };
        if let Some(error) = mutation_blocked {
            return Err(RuntimeControlPlaneError::Internal(error.to_string()));
        }
        if crate::control_plane::has_committed_runless_recovery_carrier(&driver)
            .await
            .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?
        {
            return Err(RuntimeControlPlaneError::RetirementInProgress {
                runtime_id,
                stage: "pre_destroy_terminal_publication".to_string(),
            });
        }

        let destroy_input = crate::meerkat_machine::dsl::MeerkatMachineInput::Destroy {
            session_id: crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
        };
        self.preview_session_dsl_input(&session_id, destroy_input.clone(), "Destroy")
            .await
            .map_err(RuntimeControlPlaneError::Internal)?;

        let signal_dispatcher = self
            .sessions
            .read()
            .await
            .get(&session_id)
            .and_then(|entry| entry.composition_signal_dispatcher.clone());
        let mut drv = driver.lock().await;
        let reason = "runtime destroyed";
        // Inputs a store-owned durable-tail recovery consumed are not
        // pending: adopt them before this sweep names its batch.
        drv.adopt_durable_consumed_inputs(Some(&completions))
            .await
            .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
        // A run the session left open never resumes past a destroy: its
        // mark ends here, and the destroy's sweep abandons its bound inputs
        // with the rest. Every failure below marks it again, so its inputs
        // never stay bound without the mark.
        let ended_run = match drv.resumable_run_id() {
            Some(run_id) => {
                drv.end_resumable_run(&run_id, &crate::input_state::InputAbandonReason::Destroyed)
                    .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
                Some(run_id)
            }
            None => None,
        };
        let completion_input_ids = drv.as_driver().active_input_ids();
        let prepared_terminals = match drv.prepare_runless_runtime_terminated_interaction_outboxes(
            &completion_input_ids,
            reason.to_string(),
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                if let Some(run_id) = &ended_run {
                    drv.restore_ended_resumable_run(run_id);
                }
                return Err(RuntimeControlPlaneError::Internal(error.to_string()));
            }
        };
        let prepared_destroy = match machine_prepare_destroy(&mut drv) {
            Ok(prepared) => prepared,
            Err(err) => {
                drv.rollback_prepared_runless_interaction_terminal_outboxes(prepared_terminals);
                if let Some(run_id) = &ended_run {
                    drv.restore_ended_resumable_run(run_id);
                }
                return Err(RuntimeControlPlaneError::Internal(err.to_string()));
            }
        };
        let staged_dsl = Self::stage_dsl_transition_on_authority(
            &drv.shared_dsl_authority(),
            &drv.quiescence_counter(),
            destroy_input,
            "Destroy",
        );
        let staged_dsl = match staged_dsl {
            Ok(mut staged) => {
                staged.signal_dispatcher = signal_dispatcher;
                staged
            }
            Err(reason) => {
                drv.rollback_prepared_destroy_lifecycle(prepared_destroy.lifecycle);
                drv.rollback_prepared_runless_interaction_terminal_outboxes(prepared_terminals);
                if let Some(run_id) = &ended_run {
                    drv.restore_ended_resumable_run(run_id);
                }
                drv.sync_control_projection_from_dsl_authority();
                return Err(RuntimeControlPlaneError::Internal(reason));
            }
        };
        let report = prepared_destroy.report;
        match Box::pin(machine_commit_prepared_destroy(
            &mut drv,
            prepared_destroy.lifecycle,
            runless_terminal,
            peer_end_answers,
        ))
        .await
        {
            Ok(()) => {
                if report.inputs_abandoned > 0 {
                    runless_terminal.owe();
                }
            }
            Err(err) => {
                drv.rollback_prepared_runless_interaction_terminal_outboxes(prepared_terminals);
                if let Some(run_id) = &ended_run {
                    drv.restore_ended_resumable_run(run_id);
                }
                drv.sync_control_projection_from_dsl_authority();
                return Err(RuntimeControlPlaneError::Internal(err.to_string()));
            }
        }
        let terminal_batches =
            crate::meerkat_machine::driver::DriverEntry::commit_prepared_runless_interaction_terminal_outboxes(prepared_terminals);
        drop(drv);

        // The durable destroy is already committed above, so a
        // completion-classification failure must NOT early-return and skip
        // the session DSL commit + waiter terminalization: that would leave
        // staged driver-side state behind a committed terminal. Finish the
        // commit/terminalize legs, then surface the typed fault.
        let apply_result = self
            .commit_session_dsl_transition_preserving_committed_state(
                &session_id,
                staged_dsl,
                "Destroy",
            )
            .await;
        driver
            .lock()
            .await
            .sync_control_projection_from_dsl_authority();
        let directed = terminal_batches
            .iter()
            .any(crate::meerkat_machine::driver::RunlessTerminalBatch::is_directed);
        let publication_dispatch = match (directed, publication_handle) {
            (true, Some(publication_handle)) => Some(
                self.prepare_runless_terminal_publication_dispatch(
                    &driver,
                    &completions,
                    &mutation_gate,
                    publication_handle,
                )
                .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?,
            ),
            (true, None) => {
                return Err(RuntimeControlPlaneError::Internal(
                    "runtime destroy committed directed terminals without an exact publication capability"
                        .to_string(),
                ));
            }
            (false, _) => None,
        };
        drop(mutation_guard);
        #[cfg(feature = "live")]
        drop(live_lifecycle_lease);
        runless_terminal.release();
        // The dispatch publishes every committed directed batch with its
        // nondirected siblings. Its start permit is sent before anything is
        // awaited, so a dropped caller cannot strand it.
        let publication_dispatch = publication_dispatch.map(|(result_rx, start_tx)| {
            if let Some(start_tx) = start_tx {
                let _ = start_tx.send(());
            }
            result_rx
        });
        // A batch with no directed recipient resolves here.
        let nondirected = terminal_batches
            .into_iter()
            .filter(|batch| !batch.is_directed())
            .collect::<Vec<_>>();
        let nondirected_result =
            crate::control_plane::publish_and_resolve_runless_runtime_terminations(
                &driver,
                Some(&completions),
                None,
                &nondirected,
                reason,
            )
            .await;
        let publication_result = match publication_dispatch {
            Some(result_rx) => self
                .await_runless_terminal_publication_dispatch(&runtime_id, result_rx, None)
                .await
                .and(nondirected_result),
            None => nondirected_result,
        };
        if let Err(reason) = apply_result {
            return Err(RuntimeControlPlaneError::Internal(reason));
        }
        publication_result
            .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
        Ok(report)
    }

    pub(super) async fn reset_runtime_for_authorized_archived_resume(
        &self,
        lease: &AuthorizedArchivedResumeCommitLease,
    ) -> Result<ResetReport, RuntimeDriverError> {
        let lease = &lease.prepared;
        let (driver, completions) = {
            let sessions = self.sessions.read().await;
            let entry = sessions.get(&lease.session_id).ok_or_else(|| {
                RuntimeDriverError::StaleAuthority {
                    reason: format!(
                        "archived-resume session {} disappeared before exact reset",
                        lease.session_id
                    ),
                }
            })?;
            let step = (entry.epoch_id == lease.epoch_id
                && Arc::ptr_eq(&entry.materialization_claim_state, &lease.claim_state)
                && !entry.physical_attachment_is_live())
            .then(|| entry.revival_step(&lease.session_id, lease.claim_id))
            .flatten();
            match step {
                Some(crate::actor_materialization::RevivalStep::ResetSession) => {}
                Some(crate::actor_materialization::RevivalStep::AlreadyIdle) => {
                    return Ok(ResetReport {
                        inputs_abandoned: 0,
                    });
                }
                None => {
                    return Err(RuntimeDriverError::StaleAuthority {
                        reason: format!(
                            "archived-resume session {} lost its exact quiescent claim before reset",
                            lease.session_id
                        ),
                    });
                }
            }
            (Arc::clone(&entry.driver), Arc::clone(&entry.completions))
        };
        if crate::control_plane::has_committed_runless_recovery_carrier(&driver)
            .await
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            || !driver
                .lock()
                .await
                .as_driver()
                .active_input_ids()
                .is_empty()
        {
            return Err(RuntimeDriverError::RuntimeTerminalPublicationInProgress {
                runtime_id: LogicalRuntimeId::for_session(&lease.session_id),
            });
        }
        // No active input: this reset abandons nothing and owes nothing.
        let committed = self
            .realize_reset_under_mutation_guard(
                &lease.session_id,
                &driver,
                &completions,
                &mut super::RunlessTerminalAnnouncement::default(),
            )
            .await
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;
        debug_assert!(committed.terminal_batches.is_empty());
        Ok(committed.report)
    }

    fn accept_outcome_matches_preview(preview: &AcceptOutcome, committed: &AcceptOutcome) -> bool {
        match (preview, committed) {
            (
                AcceptOutcome::Accepted {
                    input_id: preview_id,
                    ..
                },
                AcceptOutcome::Accepted {
                    input_id: committed_id,
                    ..
                },
            ) => preview_id == committed_id,
            (
                AcceptOutcome::Deduplicated {
                    input_id: preview_input,
                    existing_id: preview_existing,
                    ..
                },
                AcceptOutcome::Deduplicated {
                    input_id: committed_input,
                    existing_id: committed_existing,
                    ..
                },
            ) => preview_input == committed_input && preview_existing == committed_existing,
            (
                AcceptOutcome::Rejected {
                    reason: preview_reason,
                },
                AcceptOutcome::Rejected {
                    reason: committed_reason,
                },
            ) => preview_reason == committed_reason,
            _ => false,
        }
    }

    pub(super) async fn execute_meerkat_machine_control_command(
        &self,
        command: MeerkatMachineCommand,
    ) -> Result<MeerkatMachineCommandResult, RuntimeControlPlaneError> {
        if let MeerkatMachineCommand::Ingest { runtime_id, input } = &command {
            let spawner = MachineCleanupTaskSpawner::acquire()
                .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
            let (session_id, _, _, _) = self.lookup_entry(runtime_id).await?;
            let credential_custody = self
                .acquire_prepared_input_credential(&session_id, input, &spawner)
                .await
                .map_err(Self::control_plane_error_from_driver_error)?;
            // Pre-custody cancellation creates no owned transaction. Once held,
            // move custody into the existing task without an intervening await.
            let machine = self.clone();
            return spawner
                .spawn(async move {
                    machine
                        .execute_meerkat_machine_control_command_owned(
                            command,
                            Some(credential_custody),
                        )
                        .await
                })
                .await
                .map_err(|error| {
                    RuntimeControlPlaneError::Internal(format!(
                        "process-owned direct-ingest transaction ended without a result: {error}"
                    ))
                })?;
        }
        self.execute_meerkat_machine_control_command_owned(command, None)
            .await
    }

    async fn execute_meerkat_machine_control_command_owned(
        &self,
        command: MeerkatMachineCommand,
        ingest_custody: Option<super::credential_custody::NativeCredentialCustody>,
    ) -> Result<MeerkatMachineCommandResult, RuntimeControlPlaneError> {
        // Every arm builds its body as an `async move` block inside its own
        // monomorphized frame and there is ONE await site: at opt-level 0 each
        // inline arm reserved its locals in this frame (2.4 MiB total) and each
        // `.await` on a boxed future reserves its own Poll/Result temporaries.
        let arm: crate::stack_relief::OwnFrameFuture<
            '_,
            Result<MeerkatMachineCommandResult, RuntimeControlPlaneError>,
        > = match command {
            MeerkatMachineCommand::Ingest { runtime_id, input } => {
                crate::stack_relief::box_in_own_frame(|| async move {
                    // Bound before every native guard of this admission so
                    // that it drops after them: a queued input this admission
                    // coalesces or supersedes is told once they are released,
                    // or, when M moves into the accepted boundary work, by that
                    // work once it has released M.
                    let mut runless_terminal = self.runless_terminal_announcement();
                    let credential_custody = ingest_custody.ok_or_else(|| {
                        RuntimeControlPlaneError::Internal(
                            "owned direct-ingest transaction requires acquired credential custody"
                                .into(),
                        )
                    })?;
                    let (session_id, driver, completions, _wake_tx) =
                        self.lookup_entry(&runtime_id).await?;
                    let ready_guard = self
                        .lock_current_durability_ready_session_mutation_gate(&session_id)
                        .await
                        .map_err(|error| match error {
                            RuntimeDriverError::NotReady {
                                state: RuntimeState::Destroyed,
                            } => RuntimeControlPlaneError::InvalidState {
                                state: RuntimeState::Destroyed,
                            },
                            error => RuntimeControlPlaneError::StoreError(error.to_string()),
                        })?;
                    let mutation_gate = {
                        let sessions = self.sessions.read().await;
                        let entry = sessions.get(&session_id).ok_or(
                            RuntimeControlPlaneError::InvalidState {
                                state: RuntimeState::Destroyed,
                            },
                        )?;
                        if !Arc::ptr_eq(&entry.driver, &driver) || entry.runtime_id != runtime_id {
                            return Err(RuntimeControlPlaneError::Internal(
                                "direct Ingest runtime attachment changed before gate capture"
                                    .to_string(),
                            ));
                        }
                        entry.mutation_gate.clone()
                    };
                    let mut gate_guard = Some(ready_guard);
                    let (
                        wake_tx,
                        effect_tx,
                        boundary_handle,
                        attachment_id,
                        dsl_authority,
                        active_fence_token,
                        active_runtime_generation,
                        active_runtime_epoch_id,
                        publication_handle,
                        post_commit_hooks,
                    ) = {
                        let sessions = self.sessions.read().await;
                        let entry = sessions.get(&session_id).ok_or(
                            RuntimeControlPlaneError::InvalidState {
                                state: RuntimeState::Destroyed,
                            },
                        )?;
                        if !entry.mutation_gate.same_gate(&mutation_gate)
                            || !Arc::ptr_eq(&entry.driver, &driver)
                            || entry.runtime_id != runtime_id
                        {
                            return Err(RuntimeControlPlaneError::Internal(
                                "direct Ingest runtime attachment changed before admission"
                                    .to_string(),
                            ));
                        }
                        let dsl_authority = Arc::clone(&entry.dsl_authority);
                        let (fence, generation, epoch) = {
                            let authority = dsl_authority
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            let state = authority.state();
                            (
                                state.active_fence_token,
                                state.active_runtime_generation,
                                state.active_runtime_epoch_id.clone(),
                            )
                        };
                        (
                            entry.wake_sender(),
                            entry.effect_sender(),
                            entry.boundary_handle(),
                            entry.live_attachment_id(),
                            dsl_authority,
                            fence,
                            generation,
                            epoch,
                            entry.publication_handle(),
                            Arc::clone(&entry.post_commit_hooks),
                        )
                    };
                    let hook_input =
                        crate::hook_observation::RuntimeInputHookFacts::from_input(&input);

                    // Use the canonical admission input id (the id the `Input`
                    // already carries, which admission reports back verbatim as
                    // `AcceptOutcome::Accepted { input_id }`) rather than minting a
                    // disconnected provisional UUID. This keeps the work id the DSL
                    // observes identical to the committed admission id.
                    let ingest_input = crate::meerkat_machine::dsl::MeerkatMachineInput::Ingest {
                        session_id: crate::meerkat_machine::dsl::SessionId::from_domain(
                            &session_id,
                        ),
                        runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                            &runtime_id,
                        ),
                        fence_token: active_fence_token.unwrap_or_default(),
                        generation: active_runtime_generation,
                        runtime_epoch_id: active_runtime_epoch_id,
                        work_id: crate::meerkat_machine::dsl::WorkId::from_domain(input.id()),
                        origin: crate::meerkat_machine::dsl::WorkOrigin::Ingest,
                    };
                    // On a machine-rejected Ingest, surface the TYPED lifecycle
                    // state when the session has a known projected runtime state
                    // (e.g. Retired/Stopped) — `InvalidState { state }` is the most
                    // typed cause. Only when there is NO projected state (an unbound
                    // session) do we surface the machine-owned DSL rejection reason
                    // verbatim, rather than fabricating `InvalidState { Destroyed }`
                    // from a defaulted projection (#56: do not re-author the cause as
                    // a wrong state, but do not degrade a known typed state either).
                    if let Err(reason) = self
                        .preview_session_dsl_input(&session_id, ingest_input.clone(), "Ingest")
                        .await
                    {
                        return match self.existing_session_runtime_state(&session_id).await {
                            Some(state) => {
                                crate::hook_observation::dispatch_runtime_input_error(
                                    &post_commit_hooks,
                                    &hook_input,
                                    &RuntimeDriverError::NotReady { state },
                                );
                                Err(RuntimeControlPlaneError::InvalidState { state })
                            }
                            None => {
                                crate::hook_observation::dispatch_runtime_input_error(
                                    &post_commit_hooks,
                                    &hook_input,
                                    &RuntimeDriverError::ValidationFailed {
                                        reason: reason.clone(),
                                    },
                                );
                                Err(RuntimeControlPlaneError::Internal(reason))
                            }
                        };
                    }
                    // Acquire process-owned execution before the first durable
                    // mutation. A committed admission must never be reported as
                    // failed because cleanup-runtime initialization came later.
                    let cleanup_spawner = MachineCleanupTaskSpawner::acquire()
                        .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
                    {
                        let drv = driver.lock().await;
                        drv.authenticate_work_with_credential(&input, &credential_custody)
                            .map_err(Self::control_plane_error_from_driver_error)?;
                    }
                    self.apply_session_dsl_input_with_dispatch_failure(
                        &session_id,
                        ingest_input,
                        "Ingest",
                        CommittedEffectDispatchFailure::PreserveCommittedDslState,
                    )
                    .await
                    .map_err(RuntimeControlPlaneError::Internal)?;

                    // Boundary availability selects the generated live-staging
                    // plan. Exact attachment/run authority is revalidated by the
                    // post-admission commit before any context is published.
                    let active_turn_boundary_available =
                        Self::active_turn_boundary_candidate_available(
                            &driver,
                            boundary_handle.is_some(),
                            attachment_id.is_some(),
                        )
                        .await;

                    let (
                        outcome,
                        signal,
                        cancel_plan,
                        mut fallback_wake,
                        stages_run_boundary,
                        accepted_input_id,
                    ) = {
                        let resolved = {
                            let drv = driver.lock().await;
                            drv.resolve_admission_with_active_turn_boundary(
                                &input,
                                active_turn_boundary_available,
                            )
                            .map_err(Self::control_plane_error_from_driver_error)?
                        };
                        let flags = resolved.coarse_flags();
                        let stages_run_boundary = resolved.stages_run_boundary();
                        let preview_result = {
                            let drv = driver.lock().await;
                            drv.preview_accept_resolved_input(input.clone(), &resolved)
                                .await
                                .map_err(Self::control_plane_error_from_driver_error)?
                        };

                        // Direct Ingest holds the registration gate across
                        // preview and commit. Keep the driver's proven
                        // duplicates, refuse fresh work before staging any
                        // acceptance, and require the proof again at write.
                        let resolved = if mutation_gate
                            .build_release_requires_replay(&input)
                            .map_err(Self::control_plane_error_from_driver_error)?
                        {
                            if matches!(preview_result, AcceptOutcome::Accepted { .. }) {
                                let state = driver.lock().await.runtime_state();
                                crate::hook_observation::dispatch_runtime_input_error(
                                    &post_commit_hooks,
                                    &hook_input,
                                    &RuntimeDriverError::BuildReleasePending { state },
                                );
                                return Err(RuntimeControlPlaneError::InvalidState { state });
                            }
                            resolved.with_admission_requirement(
                                crate::accept::AdmissionRequirement::ExistingOnly,
                            )
                        } else {
                            resolved
                        };
                        let (signal, cancel_plan, accepted_effects, fallback_wake) =
                            match &preview_result {
                                AcceptOutcome::Accepted { input_id, .. } => {
                                    let fallback_wake = AcceptedIngressFallbackWakeGuard::new(
                                        wake_tx.clone(),
                                        flags.request_immediate_processing
                                            || flags.interrupt_yielding
                                            || flags.wake_if_idle,
                                    );
                                    let staged = self
                                    .stage_session_dsl_transition(
                                        &session_id,
                                        crate::meerkat_machine::dsl::MeerkatMachineInput::AcceptWithCompletion {
                                            input_id: crate::meerkat_machine::dsl::InputId::from_domain(
                                                input_id,
                                            ),
                                            request_immediate_processing: flags.request_immediate_processing,
                                            interrupt_yielding: flags.interrupt_yielding,
                                            wake_if_idle: flags.wake_if_idle,
                                        },
                                        "AcceptWithCompletion(Ingest)",
                                    )
                                    .await
                                    .map_err(RuntimeControlPlaneError::Internal)?;
                                    let effects = staged.effects.clone();
                                    let signal = Self::post_admission_signal_from_effects(&effects);
                                    let runtime_effect =
                                    crate::effect::boundary_cancel_dispatch_optional_from_dsl_effects(
                                        &effects,
                                    )
                                    .map_err(RuntimeControlPlaneError::Internal)?;
                                    // Arm exact compensation synchronously after the
                                    // DSL stage, before routed-signal or driver awaits.
                                    let cancel_plan = runtime_effect
                                    .map(|dispatch| {
                                        let committed_state = staged.committed_snapshot.state();
                                        if dispatch.run_id().is_none() {
                                            return Err(RuntimeControlPlaneError::Internal(
                                                "AcceptWithCompletion(Ingest) emitted boundary cancel without an exact active run id"
                                                    .to_string(),
                                            ));
                                        }
                                        let dispatch_generation =
                                            committed_state.boundary_cancel_dispatch_generation;
                                        let pending_dispatch =
                                            PendingBoundaryCancelDispatchGuard::new(
                                                Arc::clone(&dsl_authority),
                                                dispatch_generation,
                                            );
                                        let effect_tx = effect_tx.clone().ok_or(
                                            RuntimeControlPlaneError::InvalidState {
                                                state: RuntimeState::Destroyed,
                                            },
                                        )?;
                                        let attachment_id = attachment_id.ok_or_else(|| {
                                            RuntimeControlPlaneError::Internal(
                                                "AcceptWithCompletion(Ingest) lost its exact runtime attachment"
                                                    .to_string(),
                                            )
                                        })?;
                                        Ok(RuntimeAcceptedBoundaryCancelPlan {
                                            witness: RuntimeEffectDispatchAttachmentWitness {
                                                mutation_gate: mutation_gate.clone(),
                                                driver: driver.clone(),
                                                dsl_authority: Arc::clone(&dsl_authority),
                                                attachment_id,
                                                effect_tx,
                                            },
                                            boundary_handle: boundary_handle.clone(),
                                            pending_dispatch,
                                            dispatch,
                                            dispatch_generation,
                                            dispatch_lifecycle_phase: committed_state.lifecycle_phase,
                                        })
                                    })
                                    .transpose()?;
                                    self.commit_session_dsl_transition(
                                        &session_id,
                                        staged,
                                        "AcceptWithCompletion(Ingest)",
                                    )
                                    .await
                                    .map_err(RuntimeControlPlaneError::Internal)?;
                                    if signal.should_wake() && wake_tx.is_none() {
                                        return Err(RuntimeControlPlaneError::InvalidState {
                                            state: RuntimeState::Destroyed,
                                        });
                                    }
                                    (signal, cancel_plan, Some(effects), fallback_wake)
                                }
                                AcceptOutcome::Deduplicated { .. }
                                | AcceptOutcome::Rejected { .. } => (
                                    crate::driver::ephemeral::PostAdmissionSignal::None,
                                    None,
                                    None,
                                    AcceptedIngressFallbackWakeGuard::new(None, false),
                                ),
                            };

                        let result = {
                            let mut drv = driver.lock().await;
                            let displaced_input = resolved.displaced_queued_input();
                            let result = drv
                                .accept_resolved_input_with_credential(
                                    input,
                                    resolved,
                                    &credential_custody,
                                )
                                .await
                                .map_err(Self::control_plane_error_from_driver_error)?;
                            Self::wake_displaced_input_observers(
                                &completions,
                                displaced_input,
                                &result,
                                &mut runless_terminal,
                            )
                            .await;
                            if !Self::accept_outcome_matches_preview(&preview_result, &result) {
                                return Err(RuntimeControlPlaneError::Internal(format!(
                                    "direct ingest admission preview diverged from committed outcome: preview={preview_result:?}, committed={result:?}"
                                )));
                            }
                            if let Some(effects) = accepted_effects.as_ref() {
                                drv.absorb_post_admission_effects(effects);
                            }
                            result
                        };
                        let accepted_input_id = match &result {
                            AcceptOutcome::Accepted { input_id, .. } => Some(input_id.clone()),
                            AcceptOutcome::Deduplicated { .. } | AcceptOutcome::Rejected { .. } => {
                                None
                            }
                        };
                        (
                            result,
                            signal,
                            cancel_plan,
                            fallback_wake,
                            stages_run_boundary,
                            accepted_input_id,
                        )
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
                                    &mutation_gate,
                                    &driver,
                                    input_id,
                                )
                                .await,
                            witness: RuntimeLiveBoundaryAttachmentWitness {
                                mutation_gate: mutation_gate.clone(),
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
                        let held_mutation_gate = gate_guard.take().ok_or_else(|| {
                            RuntimeControlPlaneError::Internal(
                                "AcceptWithCompletion(Ingest) lost its held session mutation gate before asynchronous boundary work"
                                    .to_string(),
                            )
                        })?;
                        self.spawn_accepted_ingress_boundary_work(
                            cleanup_spawner,
                            &session_id,
                            held_mutation_gate,
                            live_boundary_plan,
                            cancel_plan,
                            completions,
                            wake_tx,
                            signal.should_wake(),
                            fallback_wake,
                            runless_terminal,
                        );
                    } else {
                        fallback_wake.disarm();
                        drop(gate_guard.take());
                    }

                    Ok(MeerkatMachineCommandResult::AcceptOutcome(outcome))
                })
            }
            MeerkatMachineCommand::PublishEvent { event } => {
                crate::stack_relief::box_in_own_frame(|| async move {
                    let runtime_id = event.runtime_id.clone();
                    let session_id = self.resolve_session_id(&runtime_id).await?;
                    #[cfg(test)]
                    self.run_control_command_after_logical_lookup_test_hook(
                        ControlCommandLookupTestKind::PublishEvent,
                        &session_id,
                    )
                    .await;
                    let mutation_guard = self
                        .lock_current_durability_ready_session_mutation_gate(&session_id)
                        .await
                        .map_err(|error| match error {
                            RuntimeDriverError::NotReady {
                                state: RuntimeState::Destroyed,
                            } => RuntimeControlPlaneError::NotFound(runtime_id.clone()),
                            error => RuntimeControlPlaneError::StoreError(error.to_string()),
                        })?;
                    let MutationGuardedControlEntry { driver, .. } = self
                        .capture_current_control_entry_under_mutation_guard(
                            &runtime_id,
                            &session_id,
                            &mutation_guard,
                        )
                        .await?;

                    // PublishEvent is a logical-runtime command, not an
                    // attachment-originated event: whichever incarnation owns M
                    // is its target. Retaining that current M across both legs
                    // keeps the DSL transition and driver callback on one entry.
                    // DSL-first: stage PublishEvent before driver mutation.
                    // Classify the event into the typed RuntimeEventKind discriminant
                    // before consuming the event — the DSL carries the closed enum, not
                    // a Debug-derived discriminant string. Exhaustive match (RuntimeEvent
                    // is #[non_exhaustive] but defined in this crate, so a new variant is
                    // a compile error here rather than a silent fallthrough).
                    use crate::runtime_event::RuntimeEvent;
                    let event_kind = match &event.event {
                        RuntimeEvent::InputLifecycle(_) => {
                            crate::meerkat_machine::dsl::RuntimeEventKind::InputLifecycle
                        }
                        RuntimeEvent::RunLifecycle(_) => {
                            crate::meerkat_machine::dsl::RuntimeEventKind::RunLifecycle
                        }
                        RuntimeEvent::RuntimeStateChange(_) => {
                            crate::meerkat_machine::dsl::RuntimeEventKind::RuntimeStateChange
                        }
                        RuntimeEvent::Topology(_) => {
                            crate::meerkat_machine::dsl::RuntimeEventKind::Topology
                        }
                        RuntimeEvent::Projection(_) => {
                            crate::meerkat_machine::dsl::RuntimeEventKind::Projection
                        }
                    };
                    let previous_dsl_state = self
                        .stage_session_dsl_input(
                            &session_id,
                            crate::meerkat_machine::dsl::MeerkatMachineInput::PublishEvent {
                                kind: event_kind,
                            },
                            "PublishEvent",
                        )
                        .await
                        .map_err(RuntimeControlPlaneError::Internal)?;

                    let mut drv = driver.lock().await;
                    if let Err(err) = drv.as_driver_mut().on_runtime_event(event).await {
                        drop(drv);
                        self.restore_session_dsl_state(&session_id, previous_dsl_state)
                            .await;
                        return Err(RuntimeControlPlaneError::Internal(err.to_string()));
                    }
                    drop(drv);

                    Ok(MeerkatMachineCommandResult::Unit)
                })
            }
            MeerkatMachineCommand::Retire { runtime_id } => {
                crate::stack_relief::box_in_own_frame(|| async move {
                    let report = self.retire_runtime_control_plane(&runtime_id).await?;
                    Ok(MeerkatMachineCommandResult::RetireReport(report))
                })
            }
            MeerkatMachineCommand::Recycle { runtime_id } => {
                crate::stack_relief::box_in_own_frame(|| async move {
                    let session_id = self.resolve_session_id(&runtime_id).await?;
                    #[cfg(test)]
                    self.run_control_command_after_logical_lookup_test_hook(
                        ControlCommandLookupTestKind::Recycle,
                        &session_id,
                    )
                    .await;
                    let mutation_guard = self
                        .lock_current_durability_ready_session_mutation_gate(&session_id)
                        .await
                        .map_err(|error| match error {
                            RuntimeDriverError::NotReady {
                                state: RuntimeState::Destroyed,
                            } => RuntimeControlPlaneError::NotFound(runtime_id.clone()),
                            error => RuntimeControlPlaneError::StoreError(error.to_string()),
                        })?;
                    let MutationGuardedControlEntry {
                        driver,
                        completions,
                        wake_tx,
                        ..
                    } = self
                        .capture_current_control_entry_under_mutation_guard(
                            &runtime_id,
                            &session_id,
                            &mutation_guard,
                        )
                        .await?;

                    if let Err(refusal) = self
                        .apply_session_dsl_input(
                            &session_id,
                            crate::meerkat_machine::dsl::MeerkatMachineInput::Recycle,
                            "Recycle",
                        )
                        .await
                    {
                        // The machine decides: it takes no recycle while it
                        // holds a run marked resumable. This only words that
                        // refusal, naming the run, so the caller can act on
                        // it; the machine's own text follows. The run is
                        // named only when the machine itself says the mark is
                        // what it refuses for (it would take the recycle with
                        // the run released); every other failure keeps its
                        // own text.
                        let marked_run = {
                            let drv = driver.lock().await;
                            Self::recycle_refused_for_marked_run(
                                &drv.shared_dsl_authority(),
                                &refusal,
                            )
                        };
                        return Err(RuntimeControlPlaneError::Internal(match marked_run {
                            Some(run_id) => format!(
                                "recycle refused: run {run_id} is marked resumable; resume, \
                                 release or settle it before a recycle ({refusal})"
                            ),
                            None => refusal,
                        }));
                    }

                    let (transferred, active_after_recycle) = {
                        let mut drv = driver.lock().await;
                        let transferred = match machine_recycle_preserving_work(&mut drv).await {
                            Ok(transferred) => transferred,
                            Err(err) => {
                                drv.sync_control_projection_from_dsl_authority();
                                return Err(RuntimeControlPlaneError::Internal(err.to_string()));
                            }
                        };

                        let active_after_recycle = drv.as_driver().active_input_ids();
                        (transferred, active_after_recycle)
                    };

                    {
                        let pending_after: HashSet<InputId> =
                            active_after_recycle.into_iter().collect();
                        let mut comp = completions.lock().await;
                        comp.fail_not_pending_waiters(
                            |input_id| pending_after.contains(input_id),
                            crate::completion::CompletionWaitError::AuthorityUnavailable(
                                "recycled input no longer pending after preserve-work reconciliation"
                                    .to_string(),
                            ),
                        );
                    }

                    if let Some(ref tx) = wake_tx {
                        let _ = tx.try_send(());
                    }
                    Ok(MeerkatMachineCommandResult::RecycleReport(RecycleReport {
                        inputs_transferred: transferred,
                    }))
                })
            }
            MeerkatMachineCommand::Reset { runtime_id } => {
                crate::stack_relief::box_in_own_frame(|| async move {
                    // Resolve only the logical SessionId before M. The driver and
                    // completion handles are incarnation-local and must be
                    // captured after the durability-ready mutation gate has
                    // revalidated the exact current entry; otherwise an A -> B
                    // replacement while waiting can reset A's driver while
                    // applying B's DSL transition.
                    let (session_id, _, _, _) = self.lookup_entry(&runtime_id).await?;
                    // Bound before every M this reset takes, so that the
                    // inputs it abandons are told after M is released, even
                    // when their publication later fails.
                    let runless_terminal = self.runless_terminal_announcement();
                    loop {
                        let gate_guard = self
                            .lock_current_durability_ready_session_mutation_gate(&session_id)
                            .await
                            .map_err(|error| match error {
                                RuntimeDriverError::NotReady {
                                    state: RuntimeState::Destroyed,
                                } => RuntimeControlPlaneError::NotFound(runtime_id.clone()),
                                error => RuntimeControlPlaneError::StoreError(error.to_string()),
                            })?;
                        let (locked_session_id, driver, completions, _wake_tx) =
                            self.lookup_entry(&runtime_id).await?;
                        if locked_session_id != session_id {
                            return Err(RuntimeControlPlaneError::Internal(format!(
                                "runtime reset lookup changed logical session from {session_id} to {locked_session_id} while holding the current mutation gate"
                            )));
                        }
                        let (unclaimed, mutation_gate, publication_handle) = {
                            let sessions = self.sessions.read().await;
                            let entry = sessions.get(&session_id).ok_or_else(|| {
                                RuntimeControlPlaneError::NotFound(runtime_id.clone())
                            })?;
                            (
                                entry
                                    .materialization_claim_state
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                                    .is_unclaimed(),
                                entry.mutation_gate.clone(),
                                entry.publication_handle(),
                            )
                        };
                        if !unclaimed {
                            return Err(RuntimeControlPlaneError::Internal(format!(
                                "runtime reset for session {session_id} requires the exact prepared materialization lease while an actor/attachment claim is outstanding"
                            )));
                        }

                        if crate::control_plane::has_committed_runless_recovery_carrier(&driver)
                            .await
                            .map_err(|error| {
                                RuntimeControlPlaneError::Internal(error.to_string())
                            })?
                        {
                            let publication_handle = publication_handle.ok_or_else(|| {
                                RuntimeControlPlaneError::Internal(
                                    "runtime reset recovery has no exact terminal publication capability"
                                        .to_string(),
                                )
                            })?;
                            let (result_rx, start_tx) = self
                                .prepare_runless_terminal_publication_dispatch(
                                    &driver,
                                    &completions,
                                    &mutation_gate,
                                    publication_handle,
                                )
                                .map_err(|error| {
                                    RuntimeControlPlaneError::Internal(error.to_string())
                                })?;
                            drop(gate_guard);
                            if let Some(start_tx) = start_tx {
                                let _ = start_tx.send(());
                            }
                            self.await_runless_terminal_publication_dispatch(
                                &runtime_id,
                                result_rx,
                                None,
                            )
                            .await
                            .map_err(|error| {
                                RuntimeControlPlaneError::Internal(error.to_string())
                            })?;
                            continue;
                        }

                        // From here the reset changes the session: it runs in
                        // one task that owns M, the announcement and the
                        // handles it needs, so a caller dropped mid-await only
                        // detaches it, and the reset commits and publishes, or
                        // fails typed, as a whole.
                        let reset = MutationGuardedReset {
                            runtime_id: runtime_id.clone(),
                            session_id: session_id.clone(),
                            gate_guard,
                            driver,
                            completions,
                            mutation_gate,
                            publication_handle,
                        };
                        let machine = self.clone();
                        let reset = crate::tokio::spawn(async move {
                            let mut runless_terminal = runless_terminal;
                            machine
                                .realize_and_publish_reset(reset, &mut runless_terminal)
                                .await
                        });
                        let report = reset.await.map_err(|error| {
                            RuntimeControlPlaneError::Internal(format!(
                                "the runtime reset task ended before it answered: {error}"
                            ))
                        })??;
                        break Ok(MeerkatMachineCommandResult::ResetReport(report));
                    }
                })
            }
            MeerkatMachineCommand::Recover { runtime_id } => {
                crate::stack_relief::box_in_own_frame(|| async move {
                    let session_id = self.resolve_session_id(&runtime_id).await?;
                    #[cfg(test)]
                    self.run_control_command_after_logical_lookup_test_hook(
                        ControlCommandLookupTestKind::Recover,
                        &session_id,
                    )
                    .await;
                    let mutation_guard = self
                        .lock_current_control_live_session_mutation_gate(&runtime_id, &session_id)
                        .await?;
                    let MutationGuardedControlEntry {
                        driver,
                        completions,
                        wake_tx,
                        ..
                    } = self
                        .capture_current_control_entry_under_mutation_guard(
                            &runtime_id,
                            &session_id,
                            &mutation_guard,
                        )
                        .await?;

                    self.apply_session_dsl_input(
                        &session_id,
                        crate::meerkat_machine::dsl::MeerkatMachineInput::Recover,
                        "Recover",
                    )
                    .await
                    .map_err(RuntimeControlPlaneError::Internal)?;

                    let (report, active_after_recover) = {
                        let mut drv = driver.lock().await;
                        let report = match drv.as_driver_mut().recover().await {
                            Ok(report) => report,
                            Err(err) => {
                                drv.sync_control_projection_from_dsl_authority();
                                return Err(RuntimeControlPlaneError::Internal(err.to_string()));
                            }
                        };
                        let active_after_recover = drv.as_driver().active_input_ids();
                        (report, active_after_recover)
                    };

                    {
                        let pending_after: HashSet<InputId> =
                            active_after_recover.into_iter().collect();
                        let mut comp = completions.lock().await;
                        comp.fail_not_pending_waiters(
                            |input_id| pending_after.contains(input_id),
                            crate::completion::CompletionWaitError::AuthorityUnavailable(
                                "recovered input no longer pending after preserve-work reconciliation"
                                    .to_string(),
                            ),
                        );
                    }

                    if let Some(ref tx) = wake_tx {
                        let _ = tx.try_send(());
                    }
                    Ok(MeerkatMachineCommandResult::RecoveryReport(report))
                })
            }
            MeerkatMachineCommand::Destroy { runtime_id } => {
                crate::stack_relief::box_in_own_frame(|| async move {
                    let session_id = self.resolve_session_id(&runtime_id).await?;
                    #[cfg(test)]
                    self.run_control_command_after_logical_lookup_test_hook(
                        ControlCommandLookupTestKind::Destroy,
                        &session_id,
                    )
                    .await;
                    self.converge_pending_runless_terminals_before_control_mutation(
                        &runtime_id,
                        &session_id,
                    )
                    .await?;
                    // Bound before L and M so that it drops after both: the
                    // inputs this destroy abandons are told once both are
                    // released, even when a later step fails.
                    let runless_terminal = self.runless_terminal_announcement();
                    #[cfg(feature = "live")]
                    let live_lifecycle_lease = self
                        .acquire_member_live_disposal_lease(&session_id)
                        .await
                        .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
                    // Live lifecycle replacement takes L before M. Retain the
                    // exact current L while acquiring its matching M so a
                    // replacement cannot reopen between absence proof and the
                    // destroy commit.
                    #[cfg(feature = "live")]
                    let mutation_guard = self
                        .lock_session_mutation_gate_for_live_lifecycle_lease(
                            &session_id,
                            &live_lifecycle_lease,
                            SessionMutationGateWait::Live,
                        )
                        .await
                        .map_err(|required| {
                            RuntimeControlPlaneError::StoreError(
                                degraded_gate_wait_refusal(required).to_string(),
                            )
                        })?
                        .ok_or_else(|| RuntimeControlPlaneError::NotFound(runtime_id.clone()))?;
                    #[cfg(not(feature = "live"))]
                    let mutation_guard = self
                        .lock_current_control_live_session_mutation_gate(&runtime_id, &session_id)
                        .await?;
                    // From here the destroy changes the session: it runs in
                    // one task that owns M, the live lifecycle lease, the
                    // announcements and the handles it needs, spawned with no
                    // await since M was taken, so a caller dropped mid-await
                    // only detaches it, and the destroy commits and
                    // publishes, or fails typed, as a whole.
                    let destroyed_session_id = session_id.clone();
                    let destroy = MutationGuardedDestroy {
                        runtime_id,
                        session_id,
                        #[cfg(feature = "live")]
                        live_lifecycle_lease,
                        mutation_guard,
                    };
                    let machine = self.clone();
                    let destroy = crate::tokio::spawn(async move {
                        let mut runless_terminal = runless_terminal;
                        // Bound while the destroy holds M: the pass acts on
                        // the registration this destroy ends.
                        let mut peer_end_answers = machine
                            .owed_peer_end_answer_pass(&destroyed_session_id)
                            .await;
                        let outcome = machine
                            .realize_and_publish_destroy(
                                destroy,
                                &mut runless_terminal,
                                &mut peer_end_answers,
                            )
                            .await;
                        // M and the lease are released. The destroy ended
                        // the session for the peer records the machine held
                        // marked: what it made owed is sent now, by this
                        // task and not by the destroy's caller, also when a
                        // step after the destroy's commit failed. A destroy
                        // whose commit did not land owes no pass.
                        runless_terminal.release();
                        peer_end_answers.release().await;
                        outcome
                    });
                    let report = destroy.await.map_err(|error| {
                        RuntimeControlPlaneError::Internal(format!(
                            "the runtime destroy task ended before it answered: {error}"
                        ))
                    })??;
                    Ok(MeerkatMachineCommandResult::DestroyReport(report))
                })
            }
            MeerkatMachineCommand::RuntimeState { runtime_id } => {
                crate::stack_relief::box_in_own_frame(|| async move {
                    let session_id = self.resolve_session_id(&runtime_id).await?;
                    let state = self
                        .existing_session_visible_runtime_state(&session_id)
                        .await
                        .ok_or(RuntimeControlPlaneError::NotFound(runtime_id))?;
                    Ok(MeerkatMachineCommandResult::RuntimeState(state))
                })
            }
            MeerkatMachineCommand::ResolvedSessionLlmCapabilities { session_id } => {
                crate::stack_relief::box_in_own_frame(|| async move {
                    let sessions = self.sessions.read().await;
                    let entry = sessions.get(&session_id).ok_or_else(|| {
                        RuntimeControlPlaneError::NotFound(Self::logical_runtime_id(&session_id))
                    })?;
                    let (status, surface) = {
                        let authority = entry
                            .dsl_authority
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let state = authority.state();
                        (
                            state.current_session_capability_surface_status,
                            state.current_session_capability_surface,
                        )
                    };
                    let capabilities = match status {
                        crate::meerkat_machine::dsl::SessionLlmCapabilitySurfaceStatus::Resolved => {
                            surface.map(SessionLlmCapabilitySurface::from)
                        }
                        crate::meerkat_machine::dsl::SessionLlmCapabilitySurfaceStatus::Unresolved => {
                            None
                        }
                    };
                    Ok(MeerkatMachineCommandResult::ResolvedSessionLlmCapabilities(
                        capabilities,
                    ))
                })
            }
            MeerkatMachineCommand::ConfigureModelRoutingBaseline {
                session_id,
                baseline_model,
                realtime_capable,
            } => crate::stack_relief::box_in_own_frame(|| async move {
                let _mutation_guard = self
                    .lock_current_control_durability_ready_session_mutation_gate(&session_id)
                    .await?;
                self.apply_session_dsl_input(
                    &session_id,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::SetModelRoutingBaseline {
                        baseline_model: baseline_model.to_string(),
                        realtime_capable,
                    },
                    "SetModelRoutingBaseline",
                )
                .await
                .map_err(RuntimeControlPlaneError::Internal)?;
                Ok(MeerkatMachineCommandResult::Unit)
            }),
            MeerkatMachineCommand::SessionModelRoutingStatus { session_id } => {
                crate::stack_relief::box_in_own_frame(|| async move {
                    let sessions = self.sessions.read().await;
                    let entry = sessions.get(&session_id).ok_or_else(|| {
                        RuntimeControlPlaneError::NotFound(Self::logical_runtime_id(&session_id))
                    })?;
                    let authority = entry
                        .dsl_authority
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    Ok(MeerkatMachineCommandResult::SessionModelRoutingStatus(
                        project_model_routing_status(authority.state()),
                    ))
                })
            }
            MeerkatMachineCommand::RequestSwitchTurn {
                session_id,
                request,
            } => crate::stack_relief::box_in_own_frame(|| async move {
                // A recorded denial is the request's answer: it is read
                // before anything looks at the target, so a retry of a
                // denied request builds no client and cannot fail on a
                // target that cannot be looked at now.
                if let Some(denied) = self
                    .recorded_switch_turn_result(&session_id, request.request_id)
                    .await?
                {
                    return Ok(MeerkatMachineCommandResult::SwitchTurnControlResult(denied));
                }
                let target_carries_transcript = self
                    .switch_target_carries_session_transcript(
                        &session_id,
                        request.intent.target_model.as_str(),
                    )
                    .await
                    .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
                // A target that cannot carry the transcript is denied for
                // that; nothing is built for it. One that can is looked at
                // once for the level the session holds. A look that fails is
                // the caller's error: nothing is staged and no denial is
                // recorded, so a retry can succeed.
                let evidence = if target_carries_transcript {
                    self.inspect_direct_switch_target(
                        &session_id,
                        request.request_id,
                        request.intent.target_model.as_str(),
                    )
                    .await
                    .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?
                } else {
                    SwitchTargetEvidence::not_inspected()
                };
                Ok(MeerkatMachineCommandResult::SwitchTurnControlResult(
                    self.apply_switch_turn_request(
                        &session_id,
                        *request,
                        target_carries_transcript,
                        evidence,
                    )
                    .await?,
                ))
            }),
            MeerkatMachineCommand::AdmitModelRoutingAssistantTurn { session_id } => {
                crate::stack_relief::box_in_own_frame(|| async move {
                    let _mutation_guard = self
                        .lock_current_control_durability_ready_session_mutation_gate(&session_id)
                        .await?;
                    self.apply_session_dsl_input(
                        &session_id,
                        crate::meerkat_machine::dsl::MeerkatMachineInput::AdmitModelRoutingAssistantTurn,
                        "AdmitModelRoutingAssistantTurn",
                    )
                    .await
                    .map_err(RuntimeControlPlaneError::Internal)?;
                    Ok(MeerkatMachineCommandResult::Unit)
                })
            }
            MeerkatMachineCommand::BeginImageOperation {
                session_id,
                request,
            } => crate::stack_relief::box_in_own_frame(|| async move {
                let _mutation_guard = self
                    .lock_current_control_durability_ready_session_mutation_gate(&session_id)
                    .await?;
                let request = *request;
                let operation_key = image_operation_key(request.operation_id);
                self.apply_session_dsl_input(
                        &session_id,
                        crate::meerkat_machine::dsl::MeerkatMachineInput::BeginImageOperation {
                            operation_id: operation_key.clone(),
                            target_model: request.target_model.to_string(),
                            target_realtime_capable: request.target_realtime.target_realtime_capable,
                            requires_approval: !matches!(
                                request.approval,
                                crate::meerkat_machine_types::ModelRoutingApprovalDisposition::NotRequired
                            ),
                            approval_available: !matches!(
                                request.approval,
                                crate::meerkat_machine_types::ModelRoutingApprovalDisposition::RequiredButUnavailable
                            ),
                            approval_denied: matches!(
                                request.approval,
                                crate::meerkat_machine_types::ModelRoutingApprovalDisposition::DeniedByUser
                            ),
                            approval_reason: request.approval_reason.map(routing_image_approval_reason),
                            realtime_detach_allowed: request.target_realtime.allow_realtime_detach,
                            requires_scoped_override: request.requires_scoped_override,
                        },
                        "BeginImageOperation",
                    )
                    .await
                    .map_err(RuntimeControlPlaneError::Internal)?;
                let status_state = self.session_dsl_state(&session_id).await?;
                if let Some(reason) = status_state
                    .model_routing_image_denials
                    .get(&operation_key)
                    .copied()
                {
                    let reason = image_denial_from_routing(
                        reason,
                        status_state
                            .model_routing_image_approval_reasons
                            .get(&operation_key)
                            .copied(),
                    )
                    .map_err(RuntimeControlPlaneError::Internal)?;
                    return Ok(MeerkatMachineCommandResult::ImageOperationRoutingResult(
                        crate::meerkat_machine_types::ImageOperationRoutingResult::Denied {
                            operation_id: request.operation_id,
                            reason,
                        },
                    ));
                }
                Ok(MeerkatMachineCommandResult::ImageOperationRoutingResult(
                    crate::meerkat_machine_types::ImageOperationRoutingResult::Accepted {
                        operation_id: request.operation_id,
                        phase: meerkat_core::image_generation::ImageOperationPhase::PlanResolved,
                    },
                ))
            }),
            MeerkatMachineCommand::DenyImageOperationPlan {
                session_id,
                operation_id,
                reason,
            } => crate::stack_relief::box_in_own_frame(|| async move {
                let _mutation_guard = self
                    .lock_current_control_durability_ready_session_mutation_gate(&session_id)
                    .await?;
                let operation_key = image_operation_key(operation_id);
                let expected_reason = routing_image_plan_denial(&reason);
                let terminal =
                    meerkat_core::image_generation::ImageOperationTerminalClass::Denied {
                        reason: reason.clone(),
                    };
                self.apply_session_dsl_input(
                    &session_id,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::DenyImageOperationPlan {
                        operation_id: operation_key.clone(),
                        reason: expected_reason,
                        terminal_payload: serde_json::to_string(&terminal).map_err(|err| {
                            RuntimeControlPlaneError::Internal(format!(
                                "failed to serialize image operation planner denial: {err}"
                            ))
                        })?,
                    },
                    "DenyImageOperationPlan",
                )
                .await
                .map_err(RuntimeControlPlaneError::Internal)?;
                let state = self.session_dsl_state(&session_id).await?;
                let machine_phase = state
                        .model_routing_image_operation_phases
                        .get(&operation_key)
                        .copied()
                        .ok_or_else(|| {
                            RuntimeControlPlaneError::Internal(format!(
                                "image operation planner denial missing machine phase for {operation_key}"
                            ))
                        })?;
                if machine_phase != super::dsl::RoutingImageOperationPhase::Terminal {
                    return Err(RuntimeControlPlaneError::Internal(format!(
                        "image operation planner denial did not terminalize {operation_key}: {machine_phase:?}"
                    )));
                }
                let machine_terminal = state
                        .model_routing_image_terminals
                        .get(&operation_key)
                        .copied()
                        .ok_or_else(|| {
                            RuntimeControlPlaneError::Internal(format!(
                                "image operation planner denial missing machine terminal for {operation_key}"
                            ))
                        })?;
                if machine_terminal != super::dsl::RoutingImageTerminal::Denied {
                    return Err(RuntimeControlPlaneError::Internal(format!(
                        "image operation planner denial recorded non-denied terminal for {operation_key}: {machine_terminal:?}"
                    )));
                }
                let machine_reason = state
                        .model_routing_image_plan_denials
                        .get(&operation_key)
                        .copied()
                        .ok_or_else(|| {
                            RuntimeControlPlaneError::Internal(format!(
                                "image operation planner denial missing machine denial reason for {operation_key}"
                            ))
                        })?;
                if machine_reason != expected_reason {
                    return Err(RuntimeControlPlaneError::Internal(format!(
                        "image operation planner denial reason drift for {operation_key}: {machine_reason:?}"
                    )));
                }
                let terminal_payload = state
                        .model_routing_image_terminal_payloads
                        .get(&operation_key)
                        .ok_or_else(|| {
                            RuntimeControlPlaneError::Internal(format!(
                                "image operation planner denial missing machine terminal payload for {operation_key}"
                            ))
                        })?;
                let terminal = serde_json::from_str(terminal_payload).map_err(|err| {
                        RuntimeControlPlaneError::Internal(format!(
                            "image operation planner denial machine terminal payload is invalid for {operation_key}: {err}"
                        ))
                    })?;
                Ok(MeerkatMachineCommandResult::ImageOperationPhase(
                    meerkat_core::image_generation::ImageOperationPhase::Terminal { terminal },
                ))
            }),
            MeerkatMachineCommand::ActivateImageOperationOverride {
                session_id,
                operation_id,
            } => crate::stack_relief::box_in_own_frame(|| async move {
                let _mutation_guard = self
                    .lock_current_control_durability_ready_session_mutation_gate(&session_id)
                    .await?;
                let operation_key = image_operation_key(operation_id);
                let state = self.session_dsl_state(&session_id).await?;
                let target_model = state
                    .model_routing_image_operation_target_models
                    .get(&operation_key)
                    .cloned()
                    .ok_or_else(|| {
                        RuntimeControlPlaneError::Internal(format!(
                            "image operation {operation_key} is not plan-resolved"
                        ))
                    })?;
                let target_realtime_capable = state
                    .model_routing_image_operation_realtime
                    .get(&operation_key)
                    .copied()
                    .ok_or_else(|| {
                        RuntimeControlPlaneError::Internal(format!(
                            "image operation {operation_key} is missing realtime routing facts"
                        ))
                    })?;
                self.apply_session_dsl_input(
                        &session_id,
                        crate::meerkat_machine::dsl::MeerkatMachineInput::ActivateImageOperationOverride {
                            operation_id: operation_key,
                            target_model,
                            target_realtime_capable,
                        },
                        "ActivateImageOperationOverride",
                    )
                    .await
                    .map_err(RuntimeControlPlaneError::Internal)?;
                Ok(MeerkatMachineCommandResult::ImageOperationPhase(
                    meerkat_core::image_generation::ImageOperationPhase::ScopedOverrideActive,
                ))
            }),
            MeerkatMachineCommand::ClassifyImageOperationTerminal {
                session_id,
                operation_id,
                observation,
                provider_text,
            } => crate::stack_relief::box_in_own_frame(|| async move {
                let _mutation_guard = self
                    .lock_current_control_durability_ready_session_mutation_gate(&session_id)
                    .await?;
                let operation_key = image_operation_key(operation_id);
                let (observation, http_status_code, error_code) =
                    routing_image_terminal_observation(&observation);
                let provider_text_disposition = routing_provider_text_disposition(&provider_text)
                    .map_err(RuntimeControlPlaneError::Internal)?;
                let (_, effects) = self
                        .apply_session_dsl_input(
                            &session_id,
                            crate::meerkat_machine::dsl::MeerkatMachineInput::ClassifyImageOperationTerminal {
                                operation_id: operation_key.clone(),
                                observation,
                                http_status_code,
                                error_code,
                                provider_text: provider_text_disposition,
                            },
                            "ClassifyImageOperationTerminal",
                        )
                        .await
                        .map_err(RuntimeControlPlaneError::Internal)?;
                let (terminal, effect_provider_text) = effects
                        .as_slice()
                        .iter()
                        .find_map(|effect| match effect {
                            crate::meerkat_machine::dsl::MeerkatMachineEffect::ImageOperationTerminalClassified {
                                operation_id: effect_operation_id,
                                terminal,
                                provider_text,
                            } if effect_operation_id == &operation_key => Some((*terminal, *provider_text)),
                            _ => None,
                        })
                        .ok_or_else(|| {
                            RuntimeControlPlaneError::Internal(format!(
                                "image operation terminal classification emitted no authority effect for {operation_key}"
                            ))
                        })?;
                if effect_provider_text != provider_text_disposition {
                    return Err(RuntimeControlPlaneError::Internal(format!(
                        "image operation terminal classification provider-text drift for {operation_key}: input={provider_text_disposition:?}, effect={effect_provider_text:?}"
                    )));
                }
                let terminal = image_terminal_from_classification(terminal, &provider_text)
                    .map_err(RuntimeControlPlaneError::Internal)?;
                Ok(MeerkatMachineCommandResult::ImageOperationTerminalClass(
                    terminal,
                ))
            }),
            MeerkatMachineCommand::CompleteImageOperation {
                session_id,
                operation_id,
                terminal,
            } => crate::stack_relief::box_in_own_frame(|| async move {
                let _mutation_guard = self
                    .lock_current_control_durability_ready_session_mutation_gate(&session_id)
                    .await?;
                let operation_key = image_operation_key(operation_id);
                self.apply_session_dsl_input(
                    &session_id,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::CompleteImageOperation {
                        operation_id: operation_key.clone(),
                        terminal: routing_image_terminal(terminal.clone()),
                        terminal_payload: serde_json::to_string(&terminal).map_err(|err| {
                            RuntimeControlPlaneError::Internal(format!(
                                "failed to serialize image operation terminal: {err}"
                            ))
                        })?,
                    },
                    "CompleteImageOperation",
                )
                .await
                .map_err(RuntimeControlPlaneError::Internal)?;
                let state = self.session_dsl_state(&session_id).await?;
                let phase = if state
                    .model_routing_image_operation_phases
                    .get(&operation_key)
                    .is_some_and(|phase| {
                        matches!(
                            phase,
                            crate::meerkat_machine::dsl::RoutingImageOperationPhase::Terminal
                        )
                    }) {
                    meerkat_core::image_generation::ImageOperationPhase::Terminal { terminal }
                } else {
                    meerkat_core::image_generation::ImageOperationPhase::RestoringScopedOverride
                };
                Ok(MeerkatMachineCommandResult::ImageOperationPhase(phase))
            }),
            MeerkatMachineCommand::RestoreImageOperationOverride {
                session_id,
                operation_id,
            } => crate::stack_relief::box_in_own_frame(|| async move {
                let _mutation_guard = self
                    .lock_current_control_durability_ready_session_mutation_gate(&session_id)
                    .await?;
                let operation_key = image_operation_key(operation_id);
                let state = self.session_dsl_state(&session_id).await?;
                let operation_phase = state
                    .model_routing_image_operation_phases
                    .get(&operation_key)
                    .copied()
                    .ok_or_else(|| {
                        RuntimeControlPlaneError::Internal(format!(
                            "image operation restore missing machine phase for {operation_key}"
                        ))
                    })?;
                if operation_phase
                    != super::dsl::RoutingImageOperationPhase::RestoringScopedOverride
                {
                    return Err(RuntimeControlPlaneError::Internal(format!(
                        "image operation restore requires machine restoring phase for {operation_key}: {operation_phase:?}"
                    )));
                }
                let machine_terminal = state
                    .model_routing_image_terminals
                    .get(&operation_key)
                    .copied()
                    .ok_or_else(|| {
                        RuntimeControlPlaneError::Internal(format!(
                            "image operation restore missing machine terminal for {operation_key}"
                        ))
                    })?;
                let terminal_payload = state
                        .model_routing_image_terminal_payloads
                        .get(&operation_key)
                        .ok_or_else(|| {
                            RuntimeControlPlaneError::Internal(format!(
                                "image operation restore missing machine terminal payload for {operation_key}"
                            ))
                        })?;
                let terminal: meerkat_core::image_generation::ImageOperationTerminalClass =
                        serde_json::from_str(terminal_payload).map_err(|err| {
                            RuntimeControlPlaneError::Internal(format!(
                                "image operation restore machine terminal payload is invalid for {operation_key}: {err}"
                            ))
                        })?;
                let payload_terminal = routing_image_terminal(terminal.clone());
                if payload_terminal != machine_terminal {
                    return Err(RuntimeControlPlaneError::Internal(format!(
                        "image operation restore terminal payload disagrees with machine terminal for {operation_key}: payload={payload_terminal:?}, machine={machine_terminal:?}"
                    )));
                }
                self.apply_session_dsl_input(
                        &session_id,
                        crate::meerkat_machine::dsl::MeerkatMachineInput::RestoreImageOperationOverride {
                            operation_id: operation_key.clone(),
                        },
                        "RestoreImageOperationOverride",
                    )
                    .await
                    .map_err(RuntimeControlPlaneError::Internal)?;
                let restored_state = self.session_dsl_state(&session_id).await?;
                let restored_phase = restored_state
                        .model_routing_image_operation_phases
                        .get(&operation_key)
                        .copied()
                        .ok_or_else(|| {
                            RuntimeControlPlaneError::Internal(format!(
                                "image operation restore missing terminal machine phase for {operation_key}"
                            ))
                        })?;
                if restored_phase != super::dsl::RoutingImageOperationPhase::Terminal {
                    return Err(RuntimeControlPlaneError::Internal(format!(
                        "image operation restore did not terminalize {operation_key}: {restored_phase:?}"
                    )));
                }
                Ok(MeerkatMachineCommandResult::ImageOperationPhase(
                    meerkat_core::image_generation::ImageOperationPhase::Terminal { terminal },
                ))
            }),
            MeerkatMachineCommand::RealizeCommittedModelRoutingHandoff {
                session_id,
                handoff,
            } => crate::stack_relief::box_in_own_frame(|| async move {
                let realization = self
                    .realize_committed_model_routing_handoff_inner(&session_id, *handoff)
                    .await?;
                Ok(MeerkatMachineCommandResult::ModelRoutingHandoffRealization(
                    Box::new(realization),
                ))
            }),
            MeerkatMachineCommand::LoadBoundaryReceipt {
                runtime_id,
                run_id,
                sequence,
            } => crate::stack_relief::box_in_own_frame(|| async move {
                let _session_id = self.resolve_session_id(&runtime_id).await?;
                let receipt = match &self.store {
                    Some(store) => super::driver::load_boundary_receipt_for_runtime(
                        store.as_ref(),
                        &runtime_id,
                        &run_id,
                        sequence,
                    )
                    .await
                    .map_err(|e| RuntimeControlPlaneError::StoreError(e.to_string()))?,
                    None => None,
                };
                Ok(MeerkatMachineCommandResult::BoundaryReceipt(receipt))
            }),
            _ => unreachable!("non-control command routed to control handler"),
        };
        arm.await
    }
}

impl MeerkatMachine {
    /// The recorded answer to a switch-turn request whose id holds a denial
    /// in generated state, read under the session's mutation gate; `None`
    /// when the id holds none.
    ///
    /// A denial is permanent under its id, so every road reads it before it
    /// waits for the host or looks at the target: a retry of a denied
    /// request builds no client, and a target that cannot be looked at now
    /// cannot replace the answer. The apply reads it again under its own
    /// gate.
    pub(super) async fn recorded_switch_turn_result(
        &self,
        session_id: &SessionId,
        request_id: meerkat_core::image_generation::SwitchTurnRequestId,
    ) -> Result<
        Option<meerkat_core::image_generation::SwitchTurnControlResult>,
        RuntimeControlPlaneError,
    > {
        let _mutation_guard = self
            .lock_current_control_durability_ready_session_mutation_gate(session_id)
            .await?;
        let recorded = self.session_dsl_state(session_id).await?;
        recorded_switch_turn_denial(&recorded, &switch_request_key(request_id), request_id)
    }

    /// The complete switch-turn chain, with no boundary acquisition of its own.
    ///
    /// This is the single body behind both entry points. The public
    /// `SessionServiceRuntimeExt::request_switch_turn` acquires the
    /// turn-finalization boundary and then reaches this through the command
    /// router; the pre-dequeue realization seam already holds that boundary and
    /// calls it directly. Extracting it was the point: a second copy of this
    /// sequence would be a second place for the until-changed reconfigure
    /// ordering to drift.
    ///
    /// `target_carries_transcript` is the host's fact that the target can
    /// carry the session's transcript as it stands
    /// ([`SessionLlmReconfigureHost::switch_target_carries_session_transcript`]);
    /// generated authority denies a switch onto a target that cannot.
    ///
    /// `evidence` is what the caller found when it looked at the target for
    /// the reasoning effort level the session holds
    /// ([`SwitchTargetEvidence`]); generated authority denies a switch onto
    /// a target that refuses the level, and admits nothing on evidence taken
    /// on an identity the session no longer holds.
    async fn apply_switch_turn_request(
        &self,
        session_id: &SessionId,
        request: crate::meerkat_machine_types::SwitchTurnRequest,
        target_carries_transcript: bool,
        evidence: SwitchTargetEvidence,
    ) -> Result<meerkat_core::image_generation::SwitchTurnControlResult, RuntimeControlPlaneError>
    {
        let mut _mutation_guard = Some(
            self.lock_current_control_durability_ready_session_mutation_gate(session_id)
                .await?,
        );
        let request_key = switch_request_key(request.request_id);
        // A denied request stays denied: generated authority stages nothing
        // under an id that holds a denial, so a retry is answered with the
        // recorded denial and applies nothing. A pending switch's id never
        // holds a denial, so the retry that finishes a pending switch goes on.
        let recorded = self.session_dsl_state(session_id).await?;
        if let Some(denied) =
            recorded_switch_turn_denial(&recorded, &request_key, request.request_id)?
        {
            return Ok(denied);
        }
        match &request.intent.duration {
            meerkat_core::image_generation::SwitchTurnDuration::Finite { duration } => {
                self.apply_session_dsl_input(
                    session_id,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::RequestFiniteSwitchTurn {
                        request_id: request_key.clone(),
                        target_model: request.intent.target_model.to_string(),
                        turns: finite_turn_count(*duration),
                        target_realtime_capable: request.target_realtime.target_realtime_capable,
                        requires_approval: !matches!(
                            request.approval,
                            crate::meerkat_machine_types::ModelRoutingApprovalDisposition::NotRequired
                        ),
                        approval_available: !matches!(
                            request.approval,
                            crate::meerkat_machine_types::ModelRoutingApprovalDisposition::RequiredButUnavailable
                        ),
                        approval_denied: matches!(
                            request.approval,
                            crate::meerkat_machine_types::ModelRoutingApprovalDisposition::DeniedByUser
                        ),
                        approval_reason: request
                            .approval_reason
                            .map(routing_switch_approval_reason),
                        realtime_detach_allowed: request.target_realtime.allow_realtime_detach,
                        target_carries_transcript,
                        target_reasoning_effort: evidence.verdict,
                        inspected_current_identity: evidence.inspected_identity.clone(),
                    },
                    "RequestSwitchTurn",
                )
                .await
                .map_err(RuntimeControlPlaneError::Internal)?;
            }
            meerkat_core::image_generation::SwitchTurnDuration::UntilChanged => {
                self.apply_session_dsl_input(
                    session_id,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::RequestUntilChangedSwitchTurn {
                        request_id: request_key.clone(),
                        target_model: request.intent.target_model.to_string(),
                        target_realtime_capable: request.target_realtime.target_realtime_capable,
                        requires_approval: !matches!(
                            request.approval,
                            crate::meerkat_machine_types::ModelRoutingApprovalDisposition::NotRequired
                        ),
                        approval_available: !matches!(
                            request.approval,
                            crate::meerkat_machine_types::ModelRoutingApprovalDisposition::RequiredButUnavailable
                        ),
                        approval_denied: matches!(
                            request.approval,
                            crate::meerkat_machine_types::ModelRoutingApprovalDisposition::DeniedByUser
                        ),
                        approval_reason: request
                            .approval_reason
                            .map(routing_switch_approval_reason),
                        realtime_detach_allowed: request.target_realtime.allow_realtime_detach,
                        target_carries_transcript,
                        target_reasoning_effort: evidence.verdict,
                        inspected_current_identity: evidence.inspected_identity.clone(),
                    },
                    "RequestSwitchTurn",
                )
                .await
                .map_err(RuntimeControlPlaneError::Internal)?;
                let status_state = self.session_dsl_state(session_id).await?;
                if !status_state
                    .model_routing_switch_denials
                    .contains_key(&request_key)
                {
                    let reconfigure = match self
                        .prepare_reconfigure_session_llm_command(
                            session_id,
                            crate::meerkat_machine_types::SessionLlmReconfigureRequest {
                                model: Some(request.intent.target_model.to_string()),
                                provider: None,
                                self_hosted_server_id: None,
                                provider_params: None,
                                auth_binding: None,
                                reasoning_effort: None,
                            },
                        )
                        .await
                    {
                        Ok(command) => command,
                        Err(err) => {
                            self.withdraw_failed_until_changed_switch(session_id, &request_key)
                                .await;
                            return Err(RuntimeControlPlaneError::Internal(err.to_string()));
                        }
                    };
                    // The reconfigure command takes the session mutation gate
                    // itself, so it is released here. Inputs other callers
                    // commit meanwhile are theirs: a failed reconfigure
                    // withdraws only this request.
                    drop(_mutation_guard.take());
                    #[cfg(test)]
                    {
                        let hold = self
                            .test_switch_turn_reconfigure_gap_hold
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .take();
                        if let Some((entered, release)) = hold {
                            let _ = entered.send(());
                            let _ = release.await;
                        }
                    }
                    let reconfigure_result =
                        Box::pin(self.execute_meerkat_machine_session_command(reconfigure)).await;
                    #[cfg(test)]
                    {
                        let hold = self
                            .test_switch_turn_post_reconfigure_hold
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .take();
                        if let Some((entered, release)) = hold {
                            let _ = entered.send(());
                            let _ = release.await;
                        }
                    }
                    let relocked = self
                        .lock_current_control_durability_ready_session_mutation_gate(session_id)
                        .await;
                    if let Err(err) = reconfigure_result {
                        // The caller gets the reconfigure's own error. A gate
                        // refusal means the session is gone or no longer
                        // durability-ready: nothing is withdrawn then, and the
                        // refusal does not replace that error.
                        match relocked {
                            Ok(guard) => {
                                _mutation_guard = Some(guard);
                                self.withdraw_failed_until_changed_switch(session_id, &request_key)
                                    .await;
                            }
                            Err(refusal) => tracing::debug!(
                                session_id = %session_id,
                                request_id = %request_key,
                                reason = %refusal,
                                "no session gate after a failed switch-turn; nothing withdrawn"
                            ),
                        }
                        return Err(RuntimeControlPlaneError::Internal(err.to_string()));
                    }
                    _mutation_guard = Some(relocked?);
                    // The completion records the applied target as the
                    // routing baseline, in every phase the session can reach
                    // in the gap (a stop or a retirement included).
                    self.apply_session_dsl_input(
                        session_id,
                        crate::meerkat_machine::dsl::MeerkatMachineInput::CompleteUntilChangedSwitchTurnReconfigure {
                            request_id: request_key.clone(),
                        },
                        "CompleteUntilChangedSwitchTurnReconfigure",
                    )
                    .await
                    .map_err(RuntimeControlPlaneError::Internal)?;
                }
            }
        }

        let status_state = self.session_dsl_state(session_id).await?;
        if let Some(denied) =
            recorded_switch_turn_denial(&status_state, &request_key, request.request_id)?
        {
            return Ok(denied);
        }

        Ok(
            meerkat_core::image_generation::SwitchTurnControlResult::Applied {
                request_id: request.request_id,
                target_model: request.intent.target_model,
                duration: request.intent.duration,
            },
        )
    }

    /// Withdraw an until-changed switch-turn whose reconfigure failed.
    ///
    /// The switch-turn releases the session mutation gate while its
    /// reconfigure runs, so generated state may hold facts other callers
    /// committed meanwhile (an admitted input, a run, a lifecycle change).
    /// Restoring the state read before the request would erase them, so the
    /// machine's abort arm withdraws only what the accepted request staged.
    /// A stop or a retirement in the gap keeps the staged request, and the
    /// arm withdraws it in those phases too. A refusal means the session is
    /// gone or the request is no longer the pending switch (a concurrent
    /// call with the same id settled it): there is nothing of this request
    /// to withdraw. The refusal is not retried and does not replace the
    /// reconfigure's own error, which the caller reports.
    async fn withdraw_failed_until_changed_switch(
        &self,
        session_id: &SessionId,
        request_key: &str,
    ) {
        if let Err(reason) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AbortUntilChangedSwitchTurnReconfigure {
                    request_id: request_key.to_owned(),
                },
                "AbortUntilChangedSwitchTurnReconfigure",
            )
            .await
        {
            tracing::debug!(
                session_id = %session_id,
                request_id = %request_key,
                reason = %reason,
                "a failed until-changed switch-turn has nothing to withdraw"
            );
        }
    }

    /// Whether the exact originating run left a committed boundary receipt.
    ///
    /// This is the gate that makes a handoff actionable. A committed request
    /// record alone is not enough: the record and the runtime boundary commit
    /// are written by different owners, and only the receipt proves the run
    /// that authored the request actually landed.
    async fn originating_run_boundary_committed(
        &self,
        session_id: &SessionId,
        run_id: &RunId,
    ) -> Result<bool, RuntimeControlPlaneError> {
        let Some(store) = self.store.as_ref() else {
            // No RuntimeStore means no boundary receipts exist at all for this
            // runtime, so nothing can ever be proven. Refuse rather than
            // inventing evidence.
            return Ok(false);
        };
        let runtime_id = Self::logical_runtime_id(session_id);
        let receipts = store
            .load_committed_boundary_receipts(&runtime_id, run_id)
            .await
            .map_err(|error| RuntimeControlPlaneError::StoreError(error.to_string()))?;
        Ok(!receipts.is_empty())
    }

    /// Import each exact committed fact, then ask generated authority to
    /// archive it.
    ///
    /// Import comes first and is fail-closed: the durable log is the source of
    /// the request identity, its originating run, and its target, so a machine
    /// that disagrees with any of the three is corruption rather than a
    /// convergence case. A request no runtime ever imported is exactly the one
    /// an archive must terminalize, which is why import is admissible while
    /// retired.
    ///
    /// This helper is deliberately reachable only from the archive-lease
    /// realization after its durable Retired commit. Exposing it through the
    /// ordinary runtime adapter would be a forgeable archive capability: a
    /// caller could create generated `Archived` state without inheriting the
    /// durable-terminal retry obligation.
    ///
    /// A refused archive is classified by reading generated state rather than
    /// by pre-checking it: the machine decides. Finding a realized or denied
    /// generated request in this exact durable-Requested batch is an
    /// inconsistency, not a reason to silently omit its durable terminal.
    /// Read the record generated authority currently holds for `request_key`.
    ///
    /// Every handoff transition names the state it observed as well as the
    /// state it proposes, so the machine can refuse a proposal built from a
    /// stale read. This is the shell's half of that contract: it reports what
    /// it actually saw, and never invents a record when none is present.
    async fn observed_model_routing_handoff(
        &self,
        session_id: &SessionId,
        request_key: &str,
    ) -> Result<crate::meerkat_machine::dsl::ModelRoutingHandoffRecord, RuntimeControlPlaneError>
    {
        self.session_dsl_state(session_id)
            .await?
            .model_routing_handoff
            .get(request_key)
            .cloned()
            .ok_or_else(|| {
                RuntimeControlPlaneError::Internal(format!(
                    "model-routing handoff {request_key} is absent from generated state where it was just observed"
                ))
            })
    }

    /// Drive generated authority to the terminal a durable record already
    /// carries, for requests the machine only knows as pending.
    ///
    /// Every arm reads the durable record for its facts. Nothing here resolves
    /// a model, rebinds an identity, or re-decides a denial: the decision
    /// already happened and is on disk. This is bookkeeping catching up, and it
    /// is deliberately the ONLY place where a generated terminal is minted
    /// without a live decision behind it.
    ///
    /// A durable record whose run or target disagrees with the generated
    /// record for the same request id is an inconsistency, not a state to
    /// interpret — the machine's guards refuse it, and that refusal surfaces.
    pub(super) async fn reconcile_committed_model_routing_terminals_inner(
        &self,
        session_id: &SessionId,
        settled: &[meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord],
    ) -> Result<(), RuntimeControlPlaneError> {
        use meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord as DurableRecord;

        for durable in settled {
            let request_key = switch_request_key(*durable.request_id());
            let Some(observed) = self
                .session_dsl_state(session_id)
                .await?
                .model_routing_handoff
                .get(&request_key)
                .cloned()
            else {
                // The machine never imported this request. A settled request
                // needs no generated presence, so there is nothing to catch up
                // — importing one now would manufacture lifecycle state for a
                // decision that is already over.
                continue;
            };
            if !matches!(
                observed.phase(),
                crate::meerkat_machine::dsl::RoutingHandoffPhase::Imported
                    | crate::meerkat_machine::dsl::RoutingHandoffPhase::Claimed
            ) {
                // Already terminal in the machine. Consistency between the two
                // terminals is enforced where they are produced; nothing to do.
                continue;
            }

            let run_key = durable.originating_run_id().to_string();
            let target_model = durable.intent().target_model.to_string();
            let _mutation_guard = self
                .lock_current_control_durability_ready_session_mutation_gate(session_id)
                .await?;
            // A claim is required before either terminal, so an `Imported`
            // record is advanced first. The claim carries the durable record's
            // own run and target, so a disagreement is refused here rather than
            // being carried into the terminal.
            let observed =
                if observed.phase() == crate::meerkat_machine::dsl::RoutingHandoffPhase::Imported {
                    self.apply_session_dsl_input(
                    session_id,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::ClaimModelRoutingHandoff {
                        request_id: request_key.clone(),
                        observed,
                        record: crate::meerkat_machine::dsl::ModelRoutingHandoffRecord::claimed(
                            run_key.clone(),
                            target_model.clone(),
                        )
                        .map_err(handoff_record_error)?,
                    },
                    "ClaimModelRoutingHandoff",
                )
                .await
                .map_err(RuntimeControlPlaneError::Internal)?;
                    self.observed_model_routing_handoff(session_id, &request_key)
                        .await?
                } else {
                    observed
                };

            match durable {
                DurableRecord::ModelRoutingIntentRealized {
                    applied_identity, ..
                } => {
                    self.apply_session_dsl_input(
                        session_id,
                        crate::meerkat_machine::dsl::MeerkatMachineInput::RealizeModelRoutingHandoff {
                            request_id: request_key,
                            observed,
                            record:
                                crate::meerkat_machine::dsl::ModelRoutingHandoffRecord::realized(
                                    run_key,
                                    target_model,
                                    applied_identity.model.clone(),
                                )
                                .map_err(handoff_record_error)?,
                        },
                        "RealizeModelRoutingHandoff",
                    )
                    .await
                    .map_err(RuntimeControlPlaneError::Internal)?;
                }
                DurableRecord::ModelRoutingIntentDenied { reason, .. } => {
                    self.apply_session_dsl_input(
                        session_id,
                        crate::meerkat_machine::dsl::MeerkatMachineInput::DenyModelRoutingHandoff {
                            request_id: request_key,
                            observed,
                            record: crate::meerkat_machine::dsl::ModelRoutingHandoffRecord::denied(
                                run_key,
                                target_model,
                                routing_denial_from_switch(reason),
                            )
                            .map_err(handoff_record_error)?,
                        },
                        "DenyModelRoutingHandoff",
                    )
                    .await
                    .map_err(RuntimeControlPlaneError::Internal)?;
                }
                // Abandonment is minted only by the archive chokepoint, which
                // drives the generated terminal in the same step while the
                // session is Retired. There is no live window to reconcile,
                // and the archive transition is illegal from a live phase.
                DurableRecord::ModelRoutingIntentAbandoned { .. }
                | DurableRecord::ModelRoutingIntentRequested { .. } => {}
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) async fn archive_unresolved_model_routing_handoffs_inner(
        &self,
        session_id: &SessionId,
        handoffs: &[crate::meerkat_machine_types::CommittedModelRoutingHandoff],
    ) -> Result<Vec<meerkat_core::image_generation::SwitchTurnRequestId>, RuntimeControlPlaneError>
    {
        let mut archived = Vec::with_capacity(handoffs.len());
        for handoff in handoffs {
            let request_key = switch_request_key(handoff.request_id);
            let run_key = handoff.originating_run_id.to_string();
            let target = handoff.intent.target_model.to_string();
            if !self
                .session_dsl_state(session_id)
                .await?
                .model_routing_handoff
                .contains_key(&request_key)
            {
                self.apply_session_dsl_input(
                    session_id,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::ImportCommittedModelRoutingHandoff {
                        request_id: request_key.clone(),
                        record: crate::meerkat_machine::dsl::ModelRoutingHandoffRecord::imported(
                            run_key.clone(),
                            target.clone(),
                        )
                        .map_err(handoff_record_error)?,
                    },
                    "ImportCommittedModelRoutingHandoff",
                )
                .await
                .map_err(RuntimeControlPlaneError::Internal)?;
            }
            // The archive arm names the state it observed as well as the state
            // it proposes. Import above either created the record or it was
            // already present, so this read is that exact observation.
            let observed = self
                .observed_model_routing_handoff(session_id, &request_key)
                .await?;
            match self
                .apply_session_dsl_input(
                    session_id,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::ArchiveUnresolvedModelRoutingHandoff {
                        request_id: request_key.clone(),
                        observed,
                        record: crate::meerkat_machine::dsl::ModelRoutingHandoffRecord::archived(
                            run_key,
                            target,
                        )
                        .map_err(handoff_record_error)?,
                    },
                    "ArchiveUnresolvedModelRoutingHandoff",
                )
                .await
            {
                Ok(_) => archived.push(handoff.request_id),
                Err(reason) => {
                    let state = self.session_dsl_state(session_id).await?;
                    match state
                        .model_routing_handoff
                        .get(&request_key)
                        .map(|record| record.phase())
                    {
                        Some(
                            crate::meerkat_machine::dsl::RoutingHandoffPhase::Realized
                            | crate::meerkat_machine::dsl::RoutingHandoffPhase::Denied,
                        ) => {
                            return Err(RuntimeControlPlaneError::Internal(format!(
                                "durable model-routing handoff {:?} is still Requested but generated authority already settled it; refusing to archive without an exact durable terminal",
                                handoff.request_id
                            )));
                        }
                        _ => return Err(RuntimeControlPlaneError::Internal(reason)),
                    }
                }
            }
        }
        Ok(archived)
    }

    /// Realize one committed cross-run routing handoff.
    ///
    /// Ordering is the contract, and it is not negotiable:
    ///
    /// 1. prove the originating run boundary committed,
    /// 2. import and claim through generated authority,
    /// 3. resolve the target fresh through the reconfigure host,
    /// 4. run the existing until-changed switch chain, already inside the
    ///    caller's turn-finalization boundary,
    /// 5. append and persist the exact durable terminal record,
    /// 6. only then mark the generated lifecycle terminal.
    ///
    /// Step 5 precedes step 6 so a crash between them leaves a durable record
    /// the next pass converges on, rather than a machine that believes a
    /// change happened with nothing on disk to show for it.
    async fn realize_committed_model_routing_handoff_inner(
        &self,
        session_id: &SessionId,
        handoff: crate::meerkat_machine_types::CommittedModelRoutingHandoff,
    ) -> Result<
        crate::meerkat_machine_types::ModelRoutingHandoffRealization,
        RuntimeControlPlaneError,
    > {
        use crate::meerkat_machine_types::{
            ModelRoutingHandoffHoldReason, ModelRoutingHandoffRealization,
        };

        let request_key = switch_request_key(handoff.request_id);
        let run_key = handoff.originating_run_id.to_string();
        let target_model = handoff.intent.target_model.clone();

        if !self
            .originating_run_boundary_committed(session_id, &handoff.originating_run_id)
            .await?
        {
            return Ok(ModelRoutingHandoffRealization::Held {
                reason: ModelRoutingHandoffHoldReason::OriginatingBoundaryUncommitted {
                    run_id: handoff.originating_run_id,
                },
            });
        }

        {
            let _mutation_guard = self
                .lock_current_control_durability_ready_session_mutation_gate(session_id)
                .await?;
            // Import brings a committed fact the machine has not seen. If a
            // record is already present this lap has nothing to import — and
            // must not pretend otherwise: a request that has already advanced
            // to Claimed or Realized is NOT an `Imported` record, so proposing
            // one would be a false statement about observed state rather than
            // a convergence.
            if !self
                .session_dsl_state(session_id)
                .await?
                .model_routing_handoff
                .contains_key(&request_key)
            {
                self.apply_session_dsl_input(
                    session_id,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::ImportCommittedModelRoutingHandoff {
                        request_id: request_key.clone(),
                        record: crate::meerkat_machine::dsl::ModelRoutingHandoffRecord::imported(
                            run_key.clone(),
                            target_model.to_string(),
                        )
                        .map_err(handoff_record_error)?,
                    },
                    "ImportCommittedModelRoutingHandoff",
                )
                .await
                .map_err(RuntimeControlPlaneError::Internal)?;
            }
            let observed = self
                .observed_model_routing_handoff(session_id, &request_key)
                .await?;
            // A generated `Realized` is convergence ONLY if the durable log
            // agrees, exactly.
            //
            // Exactness is a statement about the committed record, so it is
            // read rather than inferred from phase: the durable terminal must
            // name the same request, the same originating run, the same target,
            // and the identity the machine says was installed. Anything less —
            // including a durable log that still owes this request — means the
            // two authorities disagree about a routing change, and the durable
            // one is what a restart reads. That fails closed instead of being
            // interpreted as "already done".
            if observed.phase() == crate::meerkat_machine::dsl::RoutingHandoffPhase::Realized {
                let durable_matches = self
                    .llm_reconfigure_host()
                    .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?
                    .load_live_session_model_routing_control_history(session_id)
                    .await
                    .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?
                    .latest_record_for(&handoff.request_id)
                    .is_some_and(|durable| {
                        matches!(
                            durable,
                            meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord::ModelRoutingIntentRealized {
                                applied_identity, ..
                            } if applied_identity.model.as_str()
                                == observed.applied_model().map_or("", |model| model.as_str())
                        ) && durable.originating_run_id() == &handoff.originating_run_id
                            && durable.intent().target_model == handoff.intent.target_model
                    });
                if durable_matches {
                    return Ok(ModelRoutingHandoffRealization::AlreadyExact);
                }
                return Err(RuntimeControlPlaneError::Internal(format!(
                    "generated authority reports model-routing handoff {:?} realized, but the \
                     durable log carries no exactly matching realized record; refusing to \
                     proceed on contradictory authorities",
                    handoff.request_id
                )));
            }
            self.apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ClaimModelRoutingHandoff {
                    request_id: request_key.clone(),
                    // The claim names the state it observed, so generated
                    // authority refuses a proposal built from a stale read.
                    observed,
                    record: crate::meerkat_machine::dsl::ModelRoutingHandoffRecord::claimed(
                        run_key.clone(),
                        target_model.to_string(),
                    )
                    .map_err(handoff_record_error)?,
                },
                "ClaimModelRoutingHandoff",
            )
            .await
            .map_err(RuntimeControlPlaneError::Internal)?;
        }

        let host = self
            .llm_reconfigure_host()
            .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
        // A denial generated authority already holds under this request's
        // id is the request's answer: an earlier pass decided it and its
        // durable record did not land. That record is written now and the
        // target is not looked at again: a look that failed by now would
        // hold a request that is already denied.
        if let Some(meerkat_core::image_generation::SwitchTurnControlResult::Denied {
            reason,
            ..
        }) = self
            .recorded_switch_turn_result(session_id, handoff.request_id)
            .await?
        {
            return self
                .finish_denied_model_routing_handoff(session_id, host.as_ref(), handoff, reason)
                .await;
        }
        let hydrated = host
            .hydrate_session_llm_state(session_id)
            .await
            .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
        let resolve_request = crate::meerkat_machine_types::SessionLlmReconfigureRequest {
            model: Some(target_model.to_string()),
            provider: None,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
            reasoning_effort: None,
        };
        let resolved = match host
            .resolve_target_session_llm_identity(&resolve_request, &hydrated.current_identity)
            .await
        {
            Ok(resolved) => resolved,
            Err(error) => {
                // Resolution failure is a hold, never a denial: the target may
                // be reachable on a later pass (credentials, catalog, network),
                // and the pending input must simply stay unattempted.
                return Ok(ModelRoutingHandoffRealization::Held {
                    reason: ModelRoutingHandoffHoldReason::TargetUnresolvable {
                        target_model,
                        detail: error.to_string(),
                    },
                });
            }
        };

        let target_already_applied = hydrated.current_identity == resolved.target_identity;
        // Whether the target can carry the session's transcript is a
        // permanent fact, decided before any client for the target is built.
        // A target that cannot is denied by generated authority below; only
        // a target that can is proven buildable now, and a failure there is
        // a retriable hold.
        let target_carries_transcript = if target_already_applied {
            true
        } else {
            let carries = self
                .switch_target_carries_session_transcript(session_id, target_model.as_str())
                .await;
            match carries {
                Ok(carries) => carries,
                Err(error) => {
                    return Ok(ModelRoutingHandoffRealization::Held {
                        reason: ModelRoutingHandoffHoldReason::TargetUnresolvable {
                            target_model,
                            detail: error.to_string(),
                        },
                    });
                }
            }
        };
        // The target is looked at once, here: one answer says whether a
        // client for it can be built now and whether it takes the level the
        // session holds. A target that refuses the level, with a refusal
        // that cannot pass by itself, is evidence for generated authority,
        // which denies the switch below. A target that can be built and
        // whose levels cannot be read now, with a refusal that may pass by
        // itself, is neither accepted nor refused: the switch is carried out
        // on that evidence, as it was before the level was judged. A look
        // that fails for any other reason decides nothing and holds the
        // request, as before. A target that is already applied is not looked
        // at: the switch has happened.
        let evidence = if !target_already_applied && target_carries_transcript {
            match self
                .inspect_switch_target(
                    session_id,
                    handoff.request_id,
                    host.as_ref(),
                    &resolved.target_identity,
                )
                .await
            {
                // The caller holds the session's turn boundary, so the
                // identity this look was taken on is the one the request is
                // decided on: it carries no witness.
                Ok(verdict) => SwitchTargetEvidence {
                    verdict: Some(verdict),
                    inspected_identity: None,
                },
                // The host built the target's client and could not read the
                // levels its route accepts, and the refusal says a later
                // identical request may succeed. Holding the request here
                // would stop the session's runtime for a condition that
                // passes by itself, so the switch is carried out and the
                // session goes on serving: each request is refused, typed
                // and as retryable, by the check before every provider
                // request, until the levels can be read. (A refusal that
                // cannot pass by itself never arrives here: the look answers
                // it as `Refused`.)
                Err(RuntimeDriverError::ReasoningEffortRefused(refusal))
                    if refusal.is_retryable() =>
                {
                    tracing::warn!(
                        session_id = %session_id,
                        target_model = %target_model,
                        refusal = %refusal,
                        "the levels the target of a model switch accepts cannot be read now; \
                         the switch is carried out and its requests are refused until they can be"
                    );
                    SwitchTargetEvidence {
                        verdict: Some(
                            crate::meerkat_machine::dsl::TargetReasoningEffortVerdict::LevelsUnreadable,
                        ),
                        inspected_identity: None,
                    }
                }
                Err(error) => {
                    return Ok(ModelRoutingHandoffRealization::Held {
                        reason: ModelRoutingHandoffHoldReason::TargetUnresolvable {
                            target_model,
                            detail: error.to_string(),
                        },
                    });
                }
            }
        } else {
            SwitchTargetEvidence::not_inspected()
        };

        let switch_result = if target_already_applied {
            // A prior attempt may have durably persisted the target identity and
            // then crashed before appending the handoff terminal. Re-applying
            // here would perform a second unsafe rotation. The exact hydrated
            // identity is enough to finish the still-claimed request.
            meerkat_core::image_generation::SwitchTurnControlResult::Applied {
                request_id: handoff.request_id,
                target_model: handoff.intent.target_model.clone(),
                duration: handoff.intent.duration.clone(),
            }
        } else {
            match self
                .apply_switch_turn_request(
                    session_id,
                    crate::meerkat_machine_types::SwitchTurnRequest {
                        request_id: handoff.request_id,
                        intent: handoff.intent.clone(),
                        target_realtime: crate::meerkat_machine_types::ModelRoutingRealtimePolicy {
                            target_realtime_capable: resolved.target_capability_surface.realtime,
                            allow_realtime_detach: false,
                        },
                        approval:
                            crate::meerkat_machine_types::ModelRoutingApprovalDisposition::NotRequired,
                        approval_reason: None,
                    },
                    target_carries_transcript,
                    evidence,
                )
                .await
            {
                Ok(result) => result,
                Err(error) => return Err(error),
            }
        };

        // The claimed record generated authority is holding right now. Both
        // terminal arms below must name it, so it is read once here — after the
        // switch chain and before either durable append.
        let observed = self
            .observed_model_routing_handoff(session_id, &request_key)
            .await?;

        match switch_result {
            meerkat_core::image_generation::SwitchTurnControlResult::Applied { .. } => {
                let applied_identity = self
                    .current_session_llm_identity(session_id)
                    .await?
                    .unwrap_or(resolved.target_identity);
                let record = meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord::ModelRoutingIntentRealized {
                    request_id: handoff.request_id,
                    originating_run_id: handoff.originating_run_id,
                    intent: handoff.intent,
                    applied_identity: Box::new(model_routing_record_identity(&applied_identity)),
                };
                self.record_and_persist_model_routing_handoff_resolution(
                    session_id,
                    host.as_ref(),
                    record,
                )
                .await?;
                let _mutation_guard = self
                    .lock_current_control_durability_ready_session_mutation_gate(session_id)
                    .await?;
                self.apply_session_dsl_input(
                    session_id,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::RealizeModelRoutingHandoff {
                        request_id: request_key,
                        record: crate::meerkat_machine::dsl::ModelRoutingHandoffRecord::realized(
                            run_key,
                            target_model.to_string(),
                            applied_identity.model.clone(),
                        )
                        .map_err(handoff_record_error)?,
                        observed,
                    },
                    "RealizeModelRoutingHandoff",
                )
                .await
                .map_err(RuntimeControlPlaneError::Internal)?;
                Ok(ModelRoutingHandoffRealization::Realized {
                    applied_identity: Box::new(applied_identity),
                })
            }
            meerkat_core::image_generation::SwitchTurnControlResult::Denied { reason, .. } => {
                self.finish_denied_model_routing_handoff(session_id, host.as_ref(), handoff, reason)
                    .await
            }
            // The realization request is minted with
            // `ModelRoutingApprovalDisposition::NotRequired`, so the generated
            // switch authority has no approval arm to take. Reaching this is a
            // contradiction between the request we built and the verdict we
            // got back, not a state to interpret.
            meerkat_core::image_generation::SwitchTurnControlResult::AwaitingApproval {
                approval_id,
                ..
            } => Err(RuntimeControlPlaneError::Internal(format!(
                "committed model-routing handoff was minted without approval yet returned approval {approval_id} as pending"
            ))),
        }
    }

    /// Append the exact terminal record and persist it before any generated
    /// terminal is marked.
    ///
    /// An exactly-equal record already present is accepted: a crash between
    /// the persist and the generated terminal is expected, and the retry must
    /// converge rather than refuse.
    /// Durably commit one model-routing terminal record.
    ///
    /// Delegated to the host as ONE operation rather than an append followed by
    /// a persist. Split across two calls, a failure between them leaves the
    /// live session reporting a resolution the durable log never received: the
    /// next pre-dequeue lap reads live, sees nothing owed, and admits the input
    /// under the identity the handoff was committed to replace. The host owns
    /// both steps and the compensation, so live state never claims a
    /// resolution that is not on disk.
    async fn record_and_persist_model_routing_handoff_resolution(
        &self,
        session_id: &SessionId,
        host: &dyn SessionLlmReconfigureHost,
        record: meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord,
    ) -> Result<(), RuntimeControlPlaneError> {
        host.commit_session_model_routing_control_record_durable_first(session_id, record)
            .await
            .map_err(|error| RuntimeControlPlaneError::StoreError(error.to_string()))
    }

    /// End a claimed committed handoff Denied: the durable record first,
    /// then the generated terminal.
    ///
    /// A denied request ends here; the session keeps serving on its current
    /// model. `CapabilityPolicy` covers a target that cannot carry the
    /// session's transcript and one that refuses the reasoning effort level
    /// the session holds.
    async fn finish_denied_model_routing_handoff(
        &self,
        session_id: &SessionId,
        host: &dyn SessionLlmReconfigureHost,
        handoff: crate::meerkat_machine_types::CommittedModelRoutingHandoff,
        reason: meerkat_core::image_generation::SwitchTurnDenialReason,
    ) -> Result<
        crate::meerkat_machine_types::ModelRoutingHandoffRealization,
        RuntimeControlPlaneError,
    > {
        let request_key = switch_request_key(handoff.request_id);
        let run_key = handoff.originating_run_id.to_string();
        let target_model = handoff.intent.target_model.clone();
        // The claimed record generated authority is holding right now: the
        // terminal names it, so it is read before the durable append.
        let observed = self
            .observed_model_routing_handoff(session_id, &request_key)
            .await?;
        tracing::warn!(
            session_id = %session_id,
            target_model = %target_model,
            reason = ?reason,
            "a committed model-routing request was denied; the session keeps its current model"
        );
        let record = meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord::ModelRoutingIntentDenied {
            request_id: handoff.request_id,
            originating_run_id: handoff.originating_run_id,
            intent: handoff.intent,
            reason: reason.clone(),
        };
        self.record_and_persist_model_routing_handoff_resolution(session_id, host, record)
            .await?;
        let _mutation_guard = self
            .lock_current_control_durability_ready_session_mutation_gate(session_id)
            .await?;
        self.apply_session_dsl_input(
            session_id,
            crate::meerkat_machine::dsl::MeerkatMachineInput::DenyModelRoutingHandoff {
                request_id: request_key,
                record: crate::meerkat_machine::dsl::ModelRoutingHandoffRecord::denied(
                    run_key,
                    target_model.to_string(),
                    routing_denial_from_switch(&reason),
                )
                .map_err(handoff_record_error)?,
                observed,
            },
            "DenyModelRoutingHandoff",
        )
        .await
        .map_err(RuntimeControlPlaneError::Internal)?;
        Ok(crate::meerkat_machine_types::ModelRoutingHandoffRealization::Denied { reason })
    }

    /// Look at the target of a direct switch-turn request for the reasoning
    /// effort level the session holds, before the request is admitted.
    ///
    /// The session's identity is read from generated state and travels with
    /// the evidence: the request is decided only while the session still
    /// holds that identity, so evidence that went stale decides nothing. A
    /// session that holds no level resolves and builds nothing, as before. A
    /// runtime without a reconfigure host cannot look at any target: its
    /// finite requests keep their admission, said as the host's own trust.
    async fn inspect_direct_switch_target(
        &self,
        session_id: &SessionId,
        request_id: meerkat_core::image_generation::SwitchTurnRequestId,
        target_model: &str,
    ) -> Result<SwitchTargetEvidence, RuntimeDriverError> {
        use crate::meerkat_machine::dsl::TargetReasoningEffortVerdict;

        let host = self
            .llm_reconfigure_host
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some(host) = host else {
            self.note_legacy_host_trust(session_id).await;
            return Ok(SwitchTargetEvidence {
                verdict: Some(TargetReasoningEffortVerdict::LegacyUnverified),
                inspected_identity: None,
            });
        };
        let generated = self
            .generated_current_session_llm_identity(session_id)
            .await
            .map_err(Self::driver_error_from_control_plane_error)?
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "the session's current LLM identity is not known, so the target of a \
                         switch cannot be judged against it"
                    .to_string(),
            })?;
        let current = meerkat_core::SessionLlmIdentity::try_from(generated.clone())
            .map_err(RuntimeDriverError::Internal)?;
        if current
            .provider_params
            .as_ref()
            .is_none_or(|params| params.reasoning_effort.is_none())
        {
            return Ok(SwitchTargetEvidence {
                verdict: Some(TargetReasoningEffortVerdict::NoHeldEffort),
                inspected_identity: Some(generated),
            });
        }
        let resolved = host
            .resolve_target_session_llm_identity(
                &crate::meerkat_machine_types::SessionLlmReconfigureRequest {
                    model: Some(target_model.to_owned()),
                    provider: None,
                    self_hosted_server_id: None,
                    provider_params: None,
                    auth_binding: None,
                    reasoning_effort: None,
                },
                &current,
            )
            .await?;
        let verdict = self
            .inspect_switch_target(
                session_id,
                request_id,
                host.as_ref(),
                &resolved.target_identity,
            )
            .await?;
        Ok(SwitchTargetEvidence {
            verdict: Some(verdict),
            inspected_identity: Some(generated),
        })
    }

    /// Ask the host, once, about the resolved target of a switch
    /// ([`SessionLlmReconfigureHost::inspect_target_session_llm_identity`])
    /// and turn its answer into the evidence the routing machine reads.
    ///
    /// Only a typed refusal of the level that cannot pass by itself becomes
    /// `Refused`, by the refusal's own
    /// [`meerkat_core::ReasoningEffortRefusal::is_retryable`]: a reason that
    /// is not transient, or levels that cannot be read while the client
    /// names a cause that needs a person (a new sign-in). It is what a
    /// caller's own set of that level on that target is refused with. It is
    /// evidence, not a decision: generated authority denies the request, or
    /// matches no arm when the request must not be denied. Every other error
    /// is returned and decides nothing here: the caller carries a committed
    /// switch out on the typed refusal that says the levels cannot be read
    /// now and may be read later, holds it on any other, and fails a direct
    /// request on each.
    async fn inspect_switch_target(
        &self,
        session_id: &SessionId,
        request_id: meerkat_core::image_generation::SwitchTurnRequestId,
        host: &dyn SessionLlmReconfigureHost,
        target_identity: &meerkat_core::SessionLlmIdentity,
    ) -> Result<crate::meerkat_machine::dsl::TargetReasoningEffortVerdict, RuntimeDriverError> {
        use crate::meerkat_machine::dsl::TargetReasoningEffortVerdict;
        use crate::meerkat_machine_types::TargetSessionLlmInspection;

        match host
            .inspect_target_session_llm_identity(session_id, target_identity)
            .await
        {
            Ok(TargetSessionLlmInspection::NoHeldEffort) => {
                Ok(TargetReasoningEffortVerdict::NoHeldEffort)
            }
            Ok(TargetSessionLlmInspection::HeldEffortAccepted) => {
                Ok(TargetReasoningEffortVerdict::HeldEffortAccepted)
            }
            Ok(TargetSessionLlmInspection::LegacyUnverified) => {
                self.note_legacy_host_trust(session_id).await;
                Ok(TargetReasoningEffortVerdict::LegacyUnverified)
            }
            Err(RuntimeDriverError::ReasoningEffortRefused(refusal)) if !refusal.is_retryable() => {
                tracing::warn!(
                    session_id = %session_id,
                    request_id = %request_id.0,
                    target_model = %target_identity.model,
                    reason = ?refusal.reason,
                    refusal = %refusal,
                    "the target of a model switch refuses the reasoning effort level the session holds"
                );
                Ok(TargetReasoningEffortVerdict::Refused)
            }
            Err(error) => Err(error),
        }
    }

    /// Say once per session registration that a model switch went on
    /// without the answer of the target's route about a reasoning effort
    /// level: under the host's own acceptance of a held level, or, in a
    /// runtime without a reconfigure host, with nobody to ask and whether or
    /// not the session holds a level. The flag behind it deduplicates the
    /// line and decides nothing.
    async fn note_legacy_host_trust(&self, session_id: &SessionId) {
        let sessions = self.sessions.read().await;
        if let Some(entry) = sessions.get(session_id)
            && !entry
                .legacy_host_trust_noted
                .swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            tracing::warn!(
                session_id = %session_id,
                "a model switch was admitted without the target's route being asked about a \
                 reasoning effort level of the session: the reconfigure host does not implement \
                 the target inspection, or the runtime has no reconfigure host"
            );
        }
    }

    /// Whether a switch onto `target_model` can carry `session_id`'s
    /// transcript as it stands, as the reconfigure host decides it
    /// ([`SessionLlmReconfigureHost::switch_target_carries_session_transcript`])
    /// before any client for the target is built. A runtime without a
    /// reconfigure host has no host transcript to judge.
    async fn switch_target_carries_session_transcript(
        &self,
        session_id: &SessionId,
        target_model: &str,
    ) -> Result<bool, RuntimeDriverError> {
        let host = self
            .llm_reconfigure_host
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        match host {
            Some(host) => {
                host.switch_target_carries_session_transcript(session_id, target_model)
                    .await
            }
            None => Ok(true),
        }
    }

    pub(super) async fn current_session_llm_identity(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<meerkat_core::SessionLlmIdentity>, RuntimeControlPlaneError> {
        self.generated_current_session_llm_identity(session_id)
            .await?
            .map(meerkat_core::SessionLlmIdentity::try_from)
            .transpose()
            .map_err(RuntimeControlPlaneError::Internal)
    }

    /// The session's current LLM identity as generated state holds it, in
    /// the machine's own form: the value a switch request names as the
    /// identity its evidence was taken on.
    async fn generated_current_session_llm_identity(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<crate::meerkat_machine::dsl::SessionLlmIdentity>, RuntimeControlPlaneError>
    {
        let sessions = self.sessions.read().await;
        let entry = sessions.get(session_id).ok_or_else(|| {
            RuntimeControlPlaneError::NotFound(Self::logical_runtime_id(session_id))
        })?;
        let authority = entry
            .dsl_authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(authority.state().current_session_llm_identity.clone())
    }
}

/// What a switch request carries to the routing machine about its target
/// and the reasoning effort level the session holds.
#[derive(Debug, Clone)]
struct SwitchTargetEvidence {
    /// What the look at the target found. `None`: nobody looked (a target
    /// that cannot carry the transcript, which is denied for that, and a
    /// target that is already applied, which is not decided again).
    verdict: Option<crate::meerkat_machine::dsl::TargetReasoningEffortVerdict>,
    /// The session's identity the look was taken on, as generated state
    /// held it. `None` where no identity had to be read: the caller holds
    /// the session's turn boundary, or the runtime has no reconfigure host.
    inspected_identity: Option<crate::meerkat_machine::dsl::SessionLlmIdentity>,
}

impl SwitchTargetEvidence {
    fn not_inspected() -> Self {
        Self {
            verdict: None,
            inspected_identity: None,
        }
    }
}

/// Map a record-construction refusal onto the control-plane error type.
///
/// The constructors enforce the same identity invariants the decoder does, so
/// a refusal here means the shell tried to build a record that could never
/// survive its own round-trip. That is an internal contradiction, not a
/// caller-visible condition.
fn handoff_record_error(
    error: crate::meerkat_machine::dsl::ModelRoutingHandoffRecordError,
) -> RuntimeControlPlaneError {
    RuntimeControlPlaneError::Internal(format!(
        "failed to build a model-routing handoff record: {error}"
    ))
}

fn switch_request_key(id: meerkat_core::image_generation::SwitchTurnRequestId) -> String {
    id.0.to_string()
}

fn image_operation_key(id: meerkat_core::image_generation::ImageOperationId) -> String {
    id.0.to_string()
}

fn finite_turn_count(duration: meerkat_core::image_generation::FiniteScopedTurnDuration) -> u64 {
    match duration {
        meerkat_core::image_generation::FiniteScopedTurnDuration::OneTurn => 1,
        meerkat_core::image_generation::FiniteScopedTurnDuration::Turns { turns } => {
            u64::from(turns.get())
        }
    }
}

fn uuid_from_key(key: &str) -> Option<uuid::Uuid> {
    uuid::Uuid::parse_str(key).ok()
}

/// Project a surfaced denial back onto the generated denial vocabulary.
///
/// The inverse of `switch_denial_from_routing`. Total by construction: every
/// surfaced reason names one generated reason, and the generated set is the
/// smaller one, so the mapping cannot silently lose a case.
fn routing_denial_from_switch(
    reason: &meerkat_core::image_generation::SwitchTurnDenialReason,
) -> super::dsl::RoutingDenialReason {
    use meerkat_core::image_generation::SwitchTurnDenialReason;
    match reason {
        SwitchTurnDenialReason::ApprovalRequiredButUnavailable => {
            super::dsl::RoutingDenialReason::ApprovalRequiredButUnavailable
        }
        SwitchTurnDenialReason::DeniedDuringApproval { .. } => {
            super::dsl::RoutingDenialReason::DeniedDuringApproval
        }
        SwitchTurnDenialReason::ScopedOverrideConflict => {
            super::dsl::RoutingDenialReason::ScopedOverrideConflict
        }
        SwitchTurnDenialReason::RealtimeTransportConflict => {
            super::dsl::RoutingDenialReason::RealtimeTransportConflict
        }
        // The generated vocabulary is deliberately coarser than the surfaced
        // one: these all mean "this model is not admissible for this session"
        // and the generated machine makes no finer decision on them. Every
        // variant is named rather than wildcarded, so adding a surfaced reason
        // is a compile error here instead of a silent reclassification.
        SwitchTurnDenialReason::UnsupportedModel
        | SwitchTurnDenialReason::CapabilityPolicy
        | SwitchTurnDenialReason::CostPolicy
        | SwitchTurnDenialReason::SafetyPolicy
        | SwitchTurnDenialReason::ProjectionUnsupported => {
            super::dsl::RoutingDenialReason::CapabilityPolicy
        }
    }
}

fn switch_denial_from_routing(
    reason: super::dsl::RoutingDenialReason,
    approval_reason: Option<super::dsl::RoutingSwitchApprovalReason>,
) -> Result<meerkat_core::image_generation::SwitchTurnDenialReason, String> {
    use meerkat_core::image_generation::SwitchTurnDenialReason;
    match reason {
        super::dsl::RoutingDenialReason::ApprovalRequiredButUnavailable => {
            Ok(SwitchTurnDenialReason::ApprovalRequiredButUnavailable)
        }
        super::dsl::RoutingDenialReason::DeniedDuringApproval => {
            let approval_reason = approval_reason.ok_or_else(|| {
                "generated switch-turn denial is missing approval reason".to_string()
            })?;
            Ok(SwitchTurnDenialReason::DeniedDuringApproval {
                approvable: switch_approval_reason_from_routing(approval_reason),
            })
        }
        super::dsl::RoutingDenialReason::ScopedOverrideConflict => {
            Ok(SwitchTurnDenialReason::ScopedOverrideConflict)
        }
        super::dsl::RoutingDenialReason::RealtimeTransportConflict => {
            Ok(SwitchTurnDenialReason::RealtimeTransportConflict)
        }
        super::dsl::RoutingDenialReason::CapabilityPolicy => {
            Ok(SwitchTurnDenialReason::CapabilityPolicy)
        }
    }
}

/// The answer to a switch-turn request whose id holds a denial in generated
/// state: the recorded denial, with the approval reason recorded beside it.
fn recorded_switch_turn_denial(
    state: &super::dsl::MeerkatMachineState,
    request_key: &str,
    request_id: meerkat_core::image_generation::SwitchTurnRequestId,
) -> Result<Option<meerkat_core::image_generation::SwitchTurnControlResult>, RuntimeControlPlaneError>
{
    let Some(reason) = state.model_routing_switch_denials.get(request_key) else {
        return Ok(None);
    };
    let reason = switch_denial_from_routing(
        *reason,
        state
            .model_routing_switch_approval_reasons
            .get(request_key)
            .copied(),
    )
    .map_err(RuntimeControlPlaneError::Internal)?;
    Ok(Some(
        meerkat_core::image_generation::SwitchTurnControlResult::Denied { request_id, reason },
    ))
}

fn image_denial_from_routing(
    reason: super::dsl::RoutingDenialReason,
    approval_reason: Option<super::dsl::RoutingImageApprovalReason>,
) -> Result<meerkat_core::image_generation::ImageOperationDenialReason, String> {
    use meerkat_core::image_generation::ImageOperationDenialReason;
    match reason {
        super::dsl::RoutingDenialReason::ApprovalRequiredButUnavailable => {
            Ok(ImageOperationDenialReason::ApprovalRequiredButUnavailable)
        }
        super::dsl::RoutingDenialReason::DeniedDuringApproval => {
            let approval_reason = approval_reason.ok_or_else(|| {
                "generated image-operation denial is missing approval reason".to_string()
            })?;
            Ok(ImageOperationDenialReason::DeniedDuringApproval {
                approvable: image_approval_reason_from_routing(approval_reason),
            })
        }
        super::dsl::RoutingDenialReason::ScopedOverrideConflict => {
            Ok(ImageOperationDenialReason::ScopedOverrideConflict)
        }
        super::dsl::RoutingDenialReason::RealtimeTransportConflict => {
            Ok(ImageOperationDenialReason::RealtimeTransportConflict)
        }
        super::dsl::RoutingDenialReason::CapabilityPolicy => {
            Ok(ImageOperationDenialReason::CapabilityPolicy)
        }
    }
}

fn routing_switch_approval_reason(
    reason: meerkat_core::image_generation::SwitchTurnApprovalReason,
) -> super::dsl::RoutingSwitchApprovalReason {
    use meerkat_core::image_generation::SwitchTurnApprovalReason;
    match reason {
        SwitchTurnApprovalReason::CrossProvider => {
            super::dsl::RoutingSwitchApprovalReason::CrossProvider
        }
        SwitchTurnApprovalReason::CostExceedsThreshold => {
            super::dsl::RoutingSwitchApprovalReason::CostExceedsThreshold
        }
        SwitchTurnApprovalReason::SafetyHold => super::dsl::RoutingSwitchApprovalReason::SafetyHold,
        SwitchTurnApprovalReason::UntilChangedFromModelOrigin => {
            super::dsl::RoutingSwitchApprovalReason::UntilChangedFromModelOrigin
        }
        SwitchTurnApprovalReason::RealtimeDetachRequired => {
            super::dsl::RoutingSwitchApprovalReason::RealtimeDetachRequired
        }
    }
}

/// The identity as the model-routing history records it: without the
/// provider-neutral reasoning effort level.
///
/// The history is part of the session's head, which is stored twice: in the
/// session store's head row and, as a copy, in the runtime store's boundary
/// head. The release before the level existed decodes a head typed whenever
/// it loads that session, and its provider params have no member for the
/// level and refuse a key they do not know. A realized record once carried
/// the level of the session whose run made the switch, so a session whose
/// history held such a record could not be loaded there, even after the
/// level was cleared: a read, the history, a turn, and the CLI's show and
/// resume answered an error at once, while every other session of the realm
/// answered (confirmed by a run of that release on such a store). That
/// release reads the head rows of several sessions at once in two places
/// only: the storage migration census of the Meta product and the activation
/// of a realm with an external storage provider (read from its source). The
/// record names what was installed. The level stays in the session's own
/// settings, which are the only source of its live identity. Params that
/// hold nothing else are recorded as absent.
fn model_routing_record_identity(
    identity: &meerkat_core::SessionLlmIdentity,
) -> meerkat_core::SessionLlmIdentity {
    let mut recorded = identity.clone();
    if let Some(params) = recorded.provider_params.as_mut() {
        params.reasoning_effort = None;
        if params.is_empty() {
            recorded.provider_params = None;
        }
    }
    recorded
}

fn switch_approval_reason_from_routing(
    reason: super::dsl::RoutingSwitchApprovalReason,
) -> meerkat_core::image_generation::SwitchTurnApprovalReason {
    use meerkat_core::image_generation::SwitchTurnApprovalReason;
    match reason {
        super::dsl::RoutingSwitchApprovalReason::CrossProvider => {
            SwitchTurnApprovalReason::CrossProvider
        }
        super::dsl::RoutingSwitchApprovalReason::CostExceedsThreshold => {
            SwitchTurnApprovalReason::CostExceedsThreshold
        }
        super::dsl::RoutingSwitchApprovalReason::SafetyHold => SwitchTurnApprovalReason::SafetyHold,
        super::dsl::RoutingSwitchApprovalReason::UntilChangedFromModelOrigin => {
            SwitchTurnApprovalReason::UntilChangedFromModelOrigin
        }
        super::dsl::RoutingSwitchApprovalReason::RealtimeDetachRequired => {
            SwitchTurnApprovalReason::RealtimeDetachRequired
        }
    }
}

fn routing_image_approval_reason(
    reason: meerkat_core::image_generation::ImageOperationApprovalReason,
) -> super::dsl::RoutingImageApprovalReason {
    use meerkat_core::image_generation::ImageOperationApprovalReason;
    match reason {
        ImageOperationApprovalReason::CrossProvider => {
            super::dsl::RoutingImageApprovalReason::CrossProvider
        }
        ImageOperationApprovalReason::CostExceedsThreshold => {
            super::dsl::RoutingImageApprovalReason::CostExceedsThreshold
        }
        ImageOperationApprovalReason::SafetyHold => {
            super::dsl::RoutingImageApprovalReason::SafetyHold
        }
        ImageOperationApprovalReason::RealtimeDetachRequired => {
            super::dsl::RoutingImageApprovalReason::RealtimeDetachRequired
        }
    }
}

fn image_approval_reason_from_routing(
    reason: super::dsl::RoutingImageApprovalReason,
) -> meerkat_core::image_generation::ImageOperationApprovalReason {
    use meerkat_core::image_generation::ImageOperationApprovalReason;
    match reason {
        super::dsl::RoutingImageApprovalReason::CrossProvider => {
            ImageOperationApprovalReason::CrossProvider
        }
        super::dsl::RoutingImageApprovalReason::CostExceedsThreshold => {
            ImageOperationApprovalReason::CostExceedsThreshold
        }
        super::dsl::RoutingImageApprovalReason::SafetyHold => {
            ImageOperationApprovalReason::SafetyHold
        }
        super::dsl::RoutingImageApprovalReason::RealtimeDetachRequired => {
            ImageOperationApprovalReason::RealtimeDetachRequired
        }
    }
}

fn routing_image_plan_denial(
    reason: &meerkat_core::image_generation::ImageOperationDenialReason,
) -> super::dsl::RoutingImagePlanDenialReason {
    use meerkat_core::image_generation::ImageOperationDenialReason;
    match reason {
        ImageOperationDenialReason::UnsupportedTarget => {
            super::dsl::RoutingImagePlanDenialReason::UnsupportedTarget
        }
        ImageOperationDenialReason::UnsupportedCount => {
            super::dsl::RoutingImagePlanDenialReason::UnsupportedCount
        }
        ImageOperationDenialReason::CapabilityPolicy => {
            super::dsl::RoutingImagePlanDenialReason::CapabilityPolicy
        }
        ImageOperationDenialReason::CostPolicy => {
            super::dsl::RoutingImagePlanDenialReason::CostPolicy
        }
        ImageOperationDenialReason::SafetyPolicy => {
            super::dsl::RoutingImagePlanDenialReason::SafetyPolicy
        }
        ImageOperationDenialReason::ApprovalRequiredButUnavailable => {
            super::dsl::RoutingImagePlanDenialReason::ApprovalRequiredButUnavailable
        }
        ImageOperationDenialReason::DeniedDuringApproval { .. } => {
            super::dsl::RoutingImagePlanDenialReason::DeniedDuringApproval
        }
        ImageOperationDenialReason::ScopedOverrideConflict => {
            super::dsl::RoutingImagePlanDenialReason::ScopedOverrideConflict
        }
        ImageOperationDenialReason::RealtimeTransportConflict => {
            super::dsl::RoutingImagePlanDenialReason::RealtimeTransportConflict
        }
        ImageOperationDenialReason::ProjectionUnsupported => {
            super::dsl::RoutingImagePlanDenialReason::ProjectionUnsupported
        }
    }
}

fn routing_image_terminal(
    terminal: meerkat_core::image_generation::ImageOperationTerminalClass,
) -> super::dsl::RoutingImageTerminal {
    use meerkat_core::image_generation::ImageOperationTerminalClass;
    match terminal {
        ImageOperationTerminalClass::Generated => super::dsl::RoutingImageTerminal::Generated,
        ImageOperationTerminalClass::EmptyResult { .. } => {
            super::dsl::RoutingImageTerminal::EmptyResult
        }
        ImageOperationTerminalClass::Denied { .. } => super::dsl::RoutingImageTerminal::Denied,
        ImageOperationTerminalClass::RefusedByProvider => {
            super::dsl::RoutingImageTerminal::RefusedByProvider
        }
        ImageOperationTerminalClass::SafetyFiltered => {
            super::dsl::RoutingImageTerminal::SafetyFiltered
        }
        ImageOperationTerminalClass::Failed => super::dsl::RoutingImageTerminal::Failed,
        ImageOperationTerminalClass::Cancelled => super::dsl::RoutingImageTerminal::Cancelled,
        ImageOperationTerminalClass::Timeout => super::dsl::RoutingImageTerminal::Timeout,
        ImageOperationTerminalClass::ScopedRestoreFailed { .. } => {
            super::dsl::RoutingImageTerminal::ScopedRestoreFailed
        }
    }
}

fn routing_image_terminal_observation(
    observation: &meerkat_core::image_generation::ImageProviderTerminalObservation,
) -> (
    super::dsl::RoutingImageTerminalObservation,
    Option<u64>,
    super::dsl::RoutingImageProviderErrorCode,
) {
    use meerkat_core::image_generation::ImageProviderTerminalObservation;
    match observation {
        ImageProviderTerminalObservation::Generated => (
            super::dsl::RoutingImageTerminalObservation::Generated,
            None,
            super::dsl::RoutingImageProviderErrorCode::Unknown,
        ),
        ImageProviderTerminalObservation::EmptyResult => (
            super::dsl::RoutingImageTerminalObservation::EmptyResult,
            None,
            super::dsl::RoutingImageProviderErrorCode::Unknown,
        ),
        ImageProviderTerminalObservation::ProviderHttpError { status_code, code } => (
            super::dsl::RoutingImageTerminalObservation::ProviderHttpError,
            status_code.map(u64::from),
            routing_image_provider_error_code(*code),
        ),
        ImageProviderTerminalObservation::ProviderNativeError { code } => (
            super::dsl::RoutingImageTerminalObservation::ProviderNativeError,
            None,
            routing_image_provider_error_code(*code),
        ),
        ImageProviderTerminalObservation::ExecutionFailed => (
            super::dsl::RoutingImageTerminalObservation::ExecutionFailed,
            None,
            super::dsl::RoutingImageProviderErrorCode::Unknown,
        ),
        ImageProviderTerminalObservation::BlobCommitFailed => (
            super::dsl::RoutingImageTerminalObservation::BlobCommitFailed,
            None,
            super::dsl::RoutingImageProviderErrorCode::Unknown,
        ),
    }
}

fn routing_image_provider_error_code(
    code: meerkat_core::image_generation::ImageProviderErrorCode,
) -> super::dsl::RoutingImageProviderErrorCode {
    use meerkat_core::image_generation::ImageProviderErrorCode;
    match code {
        ImageProviderErrorCode::Unknown => super::dsl::RoutingImageProviderErrorCode::Unknown,
        ImageProviderErrorCode::OpenAiContentFilter => {
            super::dsl::RoutingImageProviderErrorCode::OpenAiContentFilter
        }
        ImageProviderErrorCode::OpenAiModelRefusal => {
            super::dsl::RoutingImageProviderErrorCode::OpenAiModelRefusal
        }
        ImageProviderErrorCode::GeminiSafety => {
            super::dsl::RoutingImageProviderErrorCode::GeminiSafety
        }
        ImageProviderErrorCode::GeminiModelRefusal => {
            super::dsl::RoutingImageProviderErrorCode::GeminiModelRefusal
        }
        ImageProviderErrorCode::GeminiDeadlineExceeded => {
            super::dsl::RoutingImageProviderErrorCode::GeminiDeadlineExceeded
        }
    }
}

fn routing_provider_text_disposition(
    provider_text: &meerkat_core::image_generation::ProviderTextDisposition,
) -> Result<super::dsl::RoutingProviderTextDisposition, String> {
    use meerkat_core::image_generation::ProviderTextDisposition;
    match provider_text {
        ProviderTextDisposition::NotEmitted => {
            Ok(super::dsl::RoutingProviderTextDisposition::NotEmitted)
        }
        ProviderTextDisposition::Captured { .. } => {
            Ok(super::dsl::RoutingProviderTextDisposition::Captured)
        }
        ProviderTextDisposition::EmittedButNotStored => {
            Ok(super::dsl::RoutingProviderTextDisposition::EmittedButNotStored)
        }
        ProviderTextDisposition::UnsupportedByBackend => {
            Err("image operation terminal classification does not accept unsupported provider text disposition".into())
        }
    }
}

fn image_terminal_from_classification(
    terminal: super::dsl::RoutingImageTerminal,
    provider_text: &meerkat_core::image_generation::ProviderTextDisposition,
) -> Result<meerkat_core::image_generation::ImageOperationTerminalClass, String> {
    use meerkat_core::image_generation::ImageOperationTerminalClass;
    match terminal {
        super::dsl::RoutingImageTerminal::Generated => Ok(ImageOperationTerminalClass::Generated),
        super::dsl::RoutingImageTerminal::EmptyResult => {
            Ok(ImageOperationTerminalClass::EmptyResult {
                provider_text: provider_text.clone(),
            })
        }
        super::dsl::RoutingImageTerminal::RefusedByProvider => {
            Ok(ImageOperationTerminalClass::RefusedByProvider)
        }
        super::dsl::RoutingImageTerminal::SafetyFiltered => {
            Ok(ImageOperationTerminalClass::SafetyFiltered)
        }
        super::dsl::RoutingImageTerminal::Failed => Ok(ImageOperationTerminalClass::Failed),
        super::dsl::RoutingImageTerminal::Cancelled => Ok(ImageOperationTerminalClass::Cancelled),
        super::dsl::RoutingImageTerminal::Timeout => Ok(ImageOperationTerminalClass::Timeout),
        super::dsl::RoutingImageTerminal::Denied
        | super::dsl::RoutingImageTerminal::ScopedRestoreFailed => Err(format!(
            "generated image terminal classification returned invalid provider terminal {terminal:?}"
        )),
    }
}

fn project_model_routing_status(
    state: &super::dsl::MeerkatMachineState,
) -> meerkat_core::image_generation::SessionModelRoutingStatus {
    use meerkat_core::image_generation::{
        FiniteScopedTurnDuration, ScopedModelOverrideId, ScopedModelOverrideKind,
        ScopedModelOverrideSummary, SessionModelRoutingStatus, SwitchTurnDuration, SwitchTurnPhase,
        SwitchTurnRequestId, SwitchTurnRequestSummary, TopologyEpoch,
    };
    use meerkat_core::lifecycle::run_primitive::ModelId;

    let baseline = ModelId::new(
        state
            .model_routing_baseline_model
            .clone()
            .unwrap_or_default(),
    );
    // The session's typed provider identity is owned by the machine's
    // `current_session_llm_identity` (hydrated at construction, recommitted
    // by the generated live-reconfigure transition). Project it as-is —
    // `None` faithfully reports "not hydrated"; downstream consumers must
    // not re-derive a provider from any model string.
    let session_provider = state
        .current_session_llm_identity
        .as_ref()
        .map(|identity| meerkat_core::Provider::from(identity.provider));
    let topology_epoch = TopologyEpoch(state.model_routing_topology_epoch);
    let active_turn_override = state
        .model_routing_turn_override_id
        .as_ref()
        .and_then(|id| {
            let override_id = uuid_from_key(id)?;
            let request_id =
                uuid_from_key(state.model_routing_turn_request_id.as_deref().unwrap_or(id))?;
            Some(ScopedModelOverrideSummary {
                id: ScopedModelOverrideId::new(override_id),
                kind: ScopedModelOverrideKind::FiniteSwitchTurn {
                    request_id: SwitchTurnRequestId::new(request_id),
                    duration: FiniteScopedTurnDuration::Turns {
                        turns: std::num::NonZeroU32::new(
                            state
                                .model_routing_turn_remaining_turns
                                .unwrap_or(1)
                                .try_into()
                                .unwrap_or(1),
                        )
                        .unwrap_or(std::num::NonZeroU32::MIN),
                    },
                },
                target_model: ModelId::new(
                    state
                        .model_routing_turn_target_model
                        .clone()
                        .unwrap_or_default(),
                ),
                topology_epoch,
            })
        });

    let active_operation_override =
        state
            .model_routing_operation_override_id
            .as_ref()
            .and_then(|id| {
                let operation_id = uuid_from_key(id)?;
                Some(ScopedModelOverrideSummary {
                    id: ScopedModelOverrideId::new(operation_id),
                    kind: ScopedModelOverrideKind::ImageOperation {
                        operation_id: meerkat_core::image_generation::ImageOperationId::new(
                            operation_id,
                        ),
                    },
                    target_model: ModelId::new(
                        state
                            .model_routing_operation_target_model
                            .clone()
                            .unwrap_or_default(),
                    ),
                    topology_epoch,
                })
            });

    let pending_switch_turn = state
        .model_routing_pending_switch_request_id
        .as_ref()
        .and_then(|id| {
            let request_id = uuid_from_key(id)?;
            Some(SwitchTurnRequestSummary {
                request_id: SwitchTurnRequestId::new(request_id),
                target_model: ModelId::new(
                    state
                        .model_routing_pending_switch_target_model
                        .clone()
                        .unwrap_or_default(),
                ),
                duration: state
                    .model_routing_pending_switch_turns
                    .map(|turns| SwitchTurnDuration::Finite {
                        duration: if turns == 1 {
                            FiniteScopedTurnDuration::OneTurn
                        } else {
                            FiniteScopedTurnDuration::Turns {
                                turns: std::num::NonZeroU32::new(
                                    turns.try_into().unwrap_or(u32::MAX),
                                )
                                .unwrap_or(std::num::NonZeroU32::MIN),
                            }
                        },
                    })
                    .unwrap_or(SwitchTurnDuration::UntilChanged),
                phase: SwitchTurnPhase::PendingForBoundary,
            })
        });

    SessionModelRoutingStatus::new(
        baseline,
        active_turn_override,
        active_operation_override,
        pending_switch_turn,
    )
    .with_session_provider(session_provider)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    fn make_prompt(text: &str) -> Input {
        Input::Prompt(crate::input::PromptInput {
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
            content: text.into(),
            typed_turn_appends: Vec::new(),
            turn_metadata: None,
        })
    }

    /// Row #56 gate: a machine-rejected direct `Ingest` must surface the
    /// session's REAL typed lifecycle state, NOT a re-derived
    /// `InvalidState { state: Destroyed }` fabricated from a defaulted
    /// projection. A freshly registered session has no runtime binding (no
    /// `PrepareBindings`), so the DSL preview rejects the `Ingest` transition;
    /// the dispatcher surfaces the actual (non-`Destroyed`) state rather than
    /// laundering the cause into a fabricated state.
    #[tokio::test]
    async fn rejected_direct_ingest_surfaces_machine_reason_not_invalid_state_destroyed() {
        let machine = MeerkatMachine::ephemeral();
        let session_id = SessionId::new();
        machine
            .register_session(session_id.clone())
            .await
            .expect("register session");

        let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
        let err = machine
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::Ingest {
                    runtime_id,
                    input: make_prompt("ingest before binding"),
                },
            )
            .await
            .map_err(MeerkatMachine::control_plane_error_from_command_error)
            .expect_err("ingest on an unbound session must be rejected by the DSL preview");

        // OLD behavior laundered the rejection into a re-derived
        // `InvalidState { state: Destroyed }` from a defaulted projection. The
        // fix surfaces the session's REAL typed lifecycle state when it is known
        // (here, the unbound pre-binding state), which must never be the
        // fabricated `Destroyed`. A typed `InvalidState { state }` is strictly
        // more informative than an `Internal(reason)` string.
        match err {
            RuntimeControlPlaneError::InvalidState { state } => {
                assert_ne!(
                    state,
                    RuntimeState::Destroyed,
                    "ingest rejection must surface the real pre-binding state, \
                     not a fabricated InvalidState{{Destroyed}}"
                );
            }
            other => panic!(
                "expected a typed InvalidState{{state}} for the unbound session, got {other:?}"
            ),
        }
    }

    #[tokio::test]
    async fn archive_path_imports_never_seen_committed_handoff_and_is_idempotent() {
        let machine = MeerkatMachine::ephemeral();
        let session_id = SessionId::new();
        machine
            .register_session(session_id.clone())
            .await
            .expect("register session");
        machine
            .apply_session_dsl_input(
                &session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::Retire {
                    session_id: crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
                },
                "Retire",
            )
            .await
            .expect("archive test must first reach generated Retired");

        let request_id =
            meerkat_core::image_generation::SwitchTurnRequestId::new(uuid::Uuid::new_v4());
        let handoff = crate::meerkat_machine_types::CommittedModelRoutingHandoff {
            request_id,
            originating_run_id: meerkat_core::lifecycle::RunId::new(),
            intent: meerkat_core::image_generation::SwitchTurnIntent {
                target_model: meerkat_core::lifecycle::run_primitive::ModelId::new("claude-opus-5"),
                duration: meerkat_core::image_generation::SwitchTurnDuration::UntilChanged,
                origin: meerkat_core::image_generation::SwitchTurnOrigin::Model {
                    reason:
                        meerkat_core::image_generation::SwitchTurnReasonTextDisposition::NotProvided,
                },
            },
        };

        for pass in 0..2 {
            let archived = machine
                .archive_unresolved_model_routing_handoffs_inner(
                    &session_id,
                    std::slice::from_ref(&handoff),
                )
                .await
                .expect("exact archive retry converges");
            assert_eq!(archived, vec![request_id], "archive pass {pass}");
            let state = machine
                .session_dsl_state(&session_id)
                .await
                .expect("observe generated archive state");
            assert_eq!(
                state.lifecycle_phase,
                crate::meerkat_machine::dsl::MeerkatPhase::Retired,
                "handoff import/archive must not revive the retired session"
            );
            assert_eq!(
                state
                    .model_routing_handoff
                    .get(&switch_request_key(request_id))
                    .map(|record| record.phase()),
                Some(crate::meerkat_machine::dsl::RoutingHandoffPhase::Archived)
            );
        }
    }

    /// The model-routing status projection must carry the session's typed
    /// provider identity from the machine-owned `current_session_llm_identity`
    /// — `None` before hydration, the hydrated provider after, and the
    /// SWAPPED provider after the identity is recommitted (the same machine
    /// fact the live `ReconfigureSessionLlmIdentity` transition writes).
    /// Consumers (the image auto-planner) read this instead of re-deriving a
    /// provider from the effective model string through the built-in catalog,
    /// which has no row for `ModelRegistry`-owned custom models.
    #[test]
    fn model_routing_status_projects_session_provider_from_generated_identity() {
        use crate::meerkat_machine::dsl as mm_dsl;

        let mut authority = crate::meerkat_machine::dsl_authority::new_initialized_authority(
            "initialize projection-test authority",
        );
        mm_dsl::MeerkatMachineMutator::apply(
            &mut authority,
            mm_dsl::MeerkatMachineInput::RegisterSession {
                session_id: mm_dsl::SessionId::from("projection-session"),
                runtime_epoch_id: None,
                initial_run_start_holds: std::collections::BTreeSet::new(),
            },
        )
        .expect("register session");

        // Pre-hydration: the machine holds no identity, so the projection
        // reports None rather than minting a provider from the model string.
        assert_eq!(
            project_model_routing_status(authority.state()).session_provider,
            None
        );

        let hydrate =
            |provider: mm_dsl::Provider| mm_dsl::MeerkatMachineInput::HydrateSessionLlmState {
                current_identity: mm_dsl::SessionLlmIdentity {
                    // Deliberately NOT a built-in catalog model: the projected
                    // provider must come from the typed identity, never from
                    // model-name inference.
                    model: "my-custom-model".to_string(),
                    provider,
                    self_hosted_server_id: None,
                    provider_params_repr: None,
                    auth_binding: None,
                },
                current_capability_surface: None,
                current_capability_surface_status:
                    mm_dsl::SessionLlmCapabilitySurfaceStatus::Unresolved,
                current_capability_base_filter: mm_dsl::ToolFilter::All,
            };

        mm_dsl::MeerkatMachineMutator::apply(&mut authority, hydrate(mm_dsl::Provider::Gemini))
            .expect("hydrate session llm identity");
        assert_eq!(
            project_model_routing_status(authority.state()).session_provider,
            Some(meerkat_core::Provider::Gemini)
        );

        // Identity swap: once the machine recommits a new current identity,
        // the projection follows the swapped provider.
        mm_dsl::MeerkatMachineMutator::apply(&mut authority, hydrate(mm_dsl::Provider::OpenAI))
            .expect("re-hydrate swapped session llm identity");
        assert_eq!(
            project_model_routing_status(authority.state()).session_provider,
            Some(meerkat_core::Provider::OpenAI)
        );
    }
}
