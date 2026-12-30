use super::*;
use crate::runtime::provision_guard::RetainedProvisionCustody;
use crate::runtime::provisioner::{ProvisionAttemptFailure, RetainedProvisionEffects};

/// Repair advice of a member left Broken by an explicit resume that could not
/// certify the cleanup of its own attempt. One sentence for the member's
/// Broken error (both sites) and for the log line of its parked custody. The
/// cause reaches these sites as text, so the sentence tells the two cases
/// apart in words: a member whose cause is a Recovery corruption is left as
/// it is (its retire, respawn and rotation are refused in that state), and
/// retire or respawn is the repair of every other cause.
const UNCERTIFIED_RESUME_REPAIR_ADVICE: &str = "the member is Broken; if the cause is a Recovery corruption, leave the member as it is: do not retire, respawn or rotate it (all are refused in this state and leave the mob unable to start), send it nothing, keep a copy of the state directory, and see Known limitations in the release notes; for any other cause, repair required: retire or respawn the member (not for a Recovery corruption)";

/// What the attempt that parks a custody settled for its member. Only a
/// member this attempt leaves Broken gets its repair advice in the log line
/// of the parked custody: a member settled accepted is live, and a member
/// whose work settled earlier got its advice then.
#[derive(Clone, Copy)]
enum ParkedCustodyMember {
    LeftBroken,
    SettledElsewhere,
}

/// The log line of a custody an explicit resume parks.
const PARKED_CUSTODY_LOG_LINE: &str =
    "explicit resume cannot certify member cleanup; custody remains parked";

/// [`PARKED_CUSTODY_LOG_LINE`], followed by the member's repair advice when
/// the attempt leaves that member Broken.
fn parked_custody_log_line(member: ParkedCustodyMember) -> std::borrow::Cow<'static, str> {
    match member {
        ParkedCustodyMember::LeftBroken => std::borrow::Cow::Owned(format!(
            "{PARKED_CUSTODY_LOG_LINE}; {UNCERTIFIED_RESUME_REPAIR_ADVICE}"
        )),
        ParkedCustodyMember::SettledElsewhere => {
            std::borrow::Cow::Borrowed(PARKED_CUSTODY_LOG_LINE)
        }
    }
}

impl MobActor {
    pub(super) async fn continue_explicit_resume_after_rebuild(&mut self) {
        if !self
            .dsl_authority
            .state()
            .explicit_resume_member_work
            .is_empty()
        {
            return;
        }
        // The lift's plan still has members to reach: it dispatches them as
        // its open wakes close (`boot_lift`), and the lift goes on after the
        // last of them settled.
        if self.explicit_resume_boot_dispatch_pending() {
            return;
        }
        let Some(pending) = self.pending_resume_lifecycle.take_if(|pending| {
            matches!(
                pending.phase,
                ResumeLifecyclePhase::RebuildingMembers { .. }
            )
        }) else {
            tracing::error!("settled resume member work lost its rebuilding continuation");
            self.durable_uncertainty_fail_stop
                .record_unreplied(MobError::Internal(
                    "settled resume member work lost its rebuilding continuation".to_string(),
                ));
            return;
        };
        let PendingResumeLifecycle {
            phase,
            admission,
            progress,
            reply_tx,
            ..
        } = pending;
        let ResumeLifecyclePhase::RebuildingMembers { post_commit_error } = phase else {
            let _ = reply_tx.send(Err(self.durable_uncertainty_fail_stop.record(
                MobError::Internal("resume continuation was not rebuilding members".to_string()),
            )));
            return;
        };
        if self.dsl_authority.state().explicit_resume_cancel_requested {
            // The rebuilt members are settled as every other member is: the
            // lifecycle control that superseded the resume takes them over.
            let _ = self.settle_held_member_readiness(Vec::new()).await;
            let result =
                self.finish_explicit_resume_attempt(Err(MobError::LifecycleOperationPending {
                    intent: "explicit_resume superseded by lifecycle control".to_string(),
                }));
            let _ = reply_tx.send(result);
            return;
        }
        // A lift that rebuilt no attachment observed its members' readiness
        // before the durable Resume (settled), and each member its plan
        // materialized ran its readiness in its own wake, which this resume
        // joined and settled. Nothing is left to observe, and MobMachine
        // admits one readiness per resume attempt.
        if self.dsl_authority.state().explicit_resume_readiness_settled {
            let _ = self.settle_held_member_readiness(Vec::new()).await;
            self.begin_resume_lifecycle_post_commit(
                admission,
                progress,
                post_commit_error,
                reply_tx,
            )
            .await;
            return;
        }
        progress
            .awaiting_stage(crate::runtime::state::LifecycleProgressStage::PostRebuildReadiness);
        match self.collect_member_readiness_targets(false).await {
            Err(error) => {
                let _ = self.settle_held_member_readiness(Vec::new()).await;
                self.begin_resume_lifecycle_post_commit(
                    admission,
                    progress,
                    post_commit_error.or(Some(error)),
                    reply_tx,
                )
                .await;
            }
            Ok(None) => {
                let _ = self.settle_held_member_readiness(Vec::new()).await;
                self.begin_resume_lifecycle_post_commit(
                    admission,
                    progress,
                    post_commit_error,
                    reply_tx,
                )
                .await;
            }
            Ok(Some(mut targets)) => {
                // Each rebuilt member ran its own readiness right after its
                // acceptance, before its work settled, and is Live or Broken.
                // A member still held Waking for a readiness pass (none, once
                // every member's work settled) is settled by this one.
                targets.extend(self.held_member_readiness_targets().await);
                let target_epochs: BTreeMap<_, _> = {
                    let epochs = &self.dsl_authority.state().member_materialization_epoch;
                    targets
                        .iter()
                        .filter_map(|target| {
                            let identity =
                                mob_dsl::AgentIdentity::from_domain(&target.entry.agent_identity);
                            let epoch = epochs.get(&identity).cloned()?;
                            Some((identity, epoch))
                        })
                        .collect()
                };
                self.spawn_resume_readiness_fanout(
                    targets,
                    Some(progress.clone()),
                    PendingResumeLifecycle {
                        ticket: ResumeStepTicket::default(),
                        phase: ResumeLifecyclePhase::PostCommitReadiness {
                            post_commit_error,
                            target_epochs,
                        },
                        admission,
                        progress,
                        reply_tx,
                    },
                )
                .await;
            }
        }
    }

    fn classify_explicit_resume_work(
        &mut self,
        work: &ExplicitResumeMemberWork,
    ) -> Result<mob_dsl::ResumeMemberOutcomeDisposition, MobError> {
        let identity = mob_dsl::AgentIdentity::from_domain(&work.rebuild.entry.agent_identity);
        let effects = self.apply_dsl_input_collect_effects(
            mob_dsl::MobMachineInput::ClassifyExplicitResumeMemberOutcome {
                attempt: work.attempt.clone(),
                agent_identity: identity.clone(),
                binding: work.binding.clone(),
            },
            "classify_explicit_resume_member_outcome",
        )?;
        effects
            .into_iter()
            .find_map(|effect| match effect {
                mob_dsl::MobMachineEffect::ExplicitResumeMemberOutcomeClassified {
                    attempt,
                    agent_identity,
                    binding,
                    disposition,
                } if attempt == work.attempt
                    && agent_identity == identity
                    && binding == work.binding =>
                {
                    Some(disposition)
                }
                _ => None,
            })
            .ok_or_else(|| {
                MobError::Internal("resume outcome classifier emitted no exact verdict".to_string())
            })
    }

    pub(super) fn retain_explicit_resume_error(&mut self, error: MobError) {
        match self
            .pending_resume_lifecycle
            .as_mut()
            .map(|pending| &mut pending.phase)
        {
            Some(ResumeLifecyclePhase::RebuildingMembers { post_commit_error }) => {
                post_commit_error.get_or_insert(error);
            }
            _ => {
                tracing::error!(%error, "resume error lost its rebuilding continuation");
                self.durable_uncertainty_fail_stop
                    .record_unreplied(MobError::Internal(format!(
                        "resume error lost its rebuilding continuation: {error}"
                    )));
            }
        }
    }

