use super::*;

impl MobActor {
    pub(super) async fn begin_resume_post_topology_members(
        &mut self,
        mut pending: PendingResumeLifecycle,
        topology_result: Result<(), MobError>,
    ) {
        let ResumeLifecyclePhase::PostCommitTopology { post_commit_error } = pending.phase else {
            self.durable_uncertainty_fail_stop
                .record_unreplied(MobError::Internal(
                    "post-topology work lost its matching continuation".to_string(),
                ));
            tracing::error!("post-topology work lost its matching continuation");
            return;
        };
        // The topology reconciliation settled: MobMachine's topology fence
        // comes down here, before the post-commit work, not after it. The
        // resume's own post-commit steps mutate no graph. A member run can
        // wait on graph work the fence defers (a spawn, wire or retire tool
        // call), so a fence held across post-commit work that waits on such
        // a run let the resume and the run wait on each other forever.
        if let Err(error) = self.apply_explicit_resume_input(
            |attempt| mob_dsl::MobMachineInput::SettleExplicitResumeTopology { attempt },
            "settle_explicit_resume_topology",
        ) {
            // A committed lift leaves its mob settled whatever it answers.
            let _ = self.settle_committed_explicit_resume();
            let _ = pending.reply_tx.send(Err(error));
            return;
        }
        pending.phase = ResumeLifecyclePhase::PostCommitMembers {
            step: ResumePostCommitStep::OperationBindings,
            post_commit_error: post_commit_error.or(topology_result.err()),
        };
        pending
            .progress
            .awaiting_stage(crate::runtime::state::LifecycleProgressStage::ResumeOperationBindings);
        self.pending_resume_lifecycle = Some(pending);
        if self.dsl_authority.state().explicit_resume_cancel_requested {
            self.finish_resume_post_commit_members();
            return;
        }
        #[cfg(feature = "runtime-adapter")]
        if let Some(io) = self.resume_operation_binding_io() {
            // A member whose startup custody restore was deferred gets it
            // re-attempted once. One that stays deferred is no resume failure:
            // the member keeps its deferral (and its state), and the resume
            // proceeds; any other failure is retained as for a binding below.
            for identity in self.member_custody_unrestored_identities() {
                match self
                    .reattempt_deferred_member_custody_unprompted(&identity)
                    .await
                {
                    Ok(()) | Err(MobError::MemberCustodyDeferred { .. }) => {}
                    Err(error) => self.retain_resume_post_commit_error(error),
                }
            }
            let entries = self.roster.read().await.list().cloned().collect::<Vec<_>>();
            for entry in entries {
                // A member this resume settled as Broken has no serving
                // runtime to bind; its restore failure is its typed outcome.
                // Restoring owner custody against its unbound registration
                // would turn one member's outcome into a mob-wide post-commit
                // failure (#1251 isolation).
                if self
                    .dsl_authority
                    .state()
                    .member_restore_failures
                    .contains_key(&mob_dsl::AgentIdentity::from_domain(&entry.agent_identity))
                {
                    continue;
                }
                // A member that is not materialized has no session actor of
                // its own here: the provision of its wake (the shared cold
                // recipe) binds its owner context, so its session is neither
                // read nor registered here. A Dormant member waits for its
                // first delivery; a Waking one's wake is in flight, and by
                // now every open wake belongs to someone other than the lift
                // (the lift's own planned wakes settled before this pass), so
                // binding it here would race that wake's own binding.
                // MobMachine's residency decides it.
                if crate::runtime::boot_plan::domain_member_is_unmaterialized(
                    self.dsl_authority.state(),
                    &entry.agent_identity,
                ) {
                    continue;
                }
                // Nothing acts on a member whose custody restore stays
                // deferred.
                if self
                    .member_custody_unrestored(&entry.agent_identity)
                    .is_some()
                {
                    continue;
                }
                match self.prepare_restored_member_operation_binding(entry) {
                    Ok(Some(plan)) => {
                        let identity = plan.entry.agent_identity.clone();
                        let io = io.clone();
                        #[cfg(test)]
                        let hold = super::take_explicit_resume_member_binding_hold_for_test(
                            &self.definition.id,
                            &identity,
                        );
                        self.spawn_resume_post_commit_member(
                            ResumePostCommitStep::OperationBindings,
                            identity,
                            boxed_arm_future(|| async move {
                                #[cfg(test)]
                                if let Some((entered, release)) = hold {
                                    let _ = entered.send(());
                                    let _ = release.await;
                                }
                                Self::realize_restored_member_operation_binding(
                                    io,
                                    plan,
                                    RestoredOperationBindingSeam::ExplicitResumePostCommit,
                                )
                                .await?
                                .without_takeover(
                                    RestoredOperationBindingSeam::ExplicitResumePostCommit,
                                )
                            }),
                        );
                    }
                    Ok(None) => {}
                    Err(error) => self.retain_resume_post_commit_error(error),
                }
            }
        }
        self.observe_owed_resume_post_commit_member(
            crate::runtime::state::LifecycleProgressStage::ResumeOperationBindings,
        );
        if self.resume_post_commit_member_tasks.is_empty() {
            self.begin_resume_orchestrator_notifications().await;
        }
    }

