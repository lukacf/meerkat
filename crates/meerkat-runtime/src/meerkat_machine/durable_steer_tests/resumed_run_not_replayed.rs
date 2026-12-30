//! A resumed run's failure is not replayed: the run is closed in the process.
//!
//! A run that resumes after a restart continues from its provisional tail,
//! so a call of its committed rounds may already have run. When its dispatch
//! is refused before it ran, or it fails in a way the runtime replays for an
//! ordinary run, the run's inputs are not queued for another attempt. The
//! loop settles the run where it stands: the run's inputs end with it in the
//! commit of its terminal, its tail is closed as an interrupted run with
//! every row it committed kept, and the runtime goes on serving. Work that is
//! not the run's own (an input queued behind it, a steer that waited for it,
//! a steer whose append the failed run discarded) runs once after it, and so
//! does an input admitted later.
//!
//! Where that closure cannot be proved the loop settles no more than it can
//! and asks for a reload, with nothing abandoned: the queued work stays as
//! the store holds it for the next start. Two rows reach that: a steer the
//! failed run's surviving image holds but its tail does not, and an input
//! beside the run that names another run, which keeps the tail held for
//! reconciliation.
//!
//! Routes that keep their own way, each with a row here: a failure that
//! requires the runtime's teardown (the executor stops and the tail stays
//! for the next start; when the executor's answer is that the session is
//! unavailable, the run and its input are kept for that start as a graceful
//! stop that requeues keeps them, and for an archived session the input
//! ends as stopped), a cancellation (settled as cancelled), and an
//! ordinary run of which nothing is committed (replayed).
//!
//! An ordinary run whose provisional tail holds committed work of the run
//! takes the settlement of a resumed run, for the same reason: a call of its
//! committed rounds may have run. The loop asks the store the one question
//! (`MeerkatMachine::run_tail_holds_committed_work`), which the session
//! service asks too before it would discard such a tail. Its section
//! holds its rows: the run closed in the process, an input queued behind it,
//! a steer its closing save holds, a steer its round commit does not list,
//! the steer kept in its image, the tail without a call, and the readings
//! of the question.
//!
//! The release of a run a restart marked resumable
//! (`MeerkatMachine::release_resumable_run`) asks the same question: a run
//! whose tail holds committed work is not released to an ordinary requeue,
//! which would discard that tail and begin the run's inputs again. The
//! closing section holds its rows: a call and its result, a staged call, and
//! the re-base.
//!
//! The session service hands a failure inside its own apply to the loop as
//! the run's own error and keeps the run's tail; no row here goes through
//! it. These rows are about the failures that reach the runtime loop as
//! ordinary apply failures: a surface executor's step ahead of that apply,
//! or an executor that fails the run after it began.
//!
//! The rows reconstruct the restart as `waits_across_a_restart` does: the
//! first runtime is abandoned with its run open, and a fresh runtime
//! registers the session over the same store and resumes the same run. The
//! tail that makes the run resumable is stood by the rig, and no executor of
//! these rows writes a session document: the rows the close keeps are the
//! rows of that stood tail, not a real round commit's.
//!
//! Not rowed here: the loop settles the run the same way when it fails a
//! resumed run's turn state before it calls the executor. No fixture makes
//! that step fail for a resumed run without a test hook in the loop.
//! Not rowed here either: an input of the run that a committed round had
//! already applied (the input of these rows is staged for the resumed
//! dispatch); the close's terminals being adopted, and failing to be (no
//! row has a steer in the tail's cursor); a tail the close leaves for a
//! cause other than the hold beside another run's input; and the answer of
//! a live waiter of the run's own input (the restart leaves it none). The
//! route of a lost store fence is untouched and keeps its own rows.
use super::waits_across_a_restart::{
    Abandoned, Restarted, abandon_with_waiting_steers, discard_the_stood_tail_of, restart_over,
    restart_with_waiting_steers, settle_live_boundary_work,
};
use super::*;

use meerkat_core::lifecycle::RuntimeExecutionKind;

/// A stored phase and terminal.
type StoredEnd = (
    InputLifecycleState,
    Option<crate::input_state::InputTerminalOutcome>,
);

/// The row the settlement of a failed resumed run leaves for the run's own
/// input, read from the serialized form a reader of the stored row meets:
/// abandoned with the reason `resumed_run_failed`. The run's committed
/// rounds hold the input's content and may have carried it out, so the
/// reason says neither that it ran nor that it did not; the input is never
/// queued again.
fn ended_with_the_run_row() -> StoredEnd {
    let terminal = serde_json::from_value(serde_json::json!({
        "outcome_type": "abandoned",
        "reason": "resumed_run_failed",
    }))
    .expect("`resumed_run_failed` is a stored reason this binary reads");
    (InputLifecycleState::Abandoned, Some(terminal))
}

/// A later input, admitted now, runs as a run of its own and is consumed.
/// Its end is the later fact at which a row counts what was dispatched: a
/// dispatch owed before it would have been taken before it.
async fn a_later_input_runs(rig: &DurableSteerRig) -> InputId {
    let applied_before = rig.script.apply_calls.load(Ordering::SeqCst);
    let later = queued_prompt("admitted later");
    let later_id = later.id().clone();
    rig.admit(later).await;
    rig.wait_for_apply_calls(applied_before + 1).await;
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&later_id, InputLifecycleState::Consumed)
        .await;
    later_id
}

/// The durability health of the rig's current registration, read through
/// its own driver.
async fn registration_health(
    rig: &DurableSteerRig,
) -> crate::meerkat_machine::DurabilityHealthHandle {
    let driver = {
        let sessions = rig.adapter.sessions.read().await;
        Arc::clone(
            &sessions
                .get(&rig.session_id)
                .expect("registered session")
                .driver,
        )
    };
    let entry = driver.lock().await;
    entry
        .durability_health_handle()
        .expect("a persistent registration has a durability health")
}

