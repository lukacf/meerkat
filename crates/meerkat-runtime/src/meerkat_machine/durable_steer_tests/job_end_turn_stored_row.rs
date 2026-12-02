//! What the store holds for a job-end turn while it runs, as a released
//! host would count it, and what a graceful requeue stop leaves of it.
//!
//! A background job's end gives the agent that started it a turn of its own:
//! an ephemeral continuation, which a restart discards. The store never
//! holds an ephemeral input as bound to its run: the continuation's stored
//! row stays the queued row of its admission while its turn runs.
//!
//! - At a committed round the run's tail names the continuation in its
//!   cursor. The released rule for continuing a run (every input the cursor
//!   names is stored as Staged, Applied or AppliedPendingConsumption with
//!   that run as its last run) finds the continuation not bound, so a
//!   released host that opens this store does not keep the run marked.
//! - A graceful requeue stop while the turn is in flight, on an executor
//!   that cannot suspend a run (the scripted one of these rows): the stop
//!   ends the run. The turn's waiter is told it was cancelled, the
//!   continuation's stored row is its terminal row, and the run's tail is
//!   gone. The next start marks no run, finds no tail to close and runs
//!   nothing, and a released host counts no input as bound. What a stop
//!   leaves on an executor that suspends the run is not shown here.
//!
//! The tail is stood by the rig, as in the neighbouring restart rows: the
//! scripted runner commits no session document, and it has no session
//! service, so the second row calls the session's tail recovery itself
//! where a start calls it.

use super::ephemeral_input_row_never_bound::{
    active_run, bound_as_a_0_9_19_host_counts, stored_row,
};
use super::job_end_turn_killed_at_a_committed_round::{
    dispatches, job_end_turn, standing_tail_run,
};
use super::*;

use meerkat_core::lifecycle::RuntimeExecutionKind;

/// An input's phase and the run it is bound to.
type Seed = (InputLifecycleState, Option<RunId>);

/// The inputs the cursor of the session's standing tail names.
async fn standing_cursor_inputs(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
) -> Option<Vec<InputId>> {
    let tail = store
        .load_whole_blob_provisional_tail(&MeerkatMachine::logical_runtime_id(session_id))
        .await
        .expect("the provisional tail reads")?;
    meerkat_core::Session::decode_whole_blob_document(tail.candidate_bytes())
        .expect("the tail's document decodes")
        .session()
        .try_run_cursor()
        .expect("the tail's cursor reads")
        .map(|cursor| cursor.bound_input_ids)
}

/// Whether a released host's rule continues the run of `cursor_inputs`:
/// the cursor names at least one input, and every one is among the inputs
/// that host counts as bound to `run_id`.
fn released_rule_continues(
    cursor_inputs: &[InputId],
    run_id: &RunId,
    bound: &[(InputId, RunId)],
) -> bool {
    !cursor_inputs.is_empty()
        && cursor_inputs.iter().all(|input_id| {
            bound
                .iter()
                .any(|(bound_input, bound_run)| bound_input == input_id && bound_run == run_id)
        })
}

/// What is read of a job-end turn at a committed round.
#[derive(Debug, PartialEq, Eq)]
struct AtACommittedRound {
    /// What a status read of the continuation answers: the live driver's
    /// word.
    status_read: Option<Seed>,
    /// What the store holds for the continuation.
    stored_row: Option<Seed>,
    /// The inputs the cursor of the run's tail names.
    cursor_inputs: Option<Vec<InputId>>,
    /// The inputs a released host's recovery counts as bound to a run.
    bound_for_a_released_host: Vec<(InputId, RunId)>,
    /// Whether a released host's rule continues the run.
    released_rule_continues: bool,
}

