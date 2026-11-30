//! A resumed run's failure is not replayed: the runtime stops.
//!
//! A run that resumes after a restart continues from its provisional tail,
//! so a call of its committed rounds may already have run. When its dispatch
//! is refused before it ran, or it fails in a way the runtime replays for an
//! ordinary run, the run's inputs are not queued for another attempt: the
//! runtime stops with the run's tail kept, and the next start repairs the
//! run as interrupted.
//!
//! Two failures keep their own route, on which the failed-run realization
//! still hands the run's inputs back before they end: a failure that
//! requires the runtime's teardown (its unregister then ends them), and a
//! lost store fence (the store keeps them as last committed for the new
//! owner). The teardown pin below reads the end state only; no row here
//! reaches a lost fence.
//!
//! The session service answers a stop itself for a failure inside its own
//! apply. These rows are about the failures that reach the runtime loop as
//! ordinary apply failures: a surface executor's step ahead of that apply,
//! or an executor that fails the resumed run after it began.
//!
//! The rows reconstruct the restart as `waits_across_a_restart` does: the
//! first runtime is abandoned with its run open, and a fresh runtime
//! registers the session over the same store and resumes the same run. The
//! tail that makes the run resumable is stood by the rig, and no executor of
//! these rows writes a session document: where a row reads that tail after
//! the stop, it shows that the stop left it in the store, not that a real
//! round commit survived.
//!
//! Not rowed here: the loop takes the same stop when it fails a resumed
//! run's turn state before it calls the executor. No fixture makes that
//! step fail for a resumed run without a test hook in the loop.
use super::waits_across_a_restart::{
    Abandoned, Restarted, abandon_with_waiting_steers, restart_with_waiting_steers,
    settle_live_boundary_work,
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
/// dispatched again: the runtime stops, the run's input ends as stopped
/// instead of being queued for another attempt, and the tail still stands
/// once the stop has committed. RED before: the loop realized the failure as
/// a replay, queued the input again and dispatched it as a new ordinary run,
/// beside the first run's standing tail.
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
        settled_row(&restarted.store, &rig.session_id, &restarted.batch).await,
        stopped_row(),
        "the run's input ends with the stop: it is never queued for another attempt"
    );
    assert_eq!(
        standing_tail_run(&restarted.store, &rig.session_id).await,
        Some(restarted.crashed_run.clone()),
        "the stop's commit leaves the run's tail in the store"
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
    /// The request is refused with nothing applied: a failure whose typed
    /// reason is a refused reasoning effort level, which the machine records
    /// as a refused request.
    RequestRefused,
    /// The session is unavailable: a failure that requires the runtime's
    /// teardown.
    SessionUnavailable,
}