    /// Name, in the resume's progress observation, a member whose post-commit
    /// work at `stage` is still owed, and how many members are owed in all. A
    /// stall then names a member the resume waits on, not the last member
    /// whose work finished, and reports the whole debt.
    fn observe_owed_resume_post_commit_member(
        &self,
        stage: crate::runtime::state::LifecycleProgressStage,
    ) {
        if let (Some(pending), Some(owed)) = (
            self.pending_resume_lifecycle.as_ref(),
            self.resume_post_commit_member_tasks.first(),
        ) {
            pending.progress.awaiting_owed_members(
                owed,
                self.resume_post_commit_member_tasks.len(),
                stage,
            );
        }
    }

    fn retain_resume_post_commit_error(&mut self, error: MobError) {
        tracing::warn!(%error, "resume post-commit work failed");
        match self
            .pending_resume_lifecycle
            .as_mut()
            .map(|pending| &mut pending.phase)
        {
            Some(ResumeLifecyclePhase::PostCommitMembers {
                post_commit_error, ..
            }) => {
                post_commit_error.get_or_insert(error);
            }
            _ => {
                self.durable_uncertainty_fail_stop
                    .record_unreplied(MobError::Internal(format!(
                        "resume post-commit error lost its post-commit continuation: {error}"
                    )));
            }
        }
    }

    fn spawn_resume_post_commit_member(
        &mut self,
        step: ResumePostCommitStep,
        identity: AgentIdentity,
        action: ActorCommandFuture<'static, Result<(), MobError>>,
    ) {
        let Some(attempt) = self.dsl_authority.state().explicit_resume_attempt.clone() else {
            self.durable_uncertainty_fail_stop
                .record_unreplied(MobError::Internal(
                    "post-commit member work has no resume authority".to_string(),
                ));
            tracing::error!("post-commit member work has no resume authority");
            return;
        };
        if !self
            .resume_post_commit_member_tasks
            .insert(identity.clone())
        {
            self.durable_uncertainty_fail_stop
                .record_unreplied(MobError::Internal(
                    "duplicate post-commit member task".to_string(),
                ));
            tracing::error!(%identity, "duplicate post-commit member task");
            return;
        }
        let worker = tokio::spawn(action);
        let command_tx = self.command_tx.clone();
        self.spawn_work("resume_post_commit_member_observer", async move {
            let outcome = match worker.await {
                Ok(result) => ResumePostCommitMemberOutcome::Settled(result),
                Err(error) => ResumePostCommitMemberOutcome::OwnerLost(error.to_string()),
            };
            if command_tx
                .send(RoutedMobCommand::internal(
                    MobCommand::ResumePostCommitMemberCompleted {
                        attempt,
                        step,
                        identity,
                        outcome,
                    },
                ))
                .await
                .is_err()
            {
                tracing::warn!("resume post-commit owner finished after the actor stopped");
            }
        });
    }

