//! A job's end past the bound of the chain of job-end turns, arriving while
//! a run is in flight.
//!
//! A background job's end gives the agent that started it a turn of its own,
//! at most eight such turns in a row. Past that bound the end is the
//! ordinary notice: the machine admits its continuation as it admits the
//! ordinary detached wake, whatever the phase. So it is admitted beside a
//! run in flight too, where a job-end turn below the bound is refused.
//!
//! The row holds the eighth job-end turn in flight. The ninth job's
//! operation then ends in the session's own registry, and the job-end
//! continuation is offered through the runtime's door.
//!
//! - While the run is in flight the runtime's own wake for the ended
//!   operation holds: it injects only when no turn runs. The offered
//!   continuation is admitted, waits in the steer lane, and the store holds
//!   the queued row of its admission, bound to no run. The chain stays at
//!   its bound.
//! - Once the run has finished, with no boundary taken, the continuation is
//!   dispatched alone, as pending work to resume, and is consumed. The
//!   runtime's own wake follows, alone and of the same kind. No turn of the
//!   job's own is started, and the chain is still at its bound.
//! - The registration stands, and the completion feed still holds the ended
//!   operation's entry above the agent's applied cursor: the end is still
//!   there to be told at the agent's next model-call boundary.
//!
//! The row reads its scene twice, once for the job's end and once for the
//! ordinary detached wake offered in its place, and requires the two reads
//! to be equal.
//!
//! What the row does not show: a model request. The scripted runner makes
//! none and the rig has no agent, so the agent's applied cursor never moves
//! here, and what an executor does with a dispatch that carries the
//! continuation alone is not shown. Nor does it show what an unregister
//! leaves of the feed's entry.

use super::ephemeral_input_row_never_bound::stored_row;
use super::job_end_turn_killed_at_a_committed_round::dispatches;
use super::*;

use meerkat_core::lifecycle::RuntimeExecutionKind;
use meerkat_core::ops::{OperationId, OperationResult};
use meerkat_core::ops_lifecycle::{
    CompletionCursorConsumer, OperationKind, OperationSpec, OpsLifecycleRegistry,
};

/// The end of the background job `job`, as the continuation that gives its
/// starter a turn.
fn job_end_of(job: usize) -> Input {
    Input::Continuation(crate::input::ContinuationInput::starter_job_ended(
        meerkat_core::types::SystemNoticeMessage::persisted_background_job(
            "shell",
            &format!("job-{job}"),
            meerkat_core::event::BackgroundJobTerminalStatus::Completed,
            "exit code 0".to_string(),
        ),
        Vec::new(),
    ))
}

/// What is offered through the door beside the run in flight.
#[derive(Clone, Copy, Debug)]
enum Offered {
    /// The ninth job end of the chain.
    JobEnd,
    /// The control: the ordinary detached wake.
    OrdinaryDetachedWake,
}

impl Offered {
    fn input(self) -> Input {
        match self {
            Self::JobEnd => job_end_of(9),
            Self::OrdinaryDetachedWake => Input::Continuation(
                crate::input::ContinuationInput::detached_background_op_completed(),
            ),
        }
    }
}

/// What a dispatch carries.
#[derive(Debug, PartialEq, Eq)]
enum Carried {
    TheOfferedInputAlone,
    OneInputOfTheRuntimesOwn,
    SomethingElse,
}

/// The session's count of job-end turns in a row, or `None` when the machine
/// holds no entry for the session.
async fn chain(machine: &Arc<MeerkatMachine>, session_id: &SessionId) -> Option<u64> {
    let (authority, _quiescence) = machine
        .session_counted_dsl_authority(session_id)
        .await
        .ok()?;
    let authority = authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Some(authority.state().starter_continuation_chain)
}

/// Register a background job's operation in the session's registry, as
/// started by the session's own agent for `job`, and end it.
fn end_the_operation_of(
    registry: &crate::ops_lifecycle::RuntimeOpsLifecycleRegistry,
    session_id: &SessionId,
    job: &str,
) -> OperationId {
    let id = OperationId::new();
    registry
        .register_operation(OperationSpec {
            id: id.clone(),
            kind: OperationKind::BackgroundToolOp,
            owner_session_id: session_id.clone(),
            display_name: format!("shell background job {job}"),
            source_label: "test".into(),
            operation_source: None,
            child_session_id: None,
            expect_peer_channel: false,
        })
        .expect("the operation is registered");
    registry
        .provisioning_succeeded(&id)
        .expect("the operation runs");
    registry
        .declare_operation_starter_job(&id, job)
        .expect("the starter fact");
    registry
        .complete_operation(
            &id,
            OperationResult {
                id: id.clone(),
                content: "exit code 0".into(),
                is_error: false,
                duration_ms: 1,
                tokens_used: 0,
            },
        )
        .expect("the operation ends");
    id
}