/// A refused reasoning effort level, the typed reason of a request refused
/// with nothing applied.
fn refused_reasoning_effort() -> meerkat_core::ReasoningEffortRefusal {
    serde_json::from_value(serde_json::json!({
        "requested": "max", "provider": "anthropic", "model": "claude-opus-4-5",
        "route": {"backend": "anthropic_api", "api": "messages"},
        "reason": "unsupported_level", "supported": ["low", "medium", "high"],
        "facts": "catalog",
    }))
    .expect("a reasoning effort refusal")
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
    /// The reason of each stop the runtime asked of this executor.
    stop_reasons: Arc<std::sync::Mutex<Vec<String>>>,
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
                ResumedDispatchAnswer::RequestRefused => {
                    let refusal = refused_reasoning_effort();
                    CoreExecutorError::apply_failed(
                        meerkat_core::lifecycle::core_executor::CoreApplyFailureCause::runtime_turn(
                            refusal.to_string(),
                        )
                        .with_reason(
                            meerkat_core::event::AgentErrorReason::ReasoningEffortRefused {
                                refusal: Box::new(refusal),
                            },
                        ),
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

    async fn stop_runtime_executor(&mut self, reason: String) -> Result<(), CoreExecutorError> {
        self.stop_reasons.lock().unwrap().push(reason);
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
    stop_reasons: Arc<std::sync::Mutex<Vec<String>>>,
    /// Kept so the fresh runtime stays in place while the row reads.
    _machine: Arc<MeerkatMachine>,
}

impl AnsweredRestart {
    /// Whether a stop the runtime asked of the executor carries the reason
    /// of the loop's stop of a resumed run's failure, which names the run.
    fn stopped_as_a_resumed_runs_failure(&self) -> bool {
        let prefix = format!("resumed run {} failed: ", self.crashed_run);
        self.stop_reasons
            .lock()
            .unwrap()
            .iter()
            .any(|reason| reason.starts_with(&prefix))
    }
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
    let stop_reasons = Arc::new(std::sync::Mutex::new(Vec::new()));
    machine
        .ensure_session_with_executor(
            session_id.clone(),
            Box::new(AnsweringExecutor {
                answer,
                dispatches: Arc::clone(&dispatches),
                stopped: Arc::clone(&stop),
                stop_reasons: Arc::clone(&stop_reasons),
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
        stop_reasons,
        _machine: machine,
    }
}

/// A resumed dispatch the executor refuses before anything ran is not
/// dispatched again either: the runtime stops with the reason of a resumed
/// run's failure, the run's input ends as stopped, and the tail still stands
/// once the stop has committed. `answer` is the refusal: a rejected
/// primitive, as a surface step ahead of the session service's apply
/// answers, or a request refused with nothing applied. RED before, for the
/// rejected primitive: the input was queued again and dispatched as a new
/// ordinary run. RED before, for the refused request: the runtime was kept,
/// with no stop, and the run's input ended as never executed beside the
/// standing tail.
async fn a_refused_resumed_dispatch_stops_the_runtime(
    store: Arc<dyn crate::store::RuntimeStore>,
    answer: ResumedDispatchAnswer,
) {
    let restart = restart_answering_the_resumed_dispatch(store, answer).await;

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
    assert!(
        restart.stopped_as_a_resumed_runs_failure(),
        "the stop is the loop's stop of a resumed run's failure: {:?}",
        restart.stop_reasons.lock().unwrap()
    );
    assert_eq!(
        settled_row(&restart.store, &restart.session_id, &restart.batch).await,
        stopped_row(),
        "the run's input ends with the stop: it is never queued for another attempt"
    );
    assert_eq!(
        standing_tail_run(&restart.store, &restart.session_id).await,
        Some(restart.crashed_run.clone()),
        "the stop's commit leaves the run's tail in the store"
    );
}

#[tokio::test]
async fn a_resumed_dispatch_refused_before_it_ran_is_not_dispatched_again_and_the_runtime_stops() {
    a_refused_resumed_dispatch_stops_the_runtime(
        Arc::new(crate::store::InMemoryRuntimeStore::new()),
        ResumedDispatchAnswer::RefusedBeforeItRan,
    )
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn sqlite_a_resumed_dispatch_refused_before_it_ran_is_not_dispatched_again_and_the_runtime_stops()
 {
    let directory = tempfile::tempdir().unwrap();
    a_refused_resumed_dispatch_stops_the_runtime(
        Arc::new(
            crate::store::SqliteRuntimeStore::new(directory.path().join("runtime.sqlite")).unwrap(),
        ),
        ResumedDispatchAnswer::RefusedBeforeItRan,
    )
    .await;
}

/// The refusal with nothing applied: see
/// [`a_refused_resumed_dispatch_stops_the_runtime`].
#[tokio::test]
async fn a_resumed_dispatch_refused_with_nothing_applied_is_not_dispatched_again_and_the_runtime_stops()
 {
    a_refused_resumed_dispatch_stops_the_runtime(
        Arc::new(crate::store::InMemoryRuntimeStore::new()),
        ResumedDispatchAnswer::RequestRefused,
    )
    .await;
}

/// An input queued behind a resumed run that fails ends with the runtime's
/// stop, as the run's own input does: it is not dispatched, and its stored
/// row ends as stopped. RED before: the runtime did not stop, and a second
/// dispatch carried the queued input.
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

/// PIN, green before and after: a resumed dispatch that fails with a
/// teardown-required failure (the session is unavailable) is not dispatched
/// again, its input ends as stopped, and the tail still stands once that has
/// committed. The teardown keeps its own route: the stop this executor is
/// asked for does not carry the reason of the loop's stop of a resumed run's
/// failure. The row reads the end state and that reason; it does not read
/// how the teardown's route realized the run before its stop.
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
    assert!(
        !restart.stopped_as_a_resumed_runs_failure(),
        "the teardown keeps its own route, not the stop of a resumed run's failure: {:?}",
        restart.stop_reasons.lock().unwrap()
    );
    assert_eq!(
        settled_row(&restart.store, &restart.session_id, &restart.batch).await,
        stopped_row(),
        "the run's input ends with the teardown's stop"
    );
    assert_eq!(
        standing_tail_run(&restart.store, &restart.session_id).await,
        Some(restart.crashed_run.clone()),
        "the teardown leaves the run's tail in the store"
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

/// The stop of a failed resumed run reached with one steer admitted before
/// the restart: the rig, the steer, and whether the executor stopped before
/// a second dispatch. With `joined`, the steer joined the resumed run at a
/// boundary before the run failed, after the run's last round commit.
async fn a_failed_resumed_run_beside_a_steer(joined: bool) -> (Restarted, InputId, bool) {
    let restarted = restart_with_waiting_steers(
        Arc::new(crate::store::InMemoryRuntimeStore::new()),
        &["admitted before the restart E"],
        true,
    )
    .await;
    let steer = restarted.waiting[0].clone();
    if joined {
        settle_live_boundary_work(&restarted.rig).await;
        restarted
            .rig
            .script
            .step_and_wait(RunnerStep::BoundaryThenToolCalls)
            .await;
        restarted.rig.wait_for_applied_durable(1).await;
    }
    restarted.rig.script.step(RunnerStep::FailKeepingImage);
    let stopped =
        executor_stopped_before_a_second_dispatch(&restarted.rig.script.runtime_stopped, || {
            restarted.rig.script.apply_calls.load(Ordering::SeqCst)
        })
        .await;
    (restarted, steer, stopped)
}

/// A steer that still waits for the resumed run's next boundary when the run
/// fails ends with the runtime's stop: it joins no boundary, starts no turn,
/// and its stored row ends as stopped. RED before: the runtime did not stop
/// and a second dispatch followed the failed run.
#[tokio::test]
async fn a_steer_waiting_on_a_failed_resumed_run_ends_stopped_with_it() {
    let (restarted, steer, stopped) = a_failed_resumed_run_beside_a_steer(false).await;
    let rig = &restarted.rig;

    assert_eq!(
        rig.script.primitives(),
        vec![vec![restarted.batch.clone()]],
        "nothing is dispatched after the resumed run"
    );
    assert!(
        rig.script.applied_durable().is_empty(),
        "the steer joined no boundary"
    );
    assert!(stopped, "the failure of a resumed run stops the executor");
    assert_eq!(
        settled_row(&restarted.store, &rig.session_id, &steer).await,
        stopped_row(),
        "the waiting steer ends with the stop"
    );
    assert_eq!(
        settled_row(&restarted.store, &rig.session_id, &restarted.batch).await,
        stopped_row(),
        "and so does the run's own input"
    );
}

/// A steer that joined the resumed run after the run's last round commit
/// ends with the runtime's stop too: it was applied at one boundary, starts
/// no turn of its own, and its stored row ends as stopped. RED before: the
/// runtime did not stop and a second dispatch followed the failed run.
#[tokio::test]
async fn a_steer_that_joined_a_failed_resumed_run_ends_stopped_with_it() {
    let (restarted, steer, stopped) = a_failed_resumed_run_beside_a_steer(true).await;
    let rig = &restarted.rig;

    assert_eq!(
        rig.script.applied_durable(),
        vec![steer.clone()],
        "the steer joined the resumed run at one boundary"
    );
    assert_eq!(
        rig.script.primitives(),
        vec![vec![restarted.batch.clone()]],
        "nothing is dispatched after the resumed run"
    );
    assert!(stopped, "the failure of a resumed run stops the executor");
    assert_eq!(
        settled_row(&restarted.store, &rig.session_id, &steer).await,
        stopped_row(),
        "the joined steer ends with the stop"
    );
    assert_eq!(
        settled_row(&restarted.store, &rig.session_id, &restarted.batch).await,
        stopped_row(),
        "and so does the run's own input"
    );
}

/// CONTROL, green before and after: a cancelled resumed run is settled as
/// cancelled, not stopped. Its input ends as cancelled, its tail is closed
/// in this process, and the runtime keeps serving: the next input runs as a
/// new run that carries only itself.
#[tokio::test]
async fn a_cancelled_resumed_run_is_settled_as_cancelled_and_the_runtime_keeps_serving() {
    let restarted = restart_with_waiting_steers(
        Arc::new(crate::store::InMemoryRuntimeStore::new()),
        &[],
        true,
    )
    .await;
    let rig = &restarted.rig;

    rig.script.step(RunnerStep::Cancel);

    assert_eq!(
        settled_row(&restarted.store, &rig.session_id, &restarted.batch).await,
        (InputLifecycleState::Abandoned, cancelled_terminal()),
        "the cancelled run's input ends as cancelled"
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        while standing_tail_run(&restarted.store, &rig.session_id)
            .await
            .is_some()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the cancelled run's tail is closed in this process");
    assert_next_run_carries_only_a_fresh_sentinel(rig).await;
    assert_eq!(
        scripted_dispatches(rig).len(),
        2,
        "the resumed run and the sentinel's run, nothing else"
    );
}

// ---------------------------------------------------------------------------
// The next start after the stop
// ---------------------------------------------------------------------------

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

/// The next start after a resumed run's failure stopped the runtime repairs
/// the run as interrupted, with its content kept. The stop ended the run's
/// input, so the tail is no continuable run: the durable-tail recovery
/// commits it with every row the run committed and the interrupted notice,
/// and the tail leaves the store. A fresh runtime over that store then marks
/// no run resumable and dispatches nothing: the run's input stays ended and
/// never runs again.
async fn the_next_start_repairs_the_stopped_run_as_interrupted(
    store: Arc<dyn crate::store::RuntimeStore>,
) -> NextStart {
    let restarted = restart_with_waiting_steers(Arc::clone(&store), &[], true).await;
    let session_id = restarted.rig.session_id.clone();
    let batch = restarted.batch.clone();
    restarted.rig.script.step(RunnerStep::FailKeepingImage);
    assert!(
        executor_stopped_before_a_second_dispatch(&restarted.rig.script.runtime_stopped, || {
            restarted.rig.script.apply_calls.load(Ordering::SeqCst)
        })
        .await,
        "the failure of a resumed run stops the executor"
    );
    assert_eq!(
        settled_row(&store, &session_id, &batch).await,
        stopped_row(),
        "the stop ends the run's input"
    );
    // The stopped runtime is brought to rest before the next start, as when
    // its surface unregisters the session after the stop: its teardown still
    // writes after the stop's commit, and a start in another runtime that
    // raced those writes would not be what a restart meets.
    restarted
        .rig
        .adapter
        .unregister_session(&session_id)
        .await
        .expect("the stopped runtime unregisters");
    assert_eq!(
        settled_row(&store, &session_id, &batch).await,
        stopped_row(),
        "the unregister leaves the run's input as the stop ended it"
    );
    let kept_rows = standing_tail_rows(&store, &session_id).await;
    // The stopped runtime is never driven again, as when its process ends.
    std::mem::forget(restarted);

    // The next start registers the session first: its registration replaces
    // the stopped runtime's row, which the recovery reads as not quiescent.
    let next = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let _bindings = next
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare generated runtime bindings");
    assert_eq!(
        next.resumable_run_id(&session_id).await,
        None,
        "the next start marks no run resumable"
    );

    let recovered = match crate::recovery::recover_durable_tail(store.as_ref(), &session_id)
        .await
        .expect("the kept tail recovers")
    {
        crate::recovery::DurableTailRecoveryOutcome::Committed {
            disposition,
            recovered,
            ..
        } => {
            assert_eq!(
                disposition,
                crate::meerkat_machine::dsl::DurableTailRecoveryDisposition::RepairAndCommitInterrupted,
                "the run is repaired as interrupted"
            );
            recovered
        }
        crate::recovery::DurableTailRecoveryOutcome::AlreadyAligned { .. } => {
            panic!("the kept tail must be committed, not found aligned")
        }
        crate::recovery::DurableTailRecoveryOutcome::Held => {
            panic!("the kept tail must be committed, not held")
        }
        crate::recovery::DurableTailRecoveryOutcome::Refused => {
            panic!("the kept tail must be committed, not refused")
        }
        crate::recovery::DurableTailRecoveryOutcome::Continue { .. } => {
            panic!("a run whose input the stop ended must not continue")
        }
    };
    let messages = recovered.messages();
    assert_eq!(
        &messages[..kept_rows.len()],
        kept_rows.as_slice(),
        "every row the run committed is kept"
    );
    assert_eq!(
        messages.len(),
        kept_rows.len() + 1,
        "the repair appends one row"
    );
    assert!(
        matches!(
            messages.last(),
            Some(meerkat_core::types::Message::SystemNotice(_))
        ),
        "the interrupted notice closes the run: {:?}",
        messages.last()
    );
    assert_eq!(
        standing_tail_run(&store, &session_id).await,
        None,
        "the repair consumes the tail"
    );

    let dispatches = Arc::new(std::sync::Mutex::new(Vec::new()));
    next.ensure_session_with_executor(
        session_id.clone(),
        Box::new(AnsweringExecutor {
            answer: ResumedDispatchAnswer::RefusedBeforeItRan,
            dispatches: Arc::clone(&dispatches),
            stopped: Arc::new(Notify::new()),
            stop_reasons: Arc::new(std::sync::Mutex::new(Vec::new())),
        }),
    )
    .await
    .expect("install the next start's executor");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        dispatches.lock().unwrap().clone(),
        Vec::<Dispatch>::new(),
        "the next start dispatches nothing: the run's input never runs again"
    );
    assert_eq!(
        settled_row(&store, &session_id, &batch).await,
        stopped_row(),
        "the run's input stays ended as stopped"
    );
    NextStart {
        store,
        machine: next,
        session_id,
        stopped_input: batch,
        dispatches,
    }
}

/// The fresh runtime of a next start, after it repaired the stopped run.
struct NextStart {
    store: Arc<dyn crate::store::RuntimeStore>,
    machine: Arc<MeerkatMachine>,
    session_id: SessionId,
    /// The input of the run the earlier runtime's stop ended.
    stopped_input: InputId,
    dispatches: Arc<std::sync::Mutex<Vec<Dispatch>>>,
}

#[tokio::test]
async fn the_next_start_after_a_failed_resumed_run_repairs_it_as_interrupted() {
    the_next_start_repairs_the_stopped_run_as_interrupted(Arc::new(
        crate::store::InMemoryRuntimeStore::new(),
    ))
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn sqlite_the_next_start_after_a_failed_resumed_run_repairs_it_as_interrupted() {
    let directory = tempfile::tempdir().unwrap();
    the_next_start_repairs_the_stopped_run_as_interrupted(Arc::new(
        crate::store::SqliteRuntimeStore::new(directory.path().join("runtime.sqlite")).unwrap(),
    ))
    .await;
}

/// Safe later use after the next start: an input admitted to the fresh
/// runtime, once it repaired the stopped run, runs once as a new ordinary
/// run that carries only itself, and completes. The input the stop ended is
/// still not dispatched and still reads as stopped, and no tail stands. The
/// executors of these rows have no model behind them: the row reads what is
/// dispatched and stored, not a session's turn over the repaired transcript.
async fn a_later_input_runs_once_after_the_next_start(store: Arc<dyn crate::store::RuntimeStore>) {
    let start = the_next_start_repairs_the_stopped_run_as_interrupted(store).await;
    let later = queued_prompt("admitted after the next start");
    let later_id = later.id().clone();
    let (outcome, _completion) = start
        .machine
        .accept_input_with_completion(&start.session_id, later)
        .await
        .expect("the fresh runtime admits the later input");
    assert!(outcome.is_accepted());

    assert_eq!(
        settled_row(&start.store, &start.session_id, &later_id).await,
        (
            InputLifecycleState::Consumed,
            Some(crate::input_state::InputTerminalOutcome::Consumed),
        ),
        "the later input runs and is consumed"
    );
    let dispatches = start.dispatches.lock().unwrap().clone();
    assert_eq!(
        dispatches
            .iter()
            .map(|(_, kind, inputs)| (*kind, inputs.clone()))
            .collect::<Vec<_>>(),
        vec![(
            Some(RuntimeExecutionKind::ContentTurn),
            vec![later_id.clone()]
        )],
        "one ordinary run, carrying only the later input"
    );
    assert_eq!(
        settled_row(&start.store, &start.session_id, &start.stopped_input).await,
        stopped_row(),
        "the input the stop ended stays ended"
    );
    assert_eq!(
        standing_tail_run(&start.store, &start.session_id).await,
        None,
        "no tail stands after the later run"
    );
}

#[tokio::test]
async fn a_later_input_after_the_next_start_runs_once_as_a_new_run() {
    a_later_input_runs_once_after_the_next_start(Arc::new(
        crate::store::InMemoryRuntimeStore::new(),
    ))
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn sqlite_a_later_input_after_the_next_start_runs_once_as_a_new_run() {
    let directory = tempfile::tempdir().unwrap();
    a_later_input_runs_once_after_the_next_start(Arc::new(
        crate::store::SqliteRuntimeStore::new(directory.path().join("runtime.sqlite")).unwrap(),
    ))
    .await;
}

/// NEGATIVE CASE, apart from work admitted before the stop: an input offered
/// to the runtime only after it stopped is not admitted and not run. The
/// admission is refused with the typed `NotReady { state: Stopped }`, no
/// row is stored for the input, nothing is dispatched, and the stopped run's
/// tail still stands for the next start. RED before: the runtime did not
/// stop.
#[tokio::test]
async fn an_input_admitted_to_the_stopped_runtime_is_not_run() {
    let restarted = restart_with_waiting_steers(
        Arc::new(crate::store::InMemoryRuntimeStore::new()),
        &[],
        true,
    )
    .await;
    let rig = &restarted.rig;
    rig.script.step(RunnerStep::FailKeepingImage);
    assert!(
        executor_stopped_before_a_second_dispatch(&rig.script.runtime_stopped, || {
            rig.script.apply_calls.load(Ordering::SeqCst)
        })
        .await,
        "the failure of a resumed run stops the executor"
    );
    assert_eq!(
        settled_row(&restarted.store, &rig.session_id, &restarted.batch).await,
        stopped_row(),
        "the stop ends the run's input"
    );

    let late = queued_prompt("admitted after the runtime stopped");
    let late_id = late.id().clone();
    let admitted = tokio::time::timeout(
        Duration::from_secs(5),
        rig.adapter
            .accept_input_with_completion(&rig.session_id, late),
    )
    .await
    .expect("the stopped runtime answers the admission");
    assert!(
        matches!(
            admitted,
            Err(RuntimeDriverError::NotReady {
                state: crate::runtime_state::RuntimeState::Stopped
            })
        ),
        "the stopped runtime refuses the admission as not ready: {:?}",
        admitted.map(|(outcome, _)| outcome.is_accepted())
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        rig.script.primitives(),
        vec![vec![restarted.batch.clone()]],
        "nothing is dispatched after the resumed run"
    );
    assert!(
        restarted
            .store
            .load_input_state(
                &MeerkatMachine::logical_runtime_id(&rig.session_id),
                &late_id
            )
            .await
            .expect("the refused input's row reads")
            .is_none(),
        "the refused input has no stored row"
    );
    assert_eq!(
        standing_tail_run(&restarted.store, &rig.session_id).await,
        Some(restarted.crashed_run.clone()),
        "the stopped run's tail still stands"
    );
}