    pub(super) async fn resume_post_commit_member_completed(
        &mut self,
        attempt: mob_dsl::ResumeAttemptId,
        step: ResumePostCommitStep,
        identity: AgentIdentity,
        outcome: ResumePostCommitMemberOutcome,
    ) {
        let current_step =
            self.pending_resume_lifecycle
                .as_ref()
                .and_then(|pending| match &pending.phase {
                    ResumeLifecyclePhase::PostCommitMembers { step, .. } => Some(*step),
                    _ => None,
                });
        if self.dsl_authority.state().explicit_resume_attempt.as_ref() != Some(&attempt)
            || current_step != Some(step)
            || !self.resume_post_commit_member_tasks.contains(&identity)
        {
            tracing::warn!(%identity, "ignoring stale post-commit resume completion");
            return;
        }
        let result = match outcome {
            ResumePostCommitMemberOutcome::Settled(result) => result,
            ResumePostCommitMemberOutcome::OwnerLost(error) => {
                tracing::error!(%identity, %error, "post-commit owner disappeared without settlement");
                self.durable_uncertainty_fail_stop
                    .record_unreplied(MobError::Internal(format!(
                        "post-commit owner of member '{identity}' disappeared without settlement: {error}"
                    )));
                return;
            }
        };
        self.resume_post_commit_member_tasks.remove(&identity);
        if let Err(error) = result {
            self.retain_resume_post_commit_error(error);
        }
        let stage = match step {
            ResumePostCommitStep::OperationBindings => {
                crate::runtime::state::LifecycleProgressStage::ResumeOperationBindings
            }
            ResumePostCommitStep::OrchestratorNotification => {
                crate::runtime::state::LifecycleProgressStage::OrchestratorResumeNotification
            }
        };
        if let Some(pending) = self.pending_resume_lifecycle.as_ref() {
            pending.progress.member_progress(&identity, stage);
        }
        self.observe_owed_resume_post_commit_member(stage);
        if self.resume_post_commit_member_tasks.is_empty() {
            match step {
                ResumePostCommitStep::OperationBindings => {
                    self.begin_resume_orchestrator_notifications().await;
                }
                ResumePostCommitStep::OrchestratorNotification => {
                    self.finish_resume_post_commit_members();
                }
            }
        }
    }

    async fn begin_resume_orchestrator_notifications(&mut self) {
        let Some(pending) = self.pending_resume_lifecycle.as_mut() else {
            self.durable_uncertainty_fail_stop
                .record_unreplied(MobError::Internal(
                    "resume orchestrator notifications have no resume continuation".to_string(),
                ));
            return;
        };
        let ResumeLifecyclePhase::PostCommitMembers { step, .. } = &mut pending.phase else {
            self.durable_uncertainty_fail_stop
                .record_unreplied(MobError::Internal(
                "resume orchestrator notifications found the resume outside its post-commit phase"
                    .to_string(),
            ));
            return;
        };
        *step = ResumePostCommitStep::OrchestratorNotification;
        pending.progress.awaiting_stage(
            crate::runtime::state::LifecycleProgressStage::OrchestratorResumeNotification,
        );
        if self.dsl_authority.state().explicit_resume_cancel_requested || !self.has_orchestrator {
            self.finish_resume_post_commit_members();
            return;
        }
        if let Err(error) = self.apply_dsl_signal(
            mob_dsl::MobMachineSignal::ResumeOrchestrator,
            "resume_orchestrator_after_durable_resume",
        ) {
            self.retain_resume_post_commit_error(error);
            self.finish_resume_post_commit_members();
            return;
        }
        if self.notify_orchestrator_on_resume {
            let identities = self
                .definition
                .orchestrator
                .as_ref()
                .map(|orchestrator| {
                    self.dsl_authority
                        .state()
                        .active_member_identities_for_profile(&orchestrator.profile)
                })
                .unwrap_or_default();
            for identity in identities {
                let entry = self.roster.read().await.get(&identity).cloned();
                let plan = match entry {
                    Some(entry) => crate::runtime::builder::plan_orchestrator_resume_notification(
                        self.definition.as_ref(),
                        &entry,
                        &self.dsl_authority,
                    ),
                    None => Err(MobError::Internal(format!(
                        "active orchestrator '{identity}' has no roster entry during resume"
                    ))),
                };
                match plan {
                    // A queued injection (a local AutonomousHost orchestrator)
                    // completes without waiting on the orchestrator's turn: it
                    // stays this resume's own post-commit work.
                    Ok(Some(plan)) if plan.realizes_without_a_turn() => {
                        let service = Arc::clone(&self.session_service);
                        let provisioner = Arc::clone(&self.provisioner);
                        // The notification is injected into the
                        // orchestrator's inbox: the object it goes to is
                        // marked for the idle scan, looked up before and
                        // after the injection.
                        let idle_marks = Arc::clone(&self.idle_marks);
                        let session_id = plan.session_id().clone();
                        self.spawn_resume_post_commit_member(
                            ResumePostCommitStep::OrchestratorNotification,
                            identity,
                            boxed_arm_future(|| async move {
                                crate::runtime::idle_marks::note_session_inbox_handover(
                                    &idle_marks,
                                    provisioner.as_ref(),
                                    &session_id,
                                    crate::runtime::idle_marks::HandoverSite::ResumeNotification,
                                )
                                .await;
                                let outcome = crate::runtime::builder::realize_planned_orchestrator_resume_notification(
                                    plan, service.as_ref(), provisioner.as_ref(),
                                ).await;
                                crate::runtime::idle_marks::note_session_inbox_handover(
                                    &idle_marks,
                                    provisioner.as_ref(),
                                    &session_id,
                                    crate::runtime::idle_marks::HandoverSite::ResumeNotification,
                                )
                                .await;
                                outcome
                            }),
                        );
                    }
                    Ok(Some(plan)) => self.hand_off_orchestrator_resume_notification_turn(plan),
                    Ok(None) => {}
                    Err(error) => self.retain_resume_post_commit_error(error),
                }
            }
        }
        self.observe_owed_resume_post_commit_member(
            crate::runtime::state::LifecycleProgressStage::OrchestratorResumeNotification,
        );
        if self.resume_post_commit_member_tasks.is_empty() {
            self.finish_resume_post_commit_members();
        }
    }