    /// End a rebuilt member's open wake attempt retryable for a restore
    /// error that clears on its own
    /// ([`crate::runtime::builder::restore_error_is_retryable`]): the member
    /// is Dormant again and a boot obligation it owes stays owed with its
    /// retry armed. That is the member's own outcome: the explicit resume
    /// answers Ok for it. A refused resolution is what the resume answers
    /// instead (the attempt is then abandoned before the member's work
    /// settles).
    ///
    /// A host store that refuses the member's session for a poisoned scope
    /// is written here as a warning, once for the member's session
    /// ([`super::member_status_lane::warn_poisoned_scope_retry_once`]): the
    /// resume answers Ok for the member, and a member that owes no boot work
    /// gets no owed retry that would write the line. Every other cause keeps
    /// its INFO line.
    fn resolve_explicit_resume_member_retryable(
        &mut self,
        identity: &mob_dsl::AgentIdentity,
        attempt: u64,
        error: MobError,
    ) {
        match self.apply_dsl_signal_collect_transition(
            mob_dsl::MobMachineSignal::ResolveMemberRevivalRetryable {
                agent_identity: identity.clone(),
                attempt,
                kind: mob_dsl::MemberWakeRetryableKind::ResumeGateUnavailable,
            },
            "resolve_retryable_explicit_resume_member",
        ) {
            Ok(_) => {
                let member = AgentIdentity::from(identity.0.as_str());
                if crate::runtime::builder::restore_error_is_poisoned_scope(&error) {
                    super::member_status_lane::warn_poisoned_scope_retry_once(
                        &self.member_status_view_reads,
                        self.dsl_authority.state(),
                        &self.definition.id,
                        &member,
                        &error,
                    );
                } else {
                    tracing::info!(
                        mob_id = %self.definition.id,
                        agent_identity = %identity.0,
                        %error,
                        "an explicitly resumed member's restore waits on work in flight or an unavailable store; its owed retry is armed"
                    );
                }
                self.schedule_owed_member_wake_retry(&member);
            }
            Err(refused) => self.retain_explicit_resume_error(refused),
        }
    }

    pub(super) async fn explicit_resume_member_observed(
        &mut self,
        work: Arc<ExplicitResumeMemberWork>,
        observation: Result<ExplicitResumeLiveObservation, MobError>,
    ) {
        match self.classify_explicit_resume_work(&work) {
            Ok(mob_dsl::ResumeMemberOutcomeDisposition::Current) => {}
            Ok(mob_dsl::ResumeMemberOutcomeDisposition::RollbackRequired) => {
                self.explicit_resume_member_settled(
                    work,
                    ExplicitResumeMemberCompletion::Superseded,
                )
                .await;
                return;
            }
            Err(error) => {
                tracing::warn!(%error, "discarding stale resume observation without provisioning");
                return;
            }
        }
        let observation = match observation {
            Ok(observation) => observation,
            Err(error) => {
                self.explicit_resume_member_settled(
                    work,
                    ExplicitResumeMemberCompletion::ObservationFailed(error),
                )
                .await;
                return;
            }
        };
        if matches!(observation, ExplicitResumeLiveObservation::AlreadyLive) {
            // The live actor keeps its registration: no new one applies the
            // run-start hold the host's build preparation staged.
            if work.rebuild.build_hold_staged {
                self.unstage_member_build_hold(&work.rebuild.bridge_session_id)
                    .await;
            }
            self.spawn_explicit_resume_provision(work, None);
            return;
        }
        let identity = mob_dsl::AgentIdentity::from_domain(&work.rebuild.entry.agent_identity);
        let observed = match &observation {
            ExplicitResumeLiveObservation::DurableMissing => {
                mob_dsl::MemberLiveMaterializationObservationKind::DurableSnapshotMissing
            }
            ExplicitResumeLiveObservation::DurablePresent { .. } => {
                mob_dsl::MemberLiveMaterializationObservationKind::DurableSnapshotPresent
            }
            ExplicitResumeLiveObservation::AlreadyLive => {
                self.durable_uncertainty_fail_stop
                    .record_unreplied(MobError::Internal(format!(
                        "resume member '{}' was observed live after its live observation was handled",
                        work.rebuild.entry.agent_identity
                    )));
                return;
            }
        };
        let reason = match observed {
            mob_dsl::MemberLiveMaterializationObservationKind::DurableSnapshotMissing => {
                format!(
                    "missing bridge session snapshot for '{}'",
                    work.rebuild.bridge_session_id
                )
            }
            mob_dsl::MemberLiveMaterializationObservationKind::DurableSnapshotPresent => {
                format!(
                    "live session materialization missing for '{}'",
                    work.rebuild.bridge_session_id
                )
            }
        };
        let effects = match self.apply_dsl_input_collect_effects(
            mob_dsl::MobMachineInput::ClassifyExplicitResumeMemberLive {
                attempt: work.attempt.clone(),
                agent_identity: identity.clone(),
                binding: work.binding.clone(),
                observation: observed,
                reason: reason.clone(),
            },
            "classify_explicit_resume_member_live",
        ) {
            Ok(effects) => effects,
            Err(error) => {
                self.explicit_resume_member_settled(
                    work,
                    ExplicitResumeMemberCompletion::ObservationFailed(error),
                )
                .await;
                return;
            }
        };
        let verdict = effects.into_iter().find_map(|effect| match effect {
            mob_dsl::MobMachineEffect::MemberLiveMaterializationClassified {
                agent_identity,
                observation,
                verdict,
                ..
            } if agent_identity == identity && observation == observed => Some(verdict),
            _ => None,
        });
        match verdict {
            Some(mob_dsl::MemberRevivalVerdictKind::BrokenRecorded) => {
                // Nothing is provisioned for a Broken member: no registration
                // applies the run-start hold its build preparation staged.
                if work.rebuild.build_hold_staged {
                    self.unstage_member_build_hold(&work.rebuild.bridge_session_id)
                        .await;
                }
                self.record_member_restore_failure(
                    &work.rebuild.entry.agent_identity,
                    crate::runtime::handle::RestoreFailureDiagnostic {
                        bridge_session_id: Some(work.rebuild.bridge_session_id.clone()),
                        reason,
                        hold: None,
                        cause_data: None,
                        registration_refusal: None,
                    },
                )
                .await;
                self.explicit_resume_member_settled(work, ExplicitResumeMemberCompletion::Accepted)
                    .await;
            }
            Some(mob_dsl::MemberRevivalVerdictKind::ReviveAuthorized) => {
                let ExplicitResumeLiveObservation::DurablePresent { profile } = observation else {
                    self.durable_uncertainty_fail_stop
                        .record_unreplied(MobError::Internal(
                            "resume revival authorization disagrees with durable observation"
                                .to_string(),
                        ));
                    tracing::error!(
                        "resume revival authorization disagrees with durable observation"
                    );
                    return;
                };
                // The rebuild request carries the overlay the member is rebuilt
                // with (see `recustomized_rebuild_overlay`), and the continuity
                // intent its incarnation was spawned with, read before the
                // recipe takes its provision owner. The recipe composes the
                // member's local tool sources under the tool discovery choice
                // its build carries, resolved here for its role.
                let recipe = match profile {
                    Ok(profile) => {
                        let continuity_intent = Box::pin(self.recorded_member_continuity_intent(
                            &work.rebuild.entry,
                            &work.rebuild.bridge_session_id,
                        ))
                        .await;
                        match continuity_intent {
                            Ok(continuity_intent) => self
                                .member_tool_discovery(&work.rebuild.entry.role, &profile.profile)
                                .await
                                .and_then(|tool_discovery| {
                                    self.explicit_resume_provision_recipe(
                                        &work,
                                        *profile,
                                        &tool_discovery,
                                        continuity_intent,
                                    )
                                }),
                            Err(error) => Err(error),
                        }
                    }
                    Err(error) => Err(error),
                };
                match recipe {
                    Ok(recipe) => self.spawn_explicit_resume_provision(work, Some(recipe)),
                    Err(error) => {
                        self.explicit_resume_member_settled(
                            work,
                            ExplicitResumeMemberCompletion::Failed(error),
                        )
                        .await;
                    }
                }
            }
            None => {
                tracing::error!("resume member classification emitted no matching verdict");
                self.durable_uncertainty_fail_stop
                    .record_unreplied(MobError::Internal(
                        "resume member classification emitted no matching verdict".to_string(),
                    ));
            }
        }
    }