/// Wait, bounded, until the rig's registration is marked for a reload, and
/// return the operation that asked for it. `None` when it stays ready.
async fn reload_asked_by(rig: &DurableSteerRig) -> Option<String> {
    let health = registration_health(rig).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Err(required) = health.require_ready() {
            return Some(required.operation().to_string());
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// An input offered to the rig's runtime after its loop asked for a reload
/// is refused and stores no row.
async fn assert_a_later_admission_is_refused(
    rig: &DurableSteerRig,
    store: &Arc<dyn crate::store::RuntimeStore>,
) {
    let late = queued_prompt("offered after the loop asked for a reload");
    let late_id = late.id().clone();
    let admitted = tokio::time::timeout(
        Duration::from_secs(5),
        rig.adapter
            .accept_input_with_completion(&rig.session_id, late),
    )
    .await
    .expect("the runtime answers the admission");
    assert!(
        matches!(
            admitted,
            Err(RuntimeDriverError::RecoveryRepairBlocked { .. })
        ),
        "the runtime refuses the admission until it reloads: {:?}",
        admitted.map(|(outcome, _)| outcome.is_accepted())
    );
    assert!(
        store
            .load_input_state(
                &MeerkatMachine::logical_runtime_id(&rig.session_id),
                &late_id
            )
            .await
            .expect("the refused input's row reads")
            .is_none(),
        "the refused input has no stored row"
    );
}

/// The row a runtime stop leaves for an input it ended.
fn stopped_row() -> StoredEnd {
    (
        InputLifecycleState::Abandoned,
        Some(crate::input_state::InputTerminalOutcome::Abandoned {
            reason: crate::input_state::InputAbandonReason::Stopped,
        }),
    )
}

/// The row of an input that ran and was consumed.
fn consumed_row() -> StoredEnd {
    (
        InputLifecycleState::Consumed,
        Some(crate::input_state::InputTerminalOutcome::Consumed),
    )
}

/// The stored phase and terminal of `input_id`, read from the store itself.
async fn stored_row(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
    input_id: &InputId,
) -> StoredEnd {
    let stored = store
        .load_input_state(&MeerkatMachine::logical_runtime_id(session_id), input_id)
        .await
        .expect("the input's stored row reads")
        .expect("the input keeps a stored row");
    (stored.seed.phase, stored.seed.terminal_outcome)
}

/// [`stored_row`] once the row holds a terminal. A row that holds none
/// within the bound is returned as it stands.
async fn settled_row(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
    input_id: &InputId,
) -> StoredEnd {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let row = stored_row(store, session_id, input_id).await;
        if row.1.is_some() || tokio::time::Instant::now() >= deadline {
            return row;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// The completion type of `input_id`'s final receipt, waited for.
async fn final_completion_type(rig: &DurableSteerRig, input_id: &InputId) -> serde_json::Value {
    use crate::SessionServiceRuntimeExt as _;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let read = rig
            .adapter
            .input_terminal_completion(&rig.session_id, input_id)
            .await;
        match read {
            Ok(Some(receipt)) => {
                return serde_json::to_value(&receipt).expect("the receipt serializes")
                    ["completion_type"]
                    .clone();
            }
            other => assert!(
                tokio::time::Instant::now() < deadline,
                "the input's receipt becomes final: {other:?}"
            ),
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

/// Wait, bounded, until the store holds no provisional tail for the
/// session. `false` when one still stands at the bound.
async fn tail_closed(store: &Arc<dyn crate::store::RuntimeStore>, session_id: &SessionId) -> bool {
    tokio::time::timeout(Duration::from_secs(10), async {
        while standing_tail_run(store, session_id).await.is_some() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .is_ok()
}

/// The committed document is the run's kept rows closed once: every row of
/// `kept_rows`, then one interrupted notice, and nothing else.
fn assert_closed_once_with_its_rows_kept(
    committed: &[meerkat_core::types::Message],
    kept_rows: &[meerkat_core::types::Message],
) {
    assert_eq!(
        &committed[..kept_rows.len().min(committed.len())],
        kept_rows,
        "every row the run committed is kept"
    );
    assert_eq!(
        committed.len(),
        kept_rows.len() + 1,
        "the close appends one row: {committed:?}"
    );
    assert!(
        matches!(
            committed.last(),
            Some(meerkat_core::types::Message::SystemNotice(_))
        ),
        "the interrupted notice closes the run: {:?}",
        committed.last()
    );
}

/// Whether the runtime asked the rig's executor to stop, within a short
/// bound.
async fn rig_executor_stopped(rig: &DurableSteerRig) -> bool {
    tokio::time::timeout(
        Duration::from_millis(200),
        rig.script.runtime_stopped.notified(),
    )
    .await
    .is_ok()
}

/// The runs the scripted runner was asked to apply, each with the kind its
/// primitive carried and its inputs.
fn scripted_dispatches(rig: &DurableSteerRig) -> Vec<Dispatch> {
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

/// One dispatch an executor received: the run, the kind its primitive
/// carried, and its inputs.
type Dispatch = (RunId, Option<RuntimeExecutionKind>, Vec<InputId>);

/// The dispatches without their run ids.
fn kinds_and_inputs(dispatches: &[Dispatch]) -> Vec<(Option<RuntimeExecutionKind>, Vec<InputId>)> {
    dispatches
        .iter()
        .map(|(_, kind, inputs)| (*kind, inputs.clone()))
        .collect()
}

// ---------------------------------------------------------------------------
// The failed resumed run is closed in the process
// ---------------------------------------------------------------------------

/// A resumed run that fails as an ordinary run's turn fails (the executor
/// answers a runtime-turn apply failure after the run began) is closed in
/// the process: its tail leaves the store, the committed document holds
/// every row the run committed and one interrupted notice, its input ends
/// with it and is never dispatched again, and the runtime is not stopped: an
/// input admitted afterwards runs once as a new ordinary run that carries
/// only itself. RED without the settlement: the tail stands, on main
/// beside the input's second dispatch as a new run.
async fn a_failed_resumed_run_is_closed_in_the_process(store: Arc<dyn crate::store::RuntimeStore>) {
    let restarted = restart_with_waiting_steers(store, &[], true).await;
    let rig = &restarted.rig;
    let kept_rows = standing_tail_rows(&restarted.store, &rig.session_id).await;

    rig.script.step(RunnerStep::FailKeepingImage);

    assert!(
        tail_closed(&restarted.store, &rig.session_id).await,
        "the failed resumed run's tail is closed in this process"
    );
    assert_eq!(
        settled_row(&restarted.store, &rig.session_id, &restarted.batch).await,
        ended_with_the_run_row(),
        "the run's input ends with the run: it is never queued for another attempt"
    );
    assert_closed_once_with_its_rows_kept(
        &committed_rows(&restarted.store, &rig.session_id).await,
        &kept_rows,
    );
    assert!(
        !rig_executor_stopped(rig).await,
        "the runtime is not stopped"
    );
    assert_eq!(
        scripted_dispatches(rig),
        vec![(
            restarted.crashed_run.clone(),
            Some(RuntimeExecutionKind::ResumeRun),
            vec![restarted.batch.clone()],
        )],
        "the resumed run is dispatched once, and its input is never dispatched as another run"
    );

    let later_id = a_later_input_runs(rig).await;
    let dispatches = scripted_dispatches(rig);
    assert_eq!(
        kinds_and_inputs(&dispatches),
        vec![
            (
                Some(RuntimeExecutionKind::ResumeRun),
                vec![restarted.batch.clone()]
            ),
            (
                Some(RuntimeExecutionKind::ContentTurn),
                vec![later_id.clone()]
            ),
        ],
        "counted once the later input has ended: the resumed run once, then the later input \
         alone as an ordinary run, and nothing else"
    );
    assert_ne!(
        dispatches[1].0, restarted.crashed_run,
        "the later input's run is a new run"
    );
    assert_eq!(
        stored_row(&restarted.store, &rig.session_id, &restarted.batch).await,
        ended_with_the_run_row(),
        "the failed run's input stays ended"
    );
    assert_eq!(
        standing_tail_run(&restarted.store, &rig.session_id).await,
        None,
        "no tail stands after the later run"
    );
}

#[tokio::test]
async fn a_resumed_run_that_fails_is_closed_in_the_process_and_is_not_dispatched_again() {
    a_failed_resumed_run_is_closed_in_the_process(Arc::new(
        crate::store::InMemoryRuntimeStore::new(),
    ))
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn sqlite_a_resumed_run_that_fails_is_closed_in_the_process_and_is_not_dispatched_again() {
    let directory = tempfile::tempdir().unwrap();
    a_failed_resumed_run_is_closed_in_the_process(Arc::new(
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
    /// The session is archived: a failure that requires the runtime's
    /// teardown, of a session that never runs again.
    ArchivedSession,
    /// The session's durable projection authority is unknown: a failure
    /// that requires the runtime's teardown.
    DurableProjectionAuthorityUnknown,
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

/// A gate on [`AnsweringExecutor`]'s answer to a resumed dispatch: the
/// executor signals `entered` when the dispatch reached it and answers only
/// once `release` is signalled.
#[derive(Clone)]
struct ResumedDispatchHold {
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

/// Answers every dispatch stamped `ResumeRun` with `answer` before it runs
/// anything, and completes any other run, so an input dispatched again as an
/// ordinary run would be seen applied. With `hold`, the answer to a resumed
/// dispatch waits for the hold's release.
struct AnsweringExecutor {
    answer: ResumedDispatchAnswer,
    hold: Option<ResumedDispatchHold>,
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
            if let Some(hold) = self.hold.as_ref() {
                hold.entered.notify_one();
                hold.release.notified().await;
            }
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
                ResumedDispatchAnswer::ArchivedSession => {
                    CoreExecutorError::archived_session_requires_teardown(
                        "the session of the resumed dispatch is archived",
                    )
                }
                ResumedDispatchAnswer::DurableProjectionAuthorityUnknown => {
                    CoreExecutorError::durable_projection_authority_unknown_requires_teardown(
                        "the durable projection authority of the resumed dispatch is unknown",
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
    /// The rows of the crashed run's tail, read before the fresh runtime
    /// registered.
    kept_rows: Vec<meerkat_core::types::Message>,
    dispatches: Arc<std::sync::Mutex<Vec<Dispatch>>>,
    stopped: Arc<Notify>,
    stop_reasons: Arc<std::sync::Mutex<Vec<String>>>,
    machine: Arc<MeerkatMachine>,
}

/// A persistent run with a round commit is abandoned with its process, a
/// fresh runtime registers the session over the same store, and its executor
/// answers the resumed dispatch with `answer`.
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
    register_answering_the_resumed_dispatch(store, session_id, batch, crashed_run, answer, None)
        .await
}

/// A fresh runtime registers `session_id` over `store`, whose tail of
/// `crashed_run` stands, and its executor answers the resumed dispatch with
/// `answer`, held by `hold` when one is given. A start of its own: a row
/// calls it again over the same store for the session's next start.
async fn register_answering_the_resumed_dispatch(
    store: Arc<dyn crate::store::RuntimeStore>,
    session_id: SessionId,
    batch: InputId,
    crashed_run: RunId,
    answer: ResumedDispatchAnswer,
    hold: Option<ResumedDispatchHold>,
) -> AnsweredRestart {
    let kept_rows = standing_tail_rows(&store, &session_id).await;
    let machine = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let _bindings = machine
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare generated runtime bindings");
    let dispatches = Arc::new(std::sync::Mutex::new(Vec::new()));
    let stopped = Arc::new(Notify::new());
    let stop_reasons = Arc::new(std::sync::Mutex::new(Vec::new()));
    machine
        .ensure_session_with_executor(
            session_id.clone(),
            Box::new(AnsweringExecutor {
                answer,
                hold,
                dispatches: Arc::clone(&dispatches),
                stopped: Arc::clone(&stopped),
                stop_reasons: Arc::clone(&stop_reasons),
            }),
        )
        .await
        .expect("install the answering executor");
    AnsweredRestart {
        store,
        session_id,
        batch,
        crashed_run,
        kept_rows,
        dispatches,
        stopped,
        stop_reasons,
        machine,
    }
}

/// A resumed dispatch the executor refuses before anything ran is closed in
/// the process too: the tail leaves the store with the run's rows kept and
/// one notice, the run's input ends with it and is not dispatched again, the
/// executor is asked for no stop, and an input admitted afterwards runs once
/// as a new ordinary run that carries only itself. `answer` is the refusal:
/// a rejected primitive, as a surface step ahead of the session service's
/// apply answers, or a request refused with nothing applied. RED without
/// the settlement: the tail stands (on main, for the rejected primitive,
/// beside the input's second dispatch as a new run, and for the refused
/// request beside a kept runtime).
async fn a_refused_resumed_dispatch_is_closed_in_the_process(
    store: Arc<dyn crate::store::RuntimeStore>,
    answer: ResumedDispatchAnswer,
) {
    let restart = restart_answering_the_resumed_dispatch(store, answer).await;

    assert!(
        tail_closed(&restart.store, &restart.session_id).await,
        "the refused resumed run's tail is closed in this process"
    );
    assert_eq!(
        settled_row(&restart.store, &restart.session_id, &restart.batch).await,
        ended_with_the_run_row(),
        "the run's input ends with the run: it is never queued for another attempt"
    );
    assert_closed_once_with_its_rows_kept(
        &committed_rows(&restart.store, &restart.session_id).await,
        &restart.kept_rows,
    );

    let later = queued_prompt("admitted after the refused resumed run was closed");
    let later_id = later.id().clone();
    let (outcome, _completion) = restart
        .machine
        .accept_input_with_completion(&restart.session_id, later)
        .await
        .expect("the runtime admits the later input");
    assert!(outcome.is_accepted());
    assert_eq!(
        settled_row(&restart.store, &restart.session_id, &later_id).await,
        consumed_row(),
        "the later input runs and is consumed"
    );
    let dispatches = restart.dispatches.lock().unwrap().clone();
    assert_eq!(
        dispatches[0],
        (
            restart.crashed_run.clone(),
            Some(RuntimeExecutionKind::ResumeRun),
            vec![restart.batch.clone()],
        ),
        "the refused resumed run is dispatched once"
    );
    assert_eq!(
        kinds_and_inputs(&dispatches[1..]),
        vec![(
            Some(RuntimeExecutionKind::ContentTurn),
            vec![later_id.clone()]
        )],
        "one ordinary run follows, carrying only the later input: the refused run's input is \
         never dispatched as another run"
    );
    assert_eq!(
        restart.stop_reasons.lock().unwrap().clone(),
        Vec::<String>::new(),
        "the executor is asked for no stop"
    );
    assert_eq!(
        standing_tail_run(&restart.store, &restart.session_id).await,
        None,
        "no tail stands after the later run"
    );
}

#[tokio::test]
async fn a_resumed_dispatch_refused_before_it_ran_is_closed_in_the_process() {
    a_refused_resumed_dispatch_is_closed_in_the_process(
        Arc::new(crate::store::InMemoryRuntimeStore::new()),
        ResumedDispatchAnswer::RefusedBeforeItRan,
    )
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn sqlite_a_resumed_dispatch_refused_before_it_ran_is_closed_in_the_process() {
    let directory = tempfile::tempdir().unwrap();
    a_refused_resumed_dispatch_is_closed_in_the_process(
        Arc::new(
            crate::store::SqliteRuntimeStore::new(directory.path().join("runtime.sqlite")).unwrap(),
        ),
        ResumedDispatchAnswer::RefusedBeforeItRan,
    )
    .await;
}

/// The refusal with nothing applied: see
/// [`a_refused_resumed_dispatch_is_closed_in_the_process`].
#[tokio::test]
async fn a_resumed_dispatch_refused_with_nothing_applied_is_closed_in_the_process() {
    a_refused_resumed_dispatch_is_closed_in_the_process(
        Arc::new(crate::store::InMemoryRuntimeStore::new()),
        ResumedDispatchAnswer::RequestRefused,
    )
    .await;
}

// ---------------------------------------------------------------------------
// Work that is not the failed run's own runs once after it
// ---------------------------------------------------------------------------

/// An input queued behind a resumed run that fails runs once after it: the
/// run is closed first, then the queued input is dispatched as a new
/// ordinary run that carries only itself, and completes. The failed run's
/// own input is not in that run and stays ended. RED without the
/// settlement: on main the second dispatch carries the failed run's input
/// again beside its standing tail.
async fn an_input_queued_behind_runs_once_after_the_failed_resumed_run(
    store: Arc<dyn crate::store::RuntimeStore>,
) {
    let restarted = restart_with_waiting_steers(store, &[], true).await;
    let rig = &restarted.rig;
    let kept_rows = standing_tail_rows(&restarted.store, &rig.session_id).await;
    let behind = queued_prompt("queued behind the resumed run");
    let behind_id = behind.id().clone();
    rig.admit(behind).await;

    rig.script.step(RunnerStep::FailKeepingImage);

    assert!(
        tail_closed(&restarted.store, &rig.session_id).await,
        "the failed resumed run's tail is closed in this process"
    );
    rig.wait_for_apply_calls(2).await;
    assert_closed_once_with_its_rows_kept(
        &committed_rows(&restarted.store, &rig.session_id).await,
        &kept_rows,
    );
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&behind_id, InputLifecycleState::Consumed)
        .await;
    let later_id = a_later_input_runs(rig).await;

    let dispatches = scripted_dispatches(rig);
    assert_eq!(
        kinds_and_inputs(&dispatches),
        vec![
            (
                Some(RuntimeExecutionKind::ResumeRun),
                vec![restarted.batch.clone()]
            ),
            (
                Some(RuntimeExecutionKind::ContentTurn),
                vec![behind_id.clone()]
            ),
            (
                Some(RuntimeExecutionKind::ContentTurn),
                vec![later_id.clone()]
            ),
        ],
        "counted once a later input has ended: the queued input ran once, alone, after the \
         failed run, and the failed run's input was never dispatched again"
    );
    assert_ne!(
        dispatches[1].0, restarted.crashed_run,
        "the queued input's run is a new run"
    );
    assert_eq!(
        stored_row(&restarted.store, &rig.session_id, &behind_id).await,
        consumed_row(),
        "the queued input ran and is consumed"
    );
    assert_eq!(
        stored_row(&restarted.store, &rig.session_id, &restarted.batch).await,
        ended_with_the_run_row(),
        "the failed run's input stays ended"
    );
    assert!(
        !rig_executor_stopped(rig).await,
        "the runtime is not stopped"
    );
}

#[tokio::test]
async fn an_input_queued_behind_a_failed_resumed_run_runs_once_after_it() {
    an_input_queued_behind_runs_once_after_the_failed_resumed_run(Arc::new(
        crate::store::InMemoryRuntimeStore::new(),
    ))
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn sqlite_an_input_queued_behind_a_failed_resumed_run_runs_once_after_it() {
    let directory = tempfile::tempdir().unwrap();
    an_input_queued_behind_runs_once_after_the_failed_resumed_run(Arc::new(
        crate::store::SqliteRuntimeStore::new(directory.path().join("runtime.sqlite")).unwrap(),
    ))
    .await;
}

/// How a steer admitted before the restart stands when the resumed run
/// fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SteerAtTheFailure {
    /// It still waits for the run's next boundary.
    Waiting,
    /// It joined the run at a boundary after the run's last round commit,
    /// and the failing executor reports the run's image discarded.
    JoinedAndDiscarded,
    /// It joined the run at a boundary after the run's last round commit,
    /// and the failing executor keeps the run's image.
    JoinedAndKept,
}

/// A resumed run fails beside one steer admitted before the restart.
async fn a_failed_resumed_run_beside_a_steer(at: SteerAtTheFailure) -> (Restarted, InputId) {
    let restarted = restart_with_waiting_steers(
        Arc::new(crate::store::InMemoryRuntimeStore::new()),
        &["admitted before the restart E"],
        true,
    )
    .await;
    let steer = restarted.waiting[0].clone();
    if at != SteerAtTheFailure::Waiting {
        settle_live_boundary_work(&restarted.rig).await;
        restarted
            .rig
            .script
            .step_and_wait(RunnerStep::BoundaryThenToolCalls)
            .await;
        restarted.rig.wait_for_applied_durable(1).await;
    }
    restarted
        .rig
        .script
        .step(if at == SteerAtTheFailure::JoinedAndDiscarded {
            RunnerStep::FailDiscardingImage
        } else {
            RunnerStep::FailKeepingImage
        });
    (restarted, steer)
}

/// The steer of [`a_failed_resumed_run_beside_a_steer`] takes one follow-up
/// turn of its own after the failed run is closed, and completes.
async fn assert_the_steer_runs_once_after_the_closed_run(restarted: &Restarted, steer: &InputId) {
    let rig = &restarted.rig;
    assert!(
        tail_closed(&restarted.store, &rig.session_id).await,
        "the failed resumed run's tail is closed in this process"
    );
    rig.wait_for_apply_calls(2).await;
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(steer, InputLifecycleState::Consumed)
        .await;
    let later_id = a_later_input_runs(rig).await;
    assert_eq!(
        rig.script.primitives(),
        vec![
            vec![restarted.batch.clone()],
            vec![steer.clone()],
            vec![later_id]
        ],
        "counted once a later input has ended: one follow-up turn carried the steer alone, \
         and the failed run's input was never dispatched again"
    );
    assert_eq!(
        stored_row(&restarted.store, &rig.session_id, &restarted.batch).await,
        ended_with_the_run_row(),
        "the failed run's input stays ended"
    );
    assert!(
        !rig_executor_stopped(rig).await,
        "the runtime is not stopped"
    );
}

/// A steer that still waits for the resumed run's next boundary when the run
/// fails joined nothing: it runs once after the run is closed, as a turn of
/// its own. RED without the settlement: on main the follow-up dispatch
/// carries the failed run's input again.
#[tokio::test]
async fn a_steer_waiting_on_a_failed_resumed_run_runs_once_after_it() {
    let (restarted, steer) = a_failed_resumed_run_beside_a_steer(SteerAtTheFailure::Waiting).await;
    assert!(
        restarted.rig.script.applied_durable().is_empty(),
        "the steer joined no boundary"
    );
    assert_the_steer_runs_once_after_the_closed_run(&restarted, &steer).await;
}

/// A steer that joined the resumed run after the run's last round commit,
/// and whose append the failed run's executor reports discarded with the
/// run's image, is not in what the run committed: it is put back in its lane
/// and runs once after the run is closed. RED before: as the row above.
#[tokio::test]
async fn a_steer_a_failed_resumed_run_discarded_runs_once_after_it() {
    let (restarted, steer) =
        a_failed_resumed_run_beside_a_steer(SteerAtTheFailure::JoinedAndDiscarded).await;
    assert_eq!(
        restarted.rig.script.applied_durable(),
        vec![steer.clone()],
        "the steer joined the resumed run at one boundary"
    );
    assert_the_steer_runs_once_after_the_closed_run(&restarted, &steer).await;
}

// ---------------------------------------------------------------------------
// Where the closure cannot be proved: the session reloads, nothing abandoned
// ---------------------------------------------------------------------------

/// A steer that joined the resumed run after the run's last round commit and
/// that the failing executor keeps in the run's image is in that image but
/// not in the tail a close would commit. The loop settles nothing of the
/// run: no second dispatch follows, the tail stands, and the run's input and
/// the steer keep the rows they had, neither ended, for the next start. RED
/// without the settlement: on main a second dispatch follows.
#[tokio::test]
async fn a_steer_kept_in_the_image_of_a_failed_resumed_run_is_left_for_the_next_start() {
    let (restarted, steer) =
        a_failed_resumed_run_beside_a_steer(SteerAtTheFailure::JoinedAndKept).await;
    let rig = &restarted.rig;
    assert_eq!(
        rig.script.applied_durable(),
        vec![steer.clone()],
        "the steer joined the resumed run at one boundary"
    );
    assert_eq!(
        reload_asked_by(rig).await.as_deref(),
        Some("failed_resumed_run_applied_join"),
        "the loop asks for a reload of this registration, for the kept steer"
    );
    assert_a_later_admission_is_refused(rig, &restarted.store).await;
    assert_eq!(
        rig.script.primitives(),
        vec![vec![restarted.batch.clone()]],
        "counted once the reload was asked and an admission refused: nothing is dispatched \
         after the resumed run"
    );
    assert!(
        !rig_executor_stopped(rig).await,
        "the executor is asked for no stop: nothing is abandoned"
    );
    assert_eq!(
        standing_tail_run(&restarted.store, &rig.session_id).await,
        Some(restarted.crashed_run.clone()),
        "the run's tail stands for the next start"
    );
    let batch_row = stored_row(&restarted.store, &rig.session_id, &restarted.batch).await;
    let steer_row = stored_row(&restarted.store, &rig.session_id, &steer).await;
    assert_eq!(
        (&batch_row.1, &steer_row.1),
        (&None, &None),
        "neither the run's input nor the steer is ended: {batch_row:?} {steer_row:?}"
    );
}

/// An input beside the failed resumed run that names another run keeps the
/// run's tail held for reconciliation: the row is stood by the rig as a
/// steer that was staged once for another run and came back to its lane.
/// The failed run's own input ends with the run, the close holds the tail,
/// and the loop asks for a reload instead of serving on: no second dispatch
/// follows, the other run's input keeps its row, and the store's recovery
/// answers that the tail is held. RED without the settlement: on main a
/// second dispatch follows.
#[tokio::test]
async fn an_input_of_another_run_beside_a_failed_resumed_run_keeps_the_tail_held() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let abandoned =
        abandon_with_waiting_steers(&store, &["staged once for another run E"], true).await;
    let other_runs_input = abandoned.waiting[0].clone();
    let runtime_id = MeerkatMachine::logical_runtime_id(&abandoned.session_id);
    let mut row = store
        .load_input_state(&runtime_id, &other_runs_input)
        .await
        .expect("load E's row")
        .expect("E's row is stored");
    row.seed.attempt_count = 1;
    row.seed.last_run_id = Some(RunId::new());
    store
        .persist_input_state(
            &runtime_id,
            &crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(row)
                .expect("a queued row that names another run"),
        )
        .await
        .expect("stand E's row as another run's input");
    let before = stored_row(&store, &abandoned.session_id, &other_runs_input).await;

    let restarted = restart_over(store, abandoned).await;
    let rig = &restarted.rig;
    rig.script.step(RunnerStep::FailKeepingImage);

    assert_eq!(
        settled_row(&restarted.store, &rig.session_id, &restarted.batch).await,
        ended_with_the_run_row(),
        "the failed run's own input ends with the run"
    );
    assert_eq!(
        reload_asked_by(rig).await.as_deref(),
        Some("failed_resumed_run_tail_close"),
        "the loop asks for a reload of this registration, for the tail the close left"
    );
    assert_eq!(
        rig.script.primitives(),
        vec![vec![restarted.batch.clone()]],
        "nothing is dispatched after the resumed run"
    );
    assert_eq!(
        standing_tail_run(&restarted.store, &rig.session_id).await,
        Some(restarted.crashed_run.clone()),
        "the run's tail stands, held"
    );
    assert_eq!(
        stored_row(&restarted.store, &rig.session_id, &other_runs_input).await,
        before,
        "the other run's input keeps its row"
    );
    let recovery = crate::recovery::recover_durable_tail(restarted.store.as_ref(), &rig.session_id)
        .await
        .expect("the held tail's recovery answers");
    assert!(
        matches!(recovery, crate::recovery::DurableTailRecoveryOutcome::Held),
        "the store's recovery holds the tail for reconciliation: {recovery:?}"
    );
    // NEGATIVE CASE, apart from work admitted before the failure: an input
    // offered to this runtime after its loop asked for the reload is not
    // admitted and not run, and the executor was asked for no stop.
    let late = queued_prompt("admitted after the loop asked for a reload");
    let late_id = late.id().clone();
    let admitted = tokio::time::timeout(
        Duration::from_secs(5),
        rig.adapter
            .accept_input_with_completion(&rig.session_id, late),
    )
    .await
    .expect("the runtime answers the admission");
    assert!(
        matches!(
            admitted,
            Err(RuntimeDriverError::RecoveryRepairBlocked { .. })
        ),
        "the runtime refuses the admission until it reloads: {:?}",
        admitted.map(|(outcome, _)| outcome.is_accepted())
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
        rig.script.primitives(),
        vec![vec![restarted.batch.clone()]],
        "nothing is dispatched after the resumed run"
    );
    assert!(
        !rig_executor_stopped(rig).await,
        "the executor is asked for no stop: nothing is abandoned"
    );
}

// ---------------------------------------------------------------------------
// Routes that keep their own way
// ---------------------------------------------------------------------------

/// What the store holds of an input that is kept bound to its run: its
/// phase, the run it names, its terminal, and whether it carries a stop's
/// requeue mark.
type StoredBinding = (
    InputLifecycleState,
    Option<RunId>,
    Option<crate::input_state::InputTerminalOutcome>,
    bool,
);

/// The stored binding of `input_id`, read from the store itself.
async fn stored_binding(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
    input_id: &InputId,
) -> StoredBinding {
    let stored = store
        .load_input_state(&MeerkatMachine::logical_runtime_id(session_id), input_id)
        .await
        .expect("the input's stored row reads")
        .expect("the input keeps a stored row");
    (
        stored.seed.phase,
        stored.seed.last_run_id,
        stored.seed.terminal_outcome,
        stored.state.stop_requeue.is_some(),
    )
}

/// Wait, bounded, until `machine` no longer holds a registration of the
/// session. `false` when one still stands at the bound.
async fn registration_ended(machine: &Arc<MeerkatMachine>, session_id: &SessionId) -> bool {
    tokio::time::timeout(Duration::from_secs(10), async {
        while machine.contains_session(session_id).await {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .is_ok()
}

/// A resumed dispatch whose executor answers that the session is unavailable
/// (a failure that requires the runtime's teardown) is kept for the next
/// start, as a graceful stop that requeues keeps a run it interrupts. The
/// executor is stopped and the registration ends; the run's input stays
/// staged for its run, with the stop's requeue mark and no terminal; nothing
/// is dispatched again by that registration; and the run's tail stands. The
/// next start over the same store resumes the SAME run with its own input,
/// and the input is consumed once.
///
/// RED without the cure, at the stored row: the teardown's stop ended the
/// run's input as stopped, so the next start had no run to resume and closed
/// the tail as an interrupted run.
#[tokio::test]
async fn a_resumed_dispatch_answered_session_unavailable_is_kept_for_the_next_start() {
    let restart = restart_answering_the_resumed_dispatch(
        Arc::new(crate::store::InMemoryRuntimeStore::new()),
        ResumedDispatchAnswer::SessionUnavailable,
    )
    .await;

    tokio::time::timeout(Duration::from_secs(10), restart.stopped.notified())
        .await
        .expect("the teardown stops the executor");
    assert!(
        registration_ended(&restart.machine, &restart.session_id).await,
        "the teardown ends the registration"
    );
    assert_eq!(
        stored_binding(&restart.store, &restart.session_id, &restart.batch).await,
        (
            InputLifecycleState::Staged,
            Some(restart.crashed_run.clone()),
            None,
            true,
        ),
        "the run's input stays staged for its run, marked by the stop, with no terminal"
    );
    assert_eq!(
        restart.dispatches.lock().unwrap().clone(),
        vec![(
            restart.crashed_run.clone(),
            Some(RuntimeExecutionKind::ResumeRun),
            vec![restart.batch.clone()],
        )],
        "the resumed run is dispatched once, and its input is never dispatched as another run"
    );
    assert_eq!(
        standing_tail_run(&restart.store, &restart.session_id).await,
        Some(restart.crashed_run.clone()),
        "the teardown leaves the run's tail in the store"
    );

    // The next start: a runtime whose executor serves the session. Its
    // registration resumes the same run with its own input (`restart_over`
    // asserts both).
    let next = restart_over(
        Arc::clone(&restart.store),
        Abandoned {
            session_id: restart.session_id.clone(),
            batch: restart.batch.clone(),
            crashed_run: restart.crashed_run.clone(),
            waiting: Vec::new(),
            run_resumes: true,
        },
    )
    .await;
    discard_the_stood_tail_of(&next.store, &next.rig.session_id).await;
    next.rig.script.step(RunnerStep::Finish);
    next.rig
        .wait_for_phase(&next.batch, InputLifecycleState::Consumed)
        .await;
    assert_eq!(
        kinds_and_inputs(&scripted_dispatches(&next.rig)),
        vec![(
            Some(RuntimeExecutionKind::ResumeRun),
            vec![next.batch.clone()],
        )],
        "the next start dispatches the kept run once, as a resumed run, and nothing else"
    );
}

/// The operation registry of the session's current registration.
async fn registration_registry(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
) -> Arc<crate::ops_lifecycle::RuntimeOpsLifecycleRegistry> {
    let sessions = machine.sessions.read().await;
    Arc::clone(
        &sessions
            .get(session_id)
            .expect("registered session")
            .ops_lifecycle,
    )
}

/// The completion-feed sequence through which completed runs have taken job
/// ends at `registry`.
fn taken_through(registry: &crate::ops_lifecycle::RuntimeOpsLifecycleRegistry) -> u64 {
    meerkat_core::ops_lifecycle::OpsLifecycleRegistry::completion_cursor(
        registry,
        meerkat_core::ops_lifecycle::CompletionCursorConsumer::AgentApplied,
    )
    .expect("the registry answers its applied cursor")
    .expect("the registry holds an applied cursor")
}

/// The keep of a resumed run takes no job end the run carried, and the next
/// start takes it once. The resumed dispatch is held in the executor while a
/// boundary of the run carries a job end at the registration's operation
/// registry; the executor then answers that the session is unavailable and
/// the run is kept. The keep takes nothing: the registry of the registration
/// that ended still holds the end as carried and taken by no completed run,
/// and it takes the carry for no later commit. The next start serves the
/// session from a registry of its own, which holds no carry: it answers the
/// kept run as a run that carries nothing, so the run lists every end no
/// completed run has taken, the end it carried before among them. Once a
/// boundary of the run there has carried the end, the run lists it no second
/// time; the run's commit as completed takes the end, and a second commit of
/// the run takes nothing.
///
/// RED with a keep that takes the run's carry, at the check that the keep
/// takes nothing: the registration that ended reads the end as taken, and
/// the row stops there.
///
/// What this row does not show: the telling itself. The job end is stood in
/// by its completion-feed sequence, carried at the registry as a model
/// boundary carries it. No operation ends in either registration, because an
/// end in a live registration also wakes its loop. That the end stands in
/// the next registration's feed is the work of the job's own owner, which
/// registers an ended job again where its session is served again; the
/// composed job rows hold that for a session that is unloaded and built
/// again, not for a kept run.
#[tokio::test]
async fn the_keep_of_a_resumed_run_takes_no_job_end_it_carried_and_the_next_start_takes_it_once() {
    use meerkat_core::ops_lifecycle::{CompletionToldThrough, OpsLifecycleRegistry as _};

    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let Abandoned {
        session_id,
        batch,
        crashed_run,
        ..
    } = abandon_with_waiting_steers(&store, &[], true).await;
    let hold = ResumedDispatchHold {
        entered: Arc::new(Notify::new()),
        release: Arc::new(Notify::new()),
    };
    let restart = register_answering_the_resumed_dispatch(
        Arc::clone(&store),
        session_id,
        batch,
        crashed_run,
        ResumedDispatchAnswer::SessionUnavailable,
        Some(hold.clone()),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(10), hold.entered.notified())
        .await
        .expect("the resumed dispatch reaches the executor");

    // A boundary of the resumed run places a job end in a request: the
    // registration's registry carries it for that run.
    let keeping = registration_registry(&restart.machine, &restart.session_id).await;
    let taken_before = taken_through(&keeping);
    let told = taken_before + 1;
    assert_eq!(
        keeping
            .classify_completion_told_through(&restart.crashed_run)
            .expect("the registry answers where the run lists from"),
        Some(CompletionToldThrough::new(taken_before, taken_before)),
        "before its boundary the run carries nothing"
    );
    assert_eq!(
        keeping
            .carry_completion_cursor(&restart.crashed_run, told)
            .expect("the boundary carries the end"),
        told
    );
    assert!(
        keeping
            .carried_completion_outstanding()
            .expect("the registry answers whether a carried end is outstanding"),
        "the end is carried and taken by no completed run"
    );

    // The executor answers that the session is unavailable: the run is kept.
    hold.release.notify_one();
    tokio::time::timeout(Duration::from_secs(10), restart.stopped.notified())
        .await
        .expect("the teardown stops the executor");
    assert!(
        registration_ended(&restart.machine, &restart.session_id).await,
        "the teardown ends the registration"
    );
    assert_eq!(
        stored_binding(&restart.store, &restart.session_id, &restart.batch).await,
        (
            InputLifecycleState::Staged,
            Some(restart.crashed_run.clone()),
            None,
            true,
        ),
        "the run's input stays staged for its run, marked by the stop, with no terminal"
    );

    // The keep takes nothing of what the run carried.
    assert_eq!(
        taken_through(&keeping),
        taken_before,
        "the keep takes nothing: completed runs have taken what they had taken before it"
    );
    assert!(
        keeping
            .carried_completion_outstanding()
            .expect("the registry of the registration that ended still answers"),
        "the end stays carried and taken by no completed run at the registration that ended"
    );
    assert!(
        keeping
            .commit_carried_completions(&restart.crashed_run, None)
            .is_err(),
        "the registry of a registration that ended takes the carry for no later commit"
    );

    // The next start: another registration, whose executor serves the
    // session. It resumes the same run (`restart_over` asserts that).
    let next = restart_over(
        Arc::clone(&restart.store),
        Abandoned {
            session_id: restart.session_id.clone(),
            batch: restart.batch.clone(),
            crashed_run: restart.crashed_run.clone(),
            waiting: Vec::new(),
            run_resumes: true,
        },
    )
    .await;
    let resuming = registration_registry(&next.rig.adapter, &next.rig.session_id).await;
    assert!(
        !Arc::ptr_eq(&keeping, &resuming),
        "the next start serves the session from a registry of its own"
    );
    assert!(
        !resuming
            .carried_completion_outstanding()
            .expect("the registry answers whether a carried end is outstanding"),
        "no carry reaches the next start"
    );
    let taken_at_the_start = taken_through(&resuming);
    assert!(
        taken_at_the_start < told,
        "at the next start no completed run has taken the end the kept run carried"
    );
    assert_eq!(
        resuming
            .classify_completion_told_through(&next.crashed_run)
            .expect("the registry answers where the run lists from"),
        Some(CompletionToldThrough::new(
            taken_at_the_start,
            taken_at_the_start
        )),
        "the kept run is answered as a run that carries nothing: it lists every end no \
         completed run has taken"
    );

    // A boundary of the resumed run is told the end and carries it; the run
    // then commits as completed.
    let told_again = taken_at_the_start + 1;
    assert_eq!(
        resuming
            .carry_completion_cursor(&next.crashed_run, told_again)
            .expect("the boundary carries the end"),
        told_again
    );
    assert_eq!(
        resuming
            .classify_completion_told_through(&next.crashed_run)
            .expect("the registry answers where the run lists from"),
        Some(CompletionToldThrough::new(told_again, told_again)),
        "the run that carries the end lists it no second time"
    );
    discard_the_stood_tail_of(&next.store, &next.rig.session_id).await;
    next.rig.script.step(RunnerStep::Finish);
    next.rig
        .wait_for_phase(&next.batch, InputLifecycleState::Consumed)
        .await;
    // The loop takes the carry after the run's commit, so the take is waited
    // for at the registry, bounded.
    let taken = tokio::time::timeout(Duration::from_secs(10), async {
        while taken_through(&resuming) < told_again {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .is_ok();
    assert!(
        taken,
        "the completed run's commit takes the end the run carried"
    );
    assert_eq!(
        taken_through(&resuming),
        told_again,
        "the commit takes the end the run carried and nothing above it"
    );
    assert!(
        !resuming
            .carried_completion_outstanding()
            .expect("the registry answers whether a carried end is outstanding"),
        "the commit settles the carry"
    );
    assert!(
        !matches!(
            resuming.commit_carried_completions(&next.crashed_run, None),
            Ok(Some(_))
        ),
        "a second commit of the run takes nothing"
    );
}

/// CONTROL, green before and after: a resumed dispatch whose executor
/// answers a teardown for another reason than an unavailable session keeps
/// nothing. The teardown ends the run's input as stopped, as every teardown
/// did; nothing is dispatched again, and the tail stands for the next
/// recovery.
async fn a_resumed_dispatch_whose_teardown_keeps_nothing(answer: ResumedDispatchAnswer) {
    let restart = restart_answering_the_resumed_dispatch(
        Arc::new(crate::store::InMemoryRuntimeStore::new()),
        answer,
    )
    .await;

    tokio::time::timeout(Duration::from_secs(10), restart.stopped.notified())
        .await
        .expect("the teardown stops the executor");
    assert_eq!(
        settled_row(&restart.store, &restart.session_id, &restart.batch).await,
        stopped_row(),
        "the run's input ends with the teardown's stop"
    );
    assert_eq!(
        restart.dispatches.lock().unwrap().clone(),
        vec![(
            restart.crashed_run.clone(),
            Some(RuntimeExecutionKind::ResumeRun),
            vec![restart.batch.clone()],
        )],
        "the resumed run is dispatched once, and its input is never dispatched as another run"
    );
    assert_eq!(
        standing_tail_run(&restart.store, &restart.session_id).await,
        Some(restart.crashed_run.clone()),
        "the teardown leaves the run's tail in the store"
    );
}

/// An archived session never runs again: its teardown keeps nothing.
#[tokio::test]
async fn a_resumed_dispatch_answered_archived_ends_its_input_as_stopped() {
    a_resumed_dispatch_whose_teardown_keeps_nothing(ResumedDispatchAnswer::ArchivedSession).await;
}

/// A teardown for an unknown durable projection authority keeps nothing
/// either: only the answer that the session is unavailable keeps a run.
#[tokio::test]
async fn a_resumed_dispatch_answered_projection_authority_unknown_ends_its_input_as_stopped() {
    a_resumed_dispatch_whose_teardown_keeps_nothing(
        ResumedDispatchAnswer::DurableProjectionAuthorityUnknown,
    )
    .await;
}

/// The stop's requeue mark that the stored row of `input_id` carries.
async fn stored_mark(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
    input_id: &InputId,
) -> crate::input_state::StopRequeueMark {
    store
        .load_input_state(&MeerkatMachine::logical_runtime_id(session_id), input_id)
        .await
        .expect("the input's stored row reads")
        .expect("the input keeps a stored row")
        .state
        .stop_requeue
        .expect("the kept input carries a stop's requeue mark")
}

/// A kept run is kept again by a second start that cannot serve it, and the
/// stop's max age then bounds it. The first teardown stamps the run's input
/// with the max age a graceful shutdown uses when its host names none. A
/// second start whose executor gives the same answer dispatches the resumed
/// run once and keeps it again, with a mark of its own: the age counts from
/// the last stop. Once that mark is older than its max age, the next start
/// ends the input as expired before anything is dispatched.
#[tokio::test]
async fn a_resumed_run_kept_twice_ends_as_expired_once_its_last_stop_is_older_than_the_max_age() {
    let first = restart_answering_the_resumed_dispatch(
        Arc::new(crate::store::InMemoryRuntimeStore::new()),
        ResumedDispatchAnswer::SessionUnavailable,
    )
    .await;
    tokio::time::timeout(Duration::from_secs(10), first.stopped.notified())
        .await
        .expect("the first teardown stops the executor");
    assert!(
        registration_ended(&first.machine, &first.session_id).await,
        "the first teardown ends the registration"
    );
    let first_mark = stored_mark(&first.store, &first.session_id, &first.batch).await;
    assert_eq!(
        u128::from(first_mark.max_age_ms),
        crate::UnregisterQueuedInputs::DEFAULT_MAX_AGE.as_millis(),
        "the teardown's stop carries a graceful shutdown's default max age"
    );

    let second = register_answering_the_resumed_dispatch(
        Arc::clone(&first.store),
        first.session_id.clone(),
        first.batch.clone(),
        first.crashed_run.clone(),
        ResumedDispatchAnswer::SessionUnavailable,
        None,
    )
    .await;
    tokio::time::timeout(Duration::from_secs(10), second.stopped.notified())
        .await
        .expect("the second teardown stops the executor");
    assert!(
        registration_ended(&second.machine, &second.session_id).await,
        "the second teardown ends the registration"
    );
    assert_eq!(
        second.dispatches.lock().unwrap().clone(),
        vec![(
            second.crashed_run.clone(),
            Some(RuntimeExecutionKind::ResumeRun),
            vec![second.batch.clone()],
        )],
        "the second start dispatches the kept run once, as a resumed run"
    );
    assert_eq!(
        stored_binding(&second.store, &second.session_id, &second.batch).await,
        (
            InputLifecycleState::Staged,
            Some(second.crashed_run.clone()),
            None,
            true,
        ),
        "the run's input is kept again, staged for its run"
    );
    let second_mark = stored_mark(&second.store, &second.session_id, &second.batch).await;
    assert!(
        second_mark.stopped_at > first_mark.stopped_at,
        "the second stop stamps its own mark: {second_mark:?} after {first_mark:?}"
    );

    // The last stop is now older than its max age.
    let runtime_id = MeerkatMachine::logical_runtime_id(&second.session_id);
    let mut row = second
        .store
        .load_input_state(&runtime_id, &second.batch)
        .await
        .expect("load the kept input's row")
        .expect("the kept input's row is stored");
    row.state.stop_requeue = Some(crate::input_state::StopRequeueMark {
        stopped_at: chrono::Utc::now() - chrono::Duration::hours(1),
        max_age_ms: second_mark.max_age_ms,
    });
    second
        .store
        .persist_input_state(
            &runtime_id,
            &crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(row)
                .expect("a staged row with an older mark"),
        )
        .await
        .expect("stand the kept input's mark an hour back");

    let third = register_answering_the_resumed_dispatch(
        Arc::clone(&second.store),
        second.session_id.clone(),
        second.batch.clone(),
        second.crashed_run.clone(),
        ResumedDispatchAnswer::SessionUnavailable,
        None,
    )
    .await;
    assert_eq!(
        settled_row(&third.store, &third.session_id, &third.batch).await,
        (
            InputLifecycleState::Abandoned,
            Some(crate::input_state::InputTerminalOutcome::Abandoned {
                reason: crate::input_state::InputAbandonReason::RequeueExpired,
            }),
        ),
        "a start after the stop's max age ends the kept input as expired"
    );
    assert_eq!(
        third.dispatches.lock().unwrap().clone(),
        Vec::new(),
        "the expired run is dispatched by no executor again"
    );
}

/// A plain unregister that is already in progress keeps its own
/// disposition. The resumed dispatch is held in the executor while a plain
/// unregister of the registration begins; the executor then answers that
/// the session is unavailable. The teardown joins the unregister that
/// stops, the machine refuses to keep the run under it, and the run's input
/// ends as stopped with that unregister, as before.
#[tokio::test]
async fn a_resumed_dispatch_answered_session_unavailable_under_a_plain_unregister_ends_as_stopped()
{
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let Abandoned {
        session_id,
        batch,
        crashed_run,
        ..
    } = abandon_with_waiting_steers(&store, &[], true).await;
    let hold = ResumedDispatchHold {
        entered: Arc::new(Notify::new()),
        release: Arc::new(Notify::new()),
    };
    let restart = register_answering_the_resumed_dispatch(
        Arc::clone(&store),
        session_id,
        batch,
        crashed_run,
        ResumedDispatchAnswer::SessionUnavailable,
        Some(hold.clone()),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(10), hold.entered.notified())
        .await
        .expect("the resumed dispatch reaches the executor");

    let registration = restart
        .machine
        .current_session_registration_witness(&restart.session_id)
        .await
        .expect("the session is registered");
    restart
        .machine
        .observe_unregister_session_registration_with_queued_inputs_if_current(
            &registration,
            crate::UnregisterQueuedInputs::Stop,
        )
        .await
        .expect("the plain unregister begins");
    hold.release.notify_one();

    assert!(
        registration_ended(&restart.machine, &restart.session_id).await,
        "the unregister ends the registration"
    );
    assert_eq!(
        settled_row(&restart.store, &restart.session_id, &restart.batch).await,
        stopped_row(),
        "the run's input ends with the unregister that stops"
    );
    assert_eq!(
        restart.dispatches.lock().unwrap().clone(),
        vec![(
            restart.crashed_run.clone(),
            Some(RuntimeExecutionKind::ResumeRun),
            vec![restart.batch.clone()],
        )],
        "the resumed run is dispatched once, and its input is never dispatched as another run"
    );
}

/// A resumed run that a durable steer joined after its last round commit is
/// answered that the session is unavailable while that join is still
/// published. The machine refuses to keep the run for the join, and the
/// teardown's unregister, which requeues, already stands. The run's input
/// then ends with the run, with the reason `resumed_run_failed`, and is not
/// handed back to its lane: under a stop that keeps queued prompts, an input
/// handed back would be kept without its run, and the next start would run
/// it from its beginning over the rounds the run committed. Nothing is
/// dispatched again, the executor is stopped, the registration ends, and the
/// run's tail stands for the next start's recovery.
///
/// RED before, at the stored row: the input was handed back to its lane and
/// the stop ended it as stopped. It reads stopped and not a kept prompt
/// because the machine holds no prompt fact for an input a restart recovered
/// as bound to a run, so the stop's keep of queued prompts does not apply to
/// it.
///
/// What this row does not show: an input admitted in the registration that
/// resumed its run (a run a store fence gap suspended), which holds every
/// fact the stop's keep reads. The suspended-run rows of the peer input
/// module hold that form at the machine's own steps
/// (`a_prompt_of_a_failed_resumed_run_handed_back_under_a_requeueing_stop_is_kept_without_its_run`).
#[tokio::test]
async fn a_resumed_run_a_steer_joined_answered_session_unavailable_ends_its_input_with_the_run() {
    let restarted = restart_with_waiting_steers(
        Arc::new(crate::store::InMemoryRuntimeStore::new()),
        &["admitted before the restart F"],
        true,
    )
    .await;
    let steer = restarted.waiting[0].clone();
    let rig = &restarted.rig;
    settle_live_boundary_work(rig).await;
    rig.script
        .step_and_wait(RunnerStep::BoundaryThenToolCalls)
        .await;
    rig.wait_for_applied_durable(1).await;
    assert_eq!(
        rig.script.applied_durable(),
        vec![steer.clone()],
        "the steer joined the resumed run at one boundary"
    );
    rig.script.step(RunnerStep::FailSessionUnavailable);

    assert!(
        registration_ended(&rig.adapter, &rig.session_id).await,
        "the teardown ends the registration"
    );
    assert_eq!(
        settled_row(&restarted.store, &rig.session_id, &restarted.batch).await,
        ended_with_the_run_row(),
        "the run's input ends with the run and is not handed back to its lane"
    );
    let whole = stored_binding(&restarted.store, &rig.session_id, &restarted.batch).await;
    assert!(
        whole.0 == InputLifecycleState::Abandoned && whole.2.is_some() && !whole.3,
        "the whole stored row: ended, with its terminal and no stop's mark, so nothing of the \
         run is kept queued for the next start: {whole:?}"
    );
    assert_eq!(
        rig.script.primitives(),
        vec![vec![restarted.batch.clone()]],
        "the resumed run is dispatched once, and its input is never dispatched as another run"
    );
    assert!(
        rig_executor_stopped(rig).await,
        "the teardown stops the executor"
    );
    assert_eq!(
        standing_tail_run(&restarted.store, &rig.session_id).await,
        Some(restarted.crashed_run.clone()),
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

/// CONTROL, green before and after: a cancelled resumed run is settled as
/// cancelled. Its input ends as cancelled, its tail is closed in this
/// process, and the runtime keeps serving: the next input runs as a new run
/// that carries only itself.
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
    assert!(
        tail_closed(&restarted.store, &rig.session_id).await,
        "the cancelled run's tail is closed in this process"
    );
    a_later_input_runs(rig).await;
    assert_eq!(
        scripted_dispatches(rig).len(),
        2,
        "counted once the later input has ended: the resumed run and the later input's run, \
         nothing else"
    );
}

// ---------------------------------------------------------------------------
// The next start after the close
// ---------------------------------------------------------------------------

/// The next start after a failed resumed run was closed in the process finds
/// nothing to close: the store's recovery answers that the committed
/// document is already aligned, the document still holds the run's rows and
/// one notice, a fresh runtime over that store marks no run resumable and
/// dispatches nothing, and an input admitted to it runs once as a new
/// ordinary run that carries only itself. RED before: the earlier runtime
/// left the tail standing, so the first bound here was not met.
async fn the_next_start_after_the_close_finds_nothing_to_close(
    store: Arc<dyn crate::store::RuntimeStore>,
) {
    let restarted = restart_with_waiting_steers(Arc::clone(&store), &[], true).await;
    let session_id = restarted.rig.session_id.clone();
    let batch = restarted.batch.clone();
    let kept_rows = standing_tail_rows(&store, &session_id).await;
    restarted.rig.script.step(RunnerStep::FailKeepingImage);
    assert!(
        tail_closed(&store, &session_id).await,
        "the failed resumed run's tail is closed in the earlier process"
    );
    assert_eq!(
        settled_row(&store, &session_id, &batch).await,
        ended_with_the_run_row(),
        "the run's input ended with the run"
    );
    // The earlier runtime is brought to rest before the next start, as when
    // its surface unregisters the session: a start in another runtime that
    // raced its writes would not be what a restart meets.
    crate::meerkat_machine::tests::unregister_until_terminal(&restarted.rig.adapter, &session_id)
        .await
        .expect("the earlier runtime unregisters");
    let closed_rows = committed_rows(&store, &session_id).await;
    assert_closed_once_with_its_rows_kept(&closed_rows, &kept_rows);
    std::mem::forget(restarted);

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
    let recovery = crate::recovery::recover_durable_tail(store.as_ref(), &session_id)
        .await
        .expect("the next start's recovery answers");
    assert!(
        matches!(
            recovery,
            crate::recovery::DurableTailRecoveryOutcome::AlreadyAligned { .. }
        ),
        "nothing is left to close: {recovery:?}"
    );
    assert_eq!(
        committed_rows(&store, &session_id).await,
        closed_rows,
        "the run is closed once: no second notice"
    );

    let dispatches = Arc::new(std::sync::Mutex::new(Vec::new()));
    next.ensure_session_with_executor(
        session_id.clone(),
        Box::new(AnsweringExecutor {
            answer: ResumedDispatchAnswer::RefusedBeforeItRan,
            hold: None,
            dispatches: Arc::clone(&dispatches),
            stopped: Arc::new(Notify::new()),
            stop_reasons: Arc::new(std::sync::Mutex::new(Vec::new())),
        }),
    )
    .await
    .expect("install the next start's executor");
    let later = queued_prompt("admitted after the next start");
    let later_id = later.id().clone();
    let (outcome, _completion) = next
        .accept_input_with_completion(&session_id, later)
        .await
        .expect("the fresh runtime admits the later input");
    assert!(outcome.is_accepted());
    assert_eq!(
        settled_row(&store, &session_id, &later_id).await,
        consumed_row(),
        "the later input runs and is consumed"
    );
    assert_eq!(
        kinds_and_inputs(&dispatches.lock().unwrap()),
        vec![(
            Some(RuntimeExecutionKind::ContentTurn),
            vec![later_id.clone()]
        )],
        "counted once the later input has ended: one ordinary run, carrying only the later \
         input; the failed run's input was never dispatched at the next start"
    );
    assert_eq!(
        stored_row(&store, &session_id, &batch).await,
        ended_with_the_run_row(),
        "the failed run's input stays ended"
    );
    assert_eq!(
        standing_tail_run(&store, &session_id).await,
        None,
        "no tail stands after the later run"
    );
}

#[tokio::test]
async fn the_next_start_after_a_failed_resumed_run_was_closed_finds_nothing_to_close() {
    the_next_start_after_the_close_finds_nothing_to_close(Arc::new(
        crate::store::InMemoryRuntimeStore::new(),
    ))
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn sqlite_the_next_start_after_a_failed_resumed_run_was_closed_finds_nothing_to_close() {
    let directory = tempfile::tempdir().unwrap();
    the_next_start_after_the_close_finds_nothing_to_close(Arc::new(
        crate::store::SqliteRuntimeStore::new(directory.path().join("runtime.sqlite")).unwrap(),
    ))
    .await;
}

// ---------------------------------------------------------------------------
// A restart at the settlement boundary
// ---------------------------------------------------------------------------

/// The runtime dies at the settlement boundary: after the loop committed
/// the resumed run's failure with the run's input ended, and before it
/// closed the run's tail (a gate in the loop holds it there, and it is
/// never let go). The store then holds the run's input ended, the tail
/// standing and the input queued behind the run untouched. The next start
/// closes the run once: the store's recovery commits the tail as an
/// interrupted run with every row kept and one notice, a second recovery
/// finds nothing to close, no run is resumable, the queued input runs once
/// as a new ordinary run that carries only itself, and the failed run's
/// input is never dispatched again. RED before: the loop never reached the
/// boundary, because it stopped the executor instead of settling the run.
async fn a_restart_at_the_settlement_boundary_closes_the_run_once(
    store: Arc<dyn crate::store::RuntimeStore>,
) {
    let restarted = restart_with_waiting_steers(Arc::clone(&store), &[], true).await;
    let session_id = restarted.rig.session_id.clone();
    let batch = restarted.batch.clone();
    let crashed_run = restarted.crashed_run.clone();
    let kept_rows = standing_tail_rows(&store, &session_id).await;
    let behind = queued_prompt("queued behind the resumed run");
    let behind_id = behind.id().clone();
    restarted.rig.admit(behind).await;
    let (reached, release) = restarted
        .rig
        .adapter
        .arm_runtime_loop_before_failed_resumed_run_tail_close_test_hook(session_id.clone());

    restarted.rig.script.step(RunnerStep::FailKeepingImage);
    tokio::time::timeout(Duration::from_secs(10), reached)
        .await
        .expect("the loop reaches the settlement boundary")
        .expect("the gate reports");

    assert_eq!(
        stored_row(&store, &session_id, &batch).await,
        ended_with_the_run_row(),
        "at the boundary the run's input is ended in the store"
    );
    assert_eq!(
        standing_tail_run(&store, &session_id).await,
        Some(crashed_run.clone()),
        "at the boundary the run's tail still stands"
    );
    assert_eq!(
        stored_row(&store, &session_id, &behind_id).await.1,
        None,
        "the input queued behind the run is not ended"
    );
    assert_eq!(
        restarted.rig.script.primitives(),
        vec![vec![batch.clone()]],
        "nothing is dispatched after the resumed run"
    );
    // The runtime is never let past the gate and never driven again, as
    // when its process dies there.
    std::mem::forget(release);
    std::mem::forget(restarted);

    // The next start registers the session first: its registration replaces
    // the dead runtime's row, which the recovery would read as not quiescent.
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
        "the next start marks no run resumable: the run is not resumed"
    );
    let recovery = crate::recovery::recover_durable_tail(store.as_ref(), &session_id)
        .await
        .expect("the next start's recovery answers");
    assert!(
        matches!(
            recovery,
            crate::recovery::DurableTailRecoveryOutcome::Committed {
                disposition:
                    crate::meerkat_machine::dsl::DurableTailRecoveryDisposition::RepairAndCommitInterrupted,
                ..
            }
        ),
        "the next start closes the run as interrupted: {recovery:?}"
    );
    let closed_rows = committed_rows(&store, &session_id).await;
    assert_closed_once_with_its_rows_kept(&closed_rows, &kept_rows);
    assert_eq!(
        standing_tail_run(&store, &session_id).await,
        None,
        "the close consumes the tail"
    );
    let again = crate::recovery::recover_durable_tail(store.as_ref(), &session_id)
        .await
        .expect("a second recovery answers");
    assert!(
        matches!(
            again,
            crate::recovery::DurableTailRecoveryOutcome::AlreadyAligned { .. }
        ),
        "a second recovery finds nothing to close: {again:?}"
    );
    assert_eq!(
        committed_rows(&store, &session_id).await,
        closed_rows,
        "the run is closed once: no second notice"
    );

    let dispatches = Arc::new(std::sync::Mutex::new(Vec::new()));
    next.ensure_session_with_executor(
        session_id.clone(),
        Box::new(AnsweringExecutor {
            answer: ResumedDispatchAnswer::RefusedBeforeItRan,
            hold: None,
            dispatches: Arc::clone(&dispatches),
            stopped: Arc::new(Notify::new()),
            stop_reasons: Arc::new(std::sync::Mutex::new(Vec::new())),
        }),
    )
    .await
    .expect("install the next start's executor");
    assert_eq!(
        settled_row(&store, &session_id, &behind_id).await,
        consumed_row(),
        "the input queued behind the run runs at the next start and is consumed"
    );
    let later = queued_prompt("admitted after the next start");
    let later_id = later.id().clone();
    let (outcome, _completion) = next
        .accept_input_with_completion(&session_id, later)
        .await
        .expect("the fresh runtime admits the later input");
    assert!(outcome.is_accepted());
    assert_eq!(
        settled_row(&store, &session_id, &later_id).await,
        consumed_row(),
        "a later input runs at the next start and is consumed"
    );
    assert_eq!(
        kinds_and_inputs(&dispatches.lock().unwrap()),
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
        "counted once the later input has ended: the queued input ran once, alone, then the \
         later input; the failed run's input was never dispatched at the next start"
    );
    assert_eq!(
        stored_row(&store, &session_id, &batch).await,
        ended_with_the_run_row(),
        "the failed run's input stays ended"
    );
    assert_eq!(
        standing_tail_run(&store, &session_id).await,
        None,
        "no tail stands after the queued input's run"
    );
}

#[tokio::test]
async fn a_restart_at_the_settlement_boundary_of_a_failed_resumed_run_closes_it_once() {
    a_restart_at_the_settlement_boundary_closes_the_run_once(Arc::new(
        crate::store::InMemoryRuntimeStore::new(),
    ))
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn sqlite_a_restart_at_the_settlement_boundary_of_a_failed_resumed_run_closes_it_once() {
    let directory = tempfile::tempdir().unwrap();
    a_restart_at_the_settlement_boundary_closes_the_run_once(Arc::new(
        crate::store::SqliteRuntimeStore::new(directory.path().join("runtime.sqlite")).unwrap(),
    ))
    .await;
}

// ---------------------------------------------------------------------------
// The stored reason, its receipt, and the reload mark
// ---------------------------------------------------------------------------

/// What a reader of the settled input gets, in the shape Meta's
/// announcements read it: the stored phase and terminal outcome, and the
/// completion type of the final receipt. The receipt is the failed run's
/// own, unchanged (`abandoned_with_error`); the reason beside it is what
/// says the input may have been carried out and must not be delivered again
/// on its own. The same stored row without its receipt is not read as an
/// input that ended without one: that read fails closed.
#[tokio::test]
async fn the_input_of_a_failed_resumed_run_stores_its_reason_beside_the_failed_runs_receipt() {
    use crate::SessionServiceRuntimeExt as _;
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let restarted = restart_with_waiting_steers(Arc::clone(&store), &[], true).await;
    let rig = &restarted.rig;
    rig.script.step(RunnerStep::FailKeepingImage);
    assert!(
        tail_closed(&store, &rig.session_id).await,
        "the failed resumed run's tail is closed in this process"
    );
    assert_eq!(
        settled_row(&store, &rig.session_id, &restarted.batch).await,
        ended_with_the_run_row(),
        "the run's input ends with the run"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let receipt = loop {
        let read = rig
            .adapter
            .input_terminal_completion(&rig.session_id, &restarted.batch)
            .await;
        match read {
            Ok(Some(receipt)) => break receipt,
            other => assert!(
                tokio::time::Instant::now() < deadline,
                "the settled input's receipt becomes final: {other:?}"
            ),
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    let stored = store
        .load_input_state(
            &MeerkatMachine::logical_runtime_id(&rig.session_id),
            &restarted.batch,
        )
        .await
        .expect("the input's stored row reads")
        .expect("the input keeps a stored row");
    assert_eq!(
        serde_json::json!({
            "phase": serde_json::to_value(stored.seed.phase).unwrap(),
            "terminal_outcome": serde_json::to_value(&stored.seed.terminal_outcome).unwrap(),
            "completion": serde_json::to_value(&receipt).unwrap()["completion_type"],
        }),
        serde_json::json!({
            "phase": "abandoned",
            "terminal_outcome": { "outcome_type": "abandoned", "reason": "resumed_run_failed" },
            "completion": "abandoned_with_error",
        }),
        "the reading of the settled input: the failed run's receipt, and the input's reason"
    );

    let mut without_receipt = stored.clone();
    without_receipt.state.terminal_completion = None;
    assert!(
        crate::input_state::receipt_less_terminal(&without_receipt).is_err(),
        "a row with this reason and no receipt is not read as an input that ended without one"
    );
}

/// A stored reason no binary knows is not read as any reason: the terminal
/// outcome does not decode, so nothing is concluded from it.
#[test]
fn a_stored_reason_no_binary_knows_does_not_decode() {
    let unknown =
        serde_json::from_value::<crate::input_state::InputTerminalOutcome>(serde_json::json!({
            "outcome_type": "abandoned",
            "reason": "a_reason_no_binary_knows",
        }));
    assert!(
        unknown.is_err(),
        "an unknown reason has no default: {unknown:?}"
    );
}

/// PIN, green before and after: a reload mark set through a registration's
/// own durability health reaches that registration only. The registration
/// of the kept-steer row is marked; the session is then registered again in
/// the same runtime, as a reload does; the successor is ready, and a mark
/// set late through the earlier registration's health leaves it ready. The
/// loop sets its marks through its own driver's health while it still holds
/// its authority, so a successor cannot be reached by one. The row also
/// reads what that reload dispatches: nothing of the run was settled, so the
/// same run resumes from its tail and goes to an executor again.
///
/// Why no row fails on the earlier form of the mark (by the session's id,
/// after the loop had released its authority): that form reaches a
/// successor only when the successor registers between the release and the
/// mark, a window inside one function of the loop that a test cannot open
/// without a hook at that point in the product. This row therefore pins the
/// property the present form relies on, and is green before and after.
#[tokio::test]
async fn a_reload_mark_of_a_failed_resumed_run_does_not_reach_a_successor_registration() {
    let (restarted, _steer) =
        a_failed_resumed_run_beside_a_steer(SteerAtTheFailure::JoinedAndKept).await;
    let rig = &restarted.rig;
    assert_eq!(
        reload_asked_by(rig).await.as_deref(),
        Some("failed_resumed_run_applied_join"),
        "the earlier registration is marked for a reload"
    );
    let earlier_health = registration_health(rig).await;

    // The reload: the machine discards the marked registration and
    // publishes a cold successor from the store; the rig then attaches its
    // executor to that successor.
    let witness = rig
        .adapter
        .current_session_registration_witness(&rig.session_id)
        .await
        .expect("the marked registration has a witness");
    let disposition = rig
        .adapter
        .recover_or_discard_reload_required_registration_if_current(&witness)
        .await
        .expect("the reload of the marked registration");
    assert!(
        matches!(
            disposition,
            crate::meerkat_machine::ReloadRequiredRegistrationDisposition::Discarded
        ),
        "the reload replaces the marked registration: {disposition:?}"
    );
    let successor =
        DurableSteerRig::with_adapter_for_session(Arc::clone(&rig.adapter), rig.session_id.clone())
            .await;
    successor.wait_for_apply_calls(1).await;
    assert_eq!(
        scripted_dispatches(&successor),
        vec![(
            restarted.crashed_run.clone(),
            Some(RuntimeExecutionKind::ResumeRun),
            vec![restarted.batch.clone()],
        )],
        "nothing of the run was settled, so the reload resumes the same run from its tail: \
         the run goes to an executor again"
    );
    let successor_health = registration_health(&successor).await;
    assert!(
        successor_health.require_ready().is_ok(),
        "the successor registration starts ready"
    );
    earlier_health.mark_reload_required(
        "late_mark_of_the_earlier_registration",
        "a mark set after the successor registered",
    );
    assert!(
        earlier_health.require_ready().is_err(),
        "the earlier registration stays marked"
    );
    assert!(
        successor_health.require_ready().is_ok(),
        "a mark of the earlier registration does not reach its successor"
    );
}

/// Refuses its first dispatch with a request refused with nothing applied
/// (a refused reasoning effort level) and completes every later one.
struct RefusesItsFirstRequest {
    refused: bool,
    dispatches: Arc<std::sync::Mutex<Vec<Dispatch>>>,
}

#[async_trait::async_trait]
impl CoreExecutor for RefusesItsFirstRequest {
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
        if !std::mem::replace(&mut self.refused, true) {
            let refusal = refused_reasoning_effort();
            return Err(CoreExecutorError::apply_failed(
                meerkat_core::lifecycle::core_executor::CoreApplyFailureCause::runtime_turn(
                    refusal.to_string(),
                )
                .with_reason(
                    meerkat_core::event::AgentErrorReason::ReasoningEffortRefused {
                        refusal: Box::new(refusal),
                    },
                ),
            ));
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
        Ok(())
    }
}

/// CONTROL, green before and after, beside the row with both facts
/// ([`the_input_of_a_failed_resumed_run_stores_its_reason_beside_the_failed_runs_receipt`]):
/// an ordinary run, with no restart and no committed round, whose request is
/// refused with nothing applied. Its input's reading has the same kind of
/// receipt, the failed run's (`abandoned_with_error`), and no such reason:
/// it ends `never_executed`, which is true of it. So a reader that holds
/// the input of a failed resumed run can tell the two apart by the reason
/// alone, and the ordinary case keeps the reading it had. The refused input
/// is not dispatched again by the runtime either way; whether a consumer
/// offers its content again is that consumer's policy, and this reading is
/// the one it may act on.
#[tokio::test]
async fn an_ordinary_refused_request_keeps_its_own_reading_beside_a_failed_resumed_run() {
    use crate::SessionServiceRuntimeExt as _;
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let session_id = SessionId::new();
    let machine = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let _bindings = machine
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare generated runtime bindings");
    let dispatches = Arc::new(std::sync::Mutex::new(Vec::new()));
    machine
        .ensure_session_with_executor(
            session_id.clone(),
            Box::new(RefusesItsFirstRequest {
                refused: false,
                dispatches: Arc::clone(&dispatches),
            }),
        )
        .await
        .expect("install the executor");

    let refused = queued_prompt("an ordinary request that is refused");
    let refused_id = refused.id().clone();
    let (outcome, _completion) = machine
        .accept_input_with_completion(&session_id, refused)
        .await
        .expect("the runtime admits the request");
    assert!(outcome.is_accepted());
    let ordinary_end = settled_row(&store, &session_id, &refused_id).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let receipt = loop {
        let read = machine
            .input_terminal_completion(&session_id, &refused_id)
            .await;
        match read {
            Ok(Some(receipt)) => break receipt,
            other => assert!(
                tokio::time::Instant::now() < deadline,
                "the refused input's receipt becomes final: {other:?}"
            ),
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    let ordinary_reading = serde_json::json!({
        "phase": serde_json::to_value(ordinary_end.0).unwrap(),
        "terminal_outcome": serde_json::to_value(&ordinary_end.1).unwrap(),
        "completion": serde_json::to_value(&receipt).unwrap()["completion_type"],
    });
    assert_eq!(
        ordinary_reading,
        serde_json::json!({
            "phase": "abandoned",
            "terminal_outcome": { "outcome_type": "abandoned", "reason": "never_executed" },
            "completion": "abandoned_with_error",
        }),
        "an ordinary refused request: the failed run's receipt, and `never_executed`"
    );
    let resumed_reading = serde_json::json!({
        "phase": "abandoned",
        "terminal_outcome": { "outcome_type": "abandoned", "reason": "resumed_run_failed" },
        "completion": "abandoned_with_error",
    });
    assert_eq!(
        (
            ordinary_reading["phase"] == resumed_reading["phase"],
            ordinary_reading["completion"] == resumed_reading["completion"],
            ordinary_reading["terminal_outcome"]["reason"].clone(),
            resumed_reading["terminal_outcome"]["reason"].clone(),
        ),
        (
            true,
            true,
            serde_json::json!("never_executed"),
            serde_json::json!("resumed_run_failed"),
        ),
        "the reading of an ordinary refused request and of a failed resumed run's input differ \
         in the reason alone"
    );

    let later = queued_prompt("admitted after the refusal");
    let later_id = later.id().clone();
    let (outcome, _completion) = machine
        .accept_input_with_completion(&session_id, later)
        .await
        .expect("the runtime admits the later input");
    assert!(outcome.is_accepted());
    assert_eq!(
        settled_row(&store, &session_id, &later_id).await,
        consumed_row(),
        "a later input runs and is consumed"
    );
    assert_eq!(
        kinds_and_inputs(&dispatches.lock().unwrap()),
        vec![
            (
                Some(RuntimeExecutionKind::ContentTurn),
                vec![refused_id.clone()]
            ),
            (
                Some(RuntimeExecutionKind::ContentTurn),
                vec![later_id.clone()]
            ),
        ],
        "counted once the later input has ended: the refused request was dispatched once, \
         then the later input alone"
    );
}

/// An input a committed round of the run had already applied ends with the
/// failed resumed run as its staged input does: abandoned with the reason
/// `resumed_run_failed`, never as consumed. A consumed terminal would carry
/// no reason, and the reason is what tells a reader that the run may have
/// carried the input out. The applied input is stood by the rig: a steer
/// admitted before the restart whose stored row is set to `Applied` and
/// bound to the run, and which the run's stood tail lists in its cursor
/// beside the batch input. RED with the applied inputs put back to
/// consumed: the row reads (Consumed, Consumed).
#[tokio::test]
async fn an_input_a_committed_round_applied_ends_with_the_failed_resumed_run() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let abandoned =
        abandon_with_waiting_steers(&store, &["applied by a committed round E"], false).await;
    let applied = abandoned.waiting[0].clone();
    let runtime_id = MeerkatMachine::logical_runtime_id(&abandoned.session_id);
    let mut row = store
        .load_input_state(&runtime_id, &applied)
        .await
        .expect("load E's row")
        .expect("E's row is stored");
    row.seed.phase = InputLifecycleState::Applied;
    row.seed.last_run_id = Some(abandoned.crashed_run.clone());
    store
        .persist_input_state(
            &runtime_id,
            &crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(row)
                .expect("an applied row bound to the run"),
        )
        .await
        .expect("stand E's row as applied by the run");
    super::next_request_recovery::observed_today::stand_continuable_run_tail(
        &store,
        &abandoned.session_id,
        &abandoned.crashed_run,
        &[abandoned.batch.clone(), applied.clone()],
    )
    .await;

    let restarted = restart_over(Arc::clone(&store), abandoned).await;
    let rig = &restarted.rig;
    let resumed = scripted_dispatches(rig);
    assert_eq!(
        resumed
            .iter()
            .map(|(run_id, kind, _)| (run_id.clone(), *kind))
            .collect::<Vec<_>>(),
        vec![(
            restarted.crashed_run.clone(),
            Some(RuntimeExecutionKind::ResumeRun)
        )],
        "the restart resumes the same run"
    );
    let mut bound = resumed[0].2.clone();
    bound.sort_by_key(ToString::to_string);
    let mut expected = vec![restarted.batch.clone(), applied.clone()];
    expected.sort_by_key(ToString::to_string);
    assert_eq!(
        bound, expected,
        "the resumed run carries both bound inputs, the staged one and the applied one"
    );

    rig.script.step(RunnerStep::FailKeepingImage);
    assert!(
        tail_closed(&store, &rig.session_id).await,
        "the failed resumed run's tail is closed in this process"
    );
    assert_eq!(
        settled_row(&store, &rig.session_id, &restarted.batch).await,
        ended_with_the_run_row(),
        "the staged input ends with the run"
    );
    assert_eq!(
        settled_row(&store, &rig.session_id, &applied).await,
        ended_with_the_run_row(),
        "the applied input ends with the run under the same reason, not as consumed"
    );
    assert_eq!(
        (
            final_completion_type(rig, &restarted.batch).await,
            final_completion_type(rig, &applied).await,
        ),
        (
            serde_json::json!("abandoned_with_error"),
            serde_json::json!("abandoned_with_error"),
        ),
        "each bound input keeps the failed run's receipt: the reason never stands without one"
    );

    let later_id = a_later_input_runs(rig).await;
    assert_eq!(
        rig.script.primitives().len(),
        2,
        "counted once a later input has ended: the resumed run and the later input's run"
    );
    assert_eq!(
        rig.script.primitives()[1],
        vec![later_id],
        "the later input runs alone: neither bound input is dispatched again"
    );
}

/// A terminal peer response of the kind that starts a run of its own: the
/// runtime appends its notice and runs a content turn.
fn terminal_peer_response() -> Input {
    Input::Peer(crate::input::PeerInput {
        directed_interaction_id: None,
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        sender_taint: None,
        header: steer_header(crate::input::InputOrigin::Peer {
            peer_id: "11111111-1111-4111-8111-111111111111".into(),
            display_identity: Some("analyst-rt".into()),
            runtime_id: None,
        }),
        convention: Some(crate::input::PeerConvention::ResponseTerminal {
            request_id: "22222222-2222-4222-8222-222222222222".into(),
            status: crate::input::ResponseTerminalStatus::Completed,
        }),
        content: String::new().into(),
        payload: Some(serde_json::json!({
            "request_intent": "checksum_token",
            "request_subject": "alpha beta gamma",
            "token": "birch seventeen"
        })),
        handling_mode: None,
        in_reply_to: None,
    })
}

/// Wait for the restart's resumed dispatch to reach the executor. Where none
/// comes within the bound, fail with the final receipt of `input`, which
/// carries the words of whatever ended the run before the executor was
/// asked.
async fn wait_for_the_resumed_dispatch(rig: &DurableSteerRig, input: &InputId) {
    use crate::SessionServiceRuntimeExt as _;
    let mut observable = rig.script.applies_observable.subscribe();
    let dispatched = tokio::time::timeout(
        Duration::from_secs(5),
        observable.wait_for(|applies| *applies >= 1),
    )
    .await
    .is_ok();
    if dispatched {
        return;
    }
    let receipt = rig
        .adapter
        .input_terminal_completion(&rig.session_id, input)
        .await
        .map(|receipt| receipt.map(|receipt| serde_json::to_value(&receipt).ok()));
    panic!(
        "the resumed run never reached the executor; the input's final receipt reads {receipt:?}"
    );
}

/// The turn-state site, for a run a terminal peer response started. Its
/// first dispatch carries the intent "append the notice and run", which the
/// loop's turn-state preparation accepts only for a content turn. When the
/// run resumes from its tail its dispatch is a resumed run WITHOUT that
/// intent: the content turn the response started carried it out, and the
/// tail holds the notice. So the preparation admits the resumed dispatch,
/// the executor is asked for the same run with the response as its input,
/// the run ends and the response is consumed. RED before: the resumed
/// dispatch kept the intent beside the resumed kind, the preparation
/// refused it before the executor was asked, and the response ended with
/// the run (`resumed_run_failed`), its work never continued.
///
/// The tail is stood by the rig, as in the rows above; the first dispatch
/// and the resume are the runtime's own.
#[tokio::test]
async fn a_resumed_run_of_a_terminal_peer_response_reaches_the_executor_and_ends_consumed() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let crashed = DurableSteerRig::persistent(Arc::clone(&store)).await;
    let session_id = crashed.session_id.clone();
    let response = terminal_peer_response();
    let batch = response.id().clone();
    crashed.admit(response).await;
    tokio::time::timeout(
        Duration::from_secs(5),
        crashed.script.apply_started.notified(),
    )
    .await
    .expect("the response's own run starts");
    let first = scripted_dispatches(&crashed);
    assert_eq!(
        first
            .iter()
            .map(|(_, kind, inputs)| (*kind, inputs.clone()))
            .collect::<Vec<_>>(),
        vec![(Some(RuntimeExecutionKind::ContentTurn), vec![batch.clone()])],
        "the response starts a content turn of its own"
    );
    assert_eq!(
        crashed.script.primitive_metadata()[0]
            .1
            .as_ref()
            .and_then(|metadata| metadata.peer_response_terminal_apply_intent),
        Some(
            meerkat_core::lifecycle::run_primitive::PeerResponseTerminalApplyIntent::AppendContentAndRun
        ),
        "the first dispatch carries the apply intent, as before"
    );
    let crashed_run = crashed
        .script
        .active_run
        .lock()
        .unwrap()
        .clone()
        .expect("active run");
    super::next_request_recovery::observed_today::stand_continuable_run_tail(
        &store,
        &session_id,
        &crashed_run,
        std::slice::from_ref(&batch),
    )
    .await;
    // The first runtime is never driven again, as when its process dies with
    // the run open.
    std::mem::forget(crashed);

    let rig = DurableSteerRig::with_adapter_for_session(
        Arc::new(
            MeerkatMachine::persistent_without_blobs(Arc::clone(&store))
                .expect("persistent machine"),
        ),
        session_id,
    )
    .await;
    wait_for_the_resumed_dispatch(&rig, &batch).await;
    let resumed = scripted_dispatches(&rig);
    assert_eq!(
        resumed,
        vec![(
            crashed_run.clone(),
            Some(RuntimeExecutionKind::ResumeRun),
            vec![batch.clone()]
        )],
        "the preparation admits the resumed dispatch: the executor is asked for the same run, \
         as a resumed run, with the response as its input"
    );
    assert_eq!(
        rig.script.primitive_metadata()[0]
            .1
            .as_ref()
            .and_then(|metadata| metadata.peer_response_terminal_apply_intent),
        None,
        "the resumed dispatch carries no apply intent: the first dispatch carried it out"
    );
    // The scripted runner commits no session document, so the hand-stood
    // tail leaves the store before the run's terminal.
    discard_the_stood_tail_of(&store, &rig.session_id).await;
    rig.script.step(RunnerStep::Finish);
    assert_eq!(
        settled_row(&store, &rig.session_id, &batch).await,
        consumed_row(),
        "the resumed run ends and the response is consumed"
    );
    let later_id = a_later_input_runs(&rig).await;
    assert_eq!(
        rig.script.primitives(),
        vec![vec![batch], vec![later_id]],
        "counted once a later input has ended: the response was handed to the executor once \
         after the restart, and the later input runs alone"
    );
}

/// The same run with a second bound input: a peer's steer that a committed
/// round of the response's run had applied. The resumed dispatch then
/// carries both inputs, so its primitive lists the steer's projection beside
/// the response's notice. It is still the resumed run of the content turn
/// the response started: it carries no apply intent, the preparation admits
/// it, and both inputs are consumed with the run.
///
/// The applied steer and the tail are stood by the rig, as in
/// `an_input_a_committed_round_applied_ends_with_the_failed_resumed_run`.
#[tokio::test]
async fn a_resumed_run_of_a_terminal_peer_response_that_a_steer_joined_reaches_the_executor() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let crashed = DurableSteerRig::persistent(Arc::clone(&store)).await;
    let session_id = crashed.session_id.clone();
    let response = terminal_peer_response();
    let batch = response.id().clone();
    crashed.admit(response).await;
    tokio::time::timeout(
        Duration::from_secs(5),
        crashed.script.apply_started.notified(),
    )
    .await
    .expect("the response's own run starts");
    let crashed_run = crashed
        .script
        .active_run
        .lock()
        .unwrap()
        .clone()
        .expect("active run");
    let steer = peer_steer("joined the response's run at a committed round");
    let joined = steer.id().clone();
    crashed.admit(steer).await;
    crashed.wait_for_waiting_delivery().await;
    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    let mut row = store
        .load_input_state(&runtime_id, &joined)
        .await
        .expect("load the steer's row")
        .expect("the steer's row is stored");
    row.seed.phase = InputLifecycleState::Applied;
    row.seed.last_run_id = Some(crashed_run.clone());
    store
        .persist_input_state(
            &runtime_id,
            &crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(row)
                .expect("an applied row bound to the run"),
        )
        .await
        .expect("stand the steer's row as applied by the run");
    super::next_request_recovery::observed_today::stand_continuable_run_tail(
        &store,
        &session_id,
        &crashed_run,
        &[batch.clone(), joined.clone()],
    )
    .await;
    // The first runtime is never driven again, as when its process dies with
    // the run open.
    std::mem::forget(crashed);

    let rig = DurableSteerRig::with_adapter_for_session(
        Arc::new(
            MeerkatMachine::persistent_without_blobs(Arc::clone(&store))
                .expect("persistent machine"),
        ),
        session_id,
    )
    .await;
    wait_for_the_resumed_dispatch(&rig, &batch).await;
    let resumed = scripted_dispatches(&rig);
    assert_eq!(
        resumed
            .iter()
            .map(|(run_id, kind, _)| (run_id.clone(), *kind))
            .collect::<Vec<_>>(),
        vec![(crashed_run.clone(), Some(RuntimeExecutionKind::ResumeRun))],
        "the preparation admits the resumed dispatch: the executor is asked for the same run, \
         as a resumed run"
    );
    let mut bound = resumed[0].2.clone();
    bound.sort_by_key(ToString::to_string);
    let mut expected = vec![batch.clone(), joined.clone()];
    expected.sort_by_key(ToString::to_string);
    assert_eq!(
        bound, expected,
        "the resumed run carries both bound inputs, the response and the applied steer"
    );
    assert_eq!(
        rig.script.primitive_metadata()[0]
            .1
            .as_ref()
            .and_then(|metadata| metadata.peer_response_terminal_apply_intent),
        None,
        "the resumed dispatch carries no apply intent"
    );
    // The scripted runner commits no session document, so the hand-stood
    // tail leaves the store before the run's terminal.
    discard_the_stood_tail_of(&store, &rig.session_id).await;
    rig.script.step(RunnerStep::Finish);
    assert_eq!(
        (
            settled_row(&store, &rig.session_id, &batch).await,
            settled_row(&store, &rig.session_id, &joined).await,
        ),
        (consumed_row(), consumed_row()),
        "the resumed run ends, and the response and the steer are consumed with it"
    );
}

/// The resumed run of a terminal peer response that then fails is settled
/// as any failed resumed run is: the response ends with the run under the
/// reason `resumed_run_failed`, which says neither that it ran nor that it
/// did not, keeps the failed run's receipt, and is never dispatched again.
/// That it now reaches the executor does not make it replayable: a second
/// dispatch would be a content turn and would append the response's notice
/// beside the one the run's committed rounds hold.
#[tokio::test]
async fn a_resumed_run_of_a_terminal_peer_response_that_fails_is_not_dispatched_again() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let crashed = DurableSteerRig::persistent(Arc::clone(&store)).await;
    let session_id = crashed.session_id.clone();
    let response = terminal_peer_response();
    let batch = response.id().clone();
    crashed.admit(response).await;
    tokio::time::timeout(
        Duration::from_secs(5),
        crashed.script.apply_started.notified(),
    )
    .await
    .expect("the response's own run starts");
    let crashed_run = crashed
        .script
        .active_run
        .lock()
        .unwrap()
        .clone()
        .expect("active run");
    super::next_request_recovery::observed_today::stand_continuable_run_tail(
        &store,
        &session_id,
        &crashed_run,
        std::slice::from_ref(&batch),
    )
    .await;
    // The first runtime is never driven again, as when its process dies with
    // the run open.
    std::mem::forget(crashed);

    let rig = DurableSteerRig::with_adapter_for_session(
        Arc::new(
            MeerkatMachine::persistent_without_blobs(Arc::clone(&store))
                .expect("persistent machine"),
        ),
        session_id,
    )
    .await;
    wait_for_the_resumed_dispatch(&rig, &batch).await;

    rig.script.step(RunnerStep::FailKeepingImage);
    assert!(
        tail_closed(&store, &rig.session_id).await,
        "the failed resumed run's tail is closed in this process"
    );
    assert_eq!(
        settled_row(&store, &rig.session_id, &batch).await,
        ended_with_the_run_row(),
        "the response ends with the run, under the reason that claims no outcome"
    );
    assert_eq!(
        final_completion_type(&rig, &batch).await,
        serde_json::json!("abandoned_with_error"),
        "the response keeps the failed run's receipt"
    );
    let later_id = a_later_input_runs(&rig).await;
    assert_eq!(
        kinds_and_inputs(&scripted_dispatches(&rig)),
        vec![
            (Some(RuntimeExecutionKind::ResumeRun), vec![batch.clone()]),
            (
                Some(RuntimeExecutionKind::ContentTurn),
                vec![later_id.clone()]
            ),
        ],
        "counted once a later input has ended: the response was dispatched once after the \
         restart, as the resumed run, and never again as a content turn"
    );
}

// ---------------------------------------------------------------------------
// An ordinary run whose tail holds committed work takes the same settlement
// ---------------------------------------------------------------------------

/// A round of `run_id` that asks for one tool call.
fn a_round_that_asks_for_a_call(run_id: &RunId) -> meerkat_core::types::BlockAssistantMessage {
    meerkat_core::types::BlockAssistantMessage {
        blocks: vec![meerkat_core::types::AssistantBlock::ToolUse {
            id: "the-runs-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string())
                .expect("raw tool arguments"),
            meta: None,
        }],
        stop_reason: Some(meerkat_core::types::StopReason::ToolUse),
        identity: meerkat_core::types::TranscriptMessageIdentity::default()
            .with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: Some(
            serde_json::from_value(serde_json::Value::String(uuid::Uuid::now_v7().to_string()))
                .expect("an assistant message id"),
        ),
    }
}

/// Leave in `store` a committed base of the session and, on it, a WholeBlob
/// provisional tail of `tail_run` whose document `write` filled in. Returns
/// the rows of that tail. The scripted runner writes no session document, so
/// the row stands the tail itself.
async fn stand_a_tail(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
    tail_run: &RunId,
    write: impl FnOnce(&mut meerkat_core::Session),
) -> Vec<meerkat_core::types::Message> {
    let runtime_id = MeerkatMachine::logical_runtime_id(session_id);
    let mut session = meerkat_core::Session::with_id(session_id.clone());
    session.push(meerkat_core::types::Message::User(
        meerkat_core::types::UserMessage::text("batch prompt keeps the runtime busy".to_string()),
    ));
    store
        .commit_session_snapshot(
            &runtime_id,
            crate::store::SerializedSessionSnapshot {
                session_snapshot: serde_json::to_vec(&session).unwrap().into(),
            },
        )
        .await
        .expect("the session's committed base");
    let base = store
        .load_whole_blob_store_authority(&runtime_id)
        .await
        .expect("read the committed base")
        .expect("a committed base");
    write(&mut session);
    let rows = session.messages().to_vec();
    let candidate = crate::store::PreparedWholeBlobProvisionalTail::prepare_from_session(
        base,
        tail_run.clone(),
        1,
        &session,
    )
    .expect("the tail's candidate");
    store
        .write_prepared_whole_blob_provisional_tail(&runtime_id, candidate)
        .await
        .expect("the run's tail");
    rows
}

/// How [`stand_a_tail_with_a_call`] leaves the tail naming its inputs.
#[derive(Debug, Clone, Copy)]
enum StoodTail<'a> {
    /// As the run's exit leaves it: a closing save, with no run cursor.
    ClosingSave,
    /// As a round commit leaves it: its run cursor binds these inputs.
    RoundCommit(&'a [InputId]),
}

/// Leave in `store` a WholeBlob provisional tail of `run_id` that holds a
/// call of the run: a round that asked for one tool call, that call's
/// result, and one user row for each of `joined`, the steers the run took in
/// after that round. Returns the rows of the tail.
async fn stand_a_tail_with_a_call(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
    run_id: &RunId,
    stood: StoodTail<'_>,
    joined: &[&str],
) -> Vec<meerkat_core::types::Message> {
    stand_a_tail(store, session_id, run_id, |session| {
        session.push(meerkat_core::types::Message::BlockAssistant(
            a_round_that_asks_for_a_call(run_id),
        ));
        session.push(meerkat_core::types::Message::tool_results(vec![
            meerkat_core::types::ToolResult::new(
                "the-runs-call".to_string(),
                "the call ran".to_string(),
                false,
            ),
        ]));
        for content in joined {
            session.push(meerkat_core::types::Message::User(
                meerkat_core::types::UserMessage::text((*content).to_string()),
            ));
        }
        if let StoodTail::RoundCommit(bound) = stood {
            session
                .set_run_cursor(&meerkat_core::SessionRunCursor::new(
                    run_id.clone(),
                    bound.to_vec(),
                    0,
                    meerkat_core::RunResumePoint::AwaitingModel,
                ))
                .expect("the run cursor is recorded");
        }
    })
    .await
}

/// A fresh runtime over `store` whose first, ordinary run is inside its
/// apply: the rig, the run's input and the run.
async fn an_ordinary_run_inside_its_apply(
    store: &Arc<dyn crate::store::RuntimeStore>,
) -> (DurableSteerRig, InputId, RunId) {
    let rig = DurableSteerRig::persistent(Arc::clone(store)).await;
    let batch = rig.start_busy_turn().await;
    let run_id = rig
        .script
        .active_run
        .lock()
        .unwrap()
        .clone()
        .expect("the run is inside its apply");
    (rig, batch, run_id)
}

/// A steer admitted to the rig's running run joins it at the run's next
/// boundary. Returns the steer and its waiter.
async fn a_steer_joins_the_running_run(
    rig: &DurableSteerRig,
    content: &str,
) -> (InputId, crate::completion::CompletionHandle) {
    let steer = peer_steer(content);
    let steer_id = steer.id().clone();
    let waiter = rig
        .admit(steer)
        .await
        .expect("the steer's admission answers with a waiter");
    rig.wait_for_waiting_delivery().await;
    rig.script
        .step_and_wait(RunnerStep::BoundaryThenToolCalls)
        .await;
    rig.wait_for_applied_durable(1).await;
    assert_eq!(
        rig.script.applied_durable(),
        vec![steer_id.clone()],
        "the steer joined the run at one boundary"
    );
    (steer_id, waiter)
}

/// An ordinary run that fails as a turn fails, with a call of the run in
/// its provisional tail, is closed in the process as a failed resumed run
/// is: its tail leaves the store, the committed document holds every row
/// the run committed and one interrupted notice, its input ends with it and
/// is never dispatched again, and the runtime is not stopped: an input
/// admitted afterwards runs once as a new run that carries only itself. RED
/// without the settlement: on main the run's input is dispatched again.
async fn a_failed_ordinary_run_with_a_call_is_closed_in_the_process(
    store: Arc<dyn crate::store::RuntimeStore>,
) {
    let (rig, batch, run_id) = an_ordinary_run_inside_its_apply(&store).await;
    let kept_rows = stand_a_tail_with_a_call(
        &store,
        &rig.session_id,
        &run_id,
        StoodTail::ClosingSave,
        &[],
    )
    .await;

    rig.script.step(RunnerStep::FailDiscardingImage);

    assert!(
        tail_closed(&store, &rig.session_id).await,
        "the failed run's tail is closed in this process"
    );
    assert_eq!(
        settled_row(&store, &rig.session_id, &batch).await,
        ended_with_the_run_row(),
        "the run's input ends with the run: it is never queued for another attempt"
    );
    assert_closed_once_with_its_rows_kept(
        &committed_rows(&store, &rig.session_id).await,
        &kept_rows,
    );
    assert_eq!(
        final_completion_type(&rig, &batch).await,
        serde_json::json!("abandoned_with_error"),
        "the input keeps the failed run's receipt"
    );
    assert!(
        !rig_executor_stopped(&rig).await,
        "the runtime is not stopped"
    );

    let later_id = a_later_input_runs(&rig).await;
    let dispatches = scripted_dispatches(&rig);
    assert_eq!(
        kinds_and_inputs(&dispatches),
        vec![
            (Some(RuntimeExecutionKind::ContentTurn), vec![batch.clone()]),
            (
                Some(RuntimeExecutionKind::ContentTurn),
                vec![later_id.clone()]
            ),
        ],
        "counted once the later input has ended: the failed run once, then the later input \
         alone, and nothing else"
    );
    assert_eq!(
        dispatches[0].0, run_id,
        "the first dispatch is the failed run"
    );
    assert_eq!(
        stored_row(&store, &rig.session_id, &batch).await,
        ended_with_the_run_row(),
        "the failed run's input stays ended"
    );
    assert_eq!(
        standing_tail_run(&store, &rig.session_id).await,
        None,
        "no tail stands after the later run"
    );
}

#[tokio::test]
async fn an_ordinary_run_that_fails_with_a_call_in_its_tail_is_closed_in_the_process() {
    a_failed_ordinary_run_with_a_call_is_closed_in_the_process(Arc::new(
        crate::store::InMemoryRuntimeStore::new(),
    ))
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn sqlite_an_ordinary_run_that_fails_with_a_call_in_its_tail_is_closed_in_the_process() {
    let directory = tempfile::tempdir().unwrap();
    a_failed_ordinary_run_with_a_call_is_closed_in_the_process(Arc::new(
        crate::store::SqliteRuntimeStore::new(directory.path().join("runtime.sqlite")).unwrap(),
    ))
    .await;
}

/// An input queued behind an ordinary run that fails with a call in its
/// tail runs once after it. The run's exit left its tail as a closing save,
/// which names no input, so the close is told the inputs that ended with the
/// run: the queued input is then not taken for the tail's own, the tail is
/// closed, and the queued input is dispatched as a new run that carries only
/// itself. RED without the settlement: on main the second dispatch carries
/// the failed run's input again. RED without the inputs told to the close:
/// the queued input holds the tail and the loop asks for a reload.
async fn an_input_queued_behind_runs_once_after_the_failed_ordinary_run(
    store: Arc<dyn crate::store::RuntimeStore>,
) {
    let (rig, batch, run_id) = an_ordinary_run_inside_its_apply(&store).await;
    let kept_rows = stand_a_tail_with_a_call(
        &store,
        &rig.session_id,
        &run_id,
        StoodTail::ClosingSave,
        &[],
    )
    .await;
    let behind = queued_prompt("queued behind the run");
    let behind_id = behind.id().clone();
    rig.admit(behind).await;

    rig.script.step(RunnerStep::FailDiscardingImage);

    assert!(
        tail_closed(&store, &rig.session_id).await,
        "the failed run's tail is closed in this process"
    );
    rig.wait_for_apply_calls(2).await;
    assert_closed_once_with_its_rows_kept(
        &committed_rows(&store, &rig.session_id).await,
        &kept_rows,
    );
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&behind_id, InputLifecycleState::Consumed)
        .await;
    let later_id = a_later_input_runs(&rig).await;

    assert_eq!(
        kinds_and_inputs(&scripted_dispatches(&rig)),
        vec![
            (Some(RuntimeExecutionKind::ContentTurn), vec![batch.clone()]),
            (
                Some(RuntimeExecutionKind::ContentTurn),
                vec![behind_id.clone()]
            ),
            (
                Some(RuntimeExecutionKind::ContentTurn),
                vec![later_id.clone()]
            ),
        ],
        "counted once a later input has ended: the queued input ran once, alone, after the \
         failed run, and the failed run's input was never dispatched again"
    );
    assert_eq!(
        stored_row(&store, &rig.session_id, &behind_id).await,
        consumed_row(),
        "the queued input ran and is consumed"
    );
    assert_eq!(
        stored_row(&store, &rig.session_id, &batch).await,
        ended_with_the_run_row(),
        "the failed run's input stays ended"
    );
    assert!(
        !rig_executor_stopped(&rig).await,
        "the runtime is not stopped"
    );
}

#[tokio::test]
async fn an_input_queued_behind_a_failed_ordinary_run_runs_once_after_it() {
    an_input_queued_behind_runs_once_after_the_failed_ordinary_run(Arc::new(
        crate::store::InMemoryRuntimeStore::new(),
    ))
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn sqlite_an_input_queued_behind_a_failed_ordinary_run_runs_once_after_it() {
    let directory = tempfile::tempdir().unwrap();
    an_input_queued_behind_runs_once_after_the_failed_ordinary_run(Arc::new(
        crate::store::SqliteRuntimeStore::new(directory.path().join("runtime.sqlite")).unwrap(),
    ))
    .await;
}

/// A steer that joined an ordinary run after the run's round, and whose
/// append the failing executor reports discarded with the run's image, is
/// consumed with the run when the run's closing save holds its content. The
/// join resolution puts the steer back in its lane; the close is told it
/// among the inputs that ended with the run, consumes it with the run, and
/// the driver adopts that terminal: the steer's waiter is told it was
/// consumed with the interrupted run, its content is in the committed
/// document once, and no turn carries it again. RED without the steer told
/// to the close: a follow-up turn carries the steer, whose content the
/// committed document already holds.
#[tokio::test]
async fn a_steer_the_closing_save_of_a_failed_ordinary_run_holds_is_consumed_with_the_run() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let (rig, batch, run_id) = an_ordinary_run_inside_its_apply(&store).await;
    let (steer, steer_waiter) =
        a_steer_joins_the_running_run(&rig, "joined after the run's round").await;
    let kept_rows = stand_a_tail_with_a_call(
        &store,
        &rig.session_id,
        &run_id,
        StoodTail::ClosingSave,
        &["joined after the run's round"],
    )
    .await;

    rig.script.step(RunnerStep::FailDiscardingImage);

    assert!(
        tail_closed(&store, &rig.session_id).await,
        "the failed run's tail is closed in this process"
    );
    assert_eq!(
        settled_row(&store, &rig.session_id, &steer).await,
        consumed_row(),
        "the steer is consumed with the run"
    );
    assert_eq!(
        stored_row(&store, &rig.session_id, &batch).await,
        ended_with_the_run_row(),
        "the run's input ends with the run"
    );
    assert_closed_once_with_its_rows_kept(
        &committed_rows(&store, &rig.session_id).await,
        &kept_rows,
    );
    let answered = tokio::time::timeout(Duration::from_secs(10), steer_waiter.try_wait())
        .await
        .expect("the steer's waiter is answered");
    assert!(
        matches!(
            &answered,
            Err(crate::completion::CompletionWaitError::ConsumedWithInterruptedRun {
                run_id: with,
            }) if *with == run_id
        ),
        "the steer's waiter is told the steer was consumed with the interrupted run: \
         {answered:?}"
    );

    let later_id = a_later_input_runs(&rig).await;
    assert_eq!(
        rig.script.primitives(),
        vec![vec![batch.clone()], vec![later_id]],
        "counted once a later input has ended: no turn carried the steer again"
    );
    assert!(
        !rig_executor_stopped(&rig).await,
        "the runtime is not stopped"
    );
}

/// A tail that still carries its run cursor is judged by the cursor. A
/// steer that joined an ordinary run after the round commit that wrote the
/// tail, and whose append the failing executor reports discarded, is not in
/// that tail, and the cursor does not list it: the close leaves it in its
/// lane although it is told the steer, and the steer takes one turn of its
/// own after the run is closed.
#[tokio::test]
async fn a_steer_the_round_commit_of_a_failed_ordinary_run_does_not_list_runs_once_after_it() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let (rig, batch, run_id) = an_ordinary_run_inside_its_apply(&store).await;
    let (steer, _steer_waiter) =
        a_steer_joins_the_running_run(&rig, "joined after the run's round commit").await;
    let kept_rows = stand_a_tail_with_a_call(
        &store,
        &rig.session_id,
        &run_id,
        StoodTail::RoundCommit(std::slice::from_ref(&batch)),
        &[],
    )
    .await;

    rig.script.step(RunnerStep::FailDiscardingImage);

    assert!(
        tail_closed(&store, &rig.session_id).await,
        "the failed run's tail is closed in this process"
    );
    rig.wait_for_apply_calls(2).await;
    assert_closed_once_with_its_rows_kept(
        &committed_rows(&store, &rig.session_id).await,
        &kept_rows,
    );
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&steer, InputLifecycleState::Consumed)
        .await;
    let later_id = a_later_input_runs(&rig).await;
    assert_eq!(
        rig.script.primitives(),
        vec![vec![batch.clone()], vec![steer.clone()], vec![later_id]],
        "counted once a later input has ended: one follow-up turn carried the steer alone, \
         and the failed run's input was never dispatched again"
    );
    assert_eq!(
        stored_row(&store, &rig.session_id, &batch).await,
        ended_with_the_run_row(),
        "the failed run's input stays ended"
    );
}

/// A steer that joined an ordinary run after the run's round and that the
/// failing executor keeps in the run's image is in that image but not in
/// the tail a close would commit. As for a resumed run, the loop settles
/// nothing of the run: no second dispatch follows, the tail stands, and the
/// run's input and the steer keep the rows they had, neither ended, for the
/// next start. The session service reports a failed turn's image as not
/// surviving, so it never reaches this.
#[tokio::test]
async fn a_steer_kept_in_the_image_of_a_failed_ordinary_run_is_left_for_the_next_start() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let (rig, batch, run_id) = an_ordinary_run_inside_its_apply(&store).await;
    let (steer, _steer_waiter) =
        a_steer_joins_the_running_run(&rig, "joined after the run's round").await;
    stand_a_tail_with_a_call(
        &store,
        &rig.session_id,
        &run_id,
        StoodTail::ClosingSave,
        &[],
    )
    .await;

    rig.script.step(RunnerStep::FailKeepingImage);

    assert_eq!(
        reload_asked_by(&rig).await.as_deref(),
        Some("failed_run_applied_join"),
        "the loop asks for a reload of this registration, for the kept steer"
    );
    assert_a_later_admission_is_refused(&rig, &store).await;
    assert_eq!(
        rig.script.primitives(),
        vec![vec![batch.clone()]],
        "counted once the reload was asked and an admission refused: nothing is dispatched \
         after the failed run"
    );
    assert!(
        !rig_executor_stopped(&rig).await,
        "the executor is asked for no stop: nothing is abandoned"
    );
    assert_eq!(
        standing_tail_run(&store, &rig.session_id).await,
        Some(run_id),
        "the run's tail stands for the next start"
    );
    let batch_row = stored_row(&store, &rig.session_id, &batch).await;
    let steer_row = stored_row(&store, &rig.session_id, &steer).await;
    assert_eq!(
        (&batch_row.1, &steer_row.1),
        (&None, &None),
        "neither the run's input nor the steer is ended: {batch_row:?} {steer_row:?}"
    );
}

/// The loop asks the store whether the failed run's tail holds committed
/// work, and the store cannot be read. The question stays open, so the loop
/// settles nothing of the run and replays nothing: it asks for a reload of
/// this registration (`failed_run_tail_read`), the run's waiter is answered
/// that the durable outcome is unknown, no second dispatch follows, the
/// executor is asked for no stop, the tail stands, and the run's input
/// keeps the row it had, not ended, for the next start. With the unread
/// answer taken as "holds none" the run's input would be dispatched again
/// over a round that may have carried a call out.
#[tokio::test]
async fn a_failed_ordinary_run_whose_tail_cannot_be_read_is_left_for_the_next_start() {
    let memory = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let store: Arc<dyn crate::store::RuntimeStore> = memory.clone();
    let rig = DurableSteerRig::persistent(Arc::clone(&store)).await;
    let prompt = queued_prompt("the run whose tail the store cannot read");
    let batch = prompt.id().clone();
    let waiter = rig
        .admit(prompt)
        .await
        .expect("the run's admission answers with a waiter");
    rig.wait_for_apply_calls(1).await;
    let run_id = rig
        .script
        .active_run
        .lock()
        .unwrap()
        .clone()
        .expect("the run is inside its apply");
    stand_a_tail_with_a_call(
        &store,
        &rig.session_id,
        &run_id,
        StoodTail::ClosingSave,
        &[],
    )
    .await;
    memory.refuse_whole_blob_provisional_tail_reads_for_test(true);

    rig.script.step(RunnerStep::FailDiscardingImage);

    assert_eq!(
        reload_asked_by(&rig).await.as_deref(),
        Some("failed_run_tail_read"),
        "the loop asks for a reload of this registration, for the tail it could not read"
    );
    let answered = tokio::time::timeout(Duration::from_secs(10), waiter.wait())
        .await
        .expect("the run's waiter is answered");
    assert!(
        matches!(
            &answered,
            Err(crate::completion::CompletionWaitError::DurableOutcomeUnknown { run_id: unknown })
                if *unknown == run_id
        ),
        "the run's waiter is told that the durable outcome is unknown: {answered:?}"
    );
    memory.refuse_whole_blob_provisional_tail_reads_for_test(false);
    assert_a_later_admission_is_refused(&rig, &store).await;
    assert_eq!(
        rig.script.primitives(),
        vec![vec![batch.clone()]],
        "counted once the reload was asked and an admission refused: nothing is dispatched \
         after the failed run"
    );
    assert!(
        !rig_executor_stopped(&rig).await,
        "the executor is asked for no stop: nothing is abandoned"
    );
    assert_eq!(
        standing_tail_run(&store, &rig.session_id).await,
        Some(run_id),
        "the run's tail stands for the next start"
    );
    let batch_row = stored_row(&store, &rig.session_id, &batch).await;
    assert_eq!(
        batch_row.1, None,
        "the run's input is not ended: {batch_row:?}"
    );
}

/// CONTROL: an ordinary run whose tail holds no call keeps its replay. The
/// tail stood here holds user rows only, as the tail of a run that asked
/// for no tool does; the loop reads that it holds no committed work and
/// hands the failure over as replayable, so the run's input is dispatched
/// again as a new run, and then completes.
#[tokio::test]
async fn an_ordinary_run_that_fails_with_no_call_in_its_tail_is_still_replayed() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let (rig, batch, run_id) = an_ordinary_run_inside_its_apply(&store).await;
    stand_a_tail(&store, &rig.session_id, &run_id, |session| {
        session.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("a row of a run that asked for no tool"),
        ));
    })
    .await;

    rig.script.step(RunnerStep::FailDiscardingImage);
    rig.wait_for_apply_calls(2).await;

    let dispatches = scripted_dispatches(&rig);
    assert_eq!(
        kinds_and_inputs(&dispatches),
        vec![
            (Some(RuntimeExecutionKind::ContentTurn), vec![batch.clone()]),
            (Some(RuntimeExecutionKind::ContentTurn), vec![batch.clone()]),
        ],
        "the failed run's input is dispatched again"
    );
    assert_ne!(dispatches[0].0, dispatches[1].0, "the replay is a new run");
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&batch, InputLifecycleState::Consumed)
        .await;
}

/// The one answer to whether a run's WholeBlob tail holds committed work of
/// the run, asked of the store as the session layer and the runtime loop
/// ask it: no tail and another run's tail hold none, whatever that other
/// tail's document holds; a tail without a call holds none, with or without
/// a cursor; a call of the run in the tail's document, a cursor that stages
/// one, and a cursor that records the run's re-base each hold it; and a
/// tail of the run whose cursor names another run counts, since nothing
/// proves whose work its document holds.
#[tokio::test]
async fn the_store_is_asked_whether_a_runs_tail_holds_committed_work() {
    async fn asked(
        write: Option<&(dyn Fn(&mut meerkat_core::Session, &RunId) + Sync)>,
        tail_of_another_run: bool,
    ) -> bool {
        let store: Arc<dyn crate::store::RuntimeStore> =
            Arc::new(crate::store::InMemoryRuntimeStore::new());
        let session_id = SessionId::new();
        let run_id = RunId::new();
        if let Some(write) = write {
            let tail_run = if tail_of_another_run {
                RunId::new()
            } else {
                run_id.clone()
            };
            stand_a_tail(&store, &session_id, &tail_run, |session| {
                write(session, &tail_run);
            })
            .await;
        }
        MeerkatMachine::run_tail_holds_committed_work(store.as_ref(), &session_id, &run_id)
            .await
            .expect("the store answers")
    }
    fn a_call(session: &mut meerkat_core::Session, run_id: &RunId) {
        session.push(meerkat_core::types::Message::BlockAssistant(
            a_round_that_asks_for_a_call(run_id),
        ));
    }
    fn a_cursor(
        session: &mut meerkat_core::Session,
        run_id: &RunId,
        resume_point: meerkat_core::RunResumePoint,
        rebased: bool,
    ) {
        let mut cursor =
            meerkat_core::SessionRunCursor::new(run_id.clone(), Vec::new(), 0, resume_point);
        cursor.rebased = rebased;
        session
            .set_run_cursor(&cursor)
            .expect("the run cursor is recorded");
    }

    assert!(!asked(None, false).await, "no tail holds none");
    assert!(
        !asked(Some(&a_call), true).await,
        "the tail of another run holds none of this run's"
    );
    assert!(
        !asked(
            Some(&|session, tail_run| a_cursor(
                session,
                tail_run,
                meerkat_core::RunResumePoint::AwaitingModel,
                false
            )),
            true
        )
        .await,
        "another run's round commit holds none of this run's: the tail is that run's, and its \
         document is not read for this one"
    );
    assert!(
        asked(
            Some(&|session, _run_id| a_cursor(
                session,
                &RunId::new(),
                meerkat_core::RunResumePoint::AwaitingModel,
                false
            )),
            false
        )
        .await,
        "a tail of this run whose cursor names another run counts: nothing proves whose work \
         the document holds"
    );
    assert!(
        !asked(Some(&|_session, _run_id| {}), false).await,
        "a closing save without a call holds none"
    );
    assert!(
        !asked(
            Some(&|session, run_id| a_cursor(
                session,
                run_id,
                meerkat_core::RunResumePoint::AwaitingModel,
                false
            )),
            false
        )
        .await,
        "a round commit without a call, of a run that never re-based, holds none"
    );
    assert!(
        asked(Some(&a_call), false).await,
        "a call of the run in the tail's document holds it"
    );
    assert!(
        asked(
            Some(&|session, run_id| a_cursor(
                session,
                run_id,
                meerkat_core::RunResumePoint::ToolsPending {
                    assistant_message: a_round_that_asks_for_a_call(run_id),
                },
                false
            )),
            false
        )
        .await,
        "a cursor that stages a call of the run holds it"
    );
    assert!(
        asked(
            Some(&|session, run_id| a_cursor(
                session,
                run_id,
                meerkat_core::RunResumePoint::AwaitingModel,
                true
            )),
            false
        )
        .await,
        "a cursor that records the run's re-base holds it"
    );
}

/// A document that does not decode counts: nothing proves that no call of
/// the run ran, or that its inputs are not committed.
#[test]
fn a_tail_document_that_does_not_decode_counts_as_committed_work() {
    assert!(MeerkatMachine::whole_blob_tail_holds_committed_work(
        &RunId::new(),
        b"not a session document"
    ));
}

/// A store that cannot say counts as applied. One that says its checkpoint
/// is applied holds committed work, and an incomplete intent holds none.
#[test]
fn a_store_that_cannot_say_counts_as_applied() {
    assert!(MeerkatMachine::head_canonical_checkpoint_holds_committed_work(None));
    assert!(MeerkatMachine::head_canonical_checkpoint_holds_committed_work(Some(true)));
    assert!(!MeerkatMachine::head_canonical_checkpoint_holds_committed_work(Some(false)));
}

/// The stored reason has two producers and one value. The input of an
/// ordinary run that failed with a call in its tail reads exactly as the
/// input of a failed resumed run reads
/// (`the_input_of_a_failed_resumed_run_stores_its_reason_beside_the_failed_runs_receipt`):
/// the stored phase and terminal outcome in their serialized form, and the
/// completion type of the final receipt, which is the failed run's own. A
/// reader that knows the reason `resumed_run_failed` reads both; no reader
/// meets a new value.
#[tokio::test]
async fn the_input_of_a_failed_ordinary_run_stores_the_reason_a_failed_resumed_runs_input_stores() {
    use crate::SessionServiceRuntimeExt as _;
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let (rig, batch, run_id) = an_ordinary_run_inside_its_apply(&store).await;
    stand_a_tail_with_a_call(
        &store,
        &rig.session_id,
        &run_id,
        StoodTail::ClosingSave,
        &[],
    )
    .await;
    rig.script.step(RunnerStep::FailDiscardingImage);
    assert!(
        tail_closed(&store, &rig.session_id).await,
        "the failed run's tail is closed in this process"
    );
    assert_eq!(
        settled_row(&store, &rig.session_id, &batch).await,
        ended_with_the_run_row(),
        "the run's input ends with the run"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let receipt = loop {
        let read = rig
            .adapter
            .input_terminal_completion(&rig.session_id, &batch)
            .await;
        match read {
            Ok(Some(receipt)) => break receipt,
            other => assert!(
                tokio::time::Instant::now() < deadline,
                "the settled input's receipt becomes final: {other:?}"
            ),
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    let stored = store
        .load_input_state(&MeerkatMachine::logical_runtime_id(&rig.session_id), &batch)
        .await
        .expect("the input's stored row reads")
        .expect("the input keeps a stored row");
    assert_eq!(
        serde_json::json!({
            "phase": serde_json::to_value(stored.seed.phase).unwrap(),
            "terminal_outcome": serde_json::to_value(&stored.seed.terminal_outcome).unwrap(),
            "completion": serde_json::to_value(&receipt).unwrap()["completion_type"],
        }),
        serde_json::json!({
            "phase": "abandoned",
            "terminal_outcome": { "outcome_type": "abandoned", "reason": "resumed_run_failed" },
            "completion": "abandoned_with_error",
        }),
        "the reading of the settled input: the failed run's receipt, and the reason a failed \
         resumed run's input stores"
    );
}

// ---------------------------------------------------------------------------
// A marked run whose tail holds committed work is not released to requeue
// ---------------------------------------------------------------------------

/// How the tail a row stands holds committed work of the run that the next
/// registration marks resumable.
#[derive(Debug, Clone, Copy)]
enum HeldWork {
    /// As a round's second commit leaves it: the call and its result are
    /// rows of the tail's document.
    CallAndResult,
    /// As a round's first commit leaves it: the tail's cursor stages the
    /// call, which may have been dispatched.
    StagedCall,
    /// The run re-based: its inputs are in the committed body.
    Rebase,
}

/// What is read when the release of a marked run is asked for.
#[derive(Debug, PartialEq, Eq)]
struct ReleaseAsked {
    /// Whether the release was refused, with a text that says the run is
    /// not released.
    refused: bool,
    /// The run the registration marks once the release was asked.
    marked_run: Option<RunId>,
    /// The run whose provisional tail stands in the store.
    tail_run: Option<RunId>,
    /// What the store holds of the run's input.
    stored: StoredBinding,
    /// What the executor was asked for once one was attached: the kind and
    /// the inputs of each dispatch.
    dispatches: Vec<(Option<RuntimeExecutionKind>, Vec<InputId>)>,
}

/// A run is abandoned with its process while its tail holds committed work
/// of it, `held`, and the next registration marks it resumable. Its host
/// asks for the run's release to an ordinary requeue
/// (`MeerkatMachine::release_resumable_run`), before any executor is
/// attached. The release is refused and releases nothing: the registration
/// keeps the run marked, the store keeps the run's tail and the input's row
/// as they were, and once an executor is attached the SAME run is asked for
/// again, as a resumed run, with its own input.
///
/// A release that was taken discarded the tail, the call's record with it,
/// and returned the input to its lane: the executor was asked for a new,
/// ordinary run of the input, which begins from a transcript without the
/// call.
async fn the_release_of_a_marked_run_that_holds_committed_work_is_refused(held: HeldWork) {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let Abandoned {
        session_id,
        batch,
        crashed_run,
        ..
    } = abandon_with_waiting_steers(&store, &[], false).await;
    let bound = std::slice::from_ref(&batch);
    match held {
        HeldWork::CallAndResult => {
            stand_a_tail_with_a_call(
                &store,
                &session_id,
                &crashed_run,
                StoodTail::RoundCommit(bound),
                &[],
            )
            .await;
        }
        HeldWork::StagedCall => {
            stand_a_tail(&store, &session_id, &crashed_run, |session| {
                session
                    .set_run_cursor(&meerkat_core::SessionRunCursor::new(
                        crashed_run.clone(),
                        bound.to_vec(),
                        0,
                        meerkat_core::RunResumePoint::ToolsPending {
                            assistant_message: a_round_that_asks_for_a_call(&crashed_run),
                        },
                    ))
                    .expect("the run cursor is recorded");
            })
            .await;
        }
        HeldWork::Rebase => {
            stand_a_tail(&store, &session_id, &crashed_run, |session| {
                let mut cursor = meerkat_core::SessionRunCursor::new(
                    crashed_run.clone(),
                    bound.to_vec(),
                    0,
                    meerkat_core::RunResumePoint::AwaitingModel,
                );
                cursor.rebased = true;
                session
                    .set_run_cursor(&cursor)
                    .expect("the run cursor is recorded");
            })
            .await;
        }
    }

    let machine = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let _bindings = machine
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare generated runtime bindings");
    assert_eq!(
        machine.resumable_run_id(&session_id).await,
        Some(crashed_run.clone()),
        "the next registration marks the run resumable"
    );
    let stored_before = stored_binding(&store, &session_id, &batch).await;
    assert_eq!(
        (stored_before.1.as_ref(), stored_before.2.as_ref()),
        (Some(&crashed_run), None),
        "the store holds the run's input bound to the run, with no terminal"
    );

    let released = machine
        .release_resumable_run(&session_id, &crashed_run)
        .await;
    let marked_run = machine.resumable_run_id(&session_id).await;
    let tail_run = standing_tail_run(&store, &session_id).await;
    let stored = stored_binding(&store, &session_id, &batch).await;
    let rig =
        DurableSteerRig::with_adapter_for_session(Arc::clone(&machine), session_id.clone()).await;
    rig.wait_for_apply_calls(1).await;
    assert_eq!(
        ReleaseAsked {
            refused: matches!(
                &released,
                Err(RuntimeDriverError::Internal(text)) if text.contains("is not released")
            ),
            marked_run,
            tail_run,
            stored,
            dispatches: kinds_and_inputs(&scripted_dispatches(&rig)),
        },
        ReleaseAsked {
            refused: true,
            marked_run: Some(crashed_run.clone()),
            tail_run: Some(crashed_run.clone()),
            stored: stored_before,
            dispatches: vec![(Some(RuntimeExecutionKind::ResumeRun), vec![batch.clone()])],
        },
        "{held:?}: the release is refused and releases nothing, and the run resumes with its \
         own input (the release answered {released:?})"
    );
}

/// The tail holds the call and its result, as a round's second commit
/// leaves it.
#[tokio::test]
async fn a_marked_run_whose_tail_holds_a_call_and_its_result_is_not_released() {
    the_release_of_a_marked_run_that_holds_committed_work_is_refused(HeldWork::CallAndResult).await;
}

/// The tail's cursor stages the call, as a round's first commit leaves it:
/// the call may have been dispatched.
#[tokio::test]
async fn a_marked_run_whose_tail_stages_a_call_is_not_released() {
    the_release_of_a_marked_run_that_holds_committed_work_is_refused(HeldWork::StagedCall).await;
}

/// The tail's cursor records the run's re-base: the refusal the release
/// already made, asked here through the release itself.
#[tokio::test]
async fn a_marked_run_whose_tail_records_its_rebase_is_not_released() {
    the_release_of_a_marked_run_that_holds_committed_work_is_refused(HeldWork::Rebase).await;
}