    /// Hand a resume notification that runs the orchestrator's turn to the
    /// actor's lifecycle owner, as the cold resume does
    /// (`builder::realize_orchestrator_resume_notification_turn`). The
    /// explicit resume never waits on that turn: the turn's model and tool
    /// work can wait on this very resume (a mob tool that spawns, wires or
    /// retires), and a long turn would hold the lift short of ready. A failed
    /// notification is recorded as a mob event naming the orchestrator and its
    /// session and surfaces like every other orchestrator lifecycle delivery;
    /// it does not fail the resume. Nothing in the resume's completion reads
    /// that turn: MobMachine bound the coordinator (`ResumeOrchestrator`)
    /// before any notification is planned.
    fn hand_off_orchestrator_resume_notification_turn(
        &mut self,
        plan: crate::runtime::builder::OrchestratorResumeNotification,
    ) {
        let emitter = crate::runtime::events::MobEventEmitter::new(
            Arc::clone(&self.events),
            self.definition.id.clone(),
        );
        self.lifecycle_tasks.spawn(
            crate::runtime::builder::realize_orchestrator_resume_notification_turn(
                plan,
                Arc::clone(&self.session_service),
                Arc::clone(&self.provisioner),
                emitter,
            ),
        );
    }

    fn finish_resume_post_commit_members(&mut self) {
        if !self.resume_post_commit_member_tasks.is_empty() {
            tracing::error!("resume post-commit completion still has owned member tasks");
            self.durable_uncertainty_fail_stop
                .record_unreplied(MobError::Internal(
                    "resume post-commit completion still has owned member tasks".to_string(),
                ));
            return;
        }
        let Some(pending) = self.pending_resume_lifecycle.take() else {
            self.durable_uncertainty_fail_stop
                .record_unreplied(MobError::Internal(
                    "resume post-commit completion has no resume continuation".to_string(),
                ));
            return;
        };
        let ResumeLifecyclePhase::PostCommitMembers {
            post_commit_error, ..
        } = pending.phase
        else {
            self.durable_uncertainty_fail_stop
                .record_unreplied(MobError::Internal(
                    "resume post-commit completion found the resume outside its post-commit phase"
                        .to_string(),
                ));
            return;
        };
        let result = if self.dsl_authority.state().explicit_resume_cancel_requested {
            Err(MobError::LifecycleOperationPending {
                intent: "explicit_resume post-commit work superseded by lifecycle control"
                    .to_string(),
            })
        } else {
            post_commit_error.map_or(Ok(()), Err)
        };
        // The topology settled when its reconciliation did
        // (`begin_resume_post_topology_members`). The attempt's end seals the
        // plan and queues the stuck-retirement re-drives, whatever the answer.
        let result = self.finish_explicit_resume_attempt(result);
        let _ = pending.reply_tx.send(result);
    }
}
