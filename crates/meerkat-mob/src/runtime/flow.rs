use super::conditions::evaluate_condition;
use super::events::MobEventEmitter;
use super::handle::MobHandle;
use super::path::{PathResolveError, resolve_context_path};
use super::supervisor::Supervisor;
use super::terminalization::{
    FlowFailureCause, FlowTerminalizationAuthority, TerminalizationOutcome, TerminalizationTarget,
};
use super::topology::{MobTopologyService, PolicyDecision};
use super::turn_executor::{
    FlowStepAdmission, FlowStepHandoff, FlowTurnExecutor, FlowTurnFailureDisposition,
    FlowTurnOutcome, TimeoutDisposition,
};
use crate::definition::{
    CollectionPolicy, DispatchMode, FlowSchemaRef, FlowStepSpec, PolicyMode, StepOutputFormat,
};
use crate::error::MobError;
use crate::ids::{AgentIdentity, FlowId, FlowNodeId, FrameId, ProfileName, RunId, StepId};
use crate::machines::mob_machine as mob_dsl;
use crate::run::flow_run;
use crate::run::{
    FailureLedgerEntry, FlowContext, FlowRoleTargets, FlowRunConfig, MobMachineFlowAuthorityToken,
    MobMachineFlowRunCommand, MobRun, MobRunProvenanceAuthority, MobRunStatus, StepLedgerEntry,
    StepRunStatus, apply_mob_machine_flow_run_command, mob_machine_run_status_is_terminal,
    mob_machine_step_status_is_terminal,
};
use crate::runtime::flow_frame_engine::{
    FlowFrameTerminalPhase, FrameStepFailureProjection, FrameStepProjection,
};
use crate::store::{MobEventStore, MobRunStore, authority_validating_mob_run_store};
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use chrono::Utc;
use futures::stream::{FuturesUnordered, StreamExt};
use indexmap::IndexMap;
use meerkat_core::service::TurnToolOverlay;
use meerkat_core::time_compat::{Duration, Instant};
use meerkat_core::types::ContentInput;
use serde_json::{Map, Value};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct FlowEngine {
    executor: Arc<dyn FlowTurnExecutor>,
    handle: MobHandle,
    run_store: Arc<dyn MobRunStore>,
    emitter: MobEventEmitter,
    terminalization: FlowTerminalizationAuthority,
    topology: Arc<MobTopologyService>,
}

#[derive(Debug, Clone)]
pub struct FrameStepProjectionEffects {
    pub step_status: StepRunStatus,
    pub persist_output: bool,
    pub failure_ledger_effect: bool,
    pub escalate_supervisor: bool,
    pub authority: MobRunProvenanceAuthority,
}

#[derive(Debug, Clone)]
struct FrameStepProjectionOutcome {
    pub step_status: StepRunStatus,
    pub effects: Option<FrameStepProjectionEffects>,
}

#[derive(Debug, Clone)]
pub struct FrameStepProjectionRequest {
    pub frame_id: FrameId,
    pub node_id: FlowNodeId,
}

impl FrameStepProjectionRequest {
    pub fn completed(frame_id: FrameId, node_id: FlowNodeId) -> Self {
        Self { frame_id, node_id }
    }

    pub fn skipped(frame_id: FrameId, node_id: FlowNodeId) -> Self {
        Self { frame_id, node_id }
    }

    pub fn failed(frame_id: FrameId, node_id: FlowNodeId) -> Self {
        Self { frame_id, node_id }
    }
}

/// The actor's cancellation fallback and a fan-out's final drain share
/// one grace policy. Draining never extends admission to the run.
pub(super) fn flow_cancel_grace_timeout(
    limits: Option<&crate::definition::LimitsSpec>,
) -> Duration {
    limits
        .and_then(|limits| limits.cancel_grace_timeout_ms)
        .map_or_else(|| Duration::from_secs(5), Duration::from_millis)
}

/// A frame and any nested fan-outs share one deadline for cleanup.
/// Explicit cancellation is also bounded by the actor's original timer.
fn closed_flow_cleanup_grace(
    limits: Option<&crate::definition::LimitsSpec>,
    cancel: Option<&CancellationToken>,
    flow_deadline: Option<Instant>,
) -> Option<Duration> {
    let now = Instant::now();
    let elapsed = match flow_deadline {
        Some(deadline) if now >= deadline => now.saturating_duration_since(deadline),
        _ if cancel.is_some_and(CancellationToken::is_cancelled) => Duration::ZERO,
        _ => return None,
    };
    Some(flow_cancel_grace_timeout(limits).saturating_sub(elapsed))
}

impl FlowEngine {
    pub fn new(
        executor: Arc<dyn FlowTurnExecutor>,
        handle: MobHandle,
        run_store: Arc<dyn MobRunStore>,
        event_store: Arc<dyn MobEventStore>,
        topology: Arc<MobTopologyService>,
    ) -> Self {
        let run_store = authority_validating_mob_run_store(run_store);
        let emitter = MobEventEmitter::new(event_store.clone(), handle.mob_id().clone());
        let terminalization = FlowTerminalizationAuthority::new(
            run_store.clone(),
            event_store,
            handle.mob_id().clone(),
        );
        Self {
            executor,
            handle,
            run_store,
            emitter,
            terminalization,
            topology,
        }
    }

    /// Execute one admitted run. `role_targets` is the binding the actor
    /// admitted for this run (`None` for a role-wide run): carried here in
    /// memory, like `config`, never re-read from the run store.
    pub async fn execute_flow(
        &self,
        run_id: RunId,
        config: FlowRunConfig,
        role_targets: Option<Arc<FlowRoleTargets>>,
        activation_params: serde_json::Value,
        cancel: CancellationToken,
    ) -> Result<(), MobError> {
        let transitioned = self.start_run_state(&run_id).await?;
        if !transitioned && !self.is_run_running(&run_id).await? {
            return Ok(());
        }
        self.emitter
            .flow_started(
                run_id.clone(),
                config.flow_id.clone(),
                activation_params.clone(),
            )
            .await?;

        let flow_started_at = Instant::now();
        let flow_deadline = config
            .limits
            .as_ref()
            .and_then(|limits| limits.max_flow_duration_ms)
            .map(Duration::from_millis)
            .map(|limit| flow_started_at + limit);

        let root_spec = &config.flow_spec.root;
        // All flow execution is routed through FlowFrameEngine so branch,
        // dependency, loop, and ready-queue decisions remain MobMachine-owned.
        {
            let frame_id = crate::ids::FrameId::from(format!("{run_id}-root").as_str());
            let context = FlowContext {
                run_id: run_id.clone(),
                activation_params: activation_params.clone(),
                step_outputs: IndexMap::new(),
                loop_outputs: IndexMap::new(),
            };
            let adapter = FlowTurnExecutorAdapter::new(
                self.clone(),
                config.clone(),
                role_targets,
                cancel.clone(),
                flow_deadline,
            );
            let max_depth = config
                .limits
                .as_ref()
                .and_then(|l| l.max_frame_depth)
                .unwrap_or(0) as u32;
            let max_active_frames = config
                .limits
                .as_ref()
                .and_then(|l| l.max_active_frames)
                .unwrap_or(0) as u32;
            let frame_engine = super::flow_frame_engine::FlowFrameEngine::new(
                self.run_store.clone(),
                Arc::new(adapter),
                self.handle.clone(),
                max_depth,
                max_active_frames,
            );
            let frame_result = frame_engine
                .execute_frame(&run_id, &frame_id, root_spec, &context)
                .await;

            match frame_result {
                Ok(frame_outcome) => {
                    let root_phase = root_frame_terminal_phase_from_machine(
                        &self.handle.query_machine_state().await?,
                        &frame_id,
                    )?;
                    match root_phase {
                        FlowFrameTerminalPhase::Failed => {
                            let machine_state = self.handle.query_machine_state().await?;
                            // Every terminal step is projected before any
                            // supervisory effect runs. A failed escalation or
                            // reset used to end this pass early, and
                            // TerminalizeFailed then recorded every later step
                            // Canceled, without its ledger row or event.
                            let mut escalations = Vec::new();
                            for projection_record in frame_outcome.step_projections.values() {
                                let step_id = &projection_record.step_id;
                                let step_status = frame_step_projection_status_from_machine(
                                    &machine_state,
                                    &run_id,
                                    step_id,
                                    &projection_record.frame_id,
                                    &projection_record.node_id,
                                )?;
                                let failure = frame_outcome.step_failures.get(step_id);
                                let (request, output, reason) = match (&step_status, failure) {
                                    (StepRunStatus::Completed, _) => (
                                        FrameStepProjectionRequest::completed(
                                            projection_record.frame_id.clone(),
                                            projection_record.node_id.clone(),
                                        ),
                                        frame_outcome.outputs.get(step_id).cloned(),
                                        None,
                                    ),
                                    (StepRunStatus::Failed, Some(failure)) => (
                                        FrameStepProjectionRequest::failed(
                                            projection_record.frame_id.clone(),
                                            projection_record.node_id.clone(),
                                        ),
                                        None,
                                        Some(failure.reason.clone()),
                                    ),
                                    (StepRunStatus::Failed, None) => (
                                        FrameStepProjectionRequest::failed(
                                            projection_record.frame_id.clone(),
                                            projection_record.node_id.clone(),
                                        ),
                                        None,
                                        Some("frame execution marked step failed".to_string()),
                                    ),
                                    (StepRunStatus::Skipped, _) => (
                                        FrameStepProjectionRequest::skipped(
                                            projection_record.frame_id.clone(),
                                            projection_record.node_id.clone(),
                                        ),
                                        None,
                                        Some("auto-skipped by failed frame execution".to_string()),
                                    ),
                                    _ => continue,
                                };
                                let projection = self
                                    .project_frame_step_status(&run_id, step_id, request)
                                    .await?;
                                if projection.step_status != step_status {
                                    return Err(MobError::Internal(format!(
                                        "failed frame projected status {:?} for step '{step_id}' \
                                         in run '{run_id}', expected {step_status:?}",
                                        projection.step_status
                                    )));
                                }
                                if self
                                    .apply_frame_step_projection(
                                        projection.effects,
                                        &run_id,
                                        step_id,
                                        output,
                                        reason.clone(),
                                    )
                                    .await?
                                {
                                    escalations.push((step_id, reason));
                                }
                            }
                            // Then every escalation MobMachine emitted is carried
                            // out in projection order, each followed by the
                            // reset as before. A failed one no longer drops the
                            // ones after it; the first failure stays the run's
                            // reported failure, terminalized by the actor as
                            // before.
                            let supervisor =
                                Supervisor::new(self.handle.clone(), self.emitter.clone());
                            let mut supervisory_failure = None;
                            for (step_id, reason) in escalations {
                                let reason = reason.as_deref().unwrap_or("frame step failed");
                                let outcome = async {
                                    supervisor
                                        .escalate(&config, &run_id, step_id, reason)
                                        .await?;
                                    supervisor.force_reset().await
                                }
                                .await;
                                match outcome {
                                    Ok(()) => {}
                                    // Cancellation is the run's own terminal
                                    // class; the cancel path owns it.
                                    Err(error @ MobError::RunCanceled(_)) => return Err(error),
                                    Err(error) => {
                                        tracing::error!(
                                            run_id = %run_id,
                                            step_id = %step_id,
                                            error = %error,
                                            "supervisor escalation for a failed root frame could \
                                             not be carried out"
                                        );
                                        if supervisory_failure.is_none() {
                                            supervisory_failure = Some(error);
                                        }
                                    }
                                }
                            }
                            if let Some(error) = supervisory_failure {
                                return Err(error);
                            }
                            return self
                                .fail_run(
                                    &run_id,
                                    &config,
                                    MobError::FlowFailed {
                                        run_id: run_id.clone(),
                                        reason: "root frame sealed failed".into(),
                                    },
                                )
                                .await;
                        }
                        FlowFrameTerminalPhase::Canceled => {
                            let _ = self
                                .terminalize_canceled(run_id.clone(), config.flow_id.clone())
                                .await?;
                            return Ok(());
                        }
                        FlowFrameTerminalPhase::Completed => {}
                    }

                    // Project the typed frame outcome into MobMachine-owned run state once at the
                    // run/frame seam. This avoids reconstructing run truth from output
                    // side maps.
                    if let TerminalizationOutcome::Transitioned = self
                        .terminalize_completed_from_frame(
                            &run_id,
                            &config,
                            &frame_outcome.outputs,
                            &frame_outcome.step_projections,
                            &frame_outcome.step_failures,
                        )
                        .await?
                    {
                        tracing::debug!(run_id = %run_id, "frame-based flow completed terminalization applied");
                    }

                    Ok(())
                }
                Err(e) => {
                    // Preserve the cancel/fail distinction (dogma Rule 4: one semantic
                    // condition, one canonical terminal path). The flat-step path calls
                    // terminalize_canceled when canceled — the frame path must too.
                    if matches!(e, MobError::RunCanceled(_)) {
                        if let TerminalizationOutcome::Transitioned = self
                            .terminalize_canceled(run_id.clone(), config.flow_id.clone())
                            .await?
                        {
                            tracing::debug!(run_id = %run_id, "frame-based flow canceled terminalization applied");
                        }
                        return Ok(());
                    }
                    frame_engine
                        .fail_running_nodes_for_terminalization(
                            &run_id, &frame_id, root_spec, &context,
                        )
                        .await?;
                    return self.fail_run(&run_id, &config, e).await;
                }
            }
        }
    }

    /// Resolve the flow-topology delegation-edge admission verdict for a
    /// `from_role -> to_role` edge under the configured enforcement `mode`.
    ///
    /// The shell extracts the *pure* rule-match verdict from the declarative
    /// `TopologyRules` (`MobTopologyService::evaluate` / `evaluate_topology`)
    /// — a config-only observation, not a semantic decision — and feeds it,
    /// together with the enforcement mode, to MobMachine as a witness. The
    /// MACHINE decides the admission verdict (`Admitted` / `DeniedStrict` /
    /// `DeniedAdvisory`); this method returns that machine-emitted verdict so
    /// the caller can mirror it. The shell never computes-and-enforces the
    /// admission itself: it only mirrors what the machine emitted.
    /// Resolve the topology-edge allow/deny verdict from MobMachine.
    ///
    /// The shell supplies the *pure* rule-match projection (`None` when no rule
    /// matched); MobMachine applies the machine-owned default policy to produce
    /// the final verdict. The shell never applies an allow-by-default fallback.
    async fn resolve_topology_edge_verdict(
        &self,
        from_role: &ProfileName,
        to_role: &ProfileName,
    ) -> Result<mob_dsl::PolicyDecision, MobError> {
        let rule_match =
            self.topology
                .evaluate(from_role, to_role)
                .map(|decision| match decision {
                    PolicyDecision::Allow => mob_dsl::PolicyDecision::Allow,
                    PolicyDecision::Deny => mob_dsl::PolicyDecision::Deny,
                });
        let effects = self
            .handle
            .apply_machine_input_effects(mob_dsl::MobMachineInput::EvaluateTopologyEdge {
                from_role: from_role.as_str().to_owned(),
                to_role: to_role.as_str().to_owned(),
                rule_match,
            })
            .await?;
        let (effect_from_role, effect_to_role, verdict) = effects
            .into_iter()
            .find_map(|effect| match effect {
                mob_dsl::MobMachineEffect::TopologyEdgeVerdictResolved {
                    from_role,
                    to_role,
                    verdict,
                } => Some((from_role, to_role, verdict)),
                _ => None,
            })
            .ok_or_else(|| {
                MobError::Internal(
                    "MobMachine accepted topology edge rule-match but emitted no verdict".into(),
                )
            })?;
        if effect_from_role != from_role.as_str() || effect_to_role != to_role.as_str() {
            return Err(MobError::Internal(format!(
                "MobMachine topology edge verdict drift: input=({from_role} -> {to_role}), effect=({effect_from_role} -> {effect_to_role})"
            )));
        }
        Ok(verdict)
    }