    /// The continuity intent `entry`'s incarnation was spawned with, read from
    /// the current epoch of the mob's journal as a cold restore reads it. An
    /// explicit resume and a warm revival provision the member with it, so a
    /// durable worker is rebuilt with its resume gate. A member whose own spawn
    /// the epoch does not hold is refused on `session_id`, never rebuilt as
    /// ephemeral.
    ///
    /// The read is the member wake path's: the continuity index the actor's
    /// start seeded, caught up to the journal by cursor first, so it folds
    /// the events appended since its last read and never replays the journal
    /// per member.
    pub(super) async fn recorded_member_continuity_intent(
        &mut self,
        entry: &RosterEntry,
        session_id: &SessionId,
    ) -> Result<crate::runtime::SpawnContinuityIntent, MobError> {
        self.member_wakes
            .continuity
            .refresh(&self.events, &self.definition.id)
            .await?;
        let recorded = self
            .member_wakes
            .continuity
            .slice_for(&entry.agent_identity);
        crate::runtime::builder::entry_continuity_intent(&recorded, entry).map_err(|reason| {
            MobError::MemberRestoreFailed {
                member_id: entry.agent_identity.clone(),
                session_id: Some(session_id.clone()),
                reason,
                hold: None,
                cause_data: None,
            }
        })
    }

    fn explicit_resume_provision_recipe(
        &mut self,
        work: &ExplicitResumeMemberWork,
        tooling: super::super::identity_change::RebuildToolProfile,
        tool_discovery: &crate::build::MemberToolDiscovery,
        continuity_intent: crate::runtime::SpawnContinuityIntent,
    ) -> Result<Box<DeferredResumeProvision>, MobError> {
        let super::super::identity_change::RebuildToolProfile {
            profile,
            handoff,
            model_updated,
        } = tooling;
        let entry = &work.rebuild.entry;
        self.authorize_spawn_profile_material(
            &entry.agent_identity,
            &entry.role,
            &profile,
            "explicit_resume_profile",
        )?;
        let external_tools = self.external_tools_for_profile(
            &profile,
            tool_discovery,
            work.rebuild.restore_spec.external_tools.clone(),
        )?;
        let identity = mob_dsl::AgentIdentity::from_domain(&entry.agent_identity);
        let session_id = mob_dsl::SessionId::from_domain(&work.rebuild.bridge_session_id);
        let transition = self.apply_dsl_signal_collect_transition(
            mob_dsl::MobMachineSignal::RecoverMemberSessionBinding {
                agent_identity: identity.clone(),
                agent_runtime_id: work.binding.agent_runtime_id.clone(),
                bridge_session_id: session_id.clone(),
                replacing: Some(session_id.clone()),
            },
            "explicit_resume_provision_owner",
        )?;
        if !transition.effects().iter().any(|effect| {
            matches!(
                effect,
                mob_dsl::MobMachineEffect::SessionProvisionOperationOwnerAuthorized {
                    agent_identity,
                    session_id: authorized_session,
                } if agent_identity == &identity && authorized_session == &session_id
            )
        }) {
            return Err(MobError::Internal(
                "explicit resume did not receive its exact provision owner".to_string(),
            ));
        }
        let crate::launch::MemberLaunchMode::Resume {
            resume_from_role, ..
        } = &work.rebuild.restore_spec.launch_mode
        else {
            return Err(MobError::Internal(
                "resume recipe lost its launch mode".to_string(),
            ));
        };
        let bundle_tools =
            super::super::tools::resolve_profile_bundle_tools(&profile, &self.tool_bundles);
        Ok(Box::new(DeferredResumeProvision {
            definition: Arc::clone(&self.definition),
            mob_incarnation: self.incarnation,
            realm_profile_store: self.realm_profile_store.clone(),
            profile_name: entry.role.clone(),
            agent_identity: entry.agent_identity.clone(),
            profile,
            external_tools,
            tool_discovery: tool_discovery.clone(),
            bundle_tools,
            compaction_curator_override: work
                .rebuild
                .restore_spec
                .compaction_curator_override
                .clone(),
            // No context: the rebuild carries the session's persisted one
            // forward (`build_resumed_agent_config`).
            context: None,
            // A fork-derived member is rebuilt with its persisted lineage.
            fork_source: entry.fork_source.clone(),
            labels: Some(entry.labels.clone()),
            additional_instructions: None,
            shell_env: None,
            tool_handoff: handoff,
            tool_access_policy: None,
            // The admission the rebuild request carries: the host's, decided
            // by MobMachine from the member's lineage when the rebuild was
            // prepared (`rebuild_explicit_resume_member_sessions`).
            tool_dispatch_admission: work.rebuild.restore_spec.tool_dispatch_admission.clone(),
            web_search_override: Default::default(),
            // The restore spec's policy choice (the host customizer's, for an
            // ordinary member) wins over the durable binding; no choice keeps
            // it. The current registry realizes either.
            application_tool_policy: work.rebuild.restore_spec.application_tool_policy.clone(),
            tool_consequence_policy_registry: self.tool_consequence_policy_registry.clone(),
            system_prompt_override: None,
            resume_from_role: resume_from_role.clone(),
            model_updated,
            model_reset: work.model_reset.clone(),
            resume_id: work.rebuild.bridge_session_id.clone(),
            prompt: ContentInput::from(
                self.fallback_spawn_prompt(&entry.role, &entry.agent_identity),
            ),
            budget_limits: None,
            keep_alive: entry.runtime_mode == crate::MobRuntimeMode::AutonomousHost,
            default_llm_client: self.default_llm_client.clone(),
            binding: crate::RuntimeBinding::Session,
            peer_name: render_member_comms_name(
                self.definition.id.as_str(),
                entry.role.as_str(),
                entry.agent_identity.as_str(),
            )?,
            owner_bridge_session_id: None,
            ops_registry: None,
            generated_self_owned_operation_owner: Some(work.rebuild.bridge_session_id.clone()),
            direct_member_incarnation: None,
            // An explicit resume rebuilds the roster's own incarnation of
            // the member.
            member_generation: Some(entry.generation),
            continuity_intent,
            // The customized restore spec's binding, as a boot restore
            // applies it; `None` keeps the one the session recorded.
            auth_binding: work.rebuild.restore_spec.auth_binding.clone(),
        }))
    }

