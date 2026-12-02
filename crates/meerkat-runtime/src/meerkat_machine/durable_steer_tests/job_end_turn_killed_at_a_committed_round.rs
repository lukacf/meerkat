//! A job-end turn killed at a committed round, and the work queued behind
//! it.
//!
//! A background job's end gives the agent that started it a turn of its own:
//! a continuation the runtime builds, admitted as a queued content turn. That
//! continuation is ephemeral, so a restart discards it; the job's end is told
//! after the restart by the shell's own notice.
//!
//! The process dies while that turn's run holds a round commit: the store
//! keeps the run's provisional tail, whose run cursor binds the one
//! continuation, the continuation's row as applied to that run, and one
//! durable prompt queued behind it. A new process registers the session and
//! recovers it. Recovery discards the continuation, the run's only input, so
//! nothing is left to continue the run with. The run must then be settled:
//! not marked resumable, its tail closed as an interrupted run's with its
//! rows kept, and the queued prompt dequeued and run as a turn of its own.
//!
//! The tail and the applied row are stood by the rig, as in the neighbouring
//! restart rows: the scripted runner commits no session document, and it has
//! no session service, so the row calls the session's tail recovery itself
//! where a start calls it. The first dispatch, the registration, both
//! recoveries and the loop are the runtime's own.

use super::*;

use meerkat_core::lifecycle::RuntimeExecutionKind;

/// The continuation a job's end gives its starting agent, as its producer
/// builds it.
pub(super) fn job_end_turn() -> Input {
    Input::Continuation(crate::input::ContinuationInput::starter_job_ended(
        meerkat_core::types::SystemNoticeMessage::persisted_background_job(
            "shell",
            "job-1",
            meerkat_core::event::BackgroundJobTerminalStatus::Completed,
            "exit code 0".to_string(),
        ),
        Vec::new(),
    ))
}

/// One dispatch an executor received: the kind its primitive carried and its
/// inputs.
type Dispatch = (Option<RuntimeExecutionKind>, Vec<InputId>);

/// The dispatches the scripted runner was asked to apply.
pub(super) fn dispatches(rig: &DurableSteerRig) -> Vec<Dispatch> {
    rig.script
        .primitive_metadata()
        .into_iter()
        .map(|(inputs, metadata)| {
            (
                metadata.and_then(|metadata| metadata.execution_kind),
                inputs,
            )
        })
        .collect()
}

/// The run whose provisional tail the store holds for the session.
pub(super) async fn standing_tail_run(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
) -> Option<RunId> {
    store
        .load_whole_blob_provisional_tail(&MeerkatMachine::logical_runtime_id(session_id))
        .await
        .expect("the provisional tail reads")
        .map(|tail| tail.authority().run_id().clone())
}

/// The rows of the provisional tail the store holds for the session.
async fn standing_tail_rows(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
) -> Vec<meerkat_core::types::Message> {
    let tail = store
        .load_whole_blob_provisional_tail(&MeerkatMachine::logical_runtime_id(session_id))
        .await
        .expect("the provisional tail reads")
        .expect("the run's tail stands");
    meerkat_core::Session::decode_whole_blob_document(tail.candidate_bytes())
        .expect("the tail's document decodes")
        .session()
        .messages()
        .to_vec()
}

/// The rows of the session's committed document.
async fn committed_rows(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
) -> Vec<meerkat_core::types::Message> {
    store
        .load_committed_whole_blob_snapshot(&MeerkatMachine::logical_runtime_id(session_id))
        .await
        .expect("the committed document reads")
        .expect("the session has a committed document")
        .session()
        .messages()
        .to_vec()
}

/// What the new process holds of the killed run once its recovery is done
/// and its loop has had a bound to start the queued work.
#[derive(Debug, PartialEq, Eq)]
struct AfterTheRestart {
    /// The run the registration keeps marked as resumable, if any.
    resumable_run: Option<RunId>,
    /// Whether the driver still tracks the job-end continuation.
    job_end_in_the_driver: bool,
    /// Whether the store still holds the job-end continuation's row.
    job_end_row_in_the_store: bool,
    /// Whether the start's tail recovery closed the run's tail as an
    /// interrupted run's.
    closed_as_interrupted: bool,
    /// The run whose provisional tail still stands, if any.
    standing_tail: Option<RunId>,
    /// What the executor was asked to run.
    dispatched: Vec<Dispatch>,
}