    async fn resolve_topology_edge_admission(
        &self,
        from_role: &ProfileName,
        to_role: &ProfileName,
        mode: &PolicyMode,
    ) -> Result<mob_dsl::MobFlowDelegationEdgeAdmissionKind, MobError> {
        let rule_verdict = match self
            .resolve_topology_edge_verdict(from_role, to_role)
            .await?
        {
            mob_dsl::PolicyDecision::Allow => mob_dsl::MobFlowDelegationEdgeRuleVerdictKind::Allow,
            mob_dsl::PolicyDecision::Deny => mob_dsl::MobFlowDelegationEdgeRuleVerdictKind::Deny,
        };
        let dsl_mode = match mode {
            PolicyMode::Advisory => mob_dsl::MobFlowDelegationEdgeModeKind::Advisory,
            PolicyMode::Strict => mob_dsl::MobFlowDelegationEdgeModeKind::Strict,
        };
        let effects = self
            .handle
            .apply_machine_input_effects(
                mob_dsl::MobMachineInput::ResolveFlowDelegationEdgeAdmission {
                    from_role: from_role.as_str().to_owned(),
                    to_role: to_role.as_str().to_owned(),
                    rule_verdict,
                    mode: dsl_mode,
                },
            )
            .await?;
        let (effect_from_role, effect_to_role, admission) = effects
            .into_iter()
            .find_map(|effect| match effect {
                mob_dsl::MobMachineEffect::FlowDelegationEdgeAdmissionResolved {
                    from_role,
                    to_role,
                    admission,
                } => Some((from_role, to_role, admission)),
                _ => None,
            })
            .ok_or_else(|| {
                MobError::Internal(
                    "MobMachine accepted flow topology edge observation but emitted no admission verdict"
                        .into(),
                )
            })?;
        if effect_from_role != from_role.as_str() || effect_to_role != to_role.as_str() {
            return Err(MobError::Internal(format!(
                "MobMachine flow topology admission drift: input=({from_role} -> {to_role}), effect=({effect_from_role} -> {effect_to_role})"
            )));
        }
        Ok(admission)
    }

    /// Canonical step execution: condition -> topology -> targets -> dispatch ->
    /// retry -> schema -> ledger -> events -> supervisor -> FanOut aggregation.
    ///
    /// Does NOT touch run or frame machine state. It may emit
    /// step-local target events while work is running, but terminal step/run
    /// projection belongs to the caller-owned machine seam. Returns
    /// `StepGuardOutcome::Completed(output)` on success or
    /// `StepGuardOutcome::Skipped { reason }` when the step's condition
    /// evaluates to false.
    ///
    /// This is the SINGLE implementation of step execution. Both the flat-step
    /// inner loop and the frame-based FlowTurnExecutorAdapter delegate here.
    pub(crate) async fn execute_step_with_all_guards(
        &self,
        request: StepExecutionRequest<'_>,
        control: StepExecutionControl<'_>,
    ) -> Result<StepGuardOutcome, MobError> {
        let StepExecutionRequest {
            run_id,
            step_id,
            step,
            context,
            config,
            role_targets,
        } = request;
        let StepExecutionControl {
            evaluate_condition_guard,
            cancel,
            flow_deadline,
        } = control;

        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(MobError::RunCanceled(run_id.clone()));
        }
        if let Some(deadline) = flow_deadline
            && Instant::now() >= deadline
        {
            return Err(MobError::FlowFailed {
                run_id: run_id.clone(),
                reason: flow_deadline_reason(deadline, run_id),
            });
        }

        // ── 1. Condition check ─────────────────────────────────────────────
        if evaluate_condition_guard && let Some(cond) = step.condition.as_ref() {
            let condition_met =
                evaluate_condition(cond, context).map_err(|error| MobError::ConditionEval {
                    location: format!("step '{step_id}'"),
                    reason: error.to_string(),
                })?;
            if !condition_met {
                let reason = "condition evaluated to false".to_string();
                return Ok(StepGuardOutcome::Skipped { reason });
            }
        }

        // ── 2. Prompt rendering ────────────────────────────────────────────
        let prompt = match render_content_input_template(&step.message, context) {
            Ok(prompt) => prompt,
            Err(error) => {
                return Ok(StepGuardOutcome::Failed {
                    reason: format!("template render failed for step '{step_id}': {error}"),
                });
            }
        };

        // ── 3. Topology check ──────────────────────────────────────────────
        // The admission verdict is owned by MobMachine. The shell extracts
        // only the pure rule-match witness and feeds it (with the enforcement
        // mode) to the machine; the machine decides Admitted/DeniedStrict/
        // DeniedAdvisory and the shell MIRRORS that verdict here. Strict-block
        // is keyed on the MACHINE's `DeniedStrict`, never on a shell-computed
        // denial.
        if let (Some(topology_spec), Some(from_role)) =
            (&config.topology, &config.orchestrator_role)
        {
            match self
                .resolve_topology_edge_admission(from_role, &step.role, &topology_spec.mode)
                .await?
            {
                mob_dsl::MobFlowDelegationEdgeAdmissionKind::Admitted => {}
                mob_dsl::MobFlowDelegationEdgeAdmissionKind::DeniedStrict => {
                    return Err(MobError::TopologyViolation {
                        from_role: from_role.clone(),
                        to_role: step.role.clone(),
                    });
                }
                mob_dsl::MobFlowDelegationEdgeAdmissionKind::DeniedAdvisory => {
                    self.emitter
                        .topology_violation(from_role.clone(), step.role.clone())
                        .await?;
                }
            }
        }

        // ── 4. Target selection ────────────────────────────────────────────
        // A member seated exempt from the definition's wiring rules
        // (`DefinitionWiring::Exempt`) is outside the shared topology, and
        // outside role-wide steps too: only a role-targeted run that names
        // it binds it.
        let mut runnable_role_members: Vec<AgentIdentity> = Vec::new();
        let mut role_wide_members: Vec<AgentIdentity> = Vec::new();
        for entry in self
            .handle
            .list_runnable_members()
            .await
            .into_iter()
            .filter(|entry| entry.role == step.role)
        {
            if !entry.definition_wiring().is_exempt() {
                role_wide_members.push(entry.agent_identity.clone());
            }
            runnable_role_members.push(entry.agent_identity);
        }
        let mut targets: Vec<AgentIdentity> = match role_targets {
            // A role-targeted run: the candidates are exactly the members
            // admitted for this role that the same projection still lists as
            // Active holders of the role. Membership can change after
            // admission (steps run later, every loop iteration runs again),
            // so this re-check runs at every execution of the step. The
            // step's collection policy decides whether the remaining bound
            // members are enough; when they are not, the run fails before
            // this step registers or dispatches anything. A bound run never
            // substitutes another member and never waits for one.
            Some(role_targets) => {
                let bound = role_targets.members(&step.role).ok_or_else(|| {
                    MobError::Internal(format!(
                        "role-targeted run '{run_id}' has no binding for role '{}' of step '{step_id}'",
                        step.role
                    ))
                })?;
                let (available, unavailable): (Vec<AgentIdentity>, Vec<AgentIdentity>) = bound
                    .iter()
                    .cloned()
                    .partition(|member| runnable_role_members.contains(member));
                let required = match (&step.dispatch_mode, &step.collection_policy) {
                    (DispatchMode::OneToOne, _) | (_, CollectionPolicy::Any) => 1,
                    (_, CollectionPolicy::All) => bound.len(),
                    (_, CollectionPolicy::Quorum { n }) => usize::from(*n),
                };
                if available.len() < required {
                    return Err(MobError::BoundFlowTargetsUnavailable {
                        run_id: run_id.clone(),
                        step_id: step_id.clone(),
                        required,
                        available,
                        unavailable,
                    });
                }
                // The binding is a sorted set, so this is the same order the
                // role-wide branch sorts into.
                available
            }
            None => {
                let mut targets = role_wide_members;
                targets.sort_by(|a, b| a.as_str().cmp(b.as_str()));
                targets
            }
        };

        let available_targets = targets.len();
        if let CollectionPolicy::Quorum { n } = step.collection_policy
            && available_targets < n as usize
        {
            let error = MobError::InsufficientTargets {
                step_id: step_id.clone(),
                required: n,
                available: available_targets,
            };
            return Err(error);
        }
        let required_targets = match step.collection_policy {
            CollectionPolicy::Quorum { n } => n as usize,
            CollectionPolicy::All | CollectionPolicy::Any => 1usize,
        };
        if available_targets < required_targets {
            let error = MobError::InsufficientTargets {
                step_id: step_id.clone(),
                required: required_targets.min(u8::MAX as usize) as u8,
                available: available_targets,
            };
            return Ok(StepGuardOutcome::Failed {
                reason: error.to_string(),
            });
        }

        // ── 5. OneToOne: truncate to 1 target ──────────────────────────────
        if targets.len() > 1 && matches!(step.dispatch_mode, DispatchMode::OneToOne) {
            targets.truncate(1);
        }

        let target_count = u32::try_from(targets.len()).map_err(|_| {
            MobError::Internal(format!(
                "step '{step_id}' selected more targets than the flow authority can represent"
            ))
        })?;
        self.cas_flow_input_with_effects(
            run_id,
            MobMachineFlowRunCommand::RegisterTargets(flow_run::inputs::RegisterTargets {
                step_id: step_id.clone(),
                target_count,
            }),
        )
        .await?;

        let dispatch_effects = self.dispatch_step_effects(run_id, step_id).await?;
        self.apply_dispatch_projection(dispatch_effects, run_id, step_id)
            .await?;

        // ── 6. Multi-target (FanOut/FanIn) ─────────────────────────────────
        if targets.len() > 1 {
            return self
                .dispatch_multi_target_canonical(
                    run_id,
                    step_id,
                    &targets,
                    step,
                    context,
                    config,
                    cancel,
                    flow_deadline,
                )
                .await;
        }

        // ── 7. Single-target dispatch with retry loop ──────────────────────
        let target = targets.into_iter().next().ok_or_else(|| {
            MobError::Internal(format!(
                "no target available for role '{}' in step '{step_id}'",
                step.role
            ))
        })?;

        let step_timeout = Duration::from_millis(step.timeout_ms.unwrap_or(30_000));
        let turn_tool_overlay = step_tool_overlay(step);

        let max_retries = config
            .limits
            .as_ref()
            .and_then(|l| l.max_step_retries)
            .unwrap_or(0);