#[tokio::test]
async fn a_job_end_turn_at_a_committed_round_is_stored_queued_and_a_released_host_finds_it_not_bound()
 {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let rig = DurableSteerRig::persistent(Arc::clone(&store)).await;

    let job_end = job_end_turn();
    let job_end_id = job_end.id().clone();
    rig.admit(job_end).await;
    rig.wait_for_apply_calls(1).await;
    let run = active_run(&rig);
    // The turn's round commit: the run's tail, whose cursor names the
    // continuation.
    super::next_request_recovery::observed_today::stand_continuable_run_tail(
        &store,
        &rig.session_id,
        &run,
        std::slice::from_ref(&job_end_id),
    )
    .await;

    let cursor_inputs = standing_cursor_inputs(&store, &rig.session_id).await;
    let bound = bound_as_a_0_9_19_host_counts(&store, &rig.session_id).await;
    let read = AtACommittedRound {
        status_read: rig
            .stored(&job_end_id)
            .await
            .map(|stored| (stored.seed.phase, stored.seed.last_run_id)),
        stored_row: stored_row(&store, &rig.session_id, &job_end_id)
            .await
            .map(|stored| (stored.seed.phase, stored.seed.last_run_id)),
        released_rule_continues: released_rule_continues(
            cursor_inputs.as_deref().unwrap_or_default(),
            &run,
            &bound,
        ),
        cursor_inputs,
        bound_for_a_released_host: bound,
    };
    assert_eq!(
        read,
        AtACommittedRound {
            status_read: Some((InputLifecycleState::Staged, Some(run.clone()))),
            stored_row: Some((InputLifecycleState::Queued, None)),
            cursor_inputs: Some(vec![job_end_id.clone()]),
            bound_for_a_released_host: Vec::new(),
            released_rule_continues: false,
        },
        "at a committed round a status read answers the job-end turn's run, the run's cursor \
         names the continuation, and the store holds the continuation's queued admission row: \
         a released host counts no input as bound, so its rule does not continue the run"
    );

    // The turn ends as any turn does: the terminal row is written with the
    // run's last commit.
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&job_end_id, InputLifecycleState::Consumed)
        .await;
}

/// What a graceful requeue stop of an in-flight job-end turn leaves, and
/// what the next start does with it.
#[derive(Debug, PartialEq, Eq)]
struct AcrossARequeueStop {
    /// What the turn's waiter is told by the stop.
    waiter: String,
    /// What the store holds for the continuation after the stop: its phase,
    /// its terminal, and whether it names the stopped run as its last run.
    stored_after_the_stop: Option<(InputLifecycleState, String, bool)>,
    /// The inputs a released host's recovery counts as bound to a run after
    /// the stop.
    bound_for_a_released_host: Vec<(InputId, RunId)>,
    /// The run whose provisional tail stands after the stop, if any.
    tail_after_the_stop: Option<RunId>,
    /// The run the next start keeps marked as resumable, if any.
    resumable_run: Option<RunId>,
    /// Whether the store still holds the continuation's row after the next
    /// start.
    row_in_the_store_after_the_start: bool,
    /// How the next start's tail recovery answered.
    tail_recovery: String,
    /// The run whose provisional tail stands after the next start, if any.
    tail_after_the_start: Option<RunId>,
    /// What the next start's executor was asked to run.
    dispatched: Vec<(Option<RuntimeExecutionKind>, Vec<InputId>)>,
}