    fn spawn_explicit_resume_provision(
        &mut self,
        work: Arc<ExplicitResumeMemberWork>,
        recipe: Option<Box<DeferredResumeProvision>>,
    ) {
        let service = Arc::clone(&self.session_service);
        let provisioner = Arc::clone(&self.provisioner);
        let readiness = self.detached_member_readiness_context();
        let command_tx = self.command_tx.clone();
        let worker_work = Arc::clone(&work);
        let worker = tokio::spawn(async move {
            let result = provision_explicit_resume_member(
                &worker_work,
                recipe,
                service,
                Arc::clone(&provisioner),
                readiness,
            )
            .await;
            deliver_explicit_resume_provision(worker_work, result, provisioner, command_tx).await;
        });
        let command_tx = self.command_tx.clone();
        // The observer can be aborted with the actor; the custody owner must
        // continue to either transfer ownership or acknowledge compensation.
        self.spawn_work("explicit_resume_provision_observer", async move {
            if let Err(error) = worker.await {
                let failure = ProvisionAttemptFailure::unproven(MobError::Internal(format!(
                    "resume provisioning owner failed before settlement: {error}"
                )));
                let _ = command_tx
                    .send(RoutedMobCommand::internal(
                        MobCommand::ResumeLifecycleMemberUnproven {
                            work,
                            failure,
                            stage: UnprovenResumeCustodyStage::BeforeAcceptance,
                        },
                    ))
                    .await;
            }
        });
    }

    pub(super) async fn explicit_resume_member_ready(
        &mut self,
        work: Arc<ExplicitResumeMemberWork>,
        applied_migration: Option<super::super::fork_build::RetainedOverlayOrigin>,
        recovered_endpoint: Option<TrustedPeerDescriptor>,
        decision_tx: oneshot::Sender<ExplicitResumeMemberDecision>,
    ) {
        let decision = match self.classify_explicit_resume_work(&work) {
            Ok(mob_dsl::ResumeMemberOutcomeDisposition::Current) => {
                let accepted = self
                    .accept_explicit_resume_member(&work, applied_migration, recovered_endpoint)
                    .await;
                match accepted {
                    Ok(()) => ExplicitResumeMemberDecision::Accept,
                    Err(error) => ExplicitResumeMemberDecision::Rollback(
                        ExplicitResumeCleanupReason::Failed(error),
                    ),
                }
            }
            Ok(mob_dsl::ResumeMemberOutcomeDisposition::RollbackRequired) => {
                ExplicitResumeMemberDecision::Rollback(ExplicitResumeCleanupReason::Superseded)
            }
            Err(error) => {
                tracing::warn!(%error, "resume offer no longer has exact outcome authority");
                ExplicitResumeMemberDecision::Rollback(ExplicitResumeCleanupReason::Failed(error))
            }
        };
        if decision_tx.send(decision).is_err() {
            tracing::error!("resume custody owner disappeared before its ownership decision");
            self.durable_uncertainty_fail_stop
                .record_unreplied(MobError::Internal(
                    "resume custody owner disappeared before its ownership decision".to_string(),
                ));
        }
    }

    /// Only this incarnation may publish either its effective overrides
    /// or, on acceptance of a migration, its retained fork inputs.
    pub(super) async fn publish_explicit_resume_overrides(&self, entry: &RosterEntry) -> bool {
        let mut roster = self.roster.write().await;
        let mut snapshot = roster.snapshot();
        let Some(current) = snapshot
            .get_by_identity_mut(&entry.agent_identity)
            .filter(|current| current.generation == entry.generation)
        else {
            return false;
        };
        current
            .effective_profile_override
            .clone_from(&entry.effective_profile_override);
        current
            .effective_model_override
            .clone_from(&entry.effective_model_override);
        *roster = super::super::roster_authority::RosterAuthority::from_roster(snapshot);
        true
    }

    async fn accept_explicit_resume_member(
        &mut self,
        work: &ExplicitResumeMemberWork,
        applied_migration: Option<super::super::fork_build::RetainedOverlayOrigin>,
        recovered_endpoint: Option<TrustedPeerDescriptor>,
    ) -> Result<(), MobError> {
        let entry = &work.rebuild.entry;
        if let Some(endpoint) = recovered_endpoint {
            let event = crate::runtime::builder::append_recovered_session_binding(
                &mut self.dsl_authority,
                &self.events,
                &self.definition.id,
                entry,
                &work.rebuild.bridge_session_id,
                Some(endpoint),
                "explicit_resume_upgrade_recovered_member_peer_endpoint",
            )
            .await?;
            self.roster.write().await.apply_event(&event);
            self.publish_machine_state_projection();
        }
        let identity = mob_dsl::AgentIdentity::from_domain(&entry.agent_identity);
        if let Some(attempt) = work.wake_attempt {
            self.resolve_explicit_resume_member_bound(&identity, attempt)?;
            // Held Waking until its own readiness, run right after this
            // acceptance, settles it Live (or Broken).
            self.startup_boot_attempts
                .insert(entry.agent_identity.clone(), attempt);
        }
        if let Some(origin) = applied_migration
            && self.publish_explicit_resume_overrides(entry).await
        {
            let spec = &work.rebuild.restore_spec;
            let mut retained = self.per_spawn_external_tools.write().await;
            retained.retain(&entry.agent_identity, spec.external_tools.clone(), origin);
            retained.retain_dispatch_admission(
                &entry.agent_identity,
                spec.tool_dispatch_admission.is_some(),
            );
        }
        self.restore_diagnostics
            .write()
            .await
            .remove(&entry.agent_identity);
        // The rebuilt session was built with the accept of its comms
        // listeners held. The Resume restores the member's trust rows in its
        // topology step, whose completion releases them; so does every end
        // of the attempt.
        #[cfg(feature = "runtime-adapter")]
        self.explicit_resume_held_listeners
            .take(self.provisioner.as_ref(), &work.rebuild.member_ref)
            .await;
        Ok(())
    }

    /// Resolve the wake attempt the rebuild of `identity` holds bound: the
    /// member's runtime binding is requested, and the member stays Waking.
    /// Its own readiness, run right after its acceptance, then settles it Live
    /// (Live means ready), or Broken with its readiness failure; its topology
    /// runs with the resume's, as for every member the resume finds live. A
    /// stale attempt (the member's wake was abandoned or superseded meanwhile)
    /// is the machine's no-op, and the rebuild is refused, so its provision
    /// is rolled back rather than committed.
    fn resolve_explicit_resume_member_bound(
        &mut self,
        identity: &mob_dsl::AgentIdentity,
        attempt: u64,
    ) -> Result<(), MobError> {
        let transition = self.apply_dsl_signal_collect_transition(
            mob_dsl::MobMachineSignal::ResolveMemberRevivalBound {
                agent_identity: identity.clone(),
                attempt,
            },
            "resolve_explicit_resume_member_bound",
        )?;
        if !crate::runtime::boot_plan::wake_feedback_applied(
            transition.effects(),
            identity,
            attempt,
        ) {
            return Err(MobError::Internal(format!(
                "the wake attempt {attempt} of '{}' was superseded before its explicit resume settled",
                identity.0
            )));
        }
        Ok(())
    }

