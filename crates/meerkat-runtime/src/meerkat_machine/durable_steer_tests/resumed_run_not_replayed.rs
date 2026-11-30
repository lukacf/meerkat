//! A resumed run never replays its inputs.
//!
//! A run that resumes after a restart continues from its provisional tail,
//! so a call of its committed rounds may already have run. When its dispatch
//! is refused before it ran, or it fails in a way the runtime replays for an
//! ordinary run, the run's inputs are never queued for another attempt: the
//! runtime stops with the run's round commits kept, and the next start
//! repairs the run as interrupted.
//!
//! The session service answers a stop itself for a failure inside its own
//! apply. These rows are about the failures that reach the runtime loop as
//! ordinary apply failures: a surface executor's step ahead of that apply,
//! or an executor that fails the resumed run after it began.
//!
//! The rows reconstruct the restart as `waits_across_a_restart` does: the
//! first runtime is abandoned with its run open, and a fresh runtime
//! registers the session over the same store and resumes the same run.
use super::waits_across_a_restart::{
    Abandoned, Restarted, abandon_with_waiting_steers, restart_with_waiting_steers,
};
use super::*;

use meerkat_core::lifecycle::RuntimeExecutionKind;

/// The row a runtime stop leaves for an input it ended.
fn stopped_row() -> (
    InputLifecycleState,
    Option<crate::input_state::InputTerminalOutcome>,
) {
    (
        InputLifecycleState::Abandoned,
        Some(crate::input_state::InputTerminalOutcome::Abandoned {
            reason: crate::input_state::InputAbandonReason::Stopped,
        }),
    )
}

/// The stored phase and terminal of `input_id`, read from the store itself
/// (a stopped runtime no longer answers for its inputs) once the row holds a
/// terminal: the executor's stop hook runs before the stop commits what it
/// ends. A row that holds none within the bound is returned as it stands.
async fn settled_row(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
    input_id: &InputId,
) -> (
    InputLifecycleState,
    Option<crate::input_state::InputTerminalOutcome>,
) {
    let runtime_id = MeerkatMachine::logical_runtime_id(session_id);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let stored = store
            .load_input_state(&runtime_id, input_id)
            .await
            .expect("the input's stored row reads")
            .expect("the input keeps a stored row");
        if stored.seed.terminal_outcome.is_some() || tokio::time::Instant::now() >= deadline {
            return (stored.seed.phase, stored.seed.terminal_outcome);
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// The run whose provisional tail the store holds for the session.
async fn standing_tail_run(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
) -> Option<RunId> {
    store
        .load_whole_blob_provisional_tail(&MeerkatMachine::logical_runtime_id(session_id))
        .await
        .expect("the provisional tail reads")
        .map(|tail| tail.authority().run_id().clone())
}

/// Wait, bounded, for what follows the failure of a resumed dispatch: the
/// executor's stop, or a second dispatch. `true` when the executor stopped.
async fn executor_stopped_before_a_second_dispatch(
    stopped: &Notify,
    dispatches: impl Fn() -> usize,
) -> bool {
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::select! {
            () = stopped.notified() => true,
            () = async {
                while dispatches() < 2 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            } => false,
        }
    })
    .await
    .unwrap_or(false)
}

/// The runs the scripted runner was asked to apply, each with the kind its
/// primitive carried and its inputs.
fn scripted_dispatches(
    rig: &DurableSteerRig,
) -> Vec<(RunId, Option<RuntimeExecutionKind>, Vec<InputId>)> {
    let runs = rig.script.applied_runs.lock().unwrap().clone();
    runs.into_iter()
        .zip(rig.script.primitive_metadata())
        .map(|(run_id, (inputs, metadata))| {
            (
                run_id,
                metadata.and_then(|metadata| metadata.execution_kind),
                inputs,
            )
        })
        .collect()
}