#[tokio::test]
async fn a_requeue_stop_of_an_in_flight_job_end_turn_keeps_nothing_for_the_next_start() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let stopped = DurableSteerRig::persistent(Arc::clone(&store)).await;
    let session_id = stopped.session_id.clone();

    let job_end = job_end_turn();
    let job_end_id = job_end.id().clone();
    let waiter = stopped
        .admit(job_end)
        .await
        .expect("the continuation's waiter");
    stopped.wait_for_apply_calls(1).await;
    let run = active_run(&stopped);
    super::next_request_recovery::observed_today::stand_continuable_run_tail(
        &store,
        &session_id,
        &run,
        std::slice::from_ref(&job_end_id),
    )
    .await;

    // The graceful requeue stop, with the turn in flight.
    let registration = stopped
        .adapter
        .current_session_registration_witness(&session_id)
        .await
        .expect("the session is registered");
    let torn_down = stopped
        .adapter
        .unregister_session_registration_until_terminal_with_queued_inputs_if_current(
            &registration,
            crate::UnregisterQueuedInputs::Requeue {
                max_age: Duration::from_mins(10),
            },
        )
        .await
        .expect("the requeue stop completes");
    assert!(torn_down, "the exact registration is torn down");
    let waiter = match tokio::time::timeout(Duration::from_secs(10), waiter.wait()).await {
        Ok(answer) => format!("{answer:?}"),
        Err(_) => "not answered".to_string(),
    };
    let stored_after_the_stop = stored_row(&store, &session_id, &job_end_id)
        .await
        .map(|stored| {
            (
                stored.seed.phase,
                format!("{:?}", stored.seed.terminal_outcome),
                stored.seed.last_run_id.as_ref() == Some(&run),
            )
        });
    let bound_for_a_released_host = bound_as_a_0_9_19_host_counts(&store, &session_id).await;
    let tail_after_the_stop = standing_tail_run(&store, &session_id).await;

    // The next start, in a new process: its registration, the session's
    // tail recovery, then the loop.
    let next = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let _bindings = next
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare generated runtime bindings");
    let resumable_run = next.resumable_run_id(&session_id).await;
    let tail_recovery = match crate::recovery::recover_durable_tail(store.as_ref(), &session_id)
        .await
        .expect("the start's tail recovery answers")
    {
        crate::recovery::DurableTailRecoveryOutcome::Committed { disposition, .. } => {
            format!("committed {disposition:?}")
        }
        crate::recovery::DurableTailRecoveryOutcome::AlreadyAligned { .. } => {
            "already aligned".to_string()
        }
        crate::recovery::DurableTailRecoveryOutcome::Held => "held".to_string(),
        crate::recovery::DurableTailRecoveryOutcome::Refused => "refused".to_string(),
        crate::recovery::DurableTailRecoveryOutcome::Continue { .. } => "continue".to_string(),
    };
    let rig =
        DurableSteerRig::with_adapter_for_session(Arc::clone(&next), session_id.clone()).await;
    let mut observable = rig.script.applies_observable.subscribe();
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        observable.wait_for(|applies| *applies >= 1),
    )
    .await;
    let read = AcrossARequeueStop {
        waiter,
        stored_after_the_stop,
        bound_for_a_released_host,
        tail_after_the_stop,
        resumable_run,
        row_in_the_store_after_the_start: stored_row(&store, &session_id, &job_end_id)
            .await
            .is_some(),
        tail_recovery,
        tail_after_the_start: standing_tail_run(&store, &session_id).await,
        dispatched: dispatches(&rig),
    };
    assert_eq!(
        read,
        AcrossARequeueStop {
            waiter: "Ok(Cancelled)".to_string(),
            stored_after_the_stop: Some((
                InputLifecycleState::Abandoned,
                "Some(Abandoned { reason: Cancelled })".to_string(),
                true
            )),
            bound_for_a_released_host: Vec::new(),
            tail_after_the_stop: None,
            resumable_run: None,
            row_in_the_store_after_the_start: true,
            tail_recovery: "already aligned".to_string(),
            tail_after_the_start: None,
            dispatched: Vec::new(),
        },
        "the stop ends the in-flight job-end turn: its waiter is told it was cancelled, its row \
         is terminal and its tail is gone, so the next start marks no run, finds no tail to \
         close and runs nothing"
    );
}

/// What a job's end is left as when it arrives while a resumed run is in
/// flight and that run's executor then answers that the session is
/// unavailable.
#[derive(Debug, PartialEq, Eq)]
struct BesideAResumedRun {
    /// Whether the machine admitted the job-end turn while the resumed run
    /// was in flight, and the input its refusal names.
    admitted: bool,
    refusal_names_the_job_end_plan: bool,
    /// Whether the store holds a row for the refused continuation.
    job_end_row_after_the_refusal: bool,
    /// What the store holds for the resumed run's own input after the
    /// teardown: its phase, its terminal, whether it names the run as its
    /// last run, and whether it carries the stop's requeue mark.
    run_input_after_the_teardown: Option<(InputLifecycleState, String, bool, bool)>,
    /// How many dispatches the torn-down registration's executor received,
    /// and whether any of them carried the continuation.
    dispatched_before_the_teardown: (usize, bool),
    /// Whether the resumed run's tail stands after the teardown.
    tail_stands_after_the_teardown: bool,
    /// The next start's dispatches, in order: the kind of each, whether it
    /// carries the resumed run's input, and whether it carries the
    /// continuation.
    dispatched_at_the_next_start: Vec<(Option<RuntimeExecutionKind>, bool, bool)>,
    /// Whether the store holds a row for the continuation once the next
    /// start's resumed run has ended.
    job_end_row_after_the_next_start: bool,
}