        match self
            .execute_single_target_with_retries(
                run_id,
                step_id,
                &target,
                &prompt,
                turn_tool_overlay,
                step.effective_output_format(),
                step_timeout,
                max_retries,
                cancel,
                flow_deadline,
            )
            .await?
        {
            Ok(value) => {
                // Wrap the single-target value through aggregate_output so the
                // final shape matches multi-target dispatch (e.g. FanOut + All
                // wraps as {"target_id": value}).
                let aggregate = aggregate_output(
                    &step.dispatch_mode,
                    &step.collection_policy,
                    &[(target.clone(), value)],
                );

                // ── 8. Schema validation (on aggregate output) ────────────
                if let Some(schema_ref) = &step.expected_schema_ref
                    && let Err(schema_err) =
                        validate_schema_ref(schema_ref, step_id, &aggregate).await
                {
                    let reason = schema_err.to_string();
                    return Ok(StepGuardOutcome::Failed { reason });
                }

                Ok(StepGuardOutcome::Completed(aggregate))
            }
            Err(failure) => Ok(StepGuardOutcome::Failed {
                reason: failure.reason,
            }),
        }
    }

    /// Multi-target dispatch for FanOut/FanIn, used by `execute_step_with_all_guards`.
    /// Parallel dispatch: all targets are dispatched concurrently via `FuturesUnordered`,
    /// each with its own retry loop. Returns the aggregated output matching the step's
    /// collection policy.
    #[allow(clippy::too_many_arguments)]
    async fn dispatch_multi_target_canonical(
        &self,
        run_id: &RunId,
        step_id: &StepId,
        targets: &[AgentIdentity],
        step: &FlowStepSpec,
        context: &FlowContext,
        config: &FlowRunConfig,
        cancel: Option<&CancellationToken>,
        flow_deadline: Option<Instant>,
    ) -> Result<StepGuardOutcome, MobError> {
        let step_timeout = Duration::from_millis(step.timeout_ms.unwrap_or(30_000));
        let turn_tool_overlay = step_tool_overlay(step);
        let prompt = match render_content_input_template(&step.message, context) {
            Ok(prompt) => prompt,
            Err(error) => {
                return Ok(StepGuardOutcome::Failed {
                    reason: format!("template render failed for step '{step_id}': {error}"),
                });
            }
        };
        let max_retries = config
            .limits
            .as_ref()
            .and_then(|l| l.max_step_retries)
            .unwrap_or(0);

        let mut in_flight = FuturesUnordered::new();
        for target in targets {
            let engine = self.clone();
            let run_id = run_id.clone();
            let step_id = step_id.clone();
            let target = target.clone();
            let prompt = prompt.clone();
            let overlay = turn_tool_overlay.clone();
            let output_format = step.effective_output_format();
            in_flight.push(async move {
                let result = engine
                    .execute_single_target_with_retries(
                        &run_id,
                        &step_id,
                        &target,
                        &prompt,
                        overlay,
                        output_format,
                        step_timeout,
                        max_retries,
                        cancel,
                        flow_deadline,
                    )
                    .await;
                (target, result)
            });
        }

        let mut successes: Vec<(AgentIdentity, Value)> = Vec::new();
        let mut failures: Vec<StepTargetFailure> = Vec::new();

        while let Some((target, result)) = in_flight.next().await {
            match result {
                Err(error) => {
                    // One target can observe the deadline while a sibling
                    // is still journaling an intent or settling a ticket.
                    // Keep the first error. The same closed admission guard
                    // covers both unpolled targets and retries during drain.
                    if !in_flight.is_empty()
                        && let Some(grace) =
                            closed_flow_cleanup_grace(config.limits.as_ref(), cancel, flow_deadline)
                    {
                        if grace.is_zero()
                            || tokio::time::timeout(grace, async {
                                while let Some((target, result)) = in_flight.next().await {
                                    if let Err(sibling_error) = result {
                                        tracing::debug!(%run_id, %step_id, %target, %sibling_error,
                                        "flow target stopped during fan-out cleanup");
                                    }
                                }
                            })
                            .await
                            .is_err()
                        {
                            // As for an actor-aborted run, local work may
                            // outlive its observer. The remote reconciler
                            // adopts exact pending inputs once the run ends.
                            self.handle.idle_marks.note_aborted_flow_task(run_id);
                            tracing::warn!(%run_id, %step_id, pending = in_flight.len(),
                                "flow targets did not settle within cancellation grace");
                        }
                    }
                    return Err(error);
                }
                Ok(Ok(value)) => {
                    successes.push((target, value));
                }
                Ok(Err(failure)) => {
                    failures.push(failure);
                }
            }
        }

        // Enforce collection policy (mirrors flat-step path's collection_satisfied check).
        let policy_satisfied = match &step.collection_policy {
            CollectionPolicy::All => failures.is_empty(),
            CollectionPolicy::Any => !successes.is_empty(),
            CollectionPolicy::Quorum { n } => successes.len() >= *n as usize,
        };

        if !policy_satisfied {
            let combined = if failures.is_empty() {
                format!(
                    "collection policy {:?} not satisfied: {} successes, {} failures",
                    step.collection_policy,
                    successes.len(),
                    failures.len()
                )
            } else {
                failures
                    .iter()
                    .map(|failure| failure.reason.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            };
            return Ok(StepGuardOutcome::Failed { reason: combined });
        }

        // Aggregate output using the step's dispatch/collection policy.
        let aggregate = aggregate_output(&step.dispatch_mode, &step.collection_policy, &successes);

        // Validate aggregated schema (mirrors flat-step path at flow.rs:453-468).
        if let Some(schema_ref) = &step.expected_schema_ref
            && let Err(schema_err) = validate_schema_ref(schema_ref, step_id, &aggregate).await
        {
            let reason = schema_err.to_string();
            return Ok(StepGuardOutcome::Failed { reason });
        }

        Ok(StepGuardOutcome::Completed(aggregate))
    }

    async fn persist_target_completed_for_ticket(
        &self,
        run_id: &RunId,
        step_id: &StepId,
        target: &AgentIdentity,
        value: &Value,
        ticket: &super::turn_executor::FlowTurnTicket,
    ) -> Result<(), MobError> {
        let obligation = ticket.remote_obligation();
        if let Some(obligation) = obligation.clone() {
            self.handle
                .commit_remote_turn_receipt(crate::run::MobRunRemoteTurnReceipt {
                    obligation,
                    outcome: crate::run::MobRunRemoteTurnReceiptOutcome::Completed {
                        value: value.clone(),
                    },
                })
                .await?;
            return Ok(());
        }
        self.emitter
            .step_target_completed_with_obligation(
                run_id.clone(),
                step_id.clone(),
                target.clone(),
                obligation,
                Some(value.clone()),
            )
            .await?;
        Ok(())
    }

    async fn persist_target_failed_for_ticket(
        &self,
        run_id: &RunId,
        step_id: &StepId,
        target: &AgentIdentity,
        reason: String,
        ticket: &super::turn_executor::FlowTurnTicket,
    ) -> Result<(), MobError> {
        self.persist_target_failed_for_ticket_with_disposition(
            run_id,
            step_id,
            target,
            reason,
            ticket,
            FlowTurnFailureDisposition::ObservedTerminal,
        )
        .await
    }

    async fn persist_target_failed_for_ticket_with_disposition(
        &self,
        run_id: &RunId,
        step_id: &StepId,
        target: &AgentIdentity,
        reason: String,
        ticket: &super::turn_executor::FlowTurnTicket,
        disposition: FlowTurnFailureDisposition,
    ) -> Result<(), MobError> {
        let obligation = ticket.remote_obligation();
        if let Some(obligation) = obligation.clone() {
            self.handle
                .commit_remote_turn_receipt(crate::run::MobRunRemoteTurnReceipt {
                    obligation,
                    outcome: crate::run::MobRunRemoteTurnReceiptOutcome::Failed {
                        reason: reason.clone(),
                        no_effect_proof: match disposition {
                            FlowTurnFailureDisposition::CertifiedNoEffect { cause } => Some(cause),
                            FlowTurnFailureDisposition::ObservedTerminal => None,
                        },
                    },
                })
                .await?;
            return Ok(());
        }
        self.emitter
            .step_target_failed_with_obligation(
                run_id.clone(),
                step_id.clone(),
                target.clone(),
                reason,
                obligation,
            )
            .await?;
        Ok(())
    }

    /// Single-target dispatch with retry loop. Used by both the single-target path
    /// in `execute_step_with_all_guards` and the parallel multi-target path in
    /// `dispatch_multi_target_canonical`. Returns `Ok(Ok(value))` on success,
    /// `Ok(Err(failure))` on terminal target failure, and `Err(MobError)` on
    /// infrastructure errors that should abort the entire step.
    #[allow(clippy::too_many_arguments)]
    async fn execute_single_target_with_retries(
        &self,
        run_id: &RunId,
        step_id: &StepId,
        target: &AgentIdentity,
        prompt: &ContentInput,
        turn_tool_overlay: Option<TurnToolOverlay>,
        output_format: StepOutputFormat,
        requested_step_timeout: Duration,
        max_retries: u32,
        cancel: Option<&CancellationToken>,
        flow_deadline: Option<Instant>,
    ) -> Result<Result<Value, StepTargetFailure>, MobError> {
        use mob_dsl::{StepFaultDispositionKind as Verdict, StepOutputFaultKind as Fault};

        let admission = FlowStepAdmission::new(run_id, step_id, target, flow_deadline, cancel);
        let mut attempt = 0;
        loop {
            admission.check()?;
            // StepDispatched is an intent. Its append and subsequent
            // preparation can block, so sample again at each handoff.
            self.emitter
                .step_dispatched(run_id.clone(), step_id.clone(), target.clone())
                .await?;
            let dispatch = match admission.check() {
                Err(error) => Ok(FlowStepHandoff::Refused(error)),
                Ok(()) => {
                    self.executor
                        .dispatch_with_admission(
                            &admission,
                            prompt.clone(),
                            turn_tool_overlay.clone(),
                        )
                        .await
                }
            };
            let ticket = match dispatch {
                Ok(FlowStepHandoff::Admitted(ticket)) => ticket,
                Ok(FlowStepHandoff::Refused(error)) => {
                    self.emitter
                        .step_target_failed(
                            run_id.clone(),
                            step_id.clone(),
                            target.clone(),
                            format!(
                                "flow dispatch refused before handoff, no input sent ({error})"
                            ),
                        )
                        .await?;
                    return Err(error);
                }
                Err(error) => {
                    return Ok(Err(StepTargetFailure::unrecorded(error.to_string())));
                }
            };

            // A dispatch can itself wait for the durable terminal. Never
            // abandon its ticket, or restart the flow budget for its wait.
            // A zero wait still polls an already available outcome.
            let (step_timeout, limiting_deadline) =
                effective_step_timeout(requested_step_timeout, flow_deadline);
            let terminal = match cancel {
                Some(cancel_token) => {
                    let wait = self.executor.await_terminal(ticket.clone(), step_timeout);
                    match ticket.wait_for_terminal_or_cancel(wait, cancel_token).await {
                        Some(result) => result,
                        None => match self.executor.on_timeout(ticket.clone()).await {
                            Ok(TimeoutDisposition::Detached | TimeoutDisposition::Canceled) => {
                                self.persist_target_failed_for_ticket(
                                    run_id,
                                    step_id,
                                    target,
                                    "run canceled while remote turn was in flight".to_string(),
                                    &ticket,
                                )
                                .await?;
                                return Err(MobError::RunCanceled(run_id.clone()));
                            }
                            Err(e) => {
                                self.persist_target_failed_for_ticket(
                                    run_id,
                                    step_id,
                                    target,
                                    format!("timeout disposition failed during cancellation: {e}"),
                                    &ticket,
                                )
                                .await?;
                                return Err(MobError::FlowFailed {
                                    run_id: run_id.clone(),
                                    reason: e.to_string(),
                                });
                            }
                        },
                    }
                }
                None => {
                    self.executor
                        .await_terminal(ticket.clone(), step_timeout)
                        .await
                }
            };

            let (fault, reason, failure) = match terminal {
                Ok(FlowTurnOutcome::Completed {
                    output,
                    structured_output,
                }) => {
                    match completed_output_value(
                        &output,
                        structured_output,
                        step_id,
                        target,
                        &output_format,
                    ) {
                        Ok(value) => {
                            self.persist_target_completed_for_ticket(
                                run_id, step_id, target, &value, &ticket,
                            )
                            .await?;
                            return Ok(Ok(value));
                        }
                        Err(fault @ StepOutputFault::MalformedJson { .. }) => (
                            Fault::MalformedJson,
                            fault.to_string(),
                            FlowTurnFailureDisposition::ObservedTerminal,
                        ),
                    }
                }
                Ok(FlowTurnOutcome::Failed {
                    reason,
                    disposition,
                }) => {
                    let fault = match &disposition {
                        FlowTurnFailureDisposition::ObservedTerminal => Fault::ObservedTurnFailure,
                        FlowTurnFailureDisposition::CertifiedNoEffect { .. } => {
                            Fault::CertifiedNoEffect
                        }
                    };
                    (fault, reason, disposition)
                }
                Ok(FlowTurnOutcome::Canceled) => {
                    if cancel.is_some_and(CancellationToken::is_cancelled) {
                        self.persist_target_failed_for_ticket(
                            run_id,
                            step_id,
                            target,
                            "run canceled while remote turn completed".to_string(),
                            &ticket,
                        )
                        .await?;
                        return Err(MobError::RunCanceled(run_id.clone()));
                    }
                    let cancel_reason = "canceled".to_string();
                    self.persist_target_failed_for_ticket(
                        run_id,
                        step_id,
                        target,
                        cancel_reason.clone(),
                        &ticket,
                    )
                    .await?;
                    return Ok(Err(StepTargetFailure::unrecorded(cancel_reason)));
                }
                Err(MobError::FlowTurnTimedOut) => {
                    let timeout_reason = match self.executor.on_timeout(ticket.clone()).await {
                        Ok(TimeoutDisposition::Detached) => {
                            format!("timeout after {}ms", step_timeout.as_millis())
                        }
                        Ok(TimeoutDisposition::Canceled) => {
                            format!("timeout + canceled after {}ms", step_timeout.as_millis())
                        }
                        Err(e) => {
                            self.persist_target_failed_for_ticket(
                                run_id,
                                step_id,
                                target,
                                format!("timeout disposition failed: {e}"),
                                &ticket,
                            )
                            .await?;
                            return Err(MobError::FlowFailed {
                                run_id: run_id.clone(),
                                reason: e.to_string(),
                            });
                        }
                    };
                    if let Some(deadline) = limiting_deadline {
                        self.persist_target_failed_for_ticket(
                            run_id,
                            step_id,
                            target,
                            timeout_reason,
                            &ticket,
                        )
                        .await?;
                        return Err(MobError::FlowFailed {
                            run_id: run_id.clone(),
                            reason: flow_deadline_reason(deadline, run_id),
                        });
                    }
                    // Timeout dispositions are terminal for this logical
                    // attempt. In particular Detached means the SAME durable
                    // input remains live under reconciliation; minting a new
                    // input here could duplicate the remote side effect.
                    self.persist_target_failed_for_ticket(
                        run_id,
                        step_id,
                        target,
                        timeout_reason.clone(),
                        &ticket,
                    )
                    .await?;
                    return Ok(Err(StepTargetFailure::unrecorded(timeout_reason)));
                }
                Err(other) => return Err(other),
            };

            // Settle the previous attempt before asking whether there may
            // be another. In particular a remote receipt belongs to the
            // original input even when its commit outlasts the flow.
            self.persist_target_failed_for_ticket_with_disposition(
                run_id,
                step_id,
                target,
                reason.clone(),
                &ticket,
                failure,
            )
            .await?;

            let verdict = crate::run::mob_machine_step_fault_disposition(
                run_id,
                step_id,
                target,
                crate::run::StepFaultObservation {
                    fault,
                    attempt,
                    max_retries,
                    deadline_elapsed: flow_deadline
                        .is_some_and(|deadline| Instant::now() >= deadline),
                    cancel_requested: cancel.is_some_and(CancellationToken::is_cancelled),
                },
            )?;
            match verdict {
                Verdict::Retry => attempt += 1,
                Verdict::Terminal => return Ok(Err(StepTargetFailure::unrecorded(reason))),
                Verdict::Canceled => return Err(MobError::RunCanceled(run_id.clone())),
                Verdict::DeadlineElapsed => {
                    let deadline = flow_deadline.ok_or_else(|| {
                        MobError::Internal(
                            "MobMachine reported an elapsed deadline for an unbounded flow"
                                .to_owned(),
                        )
                    })?;
                    return Err(MobError::FlowFailed {
                        run_id: run_id.clone(),
                        reason: flow_deadline_reason(deadline, run_id),
                    });
                }
            }
        }
    }

    /// Supervisor escalation guard used by `execute_step_with_all_guards`.
    async fn fail_run(
        &self,
        run_id: &RunId,
        config: &FlowRunConfig,
        error: MobError,
    ) -> Result<(), MobError> {
        // Classify the typed error once for the durable terminal event.
        let cause = FlowFailureCause::from_step_error(&error);
        // TerminalizeFailed is the single formal owner of unfinished work. It
        // atomically folds absent/dispatched steps to Canceled while committing
        // the Failed run snapshot and terminal event. Serial FailStep cleanup
        // here used to leave the run durably Running for every intermediate
        // store/projection round trip and could outlive the declared deadline
        // by many minutes on a large persisted frame graph. Run-level faults do
        // not fabricate per-step failure counters, ledgers, or supervisor
        // escalation. Those remain owned by an exact FailStep projection. A
        // future run-level escalation policy must be its own machine command.
        let _ = self
            .terminalize_failed(run_id.clone(), config.flow_id.clone(), cause)
            .await?;
        Ok(())
    }

    async fn apply_dispatch_projection(
        &self,
        effects: Option<Vec<flow_run::Effect>>,
        run_id: &RunId,
        step_id: &StepId,
    ) -> Result<(), MobError> {
        let Some(effects) = effects else {
            return Ok(());
        };
        let Some(step_notice) = find_step_notice_effect(&effects, step_id)? else {
            return Ok(());
        };
        if step_notice.status != StepRunStatus::Dispatched {
            return Err(MobError::Internal(format!(
                "dispatch projection for run '{run_id}' step '{step_id}' emitted {:?}",
                step_notice.status
            )));
        }
        let authority = flow_run_effects_provenance_authority(run_id, &effects, step_id)?;
        self.run_store
            .append_step_entry_if_absent_with_authority(
                run_id,
                StepLedgerEntry {
                    step_id: step_notice.step_id,
                    agent_identity: AgentIdentity::flow_system_provenance(),
                    status: StepRunStatus::Dispatched,
                    output: None,
                    timestamp: Utc::now(),
                },
                authority,
            )
            .await?;
        Ok(())
    }

    async fn apply_frame_step_projection(
        &self,
        effects: Option<FrameStepProjectionEffects>,
        run_id: &RunId,
        step_id: &StepId,
        output: Option<Value>,
        reason: Option<String>,
    ) -> Result<bool, MobError> {
        let Some(effects) = effects else {
            return Ok(false);
        };
        let authority = effects.authority.clone();
        self.run_store
            .append_step_entry_with_authority(
                run_id,
                StepLedgerEntry {
                    step_id: step_id.clone(),
                    agent_identity: AgentIdentity::flow_system_provenance(),
                    status: effects.step_status.clone(),
                    output: if effects.persist_output { output } else { None },
                    timestamp: Utc::now(),
                },
                authority.clone(),
            )
            .await?;
        match effects.step_status {
            StepRunStatus::Completed => {}
            StepRunStatus::Skipped => {
                self.emitter
                    .step_skipped(
                        run_id.clone(),
                        step_id.clone(),
                        reason.unwrap_or_else(|| "auto-skipped by frame execution".into()),
                    )
                    .await?;
            }
            StepRunStatus::Failed => {
                let reason = reason.unwrap_or_else(|| "frame step failed".into());
                if effects.failure_ledger_effect {
                    self.run_store
                        .append_failure_entry_with_authority(
                            run_id,
                            FailureLedgerEntry {
                                step_id: step_id.clone(),
                                reason: reason.clone(),
                                error_report: None,
                                error: None,
                                timestamp: Utc::now(),
                            },
                            authority,
                        )
                        .await?;
                }
                self.emitter
                    .step_failed(run_id.clone(), step_id.clone(), reason)
                    .await?;
            }
            StepRunStatus::Dispatched | StepRunStatus::Canceled => {
                return Err(MobError::Internal(format!(
                    "frame step projection cannot append non-terminal status {:?} for step '{step_id}'",
                    effects.step_status
                )));
            }
        }
        Ok(effects.escalate_supervisor)
    }

    pub(super) async fn apply_fail_step_projection(
        &self,
        effects: Option<Vec<flow_run::Effect>>,
        run_id: &RunId,
        step_id: &StepId,
        reason: &str,
    ) -> Result<bool, MobError> {
        let Some(effects) = effects else {
            return Ok(false);
        };
        let step_notice = find_step_notice_effect(&effects, step_id)?.ok_or_else(|| {
            MobError::Internal(format!(
                "fail-step projection for run '{run_id}' step '{step_id}' emitted no step notice"
            ))
        })?;
        if step_notice.status != StepRunStatus::Failed {
            return Err(MobError::Internal(format!(
                "fail-step projection for run '{run_id}' step '{step_id}' emitted {:?}",
                step_notice.status
            )));
        }
        if !has_effect(
            &effects,
            FlowRunEffectKind::AppendFailureLedger,
            Some(step_id),
            None,
        ) {
            return Err(MobError::Internal(format!(
                "fail-step projection for run '{run_id}' step '{step_id}' emitted no failure-ledger authority"
            )));
        }
        let authority = flow_run_effects_provenance_authority(run_id, &effects, step_id)?;
        self.persist_fail_step_projection_if_absent(run_id, step_id, reason, authority)
            .await?;
        Ok(has_effect(
            &effects,
            FlowRunEffectKind::EscalateSupervisor,
            Some(step_id),
            None,
        ))
    }

    async fn persist_fail_step_projection_if_absent(
        &self,
        run_id: &RunId,
        step_id: &StepId,
        reason: &str,
        authority: MobRunProvenanceAuthority,
    ) -> Result<(), MobError> {
        self.run_store
            .append_step_entry_if_absent_with_authority(
                run_id,
                StepLedgerEntry {
                    step_id: step_id.clone(),
                    agent_identity: AgentIdentity::flow_system_provenance(),
                    status: StepRunStatus::Failed,
                    output: None,
                    timestamp: Utc::now(),
                },
                authority.clone(),
            )
            .await?;
        self.run_store
            .append_failure_entry_if_absent_with_authority(
                run_id,
                FailureLedgerEntry {
                    step_id: step_id.clone(),
                    reason: reason.to_owned(),
                    error_report: None,
                    error: None,
                    timestamp: Utc::now(),
                },
                authority,
            )
            .await?;
        self.emitter
            .step_failed_if_absent(run_id.clone(), step_id.clone(), reason.to_owned())
            .await?;
        Ok(())
    }

    /// Repair every crash window left by recovered failure convergence after
    /// a `FailStep` CAS persisted but before one or more of its
    /// step/failure/event projections committed.
    pub(super) async fn repair_persisted_fail_step_projections(
        &self,
        run_id: &RunId,
        required_step_id: &StepId,
        recovered_reason: &str,
    ) -> Result<(), MobError> {
        let run = self.run_snapshot(run_id).await?;
        let required_status = run
            .flow_state
            .step_status
            .get(required_step_id)
            .and_then(|status| *status);
        if required_status != Some(flow_run::StepRunStatus::Failed) {
            return Err(MobError::Internal(format!(
                "cannot repair FailStep projection for run '{run_id}' step '{required_step_id}' from persisted status {required_status:?}"
            )));
        }

        let mut repairs = Vec::new();
        let mut required_authority_present = false;
        for step_id in run.ordered_steps()? {
            if run
                .flow_state
                .step_status
                .get(&step_id)
                .and_then(|status| *status)
                != Some(flow_run::StepRunStatus::Failed)
            {
                continue;
            }
            let Some(authority) = run.persisted_fail_step_provenance_authority(&step_id)? else {
                continue;
            };
            let mut persisted_reasons = run
                .failure_ledger
                .iter()
                .filter(|entry| entry.step_id == step_id)
                .map(|entry| entry.reason.as_str());
            let persisted_reason = persisted_reasons.next();
            if persisted_reasons.next().is_some() {
                return Err(MobError::Internal(format!(
                    "run '{run_id}' contains duplicate failure-ledger rows for step '{step_id}'"
                )));
            }
            let is_required = &step_id == required_step_id;
            let reason = match (is_required, persisted_reason) {
                (true, Some(reason)) if reason != recovered_reason => {
                    return Err(MobError::Internal(format!(
                        "run '{run_id}' exact recovered failure reason conflicts for step '{step_id}'"
                    )));
                }
                (_, Some(reason)) => reason.to_owned(),
                (true, None) => recovered_reason.to_owned(),
                (false, None) => {
                    return Err(MobError::Internal(format!(
                        "run '{run_id}' preexisting Failed step '{step_id}' has no durable failure reason; recovery refuses to invent one"
                    )));
                }
            };
            required_authority_present |= is_required;
            repairs.push((step_id, reason, authority));
        }
        if !required_authority_present {
            return Err(MobError::Internal(format!(
                "run '{run_id}' step '{required_step_id}' is Failed without exact persisted FailStep provenance authority"
            )));
        }
        for (step_id, reason, authority) in repairs {
            self.persist_fail_step_projection_if_absent(run_id, &step_id, &reason, authority)
                .await?;
        }
        Ok(())
    }

    async fn apply_skip_projection(
        &self,
        effects: Option<Vec<flow_run::Effect>>,
        run_id: &RunId,
        step_id: &StepId,
        reason: String,
    ) -> Result<(), MobError> {
        let Some(effects) = effects else {
            return Ok(());
        };
        if let Some(step_notice) = find_step_notice_effect(&effects, step_id)? {
            let authority = flow_run_effects_provenance_authority(run_id, &effects, step_id)?;
            self.run_store
                .append_step_entry_with_authority(
                    run_id,
                    StepLedgerEntry {
                        step_id: step_notice.step_id.clone(),
                        agent_identity: AgentIdentity::flow_system_provenance(),
                        status: step_notice.status,
                        output: None,
                        timestamp: Utc::now(),
                    },
                    authority,
                )
                .await?;
            self.emitter
                .step_skipped(run_id.clone(), step_id.clone(), reason)
                .await?;
        }
        Ok(())
    }

    async fn is_run_running(&self, run_id: &RunId) -> Result<bool, MobError> {
        Ok(self
            .run_store
            .get_run(run_id)
            .await?
            .is_some_and(|run| run.status == MobRunStatus::Running))
    }

    async fn run_snapshot(&self, run_id: &RunId) -> Result<MobRun, MobError> {
        self.run_store
            .get_run(run_id)
            .await?
            .ok_or_else(|| MobError::RunNotFound(run_id.clone()))
    }

    async fn start_run_state(&self, run_id: &RunId) -> Result<bool, MobError> {
        let run = self.run_snapshot(run_id).await?;
        if run.status != MobRunStatus::Pending {
            return Ok(false);
        }
        let command = MobMachineFlowRunCommand::StartRun(flow_run::inputs::StartRun {});
        Ok(self
            .handle
            .commit_flow_run_command(run_id, command, "flow_start_run")
            .await?
            .is_some())
    }

    async fn ordered_steps(&self, run_id: &RunId) -> Result<Vec<StepId>, MobError> {
        self.run_snapshot(run_id).await?.ordered_steps()
    }

    async fn step_status(
        &self,
        run_id: &RunId,
        step_id: &StepId,
    ) -> Result<Option<StepRunStatus>, MobError> {
        Ok(self
            .run_snapshot(run_id)
            .await?
            .step_status_snapshot()?
            .remove(step_id))
    }

    async fn cas_flow_input_with_effects(
        &self,
        run_id: &RunId,
        command: MobMachineFlowRunCommand,
    ) -> Result<Option<Vec<flow_run::Effect>>, MobError> {
        self.handle
            .commit_flow_run_command(run_id, command, "flow_run_command")
            .await
    }

    pub(super) async fn start_run_state_with_machine_state(
        &self,
        run_id: &RunId,
        machine_state: mob_dsl::MobMachineState,
        authority: MobMachineFlowAuthorityToken,
        machine_effects: Vec<mob_dsl::MobMachineEffect>,
        context: &'static str,
    ) -> Result<Option<Vec<flow_run::Effect>>, MobError> {
        let command = MobMachineFlowRunCommand::StartRun(flow_run::inputs::StartRun {});
        let authority_input = command.authority_input(run_id);
        for attempt in 0..5u32 {
            let run = self.run_snapshot(run_id).await?;
            if run.status != MobRunStatus::Pending {
                return Ok(None);
            }
            let outcome = apply_mob_machine_flow_run_command(
                &run.flow_state,
                &machine_state,
                run_id,
                command.clone(),
                authority,
                &machine_effects,
            )?;
            let transitioned = self
                .run_store
                .cas_run_snapshot_with_authority(
                    run_id,
                    MobRunStatus::Pending,
                    &run.flow_state,
                    MobRunStatus::Running,
                    &outcome.next_state,
                    vec![authority_input.clone()],
                )
                .await?;
            if transitioned {
                return Ok(Some(outcome.effects));
            }
            if attempt < 4 {
                tracing::debug!(attempt, context, "flow start CAS contention, retrying");
            }
        }
        Err(MobError::Internal(format!(
            "{context}: CAS contention after 5 attempts for run {run_id}"
        )))
    }

    pub(super) async fn apply_command_with_machine_state(
        &self,
        run_id: &RunId,
        command: MobMachineFlowRunCommand,
        machine_state: mob_dsl::MobMachineState,
        authority: MobMachineFlowAuthorityToken,
        machine_effects: Vec<mob_dsl::MobMachineEffect>,
        context: &'static str,
    ) -> Result<Vec<flow_run::Effect>, MobError> {
        let authority_input = command.authority_input(run_id);
        for attempt in 0..5u32 {
            let run = self.run_snapshot(run_id).await?;
            let outcome = apply_mob_machine_flow_run_command(
                &run.flow_state,
                &machine_state,
                run_id,
                command.clone(),
                authority,
                &machine_effects,
            )?;
            let transitioned = self
                .run_store
                .cas_flow_state_with_authority(
                    run_id,
                    &run.flow_state,
                    &outcome.next_state,
                    vec![authority_input.clone()],
                )
                .await?;
            if transitioned {
                return Ok(outcome.effects);
            }
            if attempt < 4 {
                tracing::debug!(attempt, context, "flow.rs CAS contention, retrying");
            }
        }
        Err(MobError::Internal(format!(
            "{context}: CAS contention after 5 attempts for run {run_id}"
        )))
    }

    async fn condition_passed(&self, run_id: &RunId, step_id: &StepId) -> Result<bool, MobError> {
        Ok(self
            .cas_flow_input_with_effects(
                run_id,
                MobMachineFlowRunCommand::ConditionPassed(flow_run::inputs::ConditionPassed {
                    step_id: step_id.clone(),
                }),
            )
            .await?
            .is_some())
    }

    async fn skip_step_effects(
        &self,
        run_id: &RunId,
        step_id: &StepId,
    ) -> Result<Option<Vec<flow_run::Effect>>, MobError> {
        self.cas_flow_input_with_effects(
            run_id,
            MobMachineFlowRunCommand::SkipStep(flow_run::inputs::SkipStep {
                step_id: step_id.clone(),
            }),
        )
        .await
    }

    #[cfg(test)]
    pub(crate) async fn fail_unfinished_steps_for_projection_test(
        &self,
        run_id: &RunId,
        reason: &str,
    ) -> Result<Vec<StepId>, MobError> {
        let mut escalation_steps = Vec::new();
        for step_id in self.ordered_steps(run_id).await? {
            let step_terminal = match self.step_status(run_id, &step_id).await? {
                Some(status) => mob_machine_step_status_is_terminal(run_id, &step_id, &status)?,
                None => false,
            };
            if step_terminal {
                continue;
            }
            let effects = self
                .cas_flow_input_with_effects(
                    run_id,
                    MobMachineFlowRunCommand::FailStep(flow_run::inputs::FailStep {
                        step_id: step_id.clone(),
                    }),
                )
                .await?;
            if self
                .apply_fail_step_projection(effects, run_id, &step_id, reason)
                .await?
            {
                escalation_steps.push(step_id);
            }
        }
        Ok(escalation_steps)
    }

    async fn dispatch_step_effects(
        &self,
        run_id: &RunId,
        step_id: &StepId,
    ) -> Result<Option<Vec<flow_run::Effect>>, MobError> {
        self.cas_flow_input_with_effects(
            run_id,
            MobMachineFlowRunCommand::DispatchStep(flow_run::inputs::DispatchStep {
                step_id: step_id.clone(),
            }),
        )
        .await
    }

    async fn complete_step_effects(
        &self,
        run_id: &RunId,
        step_id: &StepId,
    ) -> Result<Option<Vec<flow_run::Effect>>, MobError> {
        self.cas_flow_input_with_effects(
            run_id,
            MobMachineFlowRunCommand::CompleteStep(flow_run::inputs::CompleteStep {
                step_id: step_id.clone(),
            }),
        )
        .await
    }

    async fn record_step_output_effects(
        &self,
        run_id: &RunId,
        step_id: &StepId,
    ) -> Result<Option<Vec<flow_run::Effect>>, MobError> {
        self.cas_flow_input_with_effects(
            run_id,
            MobMachineFlowRunCommand::RecordStepOutput(flow_run::inputs::RecordStepOutput {
                step_id: step_id.clone(),
            }),
        )
        .await
    }

    async fn condition_rejected_effects(
        &self,
        run_id: &RunId,
        step_id: &StepId,
    ) -> Result<Option<Vec<flow_run::Effect>>, MobError> {
        self.cas_flow_input_with_effects(
            run_id,
            MobMachineFlowRunCommand::ConditionRejected(flow_run::inputs::ConditionRejected {
                step_id: step_id.clone(),
            }),
        )
        .await
    }

    async fn project_frame_step_status(
        &self,
        run_id: &RunId,
        step_id: &StepId,
        request: FrameStepProjectionRequest,
    ) -> Result<FrameStepProjectionOutcome, MobError> {
        let FrameStepProjectionRequest { frame_id, node_id } = request;
        let machine_state = self.handle.query_machine_state().await?;
        let step_status = frame_step_projection_status_from_machine(
            &machine_state,
            run_id,
            step_id,
            &frame_id,
            &node_id,
        )?;

        if let Some(projected_status) =
            machine_run_step_status_from_machine(&machine_state, run_id, step_id)?
            && mob_machine_step_status_is_terminal(run_id, step_id, &projected_status)?
        {
            if projected_status != step_status {
                return Err(MobError::Internal(format!(
                    "project_frame_step_status: MobMachine run projection has status \
                     {projected_status:?} for run '{run_id}' step '{step_id}', but frame \
                     '{frame_id}' node '{node_id}' projects {step_status:?}"
                )));
            }
            return Ok(FrameStepProjectionOutcome {
                step_status,
                effects: None,
            });
        }

        let command = MobMachineFlowRunCommand::ProjectFrameStepStatus(
            flow_run::inputs::ProjectFrameStepStatus {
                step_id: step_id.clone(),
                frame_id,
                node_id,
            },
        );
        let authority_input = command.authority_input(run_id);
        let effects = self
            .cas_flow_input_with_effects(run_id, command)
            .await?
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "project_frame_step_status: transition returned no effects for run '{run_id}' \
                     step '{step_id}'"
                ))
            })?;
        let projected_status = find_step_notice_effect(&effects, step_id)?
            .map(|notice| notice.status)
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "project_frame_step_status: transition emitted no step notice for run \
                     '{run_id}' step '{step_id}'"
                ))
            })?;

        Ok(FrameStepProjectionOutcome {
            step_status: projected_status.clone(),
            effects: Some(FrameStepProjectionEffects {
                step_status: projected_status.clone(),
                persist_output: matches!(projected_status, StepRunStatus::Completed),
                failure_ledger_effect: has_effect(
                    &effects,
                    FlowRunEffectKind::AppendFailureLedger,
                    Some(step_id),
                    None,
                ),
                escalate_supervisor: has_effect(
                    &effects,
                    FlowRunEffectKind::EscalateSupervisor,
                    Some(step_id),
                    None,
                ),
                authority: MobRunProvenanceAuthority::from_flow_authority_input(authority_input)?,
            }),
        })
    }

    async fn terminalize_completed_from_frame(
        &self,
        run_id: &RunId,
        config: &FlowRunConfig,
        outputs: &IndexMap<StepId, Value>,
        step_projections: &IndexMap<StepId, FrameStepProjection>,
        step_failures: &IndexMap<StepId, FrameStepFailureProjection>,
    ) -> Result<TerminalizationOutcome, MobError> {
        for step_id in self.ordered_steps(run_id).await? {
            let projection_record = step_projections.get(&step_id).ok_or_else(|| {
                MobError::Internal(format!(
                    "terminalize_completed_from_frame missing machine-owned frame projection \
                     for step '{step_id}' in run '{run_id}'"
                ))
            })?;
            let projection = self
                .project_frame_step_status(
                    run_id,
                    &step_id,
                    FrameStepProjectionRequest::completed(
                        projection_record.frame_id.clone(),
                        projection_record.node_id.clone(),
                    ),
                )
                .await?;
            match &projection.step_status {
                StepRunStatus::Completed => {
                    let _ = self
                        .apply_frame_step_projection(
                            projection.effects,
                            run_id,
                            &step_id,
                            outputs.get(&step_id).cloned(),
                            None,
                        )
                        .await?;
                }
                StepRunStatus::Skipped => {
                    let _ = self
                        .apply_frame_step_projection(
                            projection.effects,
                            run_id,
                            &step_id,
                            None,
                            Some("auto-skipped by frame execution".into()),
                        )
                        .await?;
                }
                // A failed step under a Completed root frame can only be a
                // tolerated failure: MobMachine classifies a frame Completed
                // while a node is Failed exactly when that node's failure
                // policy is Continue. The failure is recorded honestly (ledger
                // entry plus `step_failed` event) rather than laundered into a
                // completed step; only the run's terminal status is spared.
                StepRunStatus::Failed => {
                    // Report the genuine reason frame execution recorded for
                    // this node, exactly as the failed-frame path does. The
                    // constant is a fallback only, for a node that reached
                    // Failed without a recorded reason.
                    let reason = step_failures.get(&step_id).map_or_else(
                        || "tolerated failure under continue policy".to_string(),
                        |failure| failure.reason.clone(),
                    );
                    if self
                        .apply_frame_step_projection(
                            projection.effects,
                            run_id,
                            &step_id,
                            None,
                            Some(reason.clone()),
                        )
                        .await?
                    {
                        // MobMachine emitted EscalateSupervisor for this
                        // tolerated failure (the run crossed its configured
                        // escalation threshold). Tolerating the failure decides
                        // the run's terminal class only; it does not license the
                        // shell to drop a machine-emitted effect.
                        //
                        // `force_reset` is deliberately not paired here. It is
                        // run-failure recovery: it retires every member, which
                        // the failed-frame path can afford because the run dies
                        // immediately afterwards. This run is terminalizing
                        // Completed, so tearing the mob down would turn an
                        // advisory failure into a destroyed mob.
                        if let Err(error) =
                            Supervisor::new(self.handle.clone(), self.emitter.clone())
                                .escalate(config, run_id, &step_id, &reason)
                                .await
                        {
                            // Cancellation is not an escalation failure: it is
                            // the run's own terminal class asserting itself, and
                            // the cancel path owns it (execute_flow's `Err` arm
                            // and the actor's `RunCanceled` branch both route to
                            // terminalize_canceled). Swallowing it here would
                            // convert a canceled run into a completed one - the
                            // mirror of the bug below.
                            if matches!(error, MobError::RunCanceled(_)) {
                                return Err(error);
                            }
                            // Failing to CARRY OUT the machine's escalation
                            // decision is not the machine deciding the run
                            // failed. Propagating here would fail a run the
                            // machine classified Completed, which is exactly
                            // what `failure_policy: continue` exists to prevent.
                            // The failure is reported instead - typed event plus
                            // error-level trace - and the terminal class stands.
                            tracing::error!(
                                run_id = %run_id,
                                step_id = %step_id,
                                error = %error,
                                "supervisor escalation for a tolerated failure could not be \
                                 carried out; run terminal class is unchanged"
                            );
                            self.emitter
                                .supervisor_escalation_failed(
                                    run_id.clone(),
                                    step_id.clone(),
                                    error.to_string(),
                                )
                                .await?;
                        }
                    }
                }
                other => {
                    return Err(MobError::Internal(format!(
                        "terminalize_completed_from_frame cannot project status {other:?} \
                         for step '{step_id}' in run '{run_id}'"
                    )));
                }
            }
        }

        self.terminalize_completed(
            run_id.clone(),
            config.flow_id.clone(),
            flow_structured_output_from_outputs(outputs),
        )
        .await
    }

    pub(crate) async fn terminalize_completed(
        &self,
        run_id: RunId,
        flow_id: FlowId,
        structured_output: Option<Value>,
    ) -> Result<TerminalizationOutcome, MobError> {
        self.terminalize(
            run_id,
            flow_id,
            TerminalizationTarget::Completed { structured_output },
        )
        .await
    }

    pub(crate) async fn terminalize_failed(
        &self,
        run_id: RunId,
        flow_id: FlowId,
        cause: FlowFailureCause,
    ) -> Result<TerminalizationOutcome, MobError> {
        self.terminalize(run_id, flow_id, TerminalizationTarget::Failed { cause })
            .await
    }

    pub(crate) async fn terminalize_canceled(
        &self,
        run_id: RunId,
        flow_id: FlowId,
    ) -> Result<TerminalizationOutcome, MobError> {
        self.terminalize(
            run_id,
            flow_id,
            TerminalizationTarget::Canceled {
                cause: Some(crate::event::FlowCancelClass::CancelRequested),
            },
        )
        .await
    }

    pub(super) async fn terminalize_canceled_with_machine_state(
        &self,
        run_id: RunId,
        flow_id: FlowId,
        machine_state: mob_dsl::MobMachineState,
    ) -> Result<TerminalizationOutcome, MobError> {
        let input =
            MobMachineFlowRunCommand::TerminalizeCanceled(flow_run::inputs::TerminalizeCanceled {});
        let authority_input = input.authority_input(&run_id);
        let authority =
            MobMachineFlowAuthorityToken::from_accepted_mob_machine_input(&authority_input)?;
        self.terminalize_with_machine_state(
            run_id,
            flow_id,
            TerminalizationTarget::Canceled {
                cause: Some(crate::event::FlowCancelClass::CancelRequested),
            },
            input,
            machine_state,
            authority,
            Vec::new(),
        )
        .await
    }

    async fn terminalize(
        &self,
        run_id: RunId,
        flow_id: FlowId,
        target: TerminalizationTarget,
    ) -> Result<TerminalizationOutcome, MobError> {
        let input = match &target {
            TerminalizationTarget::Completed { .. } => {
                MobMachineFlowRunCommand::TerminalizeCompleted(
                    flow_run::inputs::TerminalizeCompleted {},
                )
            }
            TerminalizationTarget::Failed { .. } => {
                MobMachineFlowRunCommand::TerminalizeFailed(flow_run::inputs::TerminalizeFailed {})
            }
            TerminalizationTarget::Canceled { .. } => {
                MobMachineFlowRunCommand::TerminalizeCanceled(
                    flow_run::inputs::TerminalizeCanceled {},
                )
            }
        };
        self.handle
            .commit_flow_terminalization(run_id, flow_id, target, input, "flow_terminalize")
            .await
    }

    pub(super) async fn repair_persisted_terminalization(
        &self,
        run_id: RunId,
        flow_id: FlowId,
        target: TerminalizationTarget,
    ) -> Result<TerminalizationOutcome, MobError> {
        self.terminalization
            .repair_persisted_terminalization(run_id, flow_id, target)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn terminalize_with_machine_state(
        &self,
        run_id: RunId,
        flow_id: FlowId,
        target: TerminalizationTarget,
        input: MobMachineFlowRunCommand,
        machine_state: mob_dsl::MobMachineState,
        authority: MobMachineFlowAuthorityToken,
        machine_effects: Vec<mob_dsl::MobMachineEffect>,
    ) -> Result<TerminalizationOutcome, MobError> {
        let authority_input = input.authority_input(&run_id);
        for attempt in 0..5u32 {
            let run = self.run_snapshot(&run_id).await?;
            if mob_machine_run_status_is_terminal(&run_id, &run.status)? {
                return self
                    .repair_persisted_terminalization(run_id, flow_id, target)
                    .await;
            }
            let next_state = apply_mob_machine_flow_run_command(
                &run.flow_state,
                &machine_state,
                &run_id,
                input.clone(),
                authority,
                &machine_effects,
            )?
            .next_state;
            Self::verify_terminal_flow_state_steps(&run_id, &next_state)?;
            // Terminal status and terminal event commit through ONE store
            // seam (a single SQLite transaction on durable storage) so they
            // cannot split.
            let committed = self
                .terminalization
                .commit_terminalization_with_snapshot(
                    &run_id,
                    flow_id.clone(),
                    target.clone(),
                    run.status.clone(),
                    &run.flow_state,
                    &next_state,
                    vec![authority_input.clone()],
                )
                .await?;
            if let Some(outcome) = committed {
                return Ok(outcome);
            }
            if attempt < 4 {
                tracing::debug!(attempt, "terminalize CAS contention, retrying");
            }
        }
        Err(MobError::Internal(format!(
            "CAS contention after 5 attempts for run {run_id}"
        )))
    }

    fn verify_terminal_flow_state_steps(
        run_id: &RunId,
        state: &flow_run::State,
    ) -> Result<(), MobError> {
        for step_id in &state.ordered_steps {
            match state.step_status.get(step_id).copied().flatten() {
                Some(
                    flow_run::StepRunStatus::Completed
                    | flow_run::StepRunStatus::Failed
                    | flow_run::StepRunStatus::Skipped
                    | flow_run::StepRunStatus::Canceled,
                ) => {}
                Some(status) => {
                    return Err(MobError::Internal(format!(
                        "TerminalRunStepInvariant violated: run '{run_id}' is terminal but \
                         step '{step_id}' has non-terminal status {status:?}"
                    )));
                }
                None => {
                    return Err(MobError::Internal(format!(
                        "TerminalRunStepInvariant violated: run '{run_id}' is terminal but \
                         step '{step_id}' has no MobMachine-owned terminal status"
                    )));
                }
            }
        }
        Ok(())
    }
}