    pub(super) async fn explicit_resume_member_settled(
        &mut self,
        work: Arc<ExplicitResumeMemberWork>,
        completion: ExplicitResumeMemberCompletion,
    ) {
        // An accepted member is held Waking until its readiness settles it
        // (Live means ready). It runs that readiness now, its own, and its
        // work settles once the readiness resolved its attempt: the resume's
        // readiness stage only begins once every member's work settled.
        if matches!(completion, ExplicitResumeMemberCompletion::Accepted)
            && self.explicit_resume_member_held_for_readiness(&work)
        {
            self.spawn_explicit_resume_member_readiness(work).await;
            return;
        }
        // A rebuild that was not accepted leaves no registration to apply the
        // run-start hold its host's build preparation staged.
        if !matches!(completion, ExplicitResumeMemberCompletion::Accepted)
            && work.rebuild.build_hold_staged
        {
            self.unstage_member_build_hold(&work.rebuild.bridge_session_id)
                .await;
        }
        let identity = mob_dsl::AgentIdentity::from_domain(&work.rebuild.entry.agent_identity);
        let (failure, answered) = match completion {
            ExplicitResumeMemberCompletion::Failed(error) => (Some(error), false),
            ExplicitResumeMemberCompletion::ObservationFailed(error) => (Some(error), true),
            ExplicitResumeMemberCompletion::Accepted
            | ExplicitResumeMemberCompletion::Superseded => (None, false),
        };
        if let Some(error) = failure {
            if matches!(
                self.classify_explicit_resume_work(&work),
                Ok(mob_dsl::ResumeMemberOutcomeDisposition::Current)
            ) {
                // Only the rebuild's own, still open wake attempt resolves the
                // member Broken; a stale attempt is the machine's no-op.
                let open_attempt = work.wake_attempt.filter(|attempt| {
                    self.dsl_authority
                        .state()
                        .member_wake_attempts
                        .get(&identity)
                        == Some(attempt)
                });
                if let Some(attempt) = open_attempt
                    && crate::runtime::builder::restore_error_is_retryable(&error)
                {
                    // Work still in flight on the member's session (its
                    // attachment's takeover) or a store that cannot serve it
                    // now never breaks the member: its attempt ends retryable
                    // (Dormant, a boot obligation kept owed) and the resume
                    // answers the typed error.
                    self.resolve_explicit_resume_member_retryable(&identity, attempt, error);
                } else if let Some(attempt) = open_attempt {
                    let (signal, reason) = Self::member_revival_failure_signal(
                        identity.clone(),
                        attempt,
                        &work.rebuild.bridge_session_id,
                        &error,
                    );
                    let resolved = self
                        .apply_dsl_signal_collect_transition(
                            signal,
                            "resolve_failed_explicit_resume_member",
                        )
                        .map(|transition| {
                            crate::runtime::boot_plan::wake_feedback_applied(
                                transition.effects(),
                                &identity,
                                attempt,
                            )
                        });
                    match resolved {
                        Err(error) => self.retain_explicit_resume_error(error),
                        Ok(true) => {
                            self.record_member_restore_failure(
                                &work.rebuild.entry.agent_identity,
                                crate::runtime::handle::RestoreFailureDiagnostic {
                                    bridge_session_id: Some(work.rebuild.bridge_session_id.clone()),
                                    reason,
                                    hold: error.durable_resume_hold(),
                                    cause_data: error.structured_data(),
                                    registration_refusal: None,
                                },
                            )
                            .await;
                        }
                        // The attempt closed meanwhile: the machine kept the
                        // member's state, and nothing is recorded here.
                        Ok(false) => {}
                    }
                    // A member whose observation failed, before MobMachine
                    // authorized its revival, is the resume's typed answer,
                    // as a member it could not prepare is. A failure after
                    // that authorization (the member's recipe, provision or
                    // custody) is the member's own outcome, and the resume
                    // answers Ok for it.
                    if answered {
                        self.retain_explicit_resume_member_failure(error);
                    }
                } else {
                    self.retain_explicit_resume_error(error);
                }
            }
        }
        self.settle_explicit_resume_member_work(work).await;
    }

    /// Settle `work`'s member in MobMachine and let the resume go on. Settle
    /// requires the member's wake attempt closed. A resume that ends without
    /// resolving the attempt it opened (its work was classified stale, or its
    /// own resolution was refused) abandons it first: the member is Dormant
    /// again, and its next delivery wakes it. No provision of such an attempt
    /// was committed.
    async fn settle_explicit_resume_member_work(&mut self, work: Arc<ExplicitResumeMemberWork>) {
        let identity = mob_dsl::AgentIdentity::from_domain(&work.rebuild.entry.agent_identity);
        let still_open = work.wake_attempt.filter(|attempt| {
            self.dsl_authority
                .state()
                .member_wake_attempts
                .get(&identity)
                == Some(attempt)
        });
        if let Some(attempt) = still_open
            && let Err(error) = self.apply_dsl_signal(
                mob_dsl::MobMachineSignal::AbandonMemberWake {
                    agent_identity: identity.clone(),
                    attempt,
                    kind: mob_dsl::MemberWakeAbandonKind::Unsettled,
                    reason: format!(
                        "the explicit resume of bridge session '{}' ended before its member settled",
                        work.rebuild.bridge_session_id
                    ),
                },
                "abandon_unsettled_explicit_resume_member_wake",
            )
        {
            tracing::warn!(
                %error,
                "an explicit resume member's open wake attempt could not be abandoned before its settlement"
            );
        }
        if let Err(error) = self.apply_dsl_input(
            mob_dsl::MobMachineInput::SettleExplicitResumeMember {
                attempt: work.attempt.clone(),
                agent_identity: identity,
                binding: work.binding.clone(),
            },
            "settle_explicit_resume_member",
        ) {
            tracing::warn!(%error, "stale resume settlement left current authority unchanged");
            return;
        }
        if let Some(pending) = self.pending_resume_lifecycle.as_ref() {
            pending.progress.member_progress(
                &work.rebuild.entry.agent_identity,
                crate::runtime::state::LifecycleProgressStage::MemberLiveMaterialization,
            );
        }
        // A member the lift's plan rebuilt frees its slot of the plan: the
        // plan dispatches the members it has not reached yet.
        self.advance_explicit_resume_boot_plan().await;
        self.continue_explicit_resume_after_rebuild().await;
    }

    /// Whether `work`'s member was accepted and is held Waking for its
    /// readiness under the attempt its rebuild realized
    /// ([`Self::accept_explicit_resume_member`]).
    fn explicit_resume_member_held_for_readiness(&self, work: &ExplicitResumeMemberWork) -> bool {
        let Some(attempt) = work.wake_attempt else {
            return false;
        };
        let identity = mob_dsl::AgentIdentity::from_domain(&work.rebuild.entry.agent_identity);
        self.startup_boot_attempts
            .get(&work.rebuild.entry.agent_identity)
            == Some(&attempt)
            && self
                .dsl_authority
                .state()
                .member_wake_attempts
                .get(&identity)
                == Some(&attempt)
    }

    /// Run the readiness of one accepted member held Waking, off the actor
    /// (bounded as every member readiness is), and hand its outcome back
    /// ([`Self::explicit_resume_member_readiness_resolved`]).
    async fn spawn_explicit_resume_member_readiness(
        &mut self,
        work: Arc<ExplicitResumeMemberWork>,
    ) {
        let entry = self
            .roster
            .read()
            .await
            .get(&work.rebuild.entry.agent_identity)
            .cloned();
        let Some(entry) = entry else {
            // A member that left the roster closed its attempt as it left.
            self.settle_explicit_resume_member_work(work).await;
            return;
        };
        let target = MemberReadinessTarget {
            stage: member_readiness_stage(&entry),
            drain_required: member_requires_comms_drain(self.dsl_authority.state(), &entry),
            entry,
        };
        let expected = member_readiness_expectations(std::slice::from_ref(&target));
        let progress = self
            .pending_resume_lifecycle
            .as_ref()
            .map(|pending| pending.progress.clone());
        let readiness = self.spawn_member_readiness_tasks(vec![target], progress);
        let command_tx = self.command_tx.clone();
        let mob_id = self.definition.id.clone();
        self.spawn_work("explicit_resume_member_readiness", async move {
            let outcomes = collect_member_readiness_outcomes(readiness, expected, &mob_id).await;
            let _ = command_tx
                .send(RoutedMobCommand::internal(
                    MobCommand::ResumeLifecycleMemberReadinessResolved { work, outcomes },
                ))
                .await;
        });
    }

    /// An accepted member's own readiness resolved: MobMachine holds it Live
    /// (Live means ready), or Broken with its readiness failure (the
    /// member's own outcome, recorded with the member: the resume answers Ok
    /// for it); then its work settles and the resume goes on.
    pub(super) async fn explicit_resume_member_readiness_resolved(
        &mut self,
        work: Arc<ExplicitResumeMemberWork>,
        outcomes: Vec<MemberReadinessOutcome>,
    ) {
        let (outcomes, _member_failure) = self
            .settle_held_member_readiness_of(&work.rebuild.entry.agent_identity, outcomes)
            .await;
        if let Err(error) = self.apply_member_readiness_outcomes(outcomes).await {
            self.retain_explicit_resume_member_failure(error);
        }
        self.settle_explicit_resume_member_work(work).await;
    }