/// A job's end arrives while a resumed run is in flight. The machine admits
/// a job-end turn only while no turn is active, so the continuation is
/// refused there and nothing of it is stored: its producer keeps the
/// completion and asks again. The executor then answers the resumed run
/// that the session is unavailable, and the teardown keeps that run for the
/// next start (see
/// `a_resumed_dispatch_answered_session_unavailable_is_kept_for_the_next_start`
/// in the resumed run's rows). So no job-end turn is ever queued behind the
/// kept run: the run's input stays staged for it with the stop's mark, the
/// next start resumes that run with its own input alone, and no dispatch of
/// either registration carries the continuation.
///
/// What this row does not show: the producer asking again after the next
/// start (it is not in this rig; the completion's own rows hold it), and a
/// job's end past the chain's bound, which is admitted as an ordinary
/// continuation whatever the phase.
#[tokio::test]
async fn a_job_end_beside_a_resumed_run_is_not_queued_and_the_run_is_kept_alone() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let restarted =
        super::waits_across_a_restart::restart_with_waiting_steers(Arc::clone(&store), &[], true)
            .await;
    let session_id = restarted.rig.session_id.clone();
    let batch = restarted.batch.clone();
    let crashed_run = restarted.crashed_run.clone();

    // The job's end, while the resumed run is in flight.
    let job_end = job_end_turn();
    let job_end_id = job_end.id().clone();
    let admission = tokio::time::timeout(
        Duration::from_secs(5),
        restarted
            .rig
            .adapter
            .accept_input_with_completion(&session_id, job_end),
    )
    .await
    .expect("the admission answers");
    let (admitted, refusal) = match admission {
        Ok((outcome, _completion)) => (outcome.is_accepted(), String::new()),
        Err(error) => (false, format!("{error:?}")),
    };
    let job_end_row_after_the_refusal =
        stored_row(&store, &session_id, &job_end_id).await.is_some();

    // The executor answers the resumed run that the session is unavailable.
    restarted
        .rig
        .script
        .step(RunnerStep::FailSessionUnavailable);
    let registration_ended = tokio::time::timeout(Duration::from_secs(10), async {
        while restarted.rig.adapter.contains_session(&session_id).await {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .is_ok();
    assert!(registration_ended, "the teardown ends the registration");
    let run_input_after_the_teardown =
        stored_row(&store, &session_id, &batch).await.map(|stored| {
            (
                stored.seed.phase,
                format!("{:?}", stored.seed.terminal_outcome),
                stored.seed.last_run_id.as_ref() == Some(&crashed_run),
                stored.state.stop_requeue.is_some(),
            )
        });
    let before = dispatches(&restarted.rig);
    let dispatched_before_the_teardown = (
        before.len(),
        before
            .iter()
            .any(|(_, inputs)| inputs.contains(&job_end_id)),
    );
    let tail_stands_after_the_teardown =
        standing_tail_run(&store, &session_id).await == Some(crashed_run.clone());

    // The next start, in a new process, over the same store.
    let next = DurableSteerRig::with_adapter_for_session(
        Arc::new(
            MeerkatMachine::persistent_without_blobs(Arc::clone(&store))
                .expect("persistent machine"),
        ),
        session_id.clone(),
    )
    .await;
    next.wait_for_apply_calls(1).await;
    next.script.step(RunnerStep::Finish);
    next.wait_for_phase(&batch, InputLifecycleState::Consumed)
        .await;
    // Room for a turn that would follow the resumed run.
    tokio::time::sleep(Duration::from_millis(500)).await;

    let read = BesideAResumedRun {
        admitted,
        refusal_names_the_job_end_plan: refusal.contains("ResolveStarterJobEndAdmissionPlan"),
        job_end_row_after_the_refusal,
        run_input_after_the_teardown,
        dispatched_before_the_teardown,
        tail_stands_after_the_teardown,
        dispatched_at_the_next_start: dispatches(&next)
            .into_iter()
            .map(|(kind, inputs)| (kind, inputs.contains(&batch), inputs.contains(&job_end_id)))
            .collect(),
        job_end_row_after_the_next_start: stored_row(&store, &session_id, &job_end_id)
            .await
            .is_some(),
    };
    assert_eq!(
        read,
        BesideAResumedRun {
            admitted: false,
            refusal_names_the_job_end_plan: true,
            job_end_row_after_the_refusal: false,
            run_input_after_the_teardown: Some((
                InputLifecycleState::Staged,
                "None".to_string(),
                true,
                true
            )),
            dispatched_before_the_teardown: (1, false),
            tail_stands_after_the_teardown: true,
            dispatched_at_the_next_start: vec![(
                Some(RuntimeExecutionKind::ResumeRun),
                true,
                false
            )],
            job_end_row_after_the_next_start: false,
        },
        "the job-end turn is refused while the resumed run is in flight and leaves no row; the \
         teardown keeps the run with its own input alone; the next start resumes that run and \
         runs nothing for the job's end (refusal: {refusal})"
    );
}
