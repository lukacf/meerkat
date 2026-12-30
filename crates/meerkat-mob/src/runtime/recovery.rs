//! Recovery reconciliation for FlowRun state after crash/restart.
//!
//! `reconcile_run_state` must be called before resuming a run to ensure stored
//! scheduler projections already agree with the per-frame and per-loop kernel
//! snapshots.

use crate::ids::{FlowNodeId, FrameId, LoopInstanceId};
use crate::run::{
    FrameSnapshot, LoopSnapshot, MobRun, MobRunStatus, mob_machine_run_status_is_terminal,
};
use crate::run::{flow_frame, loop_iteration};

/// Errors that prevent a run from being resumed.
#[derive(Debug, thiserror::Error)]
pub enum RestoreIncompatible {
    #[error("cannot resume pre-v3 frame run: schema_version={schema_version}")]
    PreV3Schema { schema_version: u32 },
    #[error("frame invariant violated: frame {frame_id} has Ready nodes not in ready_queue")]
    FrameInvariantViolation { frame_id: FrameId },
    #[error("run projection mismatch: {field}")]
    ProjectionMismatch { field: &'static str },
    #[error("flow authority projection mismatch: {reason}")]
    FlowAuthorityProjectionMismatch { reason: String },
}

/// Validate run scheduler state against frame/loop snapshots.
///
/// Must be called before resuming a run after a crash or restart.
///
/// Recovery may not rewrite machine-owned scheduler fields from projections.
/// If the persisted projections disagree with frame/loop snapshots, the run is
/// incompatible with machine-authority recovery and must be repaired by replaying
/// accepted MobMachine transitions, not by seeding canonical fields here.
///
/// Returns `Err(RestoreIncompatible)` if the persisted state is irrecoverable.
pub fn reconcile_run_state(run: &mut MobRun) -> Result<(), RestoreIncompatible> {
    // 1. Pre-v3 check: reject active runs that predate descriptor-backed frame recovery.
    let run_terminal =
        mob_machine_run_status_is_terminal(&run.run_id, &run.status).map_err(|error| {
            RestoreIncompatible::FlowAuthorityProjectionMismatch {
                reason: error.to_string(),
            }
        })?;
    if run.schema_version < 3 && run.status != MobRunStatus::Pending && !run_terminal {
        return Err(RestoreIncompatible::PreV3Schema {
            schema_version: run.schema_version,
        });
    }

    // 2. Validate per-frame local invariant before reconciling.
    for (frame_id, frame_snap) in &run.frames {
        check_frame_invariant(frame_id, frame_snap)?;
    }

    validate_ready_frames(run)?;

    validate_pending_body_frame_loops(run)?;

    validate_active_counts(run)?;

    run.validate_flow_authority_projection().map_err(|error| {
        RestoreIncompatible::FlowAuthorityProjectionMismatch {
            reason: error.to_string(),
        }
    })?;

    Ok(())
}

/// Finish the scheduler effects of a durable step outcome, before ordinary
/// custody-loss recovery. The live executor commits the frame outcome and
/// output, then releases the slot, then registers any newly ready frame.
/// A crash can expose either boundary. Never infer a release from a count.
pub(super) async fn settle_interrupted_step(
    run: &mut MobRun,
    store: &dyn crate::store::MobRunStore,
) -> Result<(), crate::error::MobError> {
    use crate::error::MobError;
    let failure = match reconcile_run_state(run) {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    let incompatible = || {
        MobError::Internal(format!(
            "cannot resume flow run '{}': {failure}",
            run.run_id
        ))
    };
    if !matches!(failure, RestoreIncompatible::ProjectionMismatch { .. })
        || run.status != MobRunStatus::Running
    {
        return Err(incompatible());
    }
    let StepSettlement {
        frame_id,
        next,
        inputs,
    } = plan_step_settlement(run, incompatible)?;
    // The slot store operation fences both projections. A run-only CAS
    // could release a still-running node because its scheduler state is
    // identical immediately before and after committing the step output.
    let frame = run.frames.get(&frame_id).ok_or_else(incompatible)?;
    if !store
        .cas_grant_node_slot_with_authority(
            &run.run_id,
            &run.flow_state,
            next.flow_state,
            &frame_id,
            frame,
            frame.clone(),
            inputs,
        )
        .await?
    {
        return Err(incompatible());
    }
    let mut stored = store.get_run(&run.run_id).await?.ok_or_else(incompatible)?;
    if stored.flow_authority_inputs != next.flow_authority_inputs {
        return Err(incompatible());
    }
    reconcile_run_state(&mut stored).map_err(|_| incompatible())?;
    *run = stored;
    Ok(())
}

struct StepSettlement {
    frame_id: FrameId,
    next: MobRun,
    inputs: Vec<crate::machines::mob_machine::MobMachineInput>,
}

fn plan_step_settlement(
    run: &MobRun,
    incompatible: impl Fn() -> crate::error::MobError + Copy,
) -> Result<StepSettlement, crate::error::MobError> {
    use crate::machines::mob_machine as dsl;
    use crate::run::{
        FlowAuthorityInputRecord as Record, FlowFrameReducerCommandRecord as FrameCommand,
        FlowRunReducerCommandRecord as RunCommand, MobMachineFlowRunCommand as Command, flow_run,
        project_flow_frame_authority_state_from_machine, project_flow_run_state_from_machine,
    };

    // The *actual* stored aggregate must first be an exact replay, including
    // the original frame, run, loop and provenance projections.
    run.validate_flow_authority_projection()?;
    let (tail, release) = match run.flow_authority_inputs.as_slice() {
        [
            tail @ ..,
            last @ Record::AuthorizeFlowRunReducerCommand {
                command: RunCommand::NodeExecutionReleased,
                ..
            },
        ] => (tail, Some(last)),
        inputs => (inputs, None),
    };
    let [
        prefix @ ..,
        Record::AuthorizeFlowFrameReducerCommand {
            frame_id,
            node_id: Some(node_id),
            command:
                FrameCommand::CompleteNode
                | FrameCommand::SkipNode
                | FrameCommand::FailNode
                | FrameCommand::CancelNode,
            ..
        },
    ] = tail
    else {
        return Err(incompatible());
    };
    let frame_id = FrameId::from(frame_id.as_str());
    let node_id = FlowNodeId::from(node_id.0.as_str());

    // Prove that this exact step owned an execution slot immediately before
    // the recorded transition. The prefix is a witness only, never stored.
    let mut machine = dsl::MobMachineAuthority::new();
    MobRun::replay_flow_authority_inputs_into(&mut machine, prefix, "step_settlement_prefix")?;
    let mut witness = run.clone();
    witness.flow_authority_inputs.truncate(prefix.len());
    witness.flow_state = project_flow_run_state_from_machine(machine.state(), &run.run_id)?;
    let before = project_flow_frame_authority_state_from_machine(machine.state(), &frame_id)?;
    if before.node_kind.get(&node_id) != Some(&flow_frame::FlowNodeKind::Step)
        || before.node_status.get(&node_id) != Some(&flow_frame::NodeRunStatus::Running)
    {
        return Err(incompatible());
    }
    witness
        .frames
        .get_mut(&frame_id)
        .ok_or_else(incompatible)?
        .kernel_state = before;
    reconcile_run_state(&mut witness).map_err(|_| incompatible())?;

    MobRun::replay_flow_authority_inputs_into(
        &mut machine,
        &run.flow_authority_inputs[prefix.len()..],
        "step_settlement_tail",
    )?;
    let slot = Command::NodeExecutionReleased(flow_run::inputs::NodeExecutionReleased {
        frame_id: frame_id.clone(),
    })
    .authority_input(&run.run_id);
    let mut inputs = Vec::new();
    if let Some(record) = release {
        if record != &Record::from_machine_input(slot.clone())? {
            return Err(incompatible());
        }
    } else {
        dsl::MobMachineMutator::apply(&mut machine, slot.clone()).map_err(|_| incompatible())?;
        inputs.push(slot);
    }
    if super::flow_frame_engine::machine_frame_has_ready_nodes(machine.state(), &frame_id)
        && !super::flow_frame_engine::machine_run_ready_frame_registered(
            machine.state(),
            &run.run_id,
            &frame_id,
        )
    {
        let ready = Command::RegisterReadyFrame(flow_run::inputs::RegisterReadyFrame {
            frame_id: frame_id.clone(),
        })
        .authority_input(&run.run_id);
        dsl::MobMachineMutator::apply(&mut machine, ready.clone()).map_err(|_| incompatible())?;
        inputs.push(ready);
    }
    // Preview the entire transaction. Only the machine projects scheduler
    // state. A stale CAS or any other discrepancy stops recovery.
    let mut next = run.clone();
    next.flow_state = project_flow_run_state_from_machine(machine.state(), &run.run_id)?;
    next.append_flow_authority_inputs(inputs.iter().cloned())?;
    reconcile_run_state(&mut next).map_err(|_| incompatible())?;
    Ok(StepSettlement {
        frame_id,
        next,
        inputs,
    })
}

/// Check the per-frame invariant: node_status[n] == Ready ↔ n ∈ ready_queue.
fn check_frame_invariant(
    frame_id: &FrameId,
    snap: &FrameSnapshot,
) -> Result<(), RestoreIncompatible> {
    let ready_by_status: std::collections::BTreeSet<FlowNodeId> = snap
        .kernel_state
        .node_status
        .iter()
        .filter(|(_, status)| *status == &crate::run::flow_frame::NodeRunStatus::Ready)
        .map(|(node_id, _)| node_id.clone())
        .collect();

    let in_ready_queue: std::collections::BTreeSet<FlowNodeId> =
        snap.kernel_state.ready_queue.iter().cloned().collect();

    if ready_by_status != in_ready_queue {
        return Err(RestoreIncompatible::FrameInvariantViolation {
            frame_id: frame_id.clone(),
        });
    }

    Ok(())
}

fn validate_ready_frames(run: &MobRun) -> Result<(), RestoreIncompatible> {
    let mut active_frame_ids: Vec<FrameId> = run
        .frames
        .iter()
        .filter(|(_, snap)| frame_has_nonempty_ready_queue(snap))
        .map(|(frame_id, _)| frame_id.clone())
        .collect();
    active_frame_ids.sort();
    let active_frame_membership = active_frame_ids.iter().cloned().collect();
    if run.flow_state.ready_frames != active_frame_ids {
        return Err(RestoreIncompatible::ProjectionMismatch {
            field: "ready_frames",
        });
    }
    if run.flow_state.ready_frame_membership != active_frame_membership {
        return Err(RestoreIncompatible::ProjectionMismatch {
            field: "ready_frame_membership",
        });
    }
    Ok(())
}

fn validate_pending_body_frame_loops(run: &MobRun) -> Result<(), RestoreIncompatible> {
    let mut pending_loop_ids: Vec<LoopInstanceId> = run
        .loops
        .iter()
        .filter(|(_, snap)| loop_is_pending_body_frame(snap))
        .map(|(loop_id, _)| loop_id.clone())
        .collect();
    pending_loop_ids.sort();
    let pending_loop_membership = pending_loop_ids.iter().cloned().collect();
    if run.flow_state.pending_body_frame_loops != pending_loop_ids {
        return Err(RestoreIncompatible::ProjectionMismatch {
            field: "pending_body_frame_loops",
        });
    }
    if run.flow_state.pending_body_frame_loop_membership != pending_loop_membership {
        return Err(RestoreIncompatible::ProjectionMismatch {
            field: "pending_body_frame_loop_membership",
        });
    }
    Ok(())
}

fn validate_active_counts(run: &MobRun) -> Result<(), RestoreIncompatible> {
    let active_node_count = run
        .frames
        .values()
        .map(count_running_step_nodes)
        .sum::<u32>();
    let active_frame_count = run
        .loops
        .values()
        .filter_map(active_body_frame_id)
        .filter(|frame_id| run.frames.contains_key(frame_id))
        .count() as u32;

    if run.flow_state.active_node_count != active_node_count {
        return Err(RestoreIncompatible::ProjectionMismatch {
            field: "active_node_count",
        });
    }
    if run.flow_state.active_frame_count != active_frame_count {
        return Err(RestoreIncompatible::ProjectionMismatch {
            field: "active_frame_count",
        });
    }
    Ok(())
}

/// Return true if a loop snapshot represents a loop that is pending a body frame start.
///
/// This is the typed owner's predicate — identical to the live engine's
/// pending-body-frame recovery check: the loop kernel is in `Running` phase
/// AND its machine-owned `stage` is `AwaitingBodyFrame`. Pending-ness is never
/// re-derived from the absence of `active_body_frame_id`; a snapshot whose
/// stage says a body frame is active but whose frame id is missing is a
/// corrupt projection and surfaces through the active-count validation rather
/// than being silently reclassified as pending.
fn loop_is_pending_body_frame(snap: &LoopSnapshot) -> bool {
    snap.kernel_state.phase == loop_iteration::Phase::Running
        && snap.kernel_state.stage == loop_iteration::LoopIterationStage::AwaitingBodyFrame
}

fn active_body_frame_id(snap: &LoopSnapshot) -> Option<FrameId> {
    snap.kernel_state.active_body_frame_id.clone()
}

fn count_running_step_nodes(snap: &FrameSnapshot) -> u32 {
    snap.kernel_state
        .node_status
        .iter()
        .filter(|(node_id, status)| {
            *status == &crate::run::flow_frame::NodeRunStatus::Running
                && matches!(
                    snap.kernel_state
                        .node_kind
                        .get(*node_id)
                        .map(flow_frame::FlowNodeKind::as_str),
                    Some("Step")
                )
        })
        .count() as u32
}

/// Return true if the frame's `ready_queue` is present and non-empty.
fn frame_has_nonempty_ready_queue(snap: &FrameSnapshot) -> bool {
    !snap.kernel_state.ready_queue.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::RunId;
    use crate::run::{MobRun, MobRunStatus};
    use std::collections::BTreeMap;

    fn minimal_authority_backed_run(status: MobRunStatus) -> MobRun {
        MobRun::authority_backed_for_steps(
            RunId::new(),
            crate::MobId::from("test-mob"),
            crate::FlowId::from("test-flow"),
            std::iter::empty::<crate::ids::StepId>(),
            status,
            serde_json::json!({}),
        )
        .expect("authority-backed recovery run")
    }

    fn minimal_v2_run_running() -> MobRun {
        minimal_authority_backed_run(MobRunStatus::Running)
    }

    fn frame_snapshot_with_ready_queue(
        _frame_id: &str,
        ready_nodes: Vec<&str>,
        all_nodes_ready: bool,
    ) -> FrameSnapshot {
        let mut state = crate::run::flow_frame::initial_state();
        state.phase = crate::run::flow_frame::Phase::Running;
        state.ready_queue = ready_nodes.iter().map(|s| FlowNodeId::from(*s)).collect();
        state.tracked_nodes = ready_nodes.iter().map(|s| FlowNodeId::from(*s)).collect();
        if all_nodes_ready {
            state.node_status = ready_nodes
                .iter()
                .map(|s| {
                    (
                        FlowNodeId::from(*s),
                        crate::run::flow_frame::NodeRunStatus::Ready,
                    )
                })
                .collect();
        }
        FrameSnapshot {
            kernel_state: state,
        }
    }

    #[test]
    fn test_pre_v3_pending_run_is_rejected_by_authority_projection() {
        let mut run = minimal_authority_backed_run(MobRunStatus::Pending);
        run.schema_version = 2;
        let result = reconcile_run_state(&mut run);
        assert!(matches!(
            result,
            Err(RestoreIncompatible::FlowAuthorityProjectionMismatch { .. })
        ));
    }

    #[test]
    fn test_pre_v3_running_run_is_rejected() {
        let mut run = minimal_v2_run_running();
        run.schema_version = 2;
        run.status = MobRunStatus::Running;
        let result = reconcile_run_state(&mut run);
        assert!(matches!(
            result,
            Err(RestoreIncompatible::PreV3Schema { .. })
        ));
    }

    #[test]
    fn test_empty_run_reconciles_ok() {
        let mut run = minimal_v2_run_running();
        assert!(reconcile_run_state(&mut run).is_ok());
    }

    #[test]
    fn test_active_counts_without_frame_authority_rejects() {
        let mut run = minimal_v2_run_running();
        let mut root = crate::run::flow_frame::initial_state();
        root.phase = crate::run::flow_frame::Phase::Running;
        root.node_status = BTreeMap::from([(
            FlowNodeId::from("loop-node"),
            crate::run::flow_frame::NodeRunStatus::Running,
        )]);
        root.node_kind = BTreeMap::from([(
            FlowNodeId::from("loop-node"),
            crate::run::flow_frame::FlowNodeKind::Loop,
        )]);
        run.frames
            .insert(FrameId::from("root"), FrameSnapshot { kernel_state: root });

        let mut body = crate::run::flow_frame::initial_state();
        body.phase = crate::run::flow_frame::Phase::Running;
        body.node_status = BTreeMap::from([(
            FlowNodeId::from("body-step"),
            crate::run::flow_frame::NodeRunStatus::Running,
        )]);
        body.node_kind = BTreeMap::from([(
            FlowNodeId::from("body-step"),
            crate::run::flow_frame::FlowNodeKind::Step,
        )]);
        run.frames.insert(
            FrameId::from("body-frame"),
            FrameSnapshot { kernel_state: body },
        );

        let mut loop_state = crate::run::loop_iteration::initial_state();
        loop_state.phase = crate::run::loop_iteration::Phase::Running;
        // The machine-owned stage must agree with the active body frame so the
        // pending-body-frame validation passes and the authority projection
        // check is what rejects the unbacked counts.
        loop_state.stage = crate::run::loop_iteration::LoopIterationStage::BodyFrameActive;
        loop_state.active_body_frame_id = Some(FrameId::from("body-frame"));
        run.loops.insert(
            LoopInstanceId::from("loop-1"),
            LoopSnapshot {
                kernel_state: loop_state,
            },
        );

        run.flow_state.active_node_count = 1;
        run.flow_state.active_frame_count = 1;
        let result = reconcile_run_state(&mut run);
        assert!(matches!(
            result,
            Err(RestoreIncompatible::FlowAuthorityProjectionMismatch { .. })
        ));
    }

    #[test]
    fn test_pending_body_frame_uses_machine_owned_stage_not_field_absence() {
        // The typed owner's predicate: Running + AwaitingBodyFrame is pending.
        let mut awaiting = crate::run::loop_iteration::initial_state();
        awaiting.phase = crate::run::loop_iteration::Phase::Running;
        awaiting.stage = crate::run::loop_iteration::LoopIterationStage::AwaitingBodyFrame;
        assert!(loop_is_pending_body_frame(&LoopSnapshot {
            kernel_state: awaiting,
        }));

        // Regression: a corrupt snapshot whose stage says a body frame is
        // ACTIVE but whose `active_body_frame_id` is missing must NOT be
        // reclassified as pending from the field's absence.
        let mut corrupt = crate::run::loop_iteration::initial_state();
        corrupt.phase = crate::run::loop_iteration::Phase::Running;
        corrupt.stage = crate::run::loop_iteration::LoopIterationStage::BodyFrameActive;
        corrupt.active_body_frame_id = None;
        assert!(
            !loop_is_pending_body_frame(&LoopSnapshot {
                kernel_state: corrupt,
            }),
            "missing active_body_frame_id must not fabricate pending-ness"
        );
    }

    #[test]
    fn test_frame_invariant_valid_empty_queue() {
        let frame_id = crate::FrameId::from("f1");
        let mut state = crate::run::flow_frame::initial_state();
        state.phase = crate::run::flow_frame::Phase::Running;
        state.node_status = BTreeMap::from([(
            FlowNodeId::from("node-a"),
            crate::run::flow_frame::NodeRunStatus::Running,
        )]);
        let snap = FrameSnapshot {
            kernel_state: state,
        };
        assert!(check_frame_invariant(&frame_id, &snap).is_ok());
    }

    #[test]
    fn test_frame_invariant_violation_ready_not_in_queue() {
        let frame_id = crate::FrameId::from("f-bad");
        let mut state = crate::run::flow_frame::initial_state();
        state.phase = crate::run::flow_frame::Phase::Running;
        state.node_status = BTreeMap::from([(
            FlowNodeId::from("node-a"),
            crate::run::flow_frame::NodeRunStatus::Ready,
        )]);
        let snap = FrameSnapshot {
            kernel_state: state,
        };
        let result = check_frame_invariant(&frame_id, &snap);
        assert!(matches!(
            result,
            Err(RestoreIncompatible::FrameInvariantViolation { .. })
        ));
    }

    #[test]
    fn test_reconcile_removes_stale_ready_frames() {
        let mut run = minimal_v2_run_running();
        let stale = frame_snapshot_with_ready_queue("frame-1", vec![], false);
        run.frames.insert(crate::FrameId::from("frame-1"), stale);
        run.flow_state.ready_frames.push(FrameId::from("frame-1"));
        run.flow_state
            .ready_frame_membership
            .insert(FrameId::from("frame-1"));
        let result = reconcile_run_state(&mut run);
        assert!(matches!(
            result,
            Err(RestoreIncompatible::ProjectionMismatch {
                field: "ready_frames"
            })
        ));
    }

    #[test]
    fn test_reconcile_adds_missing_ready_frames() {
        let mut run = minimal_v2_run_running();
        let active = frame_snapshot_with_ready_queue("frame-2", vec!["node-a"], true);
        run.frames.insert(crate::FrameId::from("frame-2"), active);
        let result = reconcile_run_state(&mut run);
        assert!(matches!(
            result,
            Err(RestoreIncompatible::ProjectionMismatch {
                field: "ready_frames"
            })
        ));
    }
}