/// Outcome of canonical step execution via `execute_step_with_all_guards`.
pub(crate) enum StepGuardOutcome {
    Completed(Value),
    Skipped { reason: String },
    Failed { reason: String },
}

#[derive(Debug)]
struct StepTargetFailure {
    reason: String,
}

impl StepTargetFailure {
    fn unrecorded(reason: String) -> Self {
        Self { reason }
    }
}

pub(crate) struct StepExecutionRequest<'a> {
    run_id: &'a RunId,
    step_id: &'a StepId,
    step: &'a FlowStepSpec,
    context: &'a FlowContext,
    config: &'a FlowRunConfig,
    /// The run's admitted role targets; `None` for a role-wide run.
    role_targets: Option<&'a FlowRoleTargets>,
}

pub(crate) struct StepExecutionControl<'a> {
    evaluate_condition_guard: bool,
    cancel: Option<&'a CancellationToken>,
    flow_deadline: Option<Instant>,
}

#[derive(Debug, Clone)]
struct StepNoticeEffect {
    step_id: StepId,
    status: StepRunStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlowRunEffectKind {
    AdmitStepWork,
    EmitStepNotice,
    PersistStepOutput,
    AppendFailureLedger,
    EscalateSupervisor,
}

impl FlowRunEffectKind {
    fn parse(effect: &flow_run::Effect) -> Option<Self> {
        match effect {
            flow_run::Effect::AdmitStepWork(_) => Some(Self::AdmitStepWork),
            flow_run::Effect::EmitStepNotice(_) => Some(Self::EmitStepNotice),
            flow_run::Effect::PersistStepOutput(_) => Some(Self::PersistStepOutput),
            flow_run::Effect::AppendFailureLedger(_) => Some(Self::AppendFailureLedger),
            flow_run::Effect::EscalateSupervisor(_) => Some(Self::EscalateSupervisor),
            _ => None,
        }
    }
}

fn step_tool_overlay(step: &FlowStepSpec) -> Option<TurnToolOverlay> {
    // A step whose output is JSON (its own format, or a schema to validate
    // against) owes the flow an answer in that form: the engine says so to
    // the turn, which then cannot end by declaring no action. It is a fact
    // of the step, typed by the engine; a member placed on another host
    // does not receive dispatch context, and its step judges the output on
    // this side as before.
    let output_form_required = matches!(step.effective_output_format(), StepOutputFormat::Json);
    if step.allowed_tools.is_none() && step.blocked_tools.is_none() && !output_form_required {
        return None;
    }
    let mut dispatch_context = std::collections::BTreeMap::new();
    if output_form_required {
        dispatch_context.insert(
            meerkat_core::service::TURN_OUTPUT_FORM_REQUIRED_CONTEXT_KEY.to_string(),
            Value::Bool(true),
        );
    }
    Some(TurnToolOverlay {
        tool_choice_plan: Vec::new(),
        allowed_tools: step.allowed_tools.clone().map(|names| {
            names
                .into_iter()
                .map(meerkat_core::ToolName::from)
                .collect()
        }),
        blocked_tools: step.blocked_tools.clone().map(|names| {
            names
                .into_iter()
                .map(meerkat_core::ToolName::from)
                .collect()
        }),
        dispatch_context,
    })
}

fn find_step_notice_effect(
    effects: &[flow_run::Effect],
    expected_step_id: &StepId,
) -> Result<Option<StepNoticeEffect>, MobError> {
    for effect in effects {
        if FlowRunEffectKind::parse(effect) != Some(FlowRunEffectKind::EmitStepNotice) {
            continue;
        }
        let Some(step_id) = effect_step_id(effect)? else {
            continue;
        };
        if &step_id != expected_step_id {
            continue;
        }
        let status = effect_step_status(effect)?;
        return Ok(Some(StepNoticeEffect { step_id, status }));
    }
    Ok(None)
}

fn flow_run_effects_provenance_authority(
    run_id: &RunId,
    effects: &[flow_run::Effect],
    step_id: &StepId,
) -> Result<MobRunProvenanceAuthority, MobError> {
    let notice = find_step_notice_effect(effects, step_id)?.ok_or_else(|| {
        MobError::Internal(format!(
            "flow-run effects for run '{run_id}' step '{step_id}' did not include a step notice"
        ))
    })?;
    let command = match notice.status {
        StepRunStatus::Dispatched => {
            MobMachineFlowRunCommand::DispatchStep(flow_run::inputs::DispatchStep {
                step_id: step_id.clone(),
            })
        }
        StepRunStatus::Completed => {
            MobMachineFlowRunCommand::CompleteStep(flow_run::inputs::CompleteStep {
                step_id: step_id.clone(),
            })
        }
        StepRunStatus::Failed => MobMachineFlowRunCommand::FailStep(flow_run::inputs::FailStep {
            step_id: step_id.clone(),
        }),
        StepRunStatus::Skipped => MobMachineFlowRunCommand::SkipStep(flow_run::inputs::SkipStep {
            step_id: step_id.clone(),
        }),
        StepRunStatus::Canceled => {
            MobMachineFlowRunCommand::CancelStep(flow_run::inputs::CancelStep {
                step_id: step_id.clone(),
            })
        }
    };
    MobRunProvenanceAuthority::from_flow_authority_input(command.authority_input(run_id))
}

fn has_effect(
    effects: &[flow_run::Effect],
    expected: FlowRunEffectKind,
    expected_step_id: Option<&StepId>,
    expected_target_id: Option<&AgentIdentity>,
) -> bool {
    effects.iter().any(|effect| {
        if FlowRunEffectKind::parse(effect) != Some(expected) {
            return false;
        }
        if let Some(step_id) = expected_step_id {
            match effect_step_id(effect) {
                Ok(Some(candidate)) if &candidate == step_id => {}
                _ => return false,
            }
        }
        if let Some(target_id) = expected_target_id {
            match effect_target_id(effect) {
                Ok(Some(candidate)) if &candidate == target_id => {}
                _ => return false,
            }
        }
        true
    })
}

fn effect_step_id(effect: &flow_run::Effect) -> Result<Option<StepId>, MobError> {
    let step_id = match effect {
        flow_run::Effect::EmitStepNotice(payload) => Some(payload.step_id.clone()),
        flow_run::Effect::PersistStepOutput(payload) => Some(payload.step_id.clone()),
        flow_run::Effect::AppendFailureLedger(payload) => Some(payload.step_id.clone()),
        flow_run::Effect::AdmitStepWork(payload) => Some(payload.step_id.clone()),
        flow_run::Effect::EscalateSupervisor(payload) => Some(payload.step_id.clone()),
        _ => None,
    };
    Ok(step_id)
}

fn effect_target_id(effect: &flow_run::Effect) -> Result<Option<AgentIdentity>, MobError> {
    let target_id = match effect {
        flow_run::Effect::ProjectTargetSuccess(payload) => Some(payload.target_id.clone()),
        flow_run::Effect::ProjectTargetFailure(payload) => Some(payload.target_id.clone()),
        flow_run::Effect::ProjectTargetCanceled(payload) => Some(payload.target_id.clone()),
        _ => None,
    };
    Ok(target_id)
}

fn effect_step_status(effect: &flow_run::Effect) -> Result<StepRunStatus, MobError> {
    match effect {
        flow_run::Effect::EmitStepNotice(payload) => {
            Ok(step_status_from_flow_run(payload.step_status))
        }
        other => Err(MobError::Internal(format!(
            "flow_run effect {other:?} does not carry step_status"
        ))),
    }
}

fn step_status_from_flow_run(status: flow_run::StepRunStatus) -> StepRunStatus {
    match status {
        flow_run::StepRunStatus::Dispatched => StepRunStatus::Dispatched,
        flow_run::StepRunStatus::Completed => StepRunStatus::Completed,
        flow_run::StepRunStatus::Failed => StepRunStatus::Failed,
        flow_run::StepRunStatus::Skipped => StepRunStatus::Skipped,
        flow_run::StepRunStatus::Canceled => StepRunStatus::Canceled,
    }
}

/// Typed classification of why a step's raw output could not be turned into a
/// usable [`Value`].
///
/// Parsing is a boundary: the step's transport text is normalized (code-fence
/// stripping) and parsed exactly once here, and any failure is carried as a
/// typed fault rather than a free-form string. The retry-vs-fail decision and
/// the machine-owned terminal classification consume this typed fault; the
/// `Display` form is only the human-readable rendering for emitter notices and
/// the (still string-shaped) `StepTargetFailure` reason.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StepOutputFault {
    /// JSON output was expected but the (code-fence-normalized) text did not
    /// parse as JSON.
    MalformedJson {
        step_id: StepId,
        target: AgentIdentity,
        error: String,
        excerpt: String,
    },
}