    /// [`Self::retain_explicit_resume_error`] while the resume still waits on
    /// its members' work. A member that settles after a lifecycle control
    /// superseded the resume has no caller to answer.
    pub(super) fn retain_explicit_resume_member_failure(&mut self, error: MobError) {
        if matches!(
            self.pending_resume_lifecycle
                .as_ref()
                .map(|pending| &pending.phase),
            Some(ResumeLifecyclePhase::RebuildingMembers { .. })
        ) {
            self.retain_explicit_resume_error(error);
        } else {
            tracing::warn!(%error, "an explicit resume member settled after its resume moved on");
        }
    }

    pub(super) async fn explicit_resume_member_cleanup_held(
        &mut self,
        work: Arc<ExplicitResumeMemberWork>,
        retry_tx: oneshot::Sender<()>,
        error: String,
        attempts: u32,
        automatic_retry: bool,
    ) {
        tracing::error!(
            agent_identity = %work.rebuild.entry.agent_identity,
            %error,
            attempts,
            "explicit resume retains exact member cleanup custody"
        );
        // The rollback of the rebuild did not settle, so the session it
        // built may stand: its listeners are not left bound with their
        // accept held. Only the first notice releases: a later retry's
        // notice must not release a hold a newer rebuild of the member asked
        // for.
        #[cfg(feature = "runtime-adapter")]
        if attempts == 1 {
            super::member_wake_turn::release_listeners_of(
                self.provisioner.as_ref(),
                &work.rebuild.member_ref,
            )
            .await;
        }
        if attempts == 1 && automatic_retry {
            if retry_tx.send(()).is_err() {
                Box::pin(self.explicit_resume_member_unproven(
                    work,
                    ProvisionAttemptFailure::unproven(MobError::Internal(
                        "resume cleanup owner disappeared before retry".to_string(),
                    )),
                    UnprovenResumeCustodyStage::BeforeAcceptance,
                ))
                .await;
            }
            return;
        }
        let reason = format!(
            "explicit resume of bridge session '{}' retains uncertified cleanup of its own attempt: {error}; {UNCERTIFIED_RESUME_REPAIR_ADVICE}; the retained cleanup obligation is retried separately on the next lifecycle control",
            work.rebuild.bridge_session_id
        );
        self.retained_resume_cleanup
            .push(RetainedExplicitResumeCleanup {
                work: Arc::clone(&work),
                retry_tx,
                error,
            });
        // Isolation (#1251): the retained custody stays parked and is retried
        // on lifecycle control, but this member's work settles as a typed
        // failure so the mob-wide Resume continues for every other member.
        Box::pin(self.explicit_resume_member_settled(
            work,
            ExplicitResumeMemberCompletion::Failed(MobError::Internal(reason)),
        ))
        .await;
    }

    /// Park an attempt whose own effects cannot be certified, then settle the
    /// member's resume work as a typed failure.
    ///
    /// The parked custody keeps the effect obligation visible and is reported
    /// on every lifecycle control. Settling the work records the member as
    /// Broken (with a repair diagnostic) instead of leaving it pending, which
    /// used to stall the whole mob-wide Resume until the inactivity watchdog
    /// fired (#1251).
    pub(super) async fn explicit_resume_member_unproven(
        &mut self,
        work: Arc<ExplicitResumeMemberWork>,
        failure: ProvisionAttemptFailure,
        stage: UnprovenResumeCustodyStage,
    ) {
        if stage == UnprovenResumeCustodyStage::AfterAcceptance {
            // The member was accepted and is live; only the provision guard's
            // custody is uncertain. Park that obligation and settle the member
            // accepted, so the mob-wide Resume continues (#1251 isolation).
            self.park_unproven_resume_cleanup(
                Arc::clone(&work),
                failure,
                ParkedCustodyMember::SettledElsewhere,
            );
            Box::pin(
                self.explicit_resume_member_settled(work, ExplicitResumeMemberCompletion::Accepted),
            )
            .await;
            return;
        }
        // The rebuild's own cleanup is not proven, so a session it built may
        // stand: its listeners are not left bound with their accept held.
        #[cfg(feature = "runtime-adapter")]
        super::member_wake_turn::release_listeners_of(
            self.provisioner.as_ref(),
            &work.rebuild.member_ref,
        )
        .await;
        let reason = format!(
            "explicit resume of bridge session '{}' could not certify cleanup of its own attempt: {failure}; {UNCERTIFIED_RESUME_REPAIR_ADVICE}; the parked cleanup obligation is reported separately on each lifecycle control",
            work.rebuild.bridge_session_id
        );
        self.park_unproven_resume_cleanup(
            Arc::clone(&work),
            failure,
            ParkedCustodyMember::LeftBroken,
        );
        Box::pin(self.explicit_resume_member_settled(
            work,
            ExplicitResumeMemberCompletion::Failed(MobError::Internal(reason)),
        ))
        .await;
    }

    fn park_unproven_resume_cleanup(
        &mut self,
        work: Arc<ExplicitResumeMemberWork>,
        failure: ProvisionAttemptFailure,
        member: ParkedCustodyMember,
    ) {
        tracing::error!(
            agent_identity = %work.rebuild.entry.agent_identity,
            error = %failure,
            "{}",
            parked_custody_log_line(member)
        );
        self.unproven_resume_cleanup
            .push(UnprovenExplicitResumeCleanup { work, failure });
    }

    pub(super) fn retry_explicit_resume_cleanups(&mut self) {
        for retained in std::mem::take(&mut self.retained_resume_cleanup) {
            tracing::warn!(
                agent_identity = %retained.work.rebuild.entry.agent_identity,
                error = %retained.error,
                "retrying retained exact resume cleanup after lifecycle control"
            );
            if retained.retry_tx.send(()).is_err() {
                // The member's work already settled when this custody was
                // parked; only the effect obligation moves.
                self.park_unproven_resume_cleanup(
                    retained.work,
                    ProvisionAttemptFailure::unproven(MobError::Internal(
                        "resume cleanup owner is unavailable".to_string(),
                    )),
                    ParkedCustodyMember::SettledElsewhere,
                );
            }
        }
        for retained in &self.unproven_resume_cleanup {
            tracing::error!(
                agent_identity = %retained.work.rebuild.entry.agent_identity,
                error = %retained.failure,
                "lifecycle control still requires owner settlement evidence"
            );
        }
    }
}

/// #1251 test seam: sessions whose failed attempt is reported as retained
/// cleanup custody held by the actor.
#[cfg(test)]
pub(in crate::runtime) static CLEANUP_HELD_TEST_SESSIONS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<SessionId>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashSet::new()));

/// #1251 test seam: notified when a member refused by an occupied claim
/// starts awaiting the claim-release event.
#[cfg(test)]
pub(in crate::runtime) static CLAIM_RELEASE_WAIT_TEST_HOOKS: std::sync::LazyLock<
    std::sync::Mutex<HashMap<SessionId, Arc<tokio::sync::Notify>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