/// A resumed run that fails as an ordinary run's turn fails (the executor
/// answers a runtime-turn apply failure after the run began) is not
/// dispatched again: the runtime stops, the run's round commits stay in the
/// store, and the run's input ends as stopped instead of being queued for
/// another attempt. RED before: the loop realized the failure as a replay,
/// queued the input again and dispatched it as a new ordinary run, beside
/// the first run's standing tail.
async fn a_failed_resumed_run_stops_the_runtime(store: Arc<dyn crate::store::RuntimeStore>) {
    let restarted = restart_with_waiting_steers(store, &[], true).await;
    let rig = &restarted.rig;

    rig.script.step(RunnerStep::FailKeepingImage);
    let stopped = executor_stopped_before_a_second_dispatch(&rig.script.runtime_stopped, || {
        rig.script.apply_calls.load(Ordering::SeqCst)
    })
    .await;

    assert_eq!(
        scripted_dispatches(rig),
        vec![(
            restarted.crashed_run.clone(),
            Some(RuntimeExecutionKind::ResumeRun),
            vec![restarted.batch.clone()],
        )],
        "the resumed run is dispatched once, and its input is never dispatched as another run"
    );
    assert!(stopped, "the failure of a resumed run stops the executor");
    assert_eq!(
        standing_tail_run(&restarted.store, &rig.session_id).await,
        Some(restarted.crashed_run.clone()),
        "the resumed run's round commits are kept"
    );
    assert_eq!(
        settled_row(&restarted.store, &rig.session_id, &restarted.batch).await,
        stopped_row(),
        "the run's input ends with the stop: it is never queued for another attempt"
    );
}

#[tokio::test]
async fn a_resumed_run_that_fails_is_not_dispatched_again_and_the_runtime_stops() {
    a_failed_resumed_run_stops_the_runtime(Arc::new(crate::store::InMemoryRuntimeStore::new()))
        .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn sqlite_a_resumed_run_that_fails_is_not_dispatched_again_and_the_runtime_stops() {
    let directory = tempfile::tempdir().unwrap();
    a_failed_resumed_run_stops_the_runtime(Arc::new(
        crate::store::SqliteRuntimeStore::new(directory.path().join("runtime.sqlite")).unwrap(),
    ))
    .await;
}

/// How [`AnsweringExecutor`] answers a dispatch stamped `ResumeRun`.
#[derive(Debug, Clone, Copy)]
enum ResumedDispatchAnswer {
    /// Refused before anything ran, as a surface executor's step ahead of
    /// the session service's apply refuses a primitive.
    RefusedBeforeItRan,
    /// The session is unavailable: a failure that requires the runtime's
    /// teardown.
    SessionUnavailable,
}

/// One dispatch an [`AnsweringExecutor`] received.
type Dispatch = (RunId, Option<RuntimeExecutionKind>, Vec<InputId>);

/// Answers every dispatch stamped `ResumeRun` with `answer` before it runs
/// anything, and completes any other run, so an input dispatched again as an
/// ordinary run would be seen applied.
struct AnsweringExecutor {
    answer: ResumedDispatchAnswer,
    dispatches: Arc<std::sync::Mutex<Vec<Dispatch>>>,
    stopped: Arc<Notify>,
}

#[async_trait::async_trait]
impl CoreExecutor for AnsweringExecutor {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        let kind = primitive
            .turn_metadata()
            .and_then(|metadata| metadata.execution_kind);
        let inputs = primitive.contributing_input_ids().to_vec();
        self.dispatches
            .lock()
            .unwrap()
            .push((run_id.clone(), kind, inputs.clone()));
        if kind == Some(RuntimeExecutionKind::ResumeRun) {
            return Err(match self.answer {
                ResumedDispatchAnswer::RefusedBeforeItRan => {
                    CoreExecutorError::apply_failed_primitive_rejected(
                        "the resumed dispatch is refused before it runs",
                    )
                }
                ResumedDispatchAnswer::SessionUnavailable => {
                    CoreExecutorError::session_unavailable_requires_teardown(
                        "the session is unavailable to the resumed dispatch",
                    )
                }
            });
        }
        Ok(CoreApplyOutput::with_untyped_snapshot(
            RunBoundaryReceiptDraft {
                run_id,
                boundary: primitive.apply_boundary(),
                contributing_input_ids: inputs,
                conversation_digest: None,
                message_count: 0,
            },
            None,
            None,
        ))
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        self.stopped.notify_one();
        Ok(())
    }
}