impl std::fmt::Display for StepOutputFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StepOutputFault::MalformedJson {
                step_id,
                target,
                error,
                excerpt,
            } => write!(
                f,
                "malformed JSON output for step '{step_id}' target '{target}': {error}; raw_output={excerpt:?}"
            ),
        }
    }
}

fn parse_output_value(
    raw: &str,
    step_id: &StepId,
    target: &AgentIdentity,
    format: &StepOutputFormat,
) -> Result<Value, StepOutputFault> {
    if matches!(format, StepOutputFormat::Text) {
        return Ok(Value::String(raw.to_string()));
    }

    // The member's text is walked as the text it is. The JSON layer reads an
    // object whose one key is its own key for raw values as the JSON that
    // key's string holds, so a walk of the parsed value alone would not find
    // the key; and a text the layer refuses for that key gets the fault that
    // names the namespace. The same walk holds the text to the bound of
    // nesting, so a text nested deeper than the layer reads gets the fault
    // that names the bound.
    let entry_fault = |text: &str| {
        meerkat_core::JsonEntryFault::in_json_text(text).map(|found| {
            StepOutputFault::MalformedJson {
                step_id: step_id.clone(),
                target: target.clone(),
                error: format!("the output uses {found}"),
                excerpt: output_excerpt(raw),
            }
        })
    };

    // Try parsing the raw output as-is first. Output that is JSON as it
    // stands is walked as that JSON.
    if let Ok(value) = serde_json::from_str(raw) {
        return match entry_fault(raw) {
            Some(fault) => Err(fault),
            None => Ok(value),
        };
    }

    // LLMs sometimes wrap JSON in markdown code fences (```json ... ```).
    // Strip them and retry before reporting a parse error. Code-fence stripping
    // is a parse normalization; its failure produces the typed fault below.
    // What is left is the text the JSON layer reads next: it is walked first.
    let stripped = strip_code_fences(raw);
    if let Some(fault) = entry_fault(&stripped) {
        return Err(fault);
    }
    serde_json::from_str(&stripped).map_err(|error| StepOutputFault::MalformedJson {
        step_id: step_id.clone(),
        target: target.clone(),
        error: error.to_string(),
        excerpt: output_excerpt(raw),
    })
}