async fn provision_explicit_resume_member(
    work: &ExplicitResumeMemberWork,
    recipe: Option<Box<DeferredResumeProvision>>,
    service: Arc<dyn MobSessionService>,
    provisioner: Arc<dyn MobProvisioner>,
    readiness: DetachedMemberReadinessContext,
) -> ExplicitResumeProvisionResult {
    let custody = if let Some(recipe) = recipe {
        // An attempt refused because another owner holds this session's
        // materialization claim created nothing (typed `NoEffect`) and is
        // transient: the owner releases the claim. Re-attempt on the typed
        // claim-release event, never on a timer (#1251). Every other outcome
        // settles the member as before.
        let receipt = loop {
            let mut request = match recipe.clone().into_request(Arc::clone(&service)).await {
                Ok(request) => request,
                Err(error) => return ExplicitResumeProvisionResult::NotProvisioned(error),
            };
            request.runtime_revival_intent =
                crate::runtime::provisioner::RuntimeRevivalIntent::MissingLiveMaterialization;
            #[cfg(feature = "runtime-adapter")]
            if let Some(adapter) = readiness.runtime_adapter.as_ref() {
                match adapter
                    .update_peer_ingress_context(&work.rebuild.bridge_session_id, false, None)
                    .await
                {
                    Ok(_)
                    | Err(
                        meerkat_runtime::RuntimeDriverError::NotFound { .. }
                        | meerkat_runtime::RuntimeDriverError::Destroyed
                        | meerkat_runtime::RuntimeDriverError::NotReady { .. },
                    ) => {}
                    Err(error) => {
                        return ExplicitResumeProvisionResult::NotProvisioned(MobError::Internal(
                            format!("failed detaching stale resume ingress: {error}"),
                        ));
                    }
                }
            }
            match provisioner.provision_member_settled(request).await {
                Ok(receipt) => break receipt,
                Err(failure)
                    if failure.settlement()
                        == crate::runtime::provisioner::ProvisionEffectSettlement::NoEffect(
                            crate::runtime::provisioner::PreEffectRefusal::RegistrationOwned,
                        ) =>
                {
                    #[cfg(feature = "runtime-adapter")]
                    if let Some(adapter) = readiness.runtime_adapter.as_ref() {
                        tracing::info!(
                            agent_identity = %work.rebuild.entry.agent_identity,
                            session_id = %work.rebuild.bridge_session_id,
                            "explicit resume member awaits the materialization claim release before re-attempting"
                        );
                        #[cfg(test)]
                        if let Some(entered) = CLAIM_RELEASE_WAIT_TEST_HOOKS
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .remove(&work.rebuild.bridge_session_id)
                        {
                            entered.notify_one();
                        }
                        match adapter
                            .observe_materialization_claim_settlement(
                                &work.rebuild.bridge_session_id,
                            )
                            .await
                        {
                            meerkat_runtime::MaterializationClaimObservation::Released => {}
                            meerkat_runtime::MaterializationClaimObservation::RetainedUnattached {
                                ..
                            } => {
                                // The claim settled as an actor committed without
                                // an executor. Nothing obliges its owner to ever
                                // attach one, so waiting for it would wedge this
                                // member. Explicit resume owns its member's
                                // session, and an unattached actor is not
                                // executor authority: reclaim it through the
                                // exact #1251 preparation path (discard the
                                // actor, release its exact registration). An
                                // executor attachment committed in between is
                                // handled by that path exactly as it is at
                                // preparation; this adds no second rule.
                                tracing::info!(
                                    agent_identity = %work.rebuild.entry.agent_identity,
                                    session_id = %work.rebuild.bridge_session_id,
                                    "explicit resume member reclaims an unattached retained actor before re-attempting"
                                );
                                if let Err(error) = provisioner
                                    .prepare_member_session_for_explicit_resume(
                                        &work.rebuild.bridge_session_id,
                                        Instant::now()
                                            + crate::runtime::provisioner::EXPLICIT_RESUME_RETIRE_TOTAL_TIMEOUT,
                                        None,
                                    )
                                    .await
                                {
                                    return ExplicitResumeProvisionResult::NotProvisioned(error);
                                }
                            }
                        }
                        continue;
                    }
                    return ExplicitResumeProvisionResult::ProvisionFailed(failure);
                }
                Err(failure) => return ExplicitResumeProvisionResult::ProvisionFailed(failure),
            }
        };
        let provision = PendingProvision::new(
            receipt.member_ref,
            work.rebuild.entry.agent_identity.clone(),
            Arc::clone(&provisioner),
            receipt.operation_id,
            receipt.session_origin,
            receipt.rollback_authority,
            // A failed rebuild keeps the member seated.
            crate::runtime::provisioner::RollbackOrigin::RevivalOrRebuild,
        );
        let matches_session = match provision.member_ref() {
            Ok(member_ref) => {
                member_ref.bridge_session_id() == Some(&work.rebuild.bridge_session_id)
            }
            Err(error) => {
                return ExplicitResumeProvisionResult::FinalizationFailed { provision, error };
            }
        };
        if !matches_session {
            return ExplicitResumeProvisionResult::FinalizationFailed {
                provision,
                error: MobError::Internal("resume provision changed its exact session".to_string()),
            };
        }
        ExplicitResumeMemberCustody::Provisioned(provision)
    } else {
        return ExplicitResumeProvisionResult::Ready {
            custody: ExplicitResumeMemberCustody::Existing,
            recovered_endpoint: None,
        };
    };
    let finalized = async {
        // One rule for every readiness path: an autonomous or wired member
        // requires its drain; an unwired turn-driven one binds it only when
        // its runtime has comms.
        readiness
            .ensure_member_comms_drain(
                &work.rebuild.entry.agent_identity,
                &work.rebuild.member_ref,
                work.drain_required,
            )
            .await?;
        if work.rebuild.superseded_session_id.is_none()
            || work.rebuild.recovered_peer_endpoint.is_some()
        {
            return Ok(None);
        }
        let runtime = provisioner
            .comms_runtime(&work.rebuild.member_ref)
            .await
            .ok_or_else(|| MobError::Internal("resumed member has no comms runtime".to_string()))?;
        let peer_name = render_member_comms_name(
            readiness.mob_id.as_str(),
            work.rebuild.entry.role.as_str(),
            work.rebuild.entry.agent_identity.as_str(),
        )?;
        crate::runtime::provisioner::trusted_peer_spec_from_runtime(&peer_name, runtime.as_ref())?
            .map(Some)
            .ok_or_else(|| {
                MobError::Internal("resumed member has no exact peer endpoint".to_string())
            })
    }
    .await;
    match (custody, finalized) {
        (custody, Ok(recovered_endpoint)) => ExplicitResumeProvisionResult::Ready {
            custody,
            recovered_endpoint,
        },
        (ExplicitResumeMemberCustody::Existing, Err(error)) => {
            ExplicitResumeProvisionResult::NotProvisioned(error)
        }
        (ExplicitResumeMemberCustody::Provisioned(provision), Err(error)) => {
            ExplicitResumeProvisionResult::FinalizationFailed { provision, error }
        }
    }
}