/// A restart whose fresh runtime serves the session with an
/// [`AnsweringExecutor`].
struct AnsweredRestart {
    store: Arc<dyn crate::store::RuntimeStore>,
    session_id: SessionId,
    batch: InputId,
    crashed_run: RunId,
    dispatches: Arc<std::sync::Mutex<Vec<Dispatch>>>,
    /// Whether the executor's stop hook ran before a second dispatch.
    stopped: bool,
    /// Kept so the fresh runtime stays in place while the row reads.
    _machine: Arc<MeerkatMachine>,
}

/// A persistent run with a round commit is abandoned with its process, a
/// fresh runtime registers the session over the same store, and its executor
/// answers the resumed dispatch with `answer`. Returns once the executor
/// stopped or a second dispatch arrived.
async fn restart_answering_the_resumed_dispatch(
    store: Arc<dyn crate::store::RuntimeStore>,
    answer: ResumedDispatchAnswer,
) -> AnsweredRestart {
    let Abandoned {
        session_id,
        batch,
        crashed_run,
        ..
    } = abandon_with_waiting_steers(&store, &[], true).await;
    let machine = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let _bindings = machine
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare generated runtime bindings");
    let dispatches = Arc::new(std::sync::Mutex::new(Vec::new()));
    let stop = Arc::new(Notify::new());
    machine
        .ensure_session_with_executor(
            session_id.clone(),
            Box::new(AnsweringExecutor {
                answer,
                dispatches: Arc::clone(&dispatches),
                stopped: Arc::clone(&stop),
            }),
        )
        .await
        .expect("install the answering executor");
    let stopped =
        executor_stopped_before_a_second_dispatch(&stop, || dispatches.lock().unwrap().len()).await;
    AnsweredRestart {
        store,
        session_id,
        batch,
        crashed_run,
        dispatches,
        stopped,
        _machine: machine,
    }
}

/// A resumed dispatch refused before it ran (the executor answers a rejected
/// primitive without running anything, as a surface step ahead of the
/// session service's apply does) is not dispatched again either: the runtime
/// stops, the run's round commits stay in the store, and the run's input
/// ends as stopped. RED before: the input was queued again and dispatched as
/// a new ordinary run.
async fn a_refused_resumed_dispatch_stops_the_runtime(store: Arc<dyn crate::store::RuntimeStore>) {
    let restart =
        restart_answering_the_resumed_dispatch(store, ResumedDispatchAnswer::RefusedBeforeItRan)
            .await;

    assert_eq!(
        restart.dispatches.lock().unwrap().clone(),
        vec![(
            restart.crashed_run.clone(),
            Some(RuntimeExecutionKind::ResumeRun),
            vec![restart.batch.clone()],
        )],
        "the refused resumed run is dispatched once, and its input is never dispatched as \
         another run"
    );
    assert!(
        restart.stopped,
        "a refused resumed dispatch stops the executor"
    );
    assert_eq!(
        standing_tail_run(&restart.store, &restart.session_id).await,
        Some(restart.crashed_run.clone()),
        "the resumed run's round commits are kept"
    );
    assert_eq!(
        settled_row(&restart.store, &restart.session_id, &restart.batch).await,
        stopped_row(),
        "the run's input ends with the stop: it is never queued for another attempt"
    );
}