/// The start of a step's raw output, as its fault shows it.
fn output_excerpt(raw: &str) -> String {
    if raw.chars().count() > 200 {
        format!("{}...", raw.chars().take(200).collect::<String>())
    } else {
        raw.to_string()
    }
}

fn completed_output_value(
    raw: &str,
    structured_output: Option<Value>,
    step_id: &StepId,
    target: &AgentIdentity,
    format: &StepOutputFormat,
) -> Result<Value, StepOutputFault> {
    let value = match (format, structured_output) {
        (StepOutputFormat::Json, Some(value)) => value,
        _ => parse_output_value(raw, step_id, target, format)?,
    };
    // A step's output is written by a model and is kept in the run record.
    // A value with a key the JSON layer reserves for itself is not read back
    // as it was written, and one nested deeper than a value is kept may be
    // written into a record that cannot be read back, so such an output is
    // the step's output fault, as output that is no JSON is, whichever arm
    // it came by.
    if let Some(found) = meerkat_core::JsonEntryFault::in_json_value(&value) {
        return Err(StepOutputFault::MalformedJson {
            step_id: step_id.clone(),
            target: target.clone(),
            error: format!("the output uses {found}"),
            excerpt: output_excerpt(raw),
        });
    }
    Ok(value)
}

/// Recovery adopter projection through the same parse boundary as a live
/// FlowEngine waiter. Keeping this wrapper string-errors the private typed
/// fault without duplicating JSON/code-fence semantics in the reconciler.
pub(super) fn recovered_completed_output_value(
    raw: &str,
    structured_output: Option<Value>,
    step_id: &StepId,
    target: &AgentIdentity,
    format: &StepOutputFormat,
) -> Result<Value, String> {
    completed_output_value(raw, structured_output, step_id, target, format)
        .map_err(|error| error.to_string())
}

fn flow_structured_output_from_outputs(outputs: &IndexMap<StepId, Value>) -> Option<Value> {
    if outputs.is_empty() {
        return None;
    }

    let mut steps = Map::new();
    for (step_id, output) in outputs {
        steps.insert(step_id.as_str().to_string(), output.clone());
    }

    let mut structured_output = Map::new();
    structured_output.insert("steps".to_string(), Value::Object(steps));
    Some(Value::Object(structured_output))
}

/// Strip markdown code fences from LLM output.
///
/// Handles ```` ```json ... ``` ````, ```` ``` ... ``` ````, and leading/trailing whitespace.
fn strip_code_fences(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(open_idx) = trimmed.find("```") else {
        return trimmed.to_string();
    };

    let rest = &trimmed[open_idx + 3..];
    let after_tag = match rest.find('\n') {
        Some(i) => &rest[i + 1..],
        None => return trimmed.to_string(),
    };
    let body = after_tag.find("```").map_or(after_tag, |i| &after_tag[..i]);
    body.trim().to_string()
}

fn aggregate_output(
    dispatch_mode: &DispatchMode,
    policy: &CollectionPolicy,
    successes: &[(AgentIdentity, Value)],
) -> Value {
    if matches!(dispatch_mode, DispatchMode::FanIn) {
        return Value::Array(
            successes
                .iter()
                .map(|(target, output)| {
                    serde_json::json!({
                        "target": target.as_str(),
                        "output": output
                    })
                })
                .collect(),
        );
    }

    if matches!(policy, CollectionPolicy::Any) {
        return successes
            .first()
            .map_or(Value::Null, |(_, output)| output.clone());
    }

    let mut output = Map::new();
    for (target, value) in successes {
        output.insert(target.as_str().to_string(), value.clone());
    }
    Value::Object(output)
}