/// What is read of an input offered at the chain's bound beside a run in
/// flight that then finishes.
#[derive(Debug, PartialEq, Eq)]
struct BesideARunThatFinishes {
    admitted: bool,
    waits_in_the_steer_lane: bool,
    waits_in_the_queue: bool,
    /// The stored row after the admission: its phase and whether it names a
    /// run.
    row_after_the_admission: Option<(InputLifecycleState, bool)>,
    chain_after_the_admission: Option<u64>,
    /// While the run is still in flight: how many dispatches the executor
    /// has received, and how many inputs wait in the steer lane.
    dispatched_while_the_run_was_in_flight: usize,
    steer_lane_while_the_run_was_in_flight: usize,
    /// The dispatches after the run's own: the kind of each and what it
    /// carries.
    dispatched_after_the_run: Vec<(Option<RuntimeExecutionKind>, Carried)>,
    /// The offered input's stored phase and terminal at the end.
    row_at_the_end: Option<(InputLifecycleState, String)>,
    chain_at_the_end: Option<u64>,
    registration_stands_at_the_end: bool,
    /// The completion feed at the end: the sequence of the ended
    /// operation's entry, and the agent's applied cursor.
    feed_entry_at_the_end: Option<u64>,
    agent_applied_cursor_at_the_end: Option<u64>,
}

async fn offered_beside_the_eighth_job_end_turn(offered: Offered) -> BesideARunThatFinishes {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let rig = DurableSteerRig::persistent(Arc::clone(&store)).await;
    let session_id = rig.session_id.clone();

    // Seven job-end turns run to their end; the eighth stays in flight.
    for job in 1..=7 {
        let turn = job_end_of(job);
        let turn_id = turn.id().clone();
        rig.admit(turn).await;
        rig.wait_for_apply_calls(job).await;
        rig.script.step(RunnerStep::Finish);
        rig.wait_for_phase(&turn_id, InputLifecycleState::Consumed)
            .await;
    }
    let eighth = job_end_of(8);
    let eighth_id = eighth.id().clone();
    rig.admit(eighth).await;
    rig.wait_for_apply_calls(8).await;

    // The ninth job's operation ends in the session's registry.
    let registry = rig
        .adapter
        .ops_lifecycle_registry(&session_id)
        .await
        .expect("a registered session has its ops registry");
    let operation = end_the_operation_of(&registry, &session_id, "job-9");
    // Room for a wake the runtime would inject beside the run.
    tokio::time::sleep(Duration::from_millis(300)).await;

    // The offered input, through the door, beside the eighth turn's run.
    let input = offered.input();
    let input_id = input.id().clone();
    let admission = tokio::time::timeout(
        Duration::from_secs(5),
        rig.adapter.accept_input_with_completion(&session_id, input),
    )
    .await
    .expect("the admission answers");
    let admitted = matches!(&admission, Ok((outcome, _)) if outcome.is_accepted());
    let waits_in_the_steer_lane = tokio::time::timeout(Duration::from_secs(5), async {
        while !rig.steer_queue().await.contains(&input_id) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .is_ok();
    let waits_in_the_queue = rig.queue().await.contains(&input_id);
    let row_after_the_admission = stored_row(&store, &session_id, &input_id)
        .await
        .map(|stored| (stored.seed.phase, stored.seed.last_run_id.is_some()));
    let chain_after_the_admission = chain(&rig.adapter, &session_id).await;
    let dispatched_while_the_run_was_in_flight = dispatches(&rig).len();
    let steer_lane_while_the_run_was_in_flight = rig.steer_queue().await.len();

    // The eighth turn's run finishes, with no boundary taken; then each
    // dispatch that follows it.
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&eighth_id, InputLifecycleState::Consumed)
        .await;
    rig.wait_for_apply_calls(9).await;
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&input_id, InputLifecycleState::Consumed)
        .await;
    rig.wait_for_apply_calls(10).await;
    rig.script.step(RunnerStep::Finish);
    // Room for a dispatch that would follow.
    tokio::time::sleep(Duration::from_millis(500)).await;

    let feed = registry
        .completion_feed()
        .expect("a runtime registry has its completion feed");
    BesideARunThatFinishes {
        admitted,
        waits_in_the_steer_lane,
        waits_in_the_queue,
        row_after_the_admission,
        chain_after_the_admission,
        dispatched_while_the_run_was_in_flight,
        steer_lane_while_the_run_was_in_flight,
        dispatched_after_the_run: dispatches(&rig)
            .into_iter()
            .skip(dispatched_while_the_run_was_in_flight)
            .map(|(kind, inputs)| {
                let carried = match inputs.as_slice() {
                    [only] if only == &input_id => Carried::TheOfferedInputAlone,
                    [_] => Carried::OneInputOfTheRuntimesOwn,
                    _ => Carried::SomethingElse,
                };
                (kind, carried)
            })
            .collect(),
        row_at_the_end: stored_row(&store, &session_id, &input_id)
            .await
            .map(|stored| {
                (
                    stored.seed.phase,
                    format!("{:?}", stored.seed.terminal_outcome),
                )
            }),
        chain_at_the_end: chain(&rig.adapter, &session_id).await,
        registration_stands_at_the_end: rig.adapter.contains_session(&session_id).await,
        feed_entry_at_the_end: feed
            .list_since(0)
            .entries
            .iter()
            .find(|entry| entry.operation_id == operation)
            .map(|entry| entry.seq),
        agent_applied_cursor_at_the_end: registry
            .completion_cursor(CompletionCursorConsumer::AgentApplied)
            .ok()
            .flatten(),
    }
}