#[tokio::test]
async fn a_resumed_dispatch_refused_before_it_ran_is_not_dispatched_again_and_the_runtime_stops() {
    a_refused_resumed_dispatch_stops_the_runtime(Arc::new(
        crate::store::InMemoryRuntimeStore::new(),
    ))
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn sqlite_a_resumed_dispatch_refused_before_it_ran_is_not_dispatched_again_and_the_runtime_stops()
 {
    let directory = tempfile::tempdir().unwrap();
    a_refused_resumed_dispatch_stops_the_runtime(Arc::new(
        crate::store::SqliteRuntimeStore::new(directory.path().join("runtime.sqlite")).unwrap(),
    ))
    .await;
}

/// An input queued behind a resumed run that fails ends with the runtime's
/// stop, as the run's own input does: it is not dispatched, and its caller
/// submits it again. RED before: the runtime did not stop; the failed run's
/// input was dispatched again and the queued input ran after it.
#[tokio::test]
async fn an_input_queued_behind_a_failed_resumed_run_ends_stopped_with_it() {
    let restarted = restart_with_waiting_steers(
        Arc::new(crate::store::InMemoryRuntimeStore::new()),
        &[],
        true,
    )
    .await;
    let rig = &restarted.rig;
    let behind = queued_prompt("queued behind the resumed run");
    let behind_id = behind.id().clone();
    rig.admit(behind).await;

    rig.script.step(RunnerStep::FailKeepingImage);
    let stopped = executor_stopped_before_a_second_dispatch(&rig.script.runtime_stopped, || {
        rig.script.apply_calls.load(Ordering::SeqCst)
    })
    .await;

    assert_eq!(
        rig.script.primitives(),
        vec![vec![restarted.batch.clone()]],
        "nothing is dispatched after the resumed run"
    );
    assert!(stopped, "the failure of a resumed run stops the executor");
    assert_eq!(
        settled_row(&restarted.store, &rig.session_id, &behind_id).await,
        stopped_row(),
        "the input queued behind the run ends with the stop"
    );
    assert_eq!(
        settled_row(&restarted.store, &rig.session_id, &restarted.batch).await,
        stopped_row(),
        "and so does the run's own input"
    );
}

/// A resumed dispatch that fails with a teardown-required failure (the
/// session is unavailable) keeps the teardown's own route. Its end is the
/// same for the run: the run is not dispatched again, its round commits stay
/// in the store, and its input ends as stopped.
#[tokio::test]
async fn a_resumed_dispatch_that_requires_teardown_is_not_dispatched_again() {
    let restart = restart_answering_the_resumed_dispatch(
        Arc::new(crate::store::InMemoryRuntimeStore::new()),
        ResumedDispatchAnswer::SessionUnavailable,
    )
    .await;

    assert_eq!(
        restart.dispatches.lock().unwrap().clone(),
        vec![(
            restart.crashed_run.clone(),
            Some(RuntimeExecutionKind::ResumeRun),
            vec![restart.batch.clone()],
        )],
        "the resumed run is dispatched once, and its input is never dispatched as another run"
    );
    assert!(restart.stopped, "the teardown stops the executor");
    assert_eq!(
        standing_tail_run(&restart.store, &restart.session_id).await,
        Some(restart.crashed_run.clone()),
        "the resumed run's round commits are kept"
    );
    assert_eq!(
        settled_row(&restart.store, &restart.session_id, &restart.batch).await,
        stopped_row(),
        "the run's input ends with the teardown's stop"
    );
}

/// CONTROL: an ordinary run keeps its replay. The restart finds no round
/// commit of the crashed run, so its input runs again as a new run; when
/// that run fails the same way, the input is queued again and dispatched
/// once more, as before, and then completes.
#[tokio::test]
async fn an_ordinary_run_that_fails_is_still_replayed() {
    let restarted = restart_with_waiting_steers(
        Arc::new(crate::store::InMemoryRuntimeStore::new()),
        &[],
        false,
    )
    .await;
    let rig = &restarted.rig;

    rig.script.step(RunnerStep::FailKeepingImage);
    rig.wait_for_apply_calls(2).await;

    let dispatches = scripted_dispatches(rig);
    assert_eq!(
        dispatches
            .iter()
            .map(|(_, _, inputs)| inputs.clone())
            .collect::<Vec<_>>(),
        vec![vec![restarted.batch.clone()], vec![restarted.batch.clone()]],
        "the failed ordinary run's input is dispatched again"
    );
    for (run_id, kind, _) in &dispatches {
        assert_ne!(
            run_id, &restarted.crashed_run,
            "a run without a round commit starts again as a new run"
        );
        assert_ne!(
            *kind,
            Some(RuntimeExecutionKind::ResumeRun),
            "an ordinary run is never dispatched as a resumed run"
        );
    }
    assert_ne!(dispatches[0].0, dispatches[1].0, "the replay is a new run");
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&restarted.batch, InputLifecycleState::Consumed)
        .await;
}