async fn validate_schema_ref(
    schema_ref: &FlowSchemaRef,
    step_id: &StepId,
    output: &Value,
) -> Result<(), MobError> {
    let schema = match schema_ref {
        FlowSchemaRef::Inline(schema) => schema.as_value().clone(),
        FlowSchemaRef::Named(name) => {
            let name = name.as_str();
            #[cfg(not(target_arch = "wasm32"))]
            let raw = tokio::fs::read_to_string(name).await.map_err(|error| {
                MobError::SchemaValidation {
                    step_id: step_id.clone(),
                    message: format!("failed to read schema ref '{name}': {error}"),
                }
            })?;
            #[cfg(target_arch = "wasm32")]
            {
                let _ = name;
                return meerkat_contracts::capability::BrowserRuntimeProfile
                    .require(
                        meerkat_contracts::capability::RuntimeProfileCapability::FileSchemaResolution,
                    )
                    .map_err(|refusal| {
                        MobError::SessionError(meerkat_core::SessionError::CapabilityUnavailable(
                            refusal,
                        ))
                    });
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                serde_json::from_str(&raw).map_err(|error| MobError::SchemaValidation {
                    step_id: step_id.clone(),
                    message: format!("invalid schema JSON at '{name}': {error}"),
                })?
            }
        }
    };
    let validator =
        jsonschema::validator_for(&schema).map_err(|error| MobError::SchemaValidation {
            step_id: step_id.clone(),
            message: format!("schema compile failed: {error}"),
        })?;

    if validator.is_valid(output) {
        return Ok(());
    }

    let message = validator
        .iter_errors(output)
        .next()
        .ok_or_else(|| {
            MobError::Internal(format!(
                "schema validator reported invalid output for step '{step_id}' but yielded no errors"
            ))
        })?
        .to_string();

    Err(MobError::SchemaValidation {
        step_id: step_id.clone(),
        message,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TemplateSegment {
    Text(String),
    Placeholder(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TemplateSyntaxKind {
    UnmatchedOpen,
    UnmatchedClose,
    EmptyPlaceholder,
    NestedPlaceholderOpen,
    LoneClosingBraceInPlaceholder,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TemplateSyntaxError {
    kind: TemplateSyntaxKind,
    byte_offset: usize,
    line: usize,
    column: usize,
}

impl TemplateSyntaxError {
    fn new(template: &str, byte_offset: usize, kind: TemplateSyntaxKind) -> Self {
        let offset = byte_offset.min(template.len());
        let mut line = 1usize;
        let mut column = 1usize;
        for ch in template[..offset].chars() {
            if ch == '\n' {
                line = line.saturating_add(1);
                column = 1;
            } else {
                column = column.saturating_add(1);
            }
        }
        Self {
            kind,
            byte_offset: offset,
            line,
            column,
        }
    }

    fn kind_message(&self) -> &'static str {
        match self.kind {
            TemplateSyntaxKind::UnmatchedOpen => "unmatched '{{'",
            TemplateSyntaxKind::UnmatchedClose => "unmatched '}}'",
            TemplateSyntaxKind::EmptyPlaceholder => "empty placeholder",
            TemplateSyntaxKind::NestedPlaceholderOpen => "nested '{{' inside placeholder",
            TemplateSyntaxKind::LoneClosingBraceInPlaceholder => "single '}' inside placeholder",
        }
    }
}

impl std::fmt::Display for TemplateSyntaxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "invalid template syntax at line {}, column {} (byte {}): {}",
            self.line,
            self.column,
            self.byte_offset,
            self.kind_message()
        )
    }
}

fn parse_template(template: &str) -> Result<Vec<TemplateSegment>, TemplateSyntaxError> {
    let bytes = template.as_bytes();
    let mut cursor = 0usize;
    let mut text_start = 0usize;
    let mut segments = Vec::new();

    while cursor < bytes.len() {
        if bytes[cursor] == b'{' && cursor + 1 < bytes.len() && bytes[cursor + 1] == b'{' {
            if text_start < cursor {
                segments.push(TemplateSegment::Text(
                    template[text_start..cursor].to_string(),
                ));
            }

            let placeholder_start = cursor;
            cursor = cursor.saturating_add(2);
            let expression_start = cursor;
            let mut closed = false;

            while cursor < bytes.len() {
                if bytes[cursor] == b'{' && cursor + 1 < bytes.len() && bytes[cursor + 1] == b'{' {
                    return Err(TemplateSyntaxError::new(
                        template,
                        cursor,
                        TemplateSyntaxKind::NestedPlaceholderOpen,
                    ));
                }
                if bytes[cursor] == b'}' {
                    if cursor + 1 < bytes.len() && bytes[cursor + 1] == b'}' {
                        let expression = template[expression_start..cursor].trim();
                        if expression.is_empty() {
                            return Err(TemplateSyntaxError::new(
                                template,
                                expression_start,
                                TemplateSyntaxKind::EmptyPlaceholder,
                            ));
                        }
                        segments.push(TemplateSegment::Placeholder(expression.to_string()));
                        cursor = cursor.saturating_add(2);
                        text_start = cursor;
                        closed = true;
                        break;
                    }
                    return Err(TemplateSyntaxError::new(
                        template,
                        cursor,
                        TemplateSyntaxKind::LoneClosingBraceInPlaceholder,
                    ));
                }
                cursor = cursor.saturating_add(1);
            }

            if !closed {
                return Err(TemplateSyntaxError::new(
                    template,
                    placeholder_start,
                    TemplateSyntaxKind::UnmatchedOpen,
                ));
            }

            continue;
        }

        if bytes[cursor] == b'}' && cursor + 1 < bytes.len() && bytes[cursor + 1] == b'}' {
            return Err(TemplateSyntaxError::new(
                template,
                cursor,
                TemplateSyntaxKind::UnmatchedClose,
            ));
        }

        cursor = cursor.saturating_add(1);
    }

    if text_start < bytes.len() {
        segments.push(TemplateSegment::Text(template[text_start..].to_string()));
    }

    Ok(segments)
}

fn render_template(template: &str, context: &FlowContext) -> Result<String, String> {
    let segments = parse_template(template).map_err(|error| error.to_string())?;
    let mut rendered = String::new();

    for segment in segments {
        match segment {
            TemplateSegment::Text(text) => rendered.push_str(&text),
            TemplateSegment::Placeholder(expression) => {
                // Mirror the condition-evaluator split: an absent context ROOT
                // (a step/loop-iteration output not yet produced) is a definite
                // "not present" and renders as null, while a STRUCTURAL fault
                // (typo'd key inside a present root, unparsable reference,
                // scalar walk) fails closed instead of silently rendering null
                // into a prompt.
                let replacement = match resolve_context_path(context, &expression) {
                    Ok(value) => value.clone(),
                    Err(PathResolveError::MissingRoot { .. }) => Value::Null,
                    Err(error) => return Err(error.to_string()),
                };
                match replacement {
                    Value::String(text) => rendered.push_str(&text),
                    other => rendered.push_str(&other.to_string()),
                }
            }
        }
    }

    Ok(rendered)
}

fn render_content_input_template(
    template: &ContentInput,
    context: &FlowContext,
) -> Result<ContentInput, String> {
    match template {
        ContentInput::Text(text) => render_template(text, context).map(ContentInput::Text),
        ContentInput::Blocks(blocks) => {
            let mut rendered = Vec::with_capacity(blocks.len());
            for block in blocks {
                match block {
                    meerkat_core::types::ContentBlock::Text { text } => {
                        rendered.push(meerkat_core::types::ContentBlock::Text {
                            text: render_template(text, context)?,
                        });
                    }
                    other => rendered.push(other.clone()),
                }
            }
            Ok(ContentInput::Blocks(rendered))
        }
    }
}

// ─── FlowTurnExecutorAdapter ────────────────────────────────────────────────

/// Thin adapter that implements `FrameStepExecutor` by delegating to
/// `FlowEngine::execute_step_with_all_guards`. All step execution logic
/// (condition, topology, targets, dispatch, retry, schema, ledger, events,
/// supervisor, FanOut aggregation) lives in the canonical method on FlowEngine.
struct FlowTurnExecutorAdapter {
    engine: FlowEngine,
    config: FlowRunConfig,
    role_targets: Option<Arc<FlowRoleTargets>>,
    cancel: CancellationToken,
    flow_deadline: Option<Instant>,
}

impl FlowTurnExecutorAdapter {
    fn new(
        engine: FlowEngine,
        config: FlowRunConfig,
        role_targets: Option<Arc<FlowRoleTargets>>,
        cancel: CancellationToken,
        flow_deadline: Option<Instant>,
    ) -> Self {
        Self {
            engine,
            config,
            role_targets,
            cancel,
            flow_deadline,
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl super::flow_frame_engine::FrameStepExecutor for FlowTurnExecutorAdapter {
    async fn publish_step_completed(
        &self,
        run_id: &RunId,
        step_id: &StepId,
    ) -> Result<(), MobError> {
        self.engine
            .emitter
            .step_completed(run_id.clone(), step_id.clone())
            .await?;
        Ok(())
    }

    fn closed_cleanup_grace(&self) -> Option<Duration> {
        closed_flow_cleanup_grace(
            self.config.limits.as_ref(),
            Some(&self.cancel),
            self.flow_deadline,
        )
    }

    async fn check_runtime_guards(&self, run_id: &RunId) -> Result<(), MobError> {
        if self.cancel.is_cancelled() {
            return Err(MobError::RunCanceled(run_id.clone()));
        }
        if let Some(deadline) = self.flow_deadline
            && Instant::now() >= deadline
        {
            return Err(MobError::FlowFailed {
                run_id: run_id.clone(),
                reason: flow_deadline_reason(deadline, run_id),
            });
        }
        Ok(())
    }

    async fn execute_step(
        &self,
        run_id: &RunId,
        frame_id: &FrameId,
        node_id: &FlowNodeId,
        step_id: &StepId,
        context: &FlowContext,
    ) -> Result<super::flow_frame_engine::FrameStepResult, MobError> {
        let step = self
            .config
            .flow_spec
            .steps
            .get(step_id)
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "FlowTurnExecutorAdapter: no FlowStepSpec for step '{step_id}'"
                ))
            })?
            .clone();

        match self
            .engine
            .execute_step_with_all_guards(
                StepExecutionRequest {
                    run_id,
                    step_id,
                    step: &step,
                    context,
                    config: &self.config,
                    role_targets: self.role_targets.as_deref(),
                },
                StepExecutionControl {
                    evaluate_condition_guard: true,
                    cancel: Some(&self.cancel),
                    flow_deadline: self.flow_deadline,
                },
            )
            .await?
        {
            StepGuardOutcome::Completed(output) => {
                Ok(super::flow_frame_engine::FrameStepResult::Completed(output))
            }
            StepGuardOutcome::Skipped { reason } => {
                let _ = (frame_id, node_id, reason);
                Ok(super::flow_frame_engine::FrameStepResult::Skipped)
            }
            StepGuardOutcome::Failed { reason } => {
                let _ = (frame_id, node_id);
                Ok(super::flow_frame_engine::FrameStepResult::Failed { reason })
            }
        }
    }
}

fn frame_step_projection_status_from_machine(
    machine_state: &mob_dsl::MobMachineState,
    run_id: &RunId,
    step_id: &StepId,
    frame_id: &FrameId,
    node_id: &FlowNodeId,
) -> Result<StepRunStatus, MobError> {
    let run_key = mob_dsl::RunId::from(run_id.to_string());
    let step_key = mob_dsl::StepId::from(step_id.as_str());
    let frame_key = mob_dsl::FrameId::from(frame_id.as_str());
    let node_key = mob_dsl::FlowNodeId::from(node_id.as_str());

    if machine_state.frame_run.get(&frame_key) != Some(&run_key) {
        return Err(MobError::Internal(format!(
            "project_frame_step_status: frame '{frame_id}' does not belong to run '{run_id}'"
        )));
    }
    if !machine_state
        .frame_tracked_nodes
        .get(&frame_key)
        .is_some_and(|nodes| nodes.contains(&node_key))
    {
        return Err(MobError::Internal(format!(
            "project_frame_step_status: frame '{frame_id}' does not track node '{node_id}'"
        )));
    }
    if machine_state
        .frame_node_step_ids
        .get(&frame_key)
        .and_then(|steps| steps.get(&node_key))
        != Some(&step_key)
    {
        return Err(MobError::Internal(format!(
            "project_frame_step_status: frame '{frame_id}' node '{node_id}' is not mapped to \
             step '{step_id}'"
        )));
    }
    let Some(status) = machine_state
        .frame_node_status
        .get(&frame_key)
        .and_then(|statuses| statuses.get(&node_key))
        .copied()
    else {
        return Err(MobError::Internal(format!(
            "project_frame_step_status: frame '{frame_id}' node '{node_id}' has no machine \
             status"
        )));
    };
    match status {
        mob_dsl::NodeRunStatus::Completed => Ok(StepRunStatus::Completed),
        mob_dsl::NodeRunStatus::Skipped => Ok(StepRunStatus::Skipped),
        mob_dsl::NodeRunStatus::Failed => Ok(StepRunStatus::Failed),
        other => Err(MobError::Internal(format!(
            "project_frame_step_status: frame '{frame_id}' node '{node_id}' has \
             non-projectable status {other:?}"
        ))),
    }
}

fn machine_run_step_status_from_machine(
    machine_state: &mob_dsl::MobMachineState,
    run_id: &RunId,
    step_id: &StepId,
) -> Result<Option<StepRunStatus>, MobError> {
    let run_key = mob_dsl::RunId::from(run_id.to_string());
    let step_key = mob_dsl::StepId::from(step_id.as_str());
    machine_state
        .run_step_status
        .get(&run_key)
        .and_then(|statuses| statuses.get(&step_key))
        .copied()
        .flatten()
        .map(|status| match status {
            mob_dsl::StepRunStatus::Dispatched => Ok(StepRunStatus::Dispatched),
            mob_dsl::StepRunStatus::Completed => Ok(StepRunStatus::Completed),
            mob_dsl::StepRunStatus::Failed => Ok(StepRunStatus::Failed),
            mob_dsl::StepRunStatus::Skipped => Ok(StepRunStatus::Skipped),
            mob_dsl::StepRunStatus::Canceled => Ok(StepRunStatus::Canceled),
        })
        .transpose()
}

fn root_frame_terminal_phase_from_machine(
    machine_state: &mob_dsl::MobMachineState,
    frame_id: &FrameId,
) -> Result<FlowFrameTerminalPhase, MobError> {
    let frame_key = mob_dsl::FrameId::from(frame_id.as_str());
    match machine_state.frame_phase.get(&frame_key).copied() {
        Some(mob_dsl::FrameStatus::Completed) => Ok(FlowFrameTerminalPhase::Completed),
        Some(mob_dsl::FrameStatus::Failed) => Ok(FlowFrameTerminalPhase::Failed),
        Some(mob_dsl::FrameStatus::Canceled) => Ok(FlowFrameTerminalPhase::Canceled),
        Some(mob_dsl::FrameStatus::Running) => Err(MobError::Internal(format!(
            "root frame '{frame_id}' has non-terminal MobMachine phase Running"
        ))),
        None => Err(MobError::Internal(format!(
            "root frame '{frame_id}' is missing MobMachine frame_phase"
        ))),
    }
}

pub(super) fn flow_deadline_reason(deadline: Instant, run_id: &RunId) -> String {
    let elapsed = Instant::now().saturating_duration_since(deadline);
    let overrun_ms = elapsed.as_millis();
    if overrun_ms == 0 {
        format!("max flow duration exceeded for {run_id}")
    } else {
        format!("max flow duration exceeded for {run_id} (+{overrun_ms}ms)")
    }
}

/// Bound this ticket's wait by the remaining flow time. Keep the
/// limiting deadline so the existing timeout path can report its cause.
fn effective_step_timeout(
    requested: Duration,
    flow_deadline: Option<Instant>,
) -> (Duration, Option<Instant>) {
    if let Some(deadline) = flow_deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining <= requested {
            return (remaining, Some(deadline));
        }
    }
    (requested, None)
}

#[cfg(test)]
mod template_tests {
    use super::{
        TemplateSyntaxKind, parse_template, render_content_input_template, render_template,
    };
    use crate::ids::{RunId, StepId};
    use crate::run::FlowContext;
    use indexmap::IndexMap;
    use meerkat_core::types::{ContentBlock, ContentInput};

    fn sample_context() -> FlowContext {
        let mut step_outputs = IndexMap::new();
        step_outputs.insert(StepId::from("a"), serde_json::json!({"x": "ok"}));
        FlowContext {
            run_id: RunId::new(),
            activation_params: serde_json::json!({"user":"luka"}),
            step_outputs,
            loop_outputs: IndexMap::new(),
        }
    }