async fn deliver_explicit_resume_provision(
    work: Arc<ExplicitResumeMemberWork>,
    result: ExplicitResumeProvisionResult,
    provisioner: Arc<dyn MobProvisioner>,
    command_tx: mpsc::Sender<RoutedMobCommand>,
) {
    match result {
        ExplicitResumeProvisionResult::Ready {
            custody,
            recovered_endpoint,
        } => {
            // A ready member may simply have kept its live actor. Only
            // the actual provision used this request's migration inputs.
            let applied_migration = match &custody {
                ExplicitResumeMemberCustody::Existing => None,
                ExplicitResumeMemberCustody::Provisioned(_) => {
                    work.model_reset.as_ref().map(|_| work.overlay_origin)
                }
            };
            let (decision_tx, decision_rx) = oneshot::channel();
            let sent = command_tx
                .send(RoutedMobCommand::internal(
                    MobCommand::ResumeLifecycleMemberReady {
                        work: Arc::clone(&work),
                        applied_migration,
                        recovered_endpoint,
                        decision_tx,
                    },
                ))
                .await;
            let decision = if sent.is_ok() {
                decision_rx.await.ok()
            } else {
                None
            };
            match decision {
                Some(ExplicitResumeMemberDecision::Accept) => {
                    if let ExplicitResumeMemberCustody::Provisioned(provision) = custody
                        && let Err(error) = provision.commit()
                    {
                        let _ = command_tx
                            .send(RoutedMobCommand::internal(
                                MobCommand::ResumeLifecycleMemberUnproven {
                                    work,
                                    failure: ProvisionAttemptFailure::unproven(error),
                                    stage: UnprovenResumeCustodyStage::AfterAcceptance,
                                },
                            ))
                            .await;
                        return;
                    }
                    send_member_completion(
                        work,
                        ExplicitResumeMemberCompletion::Accepted,
                        &command_tx,
                    )
                    .await;
                }
                decision => {
                    let reason = match decision {
                        Some(ExplicitResumeMemberDecision::Rollback(reason)) => reason,
                        _ => ExplicitResumeCleanupReason::Superseded,
                    };
                    compensate_resume_member(work, custody, reason, &command_tx).await;
                }
            }
        }
        ExplicitResumeProvisionResult::NotProvisioned(error) => {
            send_member_completion(
                work,
                ExplicitResumeMemberCompletion::Failed(error),
                &command_tx,
            )
            .await;
        }
        ExplicitResumeProvisionResult::ProvisionFailed(failure) => {
            #[cfg(test)]
            if CLEANUP_HELD_TEST_SESSIONS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&work.rebuild.bridge_session_id)
            {
                // Model a retained cleanup whose automatic retry already
                // failed: the actor holds the retry trigger.
                let (retry_tx, retry_rx) = oneshot::channel();
                let _ = command_tx
                    .send(RoutedMobCommand::internal(
                        MobCommand::ResumeLifecycleMemberCleanupHeld {
                            work,
                            retry_tx,
                            error: failure.error().to_string(),
                            attempts: 2,
                            automatic_retry: false,
                        },
                    ))
                    .await;
                let _ = retry_rx.await;
                return;
            }
            if failure.requires_further_cleanup() {
                if failure.retained_effects().is_some() {
                    let (error, _, retained) = failure.into_parts();
                    if let Some(retained) = retained
                        && retry_retained_provision_effects(
                            Arc::clone(&work),
                            retained,
                            provisioner,
                            &command_tx,
                        )
                        .await
                    {
                        send_member_completion(
                            work,
                            ExplicitResumeMemberCompletion::Failed(error),
                            &command_tx,
                        )
                        .await;
                    }
                } else if command_tx
                    .send(RoutedMobCommand::internal(
                        MobCommand::ResumeLifecycleMemberUnproven {
                            work,
                            failure,
                            stage: UnprovenResumeCustodyStage::BeforeAcceptance,
                        },
                    ))
                    .await
                    .is_err()
                {
                    tracing::error!("unproven provisioning effects outlived the resume actor");
                }
            } else {
                send_member_completion(
                    work,
                    ExplicitResumeMemberCompletion::Failed(failure.into_error()),
                    &command_tx,
                )
                .await;
            }
        }
        ExplicitResumeProvisionResult::FinalizationFailed { provision, error } => {
            compensate_resume_member(
                work,
                ExplicitResumeMemberCustody::Provisioned(provision),
                ExplicitResumeCleanupReason::Failed(error),
                &command_tx,
            )
            .await;
        }
    }
}

async fn compensate_resume_member(
    work: Arc<ExplicitResumeMemberWork>,
    custody: ExplicitResumeMemberCustody,
    reason: ExplicitResumeCleanupReason,
    command_tx: &mpsc::Sender<RoutedMobCommand>,
) {
    if let ExplicitResumeMemberCustody::Provisioned(provision) = custody
        && let Err(retained) = provision.rollback_retaining_custody().await
    {
        if let Err(error) =
            retry_retained_resume_cleanup(Arc::clone(&work), retained, command_tx).await
        {
            tracing::error!(%error, "resume compensation remains unproven");
            return;
        }
    }
    let completion = match reason {
        ExplicitResumeCleanupReason::Superseded => ExplicitResumeMemberCompletion::Superseded,
        ExplicitResumeCleanupReason::Failed(error) => ExplicitResumeMemberCompletion::Failed(error),
    };
    send_member_completion(work, completion, command_tx).await;
}

async fn retry_retained_resume_cleanup(
    work: Arc<ExplicitResumeMemberWork>,
    mut custody: RetainedProvisionCustody,
    command_tx: &mpsc::Sender<RoutedMobCommand>,
) -> Result<(), MobError> {
    let mut attempts = 1;
    loop {
        let (retry_tx, retry_rx) = oneshot::channel();
        let notice = MobCommand::ResumeLifecycleMemberCleanupHeld {
            work: Arc::clone(&work),
            retry_tx,
            error: custody.error().to_string(),
            attempts,
            automatic_retry: true,
        };
        if command_tx
            .send(RoutedMobCommand::internal(notice))
            .await
            .is_err()
            || retry_rx.await.is_err()
        {
            return Err(custody.abandon("actor stopped before exact resume cleanup was settled"));
        }
        match custody.retry().await {
            Ok(()) => return Ok(()),
            Err(retained) => {
                custody = retained;
                attempts = attempts.saturating_add(1);
            }
        }
    }
}

async fn retry_retained_provision_effects(
    work: Arc<ExplicitResumeMemberWork>,
    mut retained: RetainedProvisionEffects,
    provisioner: Arc<dyn MobProvisioner>,
    command_tx: &mpsc::Sender<RoutedMobCommand>,
) -> bool {
    let mut attempts = 0_u32;
    loop {
        attempts = attempts.saturating_add(1);
        let failure = match provisioner
            .retry_retained_provision_cleanup(
                retained,
                crate::runtime::provisioner::RollbackOrigin::RevivalOrRebuild,
            )
            .await
        {
            Ok(()) => return true,
            Err(failure) => failure,
        };
        let automatic_retry = !failure.is_unsupported();
        let error = failure.error().to_string();
        (retained, _) = failure.into_parts();
        let (retry_tx, retry_rx) = oneshot::channel();
        let notice = MobCommand::ResumeLifecycleMemberCleanupHeld {
            work: Arc::clone(&work),
            retry_tx,
            error,
            attempts,
            automatic_retry,
        };
        if command_tx
            .send(RoutedMobCommand::internal(notice))
            .await
            .is_err()
            || retry_rx.await.is_err()
        {
            tracing::error!(
                member_ref = ?retained.member_ref(),
                operation_anchor = ?retained.operation_anchor(),
                detail = retained.detail(),
                "actor stopped with retained provisioning effects; cleanup is not certified"
            );
            return false;
        }
    }
}

async fn send_member_completion(
    work: Arc<ExplicitResumeMemberWork>,
    completion: ExplicitResumeMemberCompletion,
    command_tx: &mpsc::Sender<RoutedMobCommand>,
) {
    if command_tx
        .send(RoutedMobCommand::internal(
            MobCommand::ResumeLifecycleMemberSettled { work, completion },
        ))
        .await
        .is_err()
    {
        tracing::warn!("resume owner settled after its actor stopped");
    }
}

#[cfg(test)]
mod parked_custody_log_line_rows {
    use super::*;

    /// A custody parked for a member the attempt does not leave Broken (a
    /// member settled accepted, or one whose work settled earlier) keeps the
    /// line it had: no repair advice.
    #[test]
    fn a_member_not_left_broken_keeps_the_line_without_advice() {
        assert_eq!(
            parked_custody_log_line(ParkedCustodyMember::SettledElsewhere),
            "explicit resume cannot certify member cleanup; custody remains parked"
        );
    }

    /// A custody parked for a member the attempt leaves Broken has the same
    /// line, then the member's repair advice.
    #[test]
    fn a_member_left_broken_gets_the_line_then_its_repair_advice() {
        assert_eq!(
            parked_custody_log_line(ParkedCustodyMember::LeftBroken),
            format!(
                "explicit resume cannot certify member cleanup; custody remains parked; {UNCERTIFIED_RESUME_REPAIR_ADVICE}"
            )
        );
    }
}