#[tokio::test]
async fn a_job_end_turn_killed_at_a_committed_round_is_closed_and_the_queued_prompt_runs() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let crashed = DurableSteerRig::persistent(Arc::clone(&store)).await;
    let session_id = crashed.session_id.clone();
    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);

    // The job's end gets its turn: the continuation is admitted and starts a
    // content turn of its own.
    let job_end = job_end_turn();
    let job_end_id = job_end.id().clone();
    crashed.admit(job_end).await;
    tokio::time::timeout(
        Duration::from_secs(5),
        crashed.script.apply_started.notified(),
    )
    .await
    .expect("the job-end turn starts");
    assert_eq!(
        dispatches(&crashed),
        vec![(
            Some(RuntimeExecutionKind::ContentTurn),
            vec![job_end_id.clone()]
        )],
        "the job's end starts a content turn of its own"
    );
    let crashed_run = crashed
        .script
        .active_run
        .lock()
        .unwrap()
        .clone()
        .expect("active run");

    // What the turn's round commit leaves: the continuation's row applied to
    // the run, and the run's provisional tail whose cursor binds it.
    let mut row = store
        .load_input_state(&runtime_id, &job_end_id)
        .await
        .expect("load the job-end turn's row")
        .expect("the persistent driver stored the job-end turn's row");
    assert_eq!(
        row.state.durability,
        Some(crate::input::InputDurability::Ephemeral),
        "the job-end continuation is ephemeral, as its producer builds it"
    );
    row.seed.phase = InputLifecycleState::Applied;
    row.seed.last_run_id = Some(crashed_run.clone());
    store
        .persist_input_state(
            &runtime_id,
            &crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(row)
                .expect("an applied row bound to the run"),
        )
        .await
        .expect("stand the job-end turn's row as applied by the run");
    super::next_request_recovery::observed_today::stand_continuable_run_tail(
        &store,
        &session_id,
        &crashed_run,
        std::slice::from_ref(&job_end_id),
    )
    .await;
    let kept_rows = standing_tail_rows(&store, &session_id).await;

    // One durable prompt is queued behind the turn.
    let behind = queued_prompt("queued behind the job-end turn");
    let behind_id = behind.id().clone();
    crashed.admit(behind).await;
    assert_eq!(
        crashed.phase(&behind_id).await,
        Some(InputLifecycleState::Queued),
        "the prompt waits behind the job-end turn"
    );
    // The first runtime is never driven again, as when its process dies with
    // the run open.
    std::mem::forget(crashed);

    // A new process. Its registration recovers the session's inputs; the
    // session's own tail recovery then runs, called here as the session
    // service calls it at a start (the scripted runner has no session
    // service); then the loop.
    let next = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let _bindings = next
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare generated runtime bindings");
    let resumable_run = next.resumable_run_id(&session_id).await;
    let tail_recovery = crate::recovery::recover_durable_tail(store.as_ref(), &session_id)
        .await
        .expect("the start's tail recovery answers");
    let closed_as_interrupted = matches!(
        tail_recovery,
        crate::recovery::DurableTailRecoveryOutcome::Committed {
            disposition:
                crate::meerkat_machine::dsl::DurableTailRecoveryDisposition::RepairAndCommitInterrupted,
            ..
        }
    );
    let rig =
        DurableSteerRig::with_adapter_for_session(Arc::clone(&next), session_id.clone()).await;
    // The loop has a bound to start the queued prompt's turn. What it holds
    // then is read whether or not the turn started.
    let mut observable = rig.script.applies_observable.subscribe();
    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        observable.wait_for(|applies| *applies >= 1),
    )
    .await;
    let after = AfterTheRestart {
        resumable_run,
        job_end_in_the_driver: rig.stored(&job_end_id).await.is_some(),
        job_end_row_in_the_store: store
            .load_input_state(&runtime_id, &job_end_id)
            .await
            .expect("read the job-end turn's row")
            .is_some(),
        closed_as_interrupted,
        standing_tail: standing_tail_run(&store, &session_id).await,
        dispatched: dispatches(&rig),
    };
    assert_eq!(
        after,
        AfterTheRestart {
            resumable_run: None,
            job_end_in_the_driver: false,
            job_end_row_in_the_store: false,
            closed_as_interrupted: true,
            standing_tail: None,
            dispatched: vec![(
                Some(RuntimeExecutionKind::ContentTurn),
                vec![behind_id.clone()]
            )],
        },
        "recovery discards the job-end continuation, the killed run's only input, so the run is \
         settled: it is not marked resumable, the start's tail recovery closes its tail as an \
         interrupted run's, and the prompt queued behind it is dequeued and runs as a turn of \
         its own (the tail recovery answered {tail_recovery:?})"
    );

    // The tail is closed as an interrupted run's: every row the run
    // committed is kept, then one notice.
    let closed = committed_rows(&store, &session_id).await;
    assert_eq!(
        &closed[..kept_rows.len().min(closed.len())],
        kept_rows.as_slice(),
        "every row the killed run committed is kept"
    );
    assert_eq!(
        closed.len(),
        kept_rows.len() + 1,
        "the close appends one row: {closed:?}"
    );
    assert!(
        matches!(
            closed.last(),
            Some(meerkat_core::types::Message::SystemNotice(_))
        ),
        "the interrupted notice closes the run: {:?}",
        closed.last()
    );

    // The queued prompt's turn ends, and the runtime goes on serving: a
    // later prompt runs too, and no run is marked resumable at any point.
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&behind_id, InputLifecycleState::Consumed)
        .await;
    let later = queued_prompt("admitted after the restart");
    let later_id = later.id().clone();
    rig.admit(later).await;
    rig.wait_for_apply_calls(2).await;
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&later_id, InputLifecycleState::Consumed)
        .await;
    assert_eq!(
        (
            dispatches(&rig),
            rig.adapter.resumable_run_id(&rig.session_id).await,
        ),
        (
            vec![
                (
                    Some(RuntimeExecutionKind::ContentTurn),
                    vec![behind_id.clone()]
                ),
                (
                    Some(RuntimeExecutionKind::ContentTurn),
                    vec![later_id.clone()]
                ),
            ],
            None,
        ),
        "counted once a later prompt has ended: the queued prompt ran once, then the later one, \
         each alone; the job-end continuation was never dispatched after the restart"
    );
}