    #[test]
    fn test_parse_template_reports_unmatched_close_with_location() {
        let error =
            parse_template("bad }}").expect_err("parser should fail unmatched close delimiter");
        assert_eq!(error.kind, TemplateSyntaxKind::UnmatchedClose);
        assert_eq!(error.line, 1);
        assert_eq!(error.column, 5);
    }

    #[test]
    fn test_parse_template_reports_nested_placeholder_open_with_location() {
        let error = parse_template("{{ params.{{nested}} }}")
            .expect_err("parser should fail nested placeholder open");
        assert_eq!(error.kind, TemplateSyntaxKind::NestedPlaceholderOpen);
        assert_eq!(error.line, 1);
    }

    #[test]
    fn test_render_template_renders_valid_expression_path() {
        let rendered = render_template("hello {{ params.user }}", &sample_context())
            .expect("valid template should render");
        assert_eq!(rendered, "hello luka");
    }

    #[test]
    fn test_render_template_structural_fault_fails_closed() {
        // Regression: a typo'd key inside a PRESENT step output used to render
        // silently as `null` into the prompt. It must now fail closed so the
        // step surfaces a render fault instead of laundering folklore text
        // into the member prompt.
        let error = render_template("value: {{ steps.a.missing_key }}", &sample_context())
            .expect_err("a missing key inside a present root must fail template rendering");
        assert!(
            error.contains("missing_key"),
            "fault must name the offending segment: {error}"
        );

        // An unparsable reference likewise fails closed.
        assert!(
            render_template("{{ bogus.root.path }}", &sample_context()).is_err(),
            "an unparsable context reference must fail template rendering"
        );

        // Walking into a scalar likewise fails closed.
        assert!(
            render_template("{{ steps.a.x.deeper }}", &sample_context()).is_err(),
            "indexing into a scalar must fail template rendering"
        );
    }

    #[test]
    fn test_render_template_absent_root_renders_null() {
        // An absent context ROOT (a step output not yet produced) is a
        // definite "not present" — mirrored from the condition evaluator — and
        // renders as null rather than faulting the step.
        let rendered = render_template("prior: {{ steps.never_ran.output }}", &sample_context())
            .expect("an absent step root must render as null, not fault");
        assert_eq!(rendered, "prior: null");
    }

    #[test]
    fn test_render_content_input_template_preserves_non_text_blocks() {
        let rendered = render_content_input_template(
            &ContentInput::Blocks(vec![
                ContentBlock::Text {
                    text: "hello {{ params.user }}".to_string(),
                },
                ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: "abc".into(),
                },
            ]),
            &sample_context(),
        )
        .expect("valid multimodal template should render");

        match rendered {
            ContentInput::Blocks(blocks) => {
                assert!(matches!(
                    &blocks[0],
                    ContentBlock::Text { text } if text == "hello luka"
                ));
                assert!(matches!(
                    &blocks[1],
                    ContentBlock::Image {
                        media_type,
                        data,
                    } if media_type == "image/png"
                        && matches!(data, meerkat_core::ImageData::Inline { data } if data == "abc")
                ));
            }
            other => panic!("expected rendered blocks, got {other:?}"),
        }
    }
}

#[cfg(test)]
mod completed_output_value_tests {
    use super::{StepOutputFault, StepOutputFormat, completed_output_value, parse_output_value};
    use crate::ids::{AgentIdentity, StepId};

    #[test]
    fn json_format_preserves_typed_structured_output() {
        let value = completed_output_value(
            "not-json",
            Some(serde_json::json!({"answer": 42})),
            &StepId::from("step-1"),
            &AgentIdentity::from("worker-1"),
            &StepOutputFormat::Json,
        )
        .expect("structured output should be accepted directly");

        assert_eq!(value, serde_json::json!({"answer": 42}));
    }

    #[test]
    fn text_format_keeps_raw_text_output() {
        let value = completed_output_value(
            "plain text",
            Some(serde_json::json!({"answer": 42})),
            &StepId::from("step-1"),
            &AgentIdentity::from("worker-1"),
            &StepOutputFormat::Text,
        )
        .expect("text output should be accepted as raw text");

        assert_eq!(value, serde_json::json!("plain text"));
    }

    #[test]
    fn malformed_json_output_yields_typed_fault_not_free_form_string() {
        let step_id = StepId::from("step-1");
        let target = AgentIdentity::from("worker-1");
        let fault = parse_output_value(
            "this is not json at all",
            &step_id,
            &target,
            &StepOutputFormat::Json,
        )
        .expect_err("non-JSON output for a JSON-format step must fail");

        // The fault is a typed, classifiable variant (not an opaque string),
        // carrying the step/target identity so the machine-owned terminal
        // classification can route retry-vs-fail without re-parsing prose.
        match fault {
            StepOutputFault::MalformedJson {
                step_id: faulted_step,
                target: faulted_target,
                ..
            } => {
                assert_eq!(faulted_step, step_id);
                assert_eq!(faulted_target, target);
            }
        }
    }

    #[test]
    fn code_fence_normalization_recovers_fenced_json_before_faulting() {
        let value = parse_output_value(
            "```json\n{\"answer\": 42}\n```",
            &StepId::from("step-1"),
            &AgentIdentity::from("worker-1"),
            &StepOutputFormat::Json,
        )
        .expect("fenced JSON should parse after code-fence normalization");

        assert_eq!(value, serde_json::json!({"answer": 42}));
    }

    /// A step output with a key that begins with `$serde_json::private::`
    /// is the step's output fault, the one malformed JSON gets, on both arms
    /// (a structured output, and the member's text read as JSON) and where a
    /// recovered step's output is taken. The fault names the namespace.
    #[test]
    fn an_output_with_a_key_the_json_layer_reserves_is_the_malformed_output_fault() {
        let step_id = StepId::from("step-1");
        let target = AgentIdentity::from("worker-1");
        let structured = serde_json::json!({
            "items": [1, { "item": "private-notes", "$serde_json::private::RawValue": "x" }]
        });
        let text = r#"{"item":"private-notes","$serde_json::private::Other":1}"#;

        for (case, raw, structured_output) in [
            ("a structured output", "ignored", Some(structured.clone())),
            ("the member's text", text, None),
        ] {
            let fault = completed_output_value(
                raw,
                structured_output,
                &step_id,
                &target,
                &StepOutputFormat::Json,
            )
            .expect_err(case);
            let StepOutputFault::MalformedJson {
                step_id: faulted_step,
                target: faulted_target,
                ..
            } = &fault;
            assert_eq!(faulted_step, &step_id, "{case}");
            assert_eq!(faulted_target, &target, "{case}");
            let said = fault.to_string();
            assert!(
                said.contains("a key that begins with `$serde_json::private::`"),
                "{case}: {said}"
            );
        }

        let recovered = super::recovered_completed_output_value(
            text,
            Some(structured),
            &step_id,
            &target,
            &StepOutputFormat::Json,
        )
        .expect_err("a recovered step's output is checked too");
        assert!(
            recovered.contains("a key that begins with `$serde_json::private::`"),
            "{recovered}"
        );
    }

    /// The member's text is walked as the text it is. The JSON layer reads
    /// an object whose one key is its own key for raw values as the JSON
    /// that key's string holds, so a walk of the parsed value alone does not
    /// find the key. Such a text, bare or in a code fence, at the top or
    /// nested, is the step's output fault and not the value its string
    /// holds; so is a text the JSON layer itself refuses for that key. The
    /// fault names the namespace each time.
    #[test]
    fn a_text_output_whose_object_holds_only_the_key_the_json_layer_reserves_is_the_fault() {
        let step_id = StepId::from("step-1");
        let target = AgentIdentity::from("worker-1");
        for text in [
            // The key alone, its string JSON. The first text is the one a
            // structured output reply is refused for
            // (`a_reply_with_a_key_the_json_layer_reserves_is_an_invalid_output`
            // in meerkat-core): the same text is refused at both places.
            r#"{"$serde_json::private::RawValue":"{\"item\":\"private-notes\"}"}"#,
            r#"{"$serde_json::private::RawValue":"{\"approved\":true}"}"#,
            "```json\n{\"$serde_json::private::RawValue\":\"{\\\"approved\\\":true}\"}\n```",
            r#"{"verdict":{"$serde_json::private::RawValue":"{\"approved\":true}"}}"#,
            r#"[{"$serde_json::private::RawValue":"1"}]"#,
            // Texts the JSON layer refuses for the key: another key behind
            // it, and a value that is no string.
            r#"{"$serde_json::private::RawValue":"{}","approved":true}"#,
            r#"{"$serde_json::private::RawValue":{"approved":true}}"#,
        ] {
            let parsed = parse_output_value(text, &step_id, &target, &StepOutputFormat::Json)
                .map(|value| value.to_string())
                .map_err(|fault| fault.to_string());
            let completed =
                completed_output_value(text, None, &step_id, &target, &StepOutputFormat::Json)
                    .map(|value| value.to_string())
                    .map_err(|fault| fault.to_string());
            let recovered = super::recovered_completed_output_value(
                text,
                None,
                &step_id,
                &target,
                &StepOutputFormat::Json,
            )
            .map(|value| value.to_string());
            for (reader, read) in [
                ("the text's parse", parsed),
                ("a completed step", completed),
                ("a recovered step", recovered),
            ] {
                match read {
                    Err(said) => assert!(
                        said.contains("a key that begins with `$serde_json::private::`"),
                        "{reader} of {text}: the fault names the namespace: {said}"
                    ),
                    Ok(value) => panic!("{reader} of {text}: taken as {value}"),
                }
            }
        }
    }

    /// An output that only resembles such a key is taken on both arms, and a
    /// text-format step keeps its raw text whatever it holds.
    #[test]
    fn an_output_that_only_resembles_such_a_key_is_taken() {
        let step_id = StepId::from("step-1");
        let target = AgentIdentity::from("worker-1");
        for text in [
            r#"{"$serde_json":1,"$serde_json::private":2,"$serde_json::private:":3}"#,
            r#"{"$SERDE_JSON::PRIVATE::RawValue":4}"#,
            r#"{"text":"$serde_json::private::RawValue","list":["$serde_json::private::"]}"#,
        ] {
            let expected: serde_json::Value = serde_json::from_str(text).expect("the text is JSON");
            let from_text =
                completed_output_value(text, None, &step_id, &target, &StepOutputFormat::Json)
                    .expect(text);
            assert_eq!(from_text, expected, "{text}");
            let structured = completed_output_value(
                "ignored",
                Some(expected.clone()),
                &step_id,
                &target,
                &StepOutputFormat::Json,
            )
            .expect(text);
            assert_eq!(structured, expected, "{text}");
        }

        let raw = r#"{"item":1,"$serde_json::private::RawValue":"{}"}"#;
        let kept = completed_output_value(raw, None, &step_id, &target, &StepOutputFormat::Text)
            .expect("a text-format step keeps its raw text");
        assert_eq!(kept, serde_json::json!(raw));
    }

    /// An output whose arrays and objects nest deeper than a value is kept
    /// is the step's output fault, the one malformed JSON gets, on both arms
    /// (a structured output, and the member's text read as JSON, bare or in
    /// a code fence) and where a recovered step's output is taken. The fault
    /// names the bound. An output nested to the bound is taken on both arms.
    #[test]
    fn an_output_nested_past_the_bound_is_the_malformed_output_fault() {
        /// The deepest nesting of arrays and objects that is taken.
        const NESTING_BOUND: usize = meerkat_core::MAX_JSON_NESTING;

        /// An output, as JSON text, whose arrays and objects nest `depth`
        /// deep.
        fn output_nested(depth: usize) -> String {
            format!(
                "{{\"rows\":{}1{}}}",
                "[".repeat(depth - 1),
                "]".repeat(depth - 1)
            )
        }

        let step_id = StepId::from("step-1");
        let target = AgentIdentity::from("worker-1");
        let names_the_bound = format!("arrays and objects nested more than {NESTING_BOUND} deep");

        let text = output_nested(NESTING_BOUND);
        let expected: serde_json::Value = serde_json::from_str(&text).expect("the text is JSON");
        for (case, raw, structured_output) in [
            ("a structured output", "ignored", Some(expected.clone())),
            ("the member's text", text.as_str(), None),
        ] {
            let value = completed_output_value(
                raw,
                structured_output,
                &step_id,
                &target,
                &StepOutputFormat::Json,
            )
            .expect(case);
            assert_eq!(value, expected, "{case}");
        }

        let text = output_nested(NESTING_BOUND + 1);
        let fenced = format!("```json\n{text}\n```");
        let structured: serde_json::Value = serde_json::from_str(&text).expect("the text is JSON");
        for (case, raw, structured_output) in [
            ("a structured output", "ignored", Some(structured)),
            ("the member's text", text.as_str(), None),
            ("the member's text in a code fence", fenced.as_str(), None),
        ] {
            let fault = completed_output_value(
                raw,
                structured_output,
                &step_id,
                &target,
                &StepOutputFormat::Json,
            )
            .expect_err(case);
            let said = fault.to_string();
            assert!(said.contains(&names_the_bound), "{case}: {said}");
        }

        let recovered = super::recovered_completed_output_value(
            &text,
            None,
            &step_id,
            &target,
            &StepOutputFormat::Json,
        )
        .expect_err("a recovered step's output is checked too");
        assert!(recovered.contains(&names_the_bound), "{recovered}");
    }
}

#[cfg(test)]
mod strip_code_fences_tests {
    use super::strip_code_fences;

    #[test]
    fn plain_json_unchanged() {
        assert_eq!(strip_code_fences(r#"{"a":1}"#), r#"{"a":1}"#);
    }

    #[test]
    fn strips_json_fenced_block() {
        let input = "```json\n{\"narrative\": \"boom\"}\n```";
        assert_eq!(strip_code_fences(input), r#"{"narrative": "boom"}"#);
    }

    #[test]
    fn strips_plain_fenced_block() {
        let input = "```\n{\"a\":1}\n```";
        assert_eq!(strip_code_fences(input), r#"{"a":1}"#);
    }

    #[test]
    fn handles_whitespace_around_fences() {
        let input = "  \n```json\n{\"x\":2}\n```\n  ";
        assert_eq!(strip_code_fences(input), r#"{"x":2}"#);
    }

    #[test]
    fn extracts_first_fenced_block_even_with_leading_prose() {
        let input =
            "Here is the raw JSON response:\n\n```json\n{\"final_message\":\"joined\"}\n```";
        assert_eq!(strip_code_fences(input), r#"{"final_message":"joined"}"#);
    }
}

#[cfg(test)]
mod status_projection_tests {
    use super::{StepRunStatus, flow_run, step_status_from_flow_run};

    #[test]
    fn flow_run_step_status_projects_from_typed_variant() {
        assert_eq!(
            step_status_from_flow_run(flow_run::StepRunStatus::Failed),
            StepRunStatus::Failed
        );
        assert_eq!(
            step_status_from_flow_run(flow_run::StepRunStatus::Canceled),
            StepRunStatus::Canceled
        );
    }
}