/// The ninth job of a chain ends while the eighth job-end turn is still in
/// flight, and its job-end continuation is offered through the door. The
/// continuation is admitted, as the ordinary detached wake is: it waits in
/// the steer lane, alone (the runtime's own wake for the ended operation
/// holds while a turn runs), the store holds its queued row bound to no run,
/// and the chain stays at eight. Nothing is dispatched for it while the run
/// is in flight.
///
/// Once that run has finished, with no boundary taken, the executor receives
/// the continuation alone, as pending work to resume, and it is consumed;
/// the runtime's own wake follows in the same way. The chain is still at
/// eight, the registration stands, and the completion feed still holds the
/// ended operation's entry above the agent's applied cursor.
///
/// The ordinary detached wake offered in the job end's place reads the same.
#[tokio::test]
async fn a_job_end_past_the_bound_beside_a_run_in_flight_is_admitted_as_the_ordinary_detached_wake()
{
    let job_end = offered_beside_the_eighth_job_end_turn(Offered::JobEnd).await;
    let ordinary_wake = offered_beside_the_eighth_job_end_turn(Offered::OrdinaryDetachedWake).await;
    eprintln!("the ninth job end: {job_end:#?}");
    eprintln!("the ordinary detached wake: {ordinary_wake:#?}");

    assert_eq!(
        job_end,
        BesideARunThatFinishes {
            admitted: true,
            waits_in_the_steer_lane: true,
            waits_in_the_queue: false,
            row_after_the_admission: Some((InputLifecycleState::Queued, false)),
            chain_after_the_admission: Some(8),
            dispatched_while_the_run_was_in_flight: 8,
            steer_lane_while_the_run_was_in_flight: 1,
            dispatched_after_the_run: vec![
                (
                    Some(RuntimeExecutionKind::ResumePending),
                    Carried::TheOfferedInputAlone
                ),
                (
                    Some(RuntimeExecutionKind::ResumePending),
                    Carried::OneInputOfTheRuntimesOwn
                ),
            ],
            row_at_the_end: Some((InputLifecycleState::Consumed, "Some(Consumed)".to_string())),
            chain_at_the_end: Some(8),
            registration_stands_at_the_end: true,
            feed_entry_at_the_end: Some(1),
            agent_applied_cursor_at_the_end: Some(0),
        },
        "past the bound a job's end is admitted beside the run in flight, waits in the steer \
         lane with a queued row, and is dispatched alone once that run has finished; the feed \
         still holds the ended operation's entry above the agent's applied cursor"
    );
    assert_eq!(
        job_end, ordinary_wake,
        "past the bound a job's end is treated as the ordinary detached wake"
    );
}
