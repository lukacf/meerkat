//! A resumed run whose dispatch is refused ahead of the session service, on
//! real recovered sessions and both durable persistence profiles.
//!
//! Run A holds a round commit when the power goes out, with a second prompt
//! admitted and queued behind it. The next host opens the session the way
//! `rkat resume` does, and a step its executor runs ahead of the session
//! service refuses the resumed dispatch, as a surface step ahead of the
//! apply does. The session service's own apply is not entered for that
//! dispatch, so what follows is the runtime loop's: run A is settled in that
//! process. Its input is not sent again, its rounds stay in the transcript
//! with one interrupted notice, the prompt queued behind it runs once over
//! that transcript, and a later ordinary prompt completes.
//!
//! The second row lets that host die at the settlement boundary: after the
//! loop committed run A's failure with its input ended, and before it closed
//! run A's tail. A third host opens what the second left on disk, through
//! the surface's own materialization with the surface's own executor. Its
//! registration closes run A once, the queued prompt runs once there, and a
//! later prompt completes.
//!
//! A failure of a resumed run inside the session service's own apply ends
//! the same way: the service hands such a failure on as the run's own error,
//! and the runtime loop settles the run as it does here. These rows do not
//! enter that apply; meerkat-session's unit rows and the mob crate's
//! long-run rows do.

use super::*;
use meerkat_core::lifecycle::RuntimeExecutionKind;
use meerkat_core::lifecycle::core_executor::{
    CommittedSessionBoundaryAuthority, CoreApplyOutput, CoreExecutor, CoreExecutorError,
    CoreInteractionTerminalPublicationReceipt,
};
use meerkat_core::lifecycle::run_primitive::RunPrimitive;
use std::sync::atomic::AtomicUsize;

/// The surface's executor behind a step that refuses every dispatch stamped
/// `ResumeRun` before the session service sees it. Everything else is the
/// surface's own executor.
struct RefusesTheResumedDispatch {
    inner: Box<dyn CoreExecutor>,
    resumed_dispatches: Arc<AtomicUsize>,
    /// Take the resumed dispatch and never answer it, instead of refusing
    /// it: the host then commits nothing about the dispatch.
    holds_instead: bool,
    /// Answer the resumed dispatch that the session is unavailable and the
    /// executor must be torn down, instead of refusing it: what the surface's
    /// executor answers when it holds no live session for the dispatch.
    answers_session_unavailable: bool,
    /// Refuse every dispatch before it runs, a resumed one or not. The
    /// counter then counts every dispatch the step refused.
    refuses_everything: bool,
    /// Refuse the first dispatch the step sees, whatever its kind, and pass
    /// every later one on. The counter counts the refused one.
    refuses_the_first: bool,
    /// Where set, the step also stands in for a terminal publication
    /// capability, and records every interaction terminal the runtime hands
    /// it to publish, by its kind, in order. The surface's own executor of
    /// a plain session has no such capability, and the runtime admits a
    /// directed input only to a session whose executor has one (a mob
    /// member's has).
    published: Option<Arc<std::sync::Mutex<Vec<String>>>>,
}

/// The publication capability the step stands in for: it records each
/// terminal it is handed and answers it with a receipt.
struct RecordingPublication {
    published: Arc<std::sync::Mutex<Vec<String>>>,
}

fn record_published(published: &std::sync::Mutex<Vec<String>>, events: &[AgentEvent]) {
    let mut published = published.lock().unwrap();
    for event in events {
        published.push(match event {
            AgentEvent::InteractionFailed {
                interaction_id,
                reason,
            } => format!("interaction_failed for {interaction_id} because {reason}"),
            AgentEvent::InteractionComplete { interaction_id, .. } => {
                format!("interaction_complete for {interaction_id}")
            }
            _ => "another event".to_string(),
        });
    }
}

/// The one terminal the runtime owes a directed input that ended with a
/// failed resumed run: the interaction's failure, naming the interaction
/// and carrying the refusal's own words.
fn the_failed_terminal_of(directed: &meerkat_core::lifecycle::InputId) -> String {
    format!(
        "interaction_failed for {directed} because the resumed dispatch is refused ahead of the \
         session service"
    )
}

#[async_trait::async_trait]
impl meerkat_core::lifecycle::CoreExecutorPublicationHandle for RecordingPublication {
    async fn publish_interaction_terminals(
        &self,
        events: &[AgentEvent],
    ) -> Result<Vec<CoreInteractionTerminalPublicationReceipt>, CoreExecutorError> {
        let first_seq = self.published.lock().unwrap().len() as u64 + 1;
        record_published(&self.published, events);
        events
            .iter()
            .zip(first_seq..)
            .map(|(event, seq)| CoreInteractionTerminalPublicationReceipt::try_new(event, seq))
            .collect()
    }
}

#[async_trait::async_trait]
impl CoreExecutor for RefusesTheResumedDispatch {
    fn supports_work_authorization(&self) -> bool {
        self.inner.supports_work_authorization()
    }
    fn boundary_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorBoundaryHandle>> {
        self.inner.boundary_handle()
    }
    fn interrupt_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorInterruptHandle>> {
        self.inner.interrupt_handle()
    }
    fn publication_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>> {
        match &self.published {
            Some(published) => Some(Arc::new(RecordingPublication {
                published: Arc::clone(published),
            })),
            None => self.inner.publication_handle(),
        }
    }
    fn machine_managed_post_stop_unregister(&self) -> bool {
        self.inner.machine_managed_post_stop_unregister()
    }
    fn post_stop_cleanup_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPostStopCleanupHandle>> {
        self.inner.post_stop_cleanup_handle()
    }
    fn turn_finalization_boundary_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationBoundaryHandle>> {
        self.inner.turn_finalization_boundary_handle()
    }
    fn pre_dequeue_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPreDequeueHandle>> {
        self.inner.pre_dequeue_handle()
    }
    fn transcript_notice_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorTranscriptNoticeHandle>> {
        self.inner.transcript_notice_handle()
    }

    fn state_first_dispatch(
        &mut self,
        run_id: &RunId,
        first_dispatch: meerkat_core::lifecycle::RunFirstDispatch,
    ) {
        self.inner.state_first_dispatch(run_id, first_dispatch);
    }

    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        let resumed = primitive
            .turn_metadata()
            .and_then(|metadata| metadata.execution_kind)
            == Some(RuntimeExecutionKind::ResumeRun);
        if std::mem::take(&mut self.refuses_the_first) {
            self.resumed_dispatches.fetch_add(1, Ordering::SeqCst);
            return Err(CoreExecutorError::apply_failed_primitive_rejected(
                "the first dispatch is refused ahead of the session service",
            ));
        }
        if self.refuses_everything {
            self.resumed_dispatches.fetch_add(1, Ordering::SeqCst);
            return Err(CoreExecutorError::apply_failed_primitive_rejected(
                "the dispatch is refused ahead of the session service",
            ));
        }
        if resumed {
            self.resumed_dispatches.fetch_add(1, Ordering::SeqCst);
            if self.holds_instead {
                return std::future::pending().await;
            }
            if self.answers_session_unavailable {
                return Err(CoreExecutorError::session_unavailable_requires_teardown(
                    "the step holds no live session for the resumed dispatch",
                ));
            }
            return Err(CoreExecutorError::apply_failed_primitive_rejected(
                "the resumed dispatch is refused ahead of the session service",
            ));
        }
        self.inner.apply(run_id, primitive).await
    }

    async fn checkpoint_committed_session_snapshot(
        &mut self,
        session_snapshot: Arc<Vec<u8>>,
    ) -> Result<(), CoreExecutorError> {
        self.inner
            .checkpoint_committed_session_snapshot(session_snapshot)
            .await
    }
    async fn acknowledge_committed_session_boundary(
        &mut self,
        authority: &CommittedSessionBoundaryAuthority,
    ) -> Result<(), CoreExecutorError> {
        self.inner
            .acknowledge_committed_session_boundary(authority)
            .await
    }
    async fn acknowledge_compaction_finalization(
        &mut self,
        authority: &CommittedSessionBoundaryAuthority,
    ) -> Result<(), CoreExecutorError> {
        self.inner
            .acknowledge_compaction_finalization(authority)
            .await
    }
    async fn reconcile_committed_compaction_projections(
        &mut self,
        intents: &[meerkat_core::CompactionProjectionIntent],
    ) -> Result<(), CoreExecutorError> {
        self.inner
            .reconcile_committed_compaction_projections(intents)
            .await
    }
    async fn abort_uncommitted_compaction_projections(&mut self) -> Result<(), CoreExecutorError> {
        self.inner.abort_uncommitted_compaction_projections().await
    }
    async fn abort_rejected_run_projections(&mut self) -> Result<(), CoreExecutorError> {
        self.inner.abort_rejected_run_projections().await
    }
    async fn publish_interaction_terminals(
        &mut self,
        events: &[AgentEvent],
    ) -> Result<Vec<CoreInteractionTerminalPublicationReceipt>, CoreExecutorError> {
        if let Some(published) = &self.published {
            let first_seq = published.lock().unwrap().len() as u64 + 1;
            record_published(published, events);
            return events
                .iter()
                .zip(first_seq..)
                .map(|(event, seq)| CoreInteractionTerminalPublicationReceipt::try_new(event, seq))
                .collect();
        }
        self.inner.publish_interaction_terminals(events).await
    }
    async fn publish_boundary_appends_discarded(
        &mut self,
        discarded: &meerkat_core::event::BoundaryAppendsDiscarded,
    ) -> Result<(), CoreExecutorError> {
        self.inner
            .publish_boundary_appends_discarded(discarded)
            .await
    }
    async fn cancel_after_boundary(&mut self, reason: String) -> Result<(), CoreExecutorError> {
        self.inner.cancel_after_boundary(reason).await
    }
    async fn stop_runtime_executor(&mut self, reason: String) -> Result<(), CoreExecutorError> {
        self.inner.stop_runtime_executor(reason).await
    }
    async fn cleanup_after_runtime_stop_terminalized(&mut self) -> Result<(), CoreExecutorError> {
        self.inner.cleanup_after_runtime_stop_terminalized().await
    }
}

/// Materialize `session` through the surface's materialization with the
/// surface's executor behind the refusing step. Returns how many resumed
/// dispatches that step refused.
async fn materialize_refusing_the_resumed_dispatch(
    start: &Start,
    session: meerkat_core::Session,
) -> Arc<AtomicUsize> {
    materialize_behind_the_step(start, session, false).await
}

/// Materialize `session` with the surface's executor behind the step, which
/// refuses the resumed dispatch, or with `holds_instead` takes it and never
/// answers. Returns how many resumed dispatches the step received.
async fn materialize_behind_the_step(
    start: &Start,
    session: meerkat_core::Session,
    holds_instead: bool,
) -> Arc<AtomicUsize> {
    materialize_with_step(start, session, holds_instead, false, false, None).await
}

/// Materialize `session` with the surface's executor behind a step that
/// refuses every dispatch before it runs. Returns how many it refused.
async fn materialize_refusing_every_dispatch(
    start: &Start,
    session: meerkat_core::Session,
) -> Arc<AtomicUsize> {
    materialize_with_step(start, session, false, true, false, None).await
}

/// Materialize `session` with the surface's executor behind a step that
/// refuses the first dispatch it sees and passes every later one on.
/// Returns how many it refused.
async fn materialize_refusing_the_first_dispatch(
    start: &Start,
    session: meerkat_core::Session,
) -> Arc<AtomicUsize> {
    materialize_with_step(start, session, false, false, true, None).await
}

/// Materialize `session` with the surface's executor behind the step that
/// refuses the resumed dispatch. Returns how many resumed dispatches it
/// refused, and the interaction terminals the runtime handed the executor
/// to publish.
async fn materialize_refusing_the_resumed_dispatch_recording(
    start: &Start,
    session: meerkat_core::Session,
) -> (Arc<AtomicUsize>, Arc<std::sync::Mutex<Vec<String>>>) {
    let published = Arc::new(std::sync::Mutex::new(Vec::new()));
    let refused = materialize_with_step(
        start,
        session,
        false,
        false,
        false,
        Some(Arc::clone(&published)),
    )
    .await;
    (refused, published)
}

async fn materialize_with_step(
    start: &Start,
    session: meerkat_core::Session,
    holds_instead: bool,
    refuses_everything: bool,
    refuses_the_first: bool,
    published: Option<Arc<std::sync::Mutex<Vec<String>>>>,
) -> Arc<AtomicUsize> {
    let (resumed_dispatches, materialized) = try_materialize_with_step(
        start,
        session,
        holds_instead,
        false,
        refuses_everything,
        refuses_the_first,
        published,
    )
    .await;
    materialized.expect("materialize the session and its refusing executor");
    resumed_dispatches
}

/// Materialize `session` with the surface's executor behind a step that
/// answers the resumed dispatch that the session is unavailable. Returns how
/// many resumed dispatches the step received. The materialization's own
/// result is not judged: the registration it made is torn down under it.
async fn materialize_answering_session_unavailable(
    start: &Start,
    session: meerkat_core::Session,
) -> Arc<AtomicUsize> {
    let (resumed_dispatches, _materialized) =
        try_materialize_with_step(start, session, false, true, false, false, None).await;
    resumed_dispatches
}

async fn try_materialize_with_step(
    start: &Start,
    session: meerkat_core::Session,
    holds_instead: bool,
    answers_session_unavailable: bool,
    refuses_everything: bool,
    refuses_the_first: bool,
    published: Option<Arc<std::sync::Mutex<Vec<String>>>>,
) -> (
    Arc<AtomicUsize>,
    Result<(), crate::surface::SurfaceRuntimeMaterializeError>,
) {
    let resumed_dispatches = Arc::new(AtomicUsize::new(0));
    let request = CreateSessionRequest {
        model: "claude-sonnet-4-5".into(),
        prompt: "unused".into(),
        injected_context: Vec::new(),
        system_prompt: meerkat_core::SystemPromptOverride::Inherit,
        max_tokens: None,
        event_tx: None,
        initial_turn: InitialTurnPolicy::Defer,
        deferred_prompt_policy: DeferredPromptPolicy::Discard,
        build: None,
        labels: None,
    };
    let materialized = Box::pin(crate::surface::materialize_session(
        &start.service,
        &start.machine,
        session,
        request,
        {
            let service = start.service.clone();
            let machine = start.machine.clone();
            let resumed_dispatches = Arc::clone(&resumed_dispatches);
            move |id| {
                Box::new(RefusesTheResumedDispatch {
                    inner: crate::surface::default_persistent_executor(service, machine, id),
                    resumed_dispatches,
                    holds_instead,
                    answers_session_unavailable,
                    refuses_everything,
                    refuses_the_first,
                    published,
                }) as Box<dyn CoreExecutor>
            }
        },
    ))
    .await
    .map(|_| ());
    (resumed_dispatches, materialized)
}

/// The first host: run A holds a round commit and waits on the model, a
/// prompt is admitted and queued behind it, and the power goes out. Returns
/// the stores the power cut leaves, the session and run A.
async fn power_cut_with_a_prompt_queued_behind_run_a(
    head_canonical: bool,
    root: &TempDir,
    after_the_cut: &TempDir,
) -> (DiskStores, SessionId, RunId) {
    let stores = DiskStores::new(head_canonical, root);
    let client = Arc::new(ScriptedModel::new());
    let first = stores.open(root, &client);
    let id = materialize_session(&first, meerkat_core::Session::new()).await;
    let (_turn_a, run_a) = run_a_held_after_a_round_commit(&first, &client, &id).await;
    let (admitted, _behind_waiter) = first
        .machine
        .accept_input_with_completion(&id, Input::Prompt(PromptInput::new("behind", None)))
        .await
        .expect("the runtime accepts the prompt queued behind run A");
    assert!(admitted.is_accepted());
    (stores.power_cut_copy(after_the_cut), id, run_a)
}

/// The committed transcript with run A closed once and the prompt queued
/// behind it answered once.
fn run_a_closed_and_behind_answered() -> Vec<String> {
    history_with_closed_run_a("behind", "answer to behind")
}

/// Wait until the session's work is settled (no provisional tail stands and
/// every input row holds a terminal), then require the committed transcript
/// to be `expected`. The wait reads the tail and the input rows only: on a
/// head-canonical realm the strict committed read refuses while a run's
/// tail stands.
async fn wait_for_committed_rows(start: &Start, id: &SessionId, expected: &[String], what: &str) {
    let deadline = tokio::time::Instant::now() + DEADLINE;
    loop {
        let ends = stored_input_ends(start, id).await;
        if tail_run(start, id).await.is_none()
            && !ends.is_empty()
            && ends.iter().all(|(_, terminal)| terminal.is_some())
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{what}: the session's work did not settle: {ends:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(committed_rows(start, id).await, expected, "{what}");
}

/// A stored phase and terminal.
type StoredEnd = (
    InputLifecycleState,
    Option<meerkat_runtime::input_state::InputTerminalOutcome>,
);

/// The row the settlement leaves for run A's input, read from the
/// serialized form a reader of the stored row meets: abandoned with the
/// reason `resumed_run_failed`. Run A's committed rounds hold the input's
/// content and may have carried it out; the input is never queued again.
fn run_a_input_ended_with_the_run() -> StoredEnd {
    let terminal = serde_json::from_value(serde_json::json!({
        "outcome_type": "abandoned",
        "reason": "resumed_run_failed",
    }))
    .expect("`resumed_run_failed` is a stored reason this binary reads");
    (InputLifecycleState::Abandoned, Some(terminal))
}

/// What a reader of run A's input gets, in the shape Meta's announcements
/// read it: the stored phase and terminal outcome, and the completion type
/// of the input's final receipt, which this waits for.
async fn reading_of_run_a_input(start: &Start, id: &SessionId) -> serde_json::Value {
    use meerkat_runtime::SessionServiceRuntimeExt as _;
    let stored = start
        .runtime_store
        .load_input_states(&LogicalRuntimeId::for_session(id))
        .await
        .expect("read the input rows")
        .into_iter()
        .find_map(|row| match row {
            InputStateRow::Decoded(stored)
                if stored.seed.phase == InputLifecycleState::Abandoned =>
            {
                Some(stored)
            }
            _ => None,
        })
        .expect("run A's input is the abandoned row");
    let deadline = tokio::time::Instant::now() + DEADLINE;
    let receipt = loop {
        let read = start
            .machine
            .input_terminal_completion(id, &stored.state.input_id)
            .await;
        match read {
            Ok(Some(receipt)) => break receipt,
            other => assert!(
                tokio::time::Instant::now() < deadline,
                "the receipt of run A's input becomes final: {other:?}"
            ),
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    serde_json::json!({
        "phase": serde_json::to_value(stored.seed.phase).expect("the phase serializes"),
        "terminal_outcome": serde_json::to_value(&stored.seed.terminal_outcome)
            .expect("the terminal outcome serializes"),
        "completion": serde_json::to_value(&receipt).expect("the receipt serializes")
            ["completion_type"],
    })
}

/// The reading of the settled input: the failed run's own receipt, and
/// beside it the reason that says the input may have been carried out.
fn the_reading_of_a_failed_resumed_runs_input() -> serde_json::Value {
    serde_json::json!({
        "phase": "abandoned",
        "terminal_outcome": { "outcome_type": "abandoned", "reason": "resumed_run_failed" },
        "completion": "abandoned_with_error",
    })
}

/// The row of an input that ran.
fn ran_and_consumed() -> StoredEnd {
    (
        InputLifecycleState::Consumed,
        Some(meerkat_runtime::input_state::InputTerminalOutcome::Consumed),
    )
}

/// The stored phase and terminal of every input row of the session.
async fn stored_input_ends(start: &Start, id: &SessionId) -> Vec<StoredEnd> {
    start
        .runtime_store
        .load_input_states(&LogicalRuntimeId::for_session(id))
        .await
        .expect("read the input rows")
        .into_iter()
        .map(|row| {
            let InputStateRow::Decoded(stored) = row else {
                panic!("an input row decodes: {row:?}");
            };
            (stored.seed.phase, stored.seed.terminal_outcome)
        })
        .collect()
}

/// A later ordinary prompt completes, with one more model request, and the
/// transcript still holds run A closed once.
async fn assert_a_later_prompt_completes(start: &Start, client: &ScriptedModel, id: &SessionId) {
    let requests_before = client.requests.load(Ordering::SeqCst);
    client.push(Step::Text("after the recovery"));
    let outcome = turn(start, id, "again").await;
    assert!(
        matches!(outcome, Some(CompletionOutcome::Completed(ref run)) if run.text == "after the recovery"),
        "a later ordinary prompt completes: {outcome:?}"
    );
    assert_eq!(
        client.requests.load(Ordering::SeqCst),
        requests_before + 1,
        "only the later prompt's turn calls the model"
    );
    let mut expected = run_a_closed_and_behind_answered();
    expected.push("user again".to_string());
    expected.push("assistant after the recovery".to_string());
    assert_eq!(
        committed_rows(start, id).await,
        expected,
        "run A stays closed once, with its rounds kept"
    );
    assert_eq!(tail_run(start, id).await, None, "no tail stands");
}

/// The refused resumed dispatch is settled in the process that refused it.
async fn a_refused_resumed_dispatch_is_settled_and_the_work_behind_it_runs_once(
    head_canonical: bool,
) {
    let root = TempDir::new().expect("temp");
    let after_the_cut = TempDir::new().expect("temp");
    let (restarted, id, run_a) =
        power_cut_with_a_prompt_queued_behind_run_a(head_canonical, &root, &after_the_cut).await;

    let client = Arc::new(ScriptedModel::new());
    client.push(Step::Text("answer to behind"));
    let start = restarted.open(&after_the_cut, &client);
    assert_eq!(
        tail_run(&start, &id).await,
        Some(run_a),
        "the power cut left run A's tail"
    );
    let resumed_dispatches = materialize_refusing_the_resumed_dispatch(
        &start,
        restarted.stored_session(&start, &id).await,
    )
    .await;

    // Run A is closed with its rounds kept, and the prompt queued behind it
    // runs once over that transcript.
    wait_for_committed_rows(
        &start,
        &id,
        &run_a_closed_and_behind_answered(),
        "run A is closed once and the prompt queued behind it runs once",
    )
    .await;
    assert_eq!(
        resumed_dispatches.load(Ordering::SeqCst),
        1,
        "run A is dispatched as a resumed run once, and refused"
    );
    assert_eq!(
        client.requests.load(Ordering::SeqCst),
        1,
        "run A's input is not sent again: the one model request is the queued prompt's"
    );
    assert_eq!(tail_run(&start, &id).await, None, "run A's tail is closed");
    let ends = stored_input_ends(&start, &id).await;
    assert!(!ends.is_empty(), "the session's inputs have rows");
    assert!(
        ends.iter().all(|(_, terminal)| terminal.is_some()),
        "no input waits to run again: {ends:?}"
    );
    assert_eq!(
        (
            ends.len(),
            ends.contains(&run_a_input_ended_with_the_run()),
            ends.contains(&ran_and_consumed()),
        ),
        (2, true, true),
        "run A's input ended with run A, and the prompt queued behind it ran: {ends:?}"
    );
    assert_eq!(
        reading_of_run_a_input(&start, &id).await,
        the_reading_of_a_failed_resumed_runs_input(),
        "what a reader of run A's input gets: the failed run's receipt, and the input's reason"
    );

    assert_a_later_prompt_completes(&start, &client, &id).await;
    assert_eq!(
        resumed_dispatches.load(Ordering::SeqCst),
        1,
        "run A is never dispatched again"
    );
}

#[tokio::test]
async fn a_refused_resumed_dispatch_is_settled_and_the_work_behind_it_runs_once_head_canonical() {
    a_refused_resumed_dispatch_is_settled_and_the_work_behind_it_runs_once(true).await;
}

#[tokio::test]
async fn a_refused_resumed_dispatch_is_settled_and_the_work_behind_it_runs_once_whole_blob() {
    a_refused_resumed_dispatch_is_settled_and_the_work_behind_it_runs_once(false).await;
}

/// The host that refused the resumed dispatch dies at the settlement
/// boundary, and the next host finishes the closure once.
async fn a_restart_at_the_settlement_boundary_closes_the_run_once(head_canonical: bool) {
    let root = TempDir::new().expect("temp");
    let after_the_cut = TempDir::new().expect("temp");
    let (restarted, id, run_a) =
        power_cut_with_a_prompt_queued_behind_run_a(head_canonical, &root, &after_the_cut).await;

    // The second host refuses the resumed dispatch and stops at the gate
    // between the commit of run A's failure and the close of run A's tail.
    let second_client = Arc::new(ScriptedModel::new());
    let second = restarted.open(&after_the_cut, &second_client);
    let (reached, release) = second
        .machine
        .arm_runtime_loop_before_failed_resumed_run_tail_close_test_hook(id.clone());
    let resumed_dispatches = materialize_refusing_the_resumed_dispatch(
        &second,
        restarted.stored_session(&second, &id).await,
    )
    .await;
    tokio::time::timeout(DEADLINE, reached)
        .await
        .expect("the second host reaches the settlement boundary")
        .expect("the gate reports");
    assert_eq!(resumed_dispatches.load(Ordering::SeqCst), 1);
    assert_eq!(
        tail_run(&second, &id).await,
        Some(run_a.clone()),
        "at the boundary run A's tail still stands"
    );
    // The power goes out there: a byte copy of what the second host has on
    // disk. The second host itself is never let past the gate.
    let after_the_second_cut = TempDir::new().expect("temp");
    let left_at_the_boundary = restarted.power_cut_copy(&after_the_second_cut);
    assert_eq!(
        second_client.requests.load(Ordering::SeqCst),
        0,
        "the second host called the model for nothing"
    );

    // The third host is an ordinary next start: the surface's own executor.
    let client = Arc::new(ScriptedModel::new());
    client.push(Step::Text("answer to behind"));
    let start = left_at_the_boundary.open(&after_the_second_cut, &client);
    assert_eq!(
        tail_run(&start, &id).await,
        Some(run_a),
        "the cut at the boundary left run A's tail"
    );
    materialize_session(
        &start,
        left_at_the_boundary.stored_session(&start, &id).await,
    )
    .await;
    wait_for_committed_rows(
        &start,
        &id,
        &run_a_closed_and_behind_answered(),
        "the next start closes run A once and the prompt queued behind it runs once",
    )
    .await;
    assert_eq!(
        client.requests.load(Ordering::SeqCst),
        1,
        "run A is not resumed and its input is not sent again: the one model request is the \
         queued prompt's"
    );
    assert_eq!(tail_run(&start, &id).await, None, "run A's tail is closed");
    let ends = stored_input_ends(&start, &id).await;
    assert!(
        ends.iter().all(|(_, terminal)| terminal.is_some()),
        "no input waits to run again: {ends:?}"
    );
    assert_eq!(
        (
            ends.len(),
            ends.contains(&run_a_input_ended_with_the_run()),
            ends.contains(&ran_and_consumed()),
        ),
        (2, true, true),
        "run A's input stays as the second host ended it, and the prompt queued behind it ran: \
         {ends:?}"
    );
    assert_eq!(
        reading_of_run_a_input(&start, &id).await,
        the_reading_of_a_failed_resumed_runs_input(),
        "what a reader of run A's input gets after the restart: the failed run's receipt, made \
         final by the next start, and the input's reason"
    );
    assert_a_later_prompt_completes(&start, &client, &id).await;
    drop(release);
}

#[tokio::test]
async fn a_restart_at_the_settlement_boundary_closes_the_run_once_head_canonical() {
    a_restart_at_the_settlement_boundary_closes_the_run_once(true).await;
}

#[tokio::test]
async fn a_restart_at_the_settlement_boundary_closes_the_run_once_whole_blob() {
    a_restart_at_the_settlement_boundary_closes_the_run_once(false).await;
}

/// PIN, green before and after: a restart BEFORE the settlement's commit.
/// The second host's step takes the resumed dispatch and never answers it,
/// so that host commits nothing about a failure, and the power goes out
/// there. Nothing of run A is ended. A third host opens what is on disk
/// with the surface's own executor: its registration finds run A open and
/// resumes it once from its tail, under the same run id; run A's input is
/// not written again; run A completes; the prompt queued behind it runs
/// once; and a later prompt completes. This is the unsettled case: the run
/// is dispatched to an executor again at the next start, as after any
/// crash inside a resumed run.
async fn a_restart_before_the_settlement_commits_resumes_the_run_once(head_canonical: bool) {
    let root = TempDir::new().expect("temp");
    let after_the_cut = TempDir::new().expect("temp");
    let (restarted, id, run_a) =
        power_cut_with_a_prompt_queued_behind_run_a(head_canonical, &root, &after_the_cut).await;

    let second_client = Arc::new(ScriptedModel::new());
    let second = restarted.open(&after_the_cut, &second_client);
    let resumed_dispatches =
        materialize_behind_the_step(&second, restarted.stored_session(&second, &id).await, true)
            .await;
    let deadline = tokio::time::Instant::now() + DEADLINE;
    while resumed_dispatches.load(Ordering::SeqCst) == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the second host dispatches run A as a resumed run"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        tail_run(&second, &id).await,
        Some(run_a.clone()),
        "run A's tail stands while its resumed dispatch is unanswered"
    );
    let ends = stored_input_ends(&second, &id).await;
    assert!(
        ends.iter().all(|(_, terminal)| terminal.is_none()),
        "nothing is ended before a settlement commits: {ends:?}"
    );
    let after_the_second_cut = TempDir::new().expect("temp");
    let left_before_the_commit = restarted.power_cut_copy(&after_the_second_cut);

    let client = Arc::new(ScriptedModel::new());
    client.push(Step::Text("answer of run A"));
    client.push(Step::Text("answer to behind"));
    let start = left_before_the_commit.open(&after_the_second_cut, &client);
    assert_eq!(
        tail_run(&start, &id).await,
        Some(run_a),
        "the cut left run A's tail"
    );
    materialize_session(
        &start,
        left_before_the_commit.stored_session(&start, &id).await,
    )
    .await;
    let mut expected = vec![
        "user first".to_string(),
        "assistant tool use".to_string(),
        "tool results".to_string(),
        "assistant answer of run A".to_string(),
        "user behind".to_string(),
        "assistant answer to behind".to_string(),
    ];
    wait_for_committed_rows(
        &start,
        &id,
        &expected,
        "the next start resumes run A once from its tail, and the prompt queued behind it runs once",
    )
    .await;
    assert_eq!(
        client.requests.load(Ordering::SeqCst),
        2,
        "run A's one remaining model call, then the queued prompt's"
    );
    let ends = stored_input_ends(&start, &id).await;
    assert_eq!(
        ends,
        vec![ran_and_consumed(), ran_and_consumed()],
        "run A's input and the queued prompt both ran"
    );

    client.push(Step::Text("after the recovery"));
    let outcome = turn(&start, &id, "again").await;
    assert!(
        matches!(outcome, Some(CompletionOutcome::Completed(ref run)) if run.text == "after the recovery"),
        "a later ordinary prompt completes: {outcome:?}"
    );
    assert_eq!(
        client.requests.load(Ordering::SeqCst),
        3,
        "only the later prompt's turn calls the model"
    );
    expected.push("user again".to_string());
    expected.push("assistant after the recovery".to_string());
    assert_eq!(
        committed_rows(&start, &id).await,
        expected,
        "run A's input is in the transcript once"
    );
}

#[tokio::test]
async fn a_restart_before_the_settlement_commits_resumes_the_run_once_head_canonical() {
    a_restart_before_the_settlement_commits_resumes_the_run_once(true).await;
}

#[tokio::test]
async fn a_restart_before_the_settlement_commits_resumes_the_run_once_whole_blob() {
    a_restart_before_the_settlement_commits_resumes_the_run_once(false).await;
}

/// Run A is inside a tool call when the power goes out: its tail is the
/// first commit of that round, which saved the model's response with the
/// call and no result. The next host refuses the resumed dispatch ahead of
/// the session service, and run A is settled in that process with what it
/// committed kept: the saved response is in the transcript with its call
/// answered as outcome unknown (the call may have run), then the
/// interrupted notice. The call is not run again and the model is not asked
/// again for run A; a later ordinary prompt completes over that transcript.
async fn a_refused_resumed_dispatch_keeps_a_call_whose_outcome_is_unknown(head_canonical: bool) {
    let root = TempDir::new().expect("temp");
    let stores = DiskStores::new(head_canonical, &root);
    let first_client = Arc::new(ScriptedModel::new());
    let first = stores.open(&root, &first_client);
    let id = materialize_session(&first, meerkat_core::Session::new()).await;
    first_client.hold_next_tool_call();
    first_client.push(Step::Tool);
    let (admitted, _first_waiter) = first
        .machine
        .accept_input_with_completion(&id, Input::Prompt(PromptInput::new("first", None)))
        .await
        .expect("the runtime accepts run A's prompt");
    assert!(admitted.is_accepted());
    tokio::time::timeout(DEADLINE, first_client.tool_entered.acquire())
        .await
        .expect("run A runs its tool")
        .expect("tool gate")
        .forget();
    let run_a = tail_run(&first, &id)
        .await
        .expect("the first commit of run A's round stands as the provisional tail");
    // The power goes out while run A's tool call runs.
    let after_the_cut = TempDir::new().expect("temp");
    let restarted = stores.power_cut_copy(&after_the_cut);

    let client = Arc::new(ScriptedModel::new());
    let start = restarted.open(&after_the_cut, &client);
    assert_eq!(
        tail_run(&start, &id).await,
        Some(run_a),
        "the power cut left run A's tail"
    );
    let resumed_dispatches = materialize_refusing_the_resumed_dispatch(
        &start,
        restarted.stored_session(&start, &id).await,
    )
    .await;
    wait_for_committed_rows(
        &start,
        &id,
        &[
            "user first".to_string(),
            "assistant tool use".to_string(),
            "tool results".to_string(),
            "notice Generic".to_string(),
        ],
        "run A is closed once with the response its round saved",
    )
    .await;
    let session = start
        .service
        .load_authoritative_session(&id)
        .await
        .expect("read the committed session")
        .expect("the session is committed");
    let results: Vec<_> = session
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::ToolResults { results, .. } => Some(results.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(
        results.len(),
        1,
        "the saved response's one call is answered"
    );
    assert!(results[0].is_error, "the call is answered with an error");
    let payload: serde_json::Value =
        serde_json::from_str(&results[0].text_content()).expect("a typed tool error payload");
    assert_eq!(
        payload["error"], "outcome_uncertain",
        "the call's outcome is told as unknown: {payload}"
    );
    assert_eq!(
        resumed_dispatches.load(Ordering::SeqCst),
        1,
        "run A is dispatched as a resumed run once, and refused"
    );
    assert_eq!(
        client.requests.load(Ordering::SeqCst),
        0,
        "the model is not asked again for run A"
    );
    assert_eq!(
        stored_input_ends(&start, &id).await,
        vec![run_a_input_ended_with_the_run()],
        "run A's input ended with run A"
    );

    client.push(Step::Text("after the recovery"));
    let outcome = turn(&start, &id, "again").await;
    assert!(
        matches!(outcome, Some(CompletionOutcome::Completed(ref run)) if run.text == "after the recovery"),
        "a later ordinary prompt completes: {outcome:?}"
    );
    assert_eq!(
        client.requests.load(Ordering::SeqCst),
        1,
        "only the later prompt's turn calls the model"
    );
    assert_eq!(
        committed_rows(&start, &id).await,
        vec![
            "user first".to_string(),
            "assistant tool use".to_string(),
            "tool results".to_string(),
            "notice Generic".to_string(),
            "user again".to_string(),
            "assistant after the recovery".to_string(),
        ],
        "run A stays closed once, with its saved response and the unknown outcome kept"
    );
    assert_eq!(tail_run(&start, &id).await, None, "no tail stands");
}

#[tokio::test]
async fn a_refused_resumed_dispatch_keeps_a_call_whose_outcome_is_unknown_head_canonical() {
    a_refused_resumed_dispatch_keeps_a_call_whose_outcome_is_unknown(true).await;
}

#[tokio::test]
async fn a_refused_resumed_dispatch_keeps_a_call_whose_outcome_is_unknown_whole_blob() {
    a_refused_resumed_dispatch_keeps_a_call_whose_outcome_is_unknown(false).await;
}

// ---------------------------------------------------------------------------
// A graceful requeueing stop, then a refusal at the next start
// ---------------------------------------------------------------------------

/// A host's graceful stop, with the disposition its shutdown uses, of the
/// session's registration. The prompt's waiter is answered that the stop
/// kept it.
async fn graceful_requeue_stop(
    start: &Start,
    id: &SessionId,
    waiter: meerkat_runtime::completion::CompletionHandle,
) {
    let registration = start
        .machine
        .current_session_registration_witnesses()
        .await
        .into_iter()
        .find(|registration| registration.session_id() == id)
        .expect("the session's registration");
    let unregistered = start
        .machine
        .unregister_session_registration_until_terminal_with_queued_inputs_if_current(
            &registration,
            start.machine.graceful_shutdown_queued_inputs(),
        )
        .await
        .expect("the graceful stop");
    assert!(unregistered, "the graceful stop ends the registration");
    let waited = tokio::time::timeout(DEADLINE, waiter.wait())
        .await
        .expect("the prompt's waiter is answered");
    assert!(
        matches!(&waited, Err(error) if error.is_requeued_across_stop()),
        "the stop keeps the prompt: {waited:?}"
    );
    start.service.try_shutdown().await.expect("shutdown");
}

/// Wait until the stored row of `input` holds a terminal, and return it.
async fn ended_row(
    start: &Start,
    id: &SessionId,
    input: &meerkat_core::lifecycle::InputId,
) -> meerkat_runtime::input_state::StoredInputState {
    let deadline = tokio::time::Instant::now() + DEADLINE;
    loop {
        let row = kept_prompt_row(start, id, input).await;
        if row.seed.terminal_outcome.is_some() {
            return row;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the input ends: {:?}",
            row.seed
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The final receipt of `input`, waited for.
async fn final_receipt(
    start: &Start,
    id: &SessionId,
    input: &meerkat_core::lifecycle::InputId,
) -> CompletionOutcome {
    use meerkat_runtime::SessionServiceRuntimeExt as _;
    let deadline = tokio::time::Instant::now() + DEADLINE;
    loop {
        let read = start.machine.input_terminal_completion(id, input).await;
        match read {
            Ok(Some(receipt)) => return receipt,
            other => assert!(
                tokio::time::Instant::now() < deadline,
                "the input's receipt becomes final: {other:?}"
            ),
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A run WITH a round commit that a graceful requeueing stop kept, refused
/// at the next start ahead of the session service. The next start resumes
/// that run under its own id from its tail, so the refusal is a refused
/// resumed dispatch and the run is settled at that first refusal: its input
/// ends `resumed_run_failed`, is not staged again, and keeps the failed
/// run's receipt; the run's round stays in the transcript with one
/// interrupted notice; no model is asked for the run; and a later prompt
/// completes. Main's row beside it
/// (`a_run_admitted_long_before_a_graceful_restart_resumes_and_completes_once`)
/// is the same stop with a next start that is not refused.
async fn a_kept_run_refused_at_the_next_start_is_settled_at_the_first_refusal(
    head_canonical: bool,
) {
    let root = TempDir::new().expect("temp");
    let stores = DiskStores::new(head_canonical, &root);
    let first_client = Arc::new(ScriptedModel::new());
    let first = stores.open(&root, &first_client);
    let id = materialize_session(&first, meerkat_core::Session::new()).await;
    first_client.push(Step::Tool);
    first_client.push(Step::Held);
    let prompt = Input::Prompt(PromptInput::new("kept", None));
    let kept = prompt.id().clone();
    let (accepted, kept_waiter) = first
        .machine
        .accept_input_with_completion(&id, prompt)
        .await
        .expect("the runtime admits the prompt");
    assert!(accepted.is_accepted());
    tokio::time::timeout(DEADLINE, first_client.entered.acquire())
        .await
        .expect("the run reaches its second model call")
        .expect("model gate")
        .forget();
    let run = tail_run(&first, &id)
        .await
        .expect("the run's round commit stands as the provisional tail");
    graceful_requeue_stop(&first, &id, kept_waiter.expect("the prompt's waiter")).await;
    let stopped = kept_prompt_row(&first, &id, &kept).await;
    assert_eq!(
        (
            stopped.seed.last_run_id.as_ref(),
            stopped.seed.terminal_outcome.as_ref()
        ),
        (Some(&run), None),
        "the stop keeps the prompt bound to its run"
    );

    let after_the_stop = TempDir::new().expect("temp");
    let restarted = stores.power_cut_copy(&after_the_stop);
    let client = Arc::new(ScriptedModel::new());
    let start = restarted.open(&after_the_stop, &client);
    let refused = materialize_refusing_the_resumed_dispatch(
        &start,
        restarted.stored_session(&start, &id).await,
    )
    .await;

    let ended = ended_row(&start, &id, &kept).await;
    assert_eq!(
        (ended.seed.phase, ended.seed.terminal_outcome.clone()),
        run_a_input_ended_with_the_run(),
        "the kept run's input ends with the failed resumed run"
    );
    assert_eq!(
        ended.seed.last_run_id.as_ref(),
        Some(&run),
        "the input was not staged for another run"
    );
    let receipt = final_receipt(&start, &id, &kept).await;
    assert!(
        matches!(&receipt, CompletionOutcome::AbandonedWithError { error, .. }
            if error.outcome == Some(meerkat_core::TurnTerminalOutcome::Failed)),
        "the failed run's receipt is kept: {receipt:?}"
    );
    wait_for_committed_rows(
        &start,
        &id,
        &[
            "user kept".to_string(),
            "assistant tool use".to_string(),
            "tool results".to_string(),
            "notice Generic".to_string(),
        ],
        "the kept run is closed once with its round kept",
    )
    .await;
    assert_eq!(
        client.requests.load(Ordering::SeqCst),
        0,
        "no model is asked for the kept run"
    );
    assert_eq!(
        tail_run(&start, &id).await,
        None,
        "the run's tail is closed"
    );

    client.push(Step::Text("after the recovery"));
    let outcome = turn(&start, &id, "again").await;
    assert!(
        matches!(outcome, Some(CompletionOutcome::Completed(ref run)) if run.text == "after the recovery"),
        "a later ordinary prompt completes: {outcome:?}"
    );
    assert_eq!(
        (
            refused.load(Ordering::SeqCst),
            client.requests.load(Ordering::SeqCst)
        ),
        (1, 1),
        "counted once the later prompt has ended: the kept run was dispatched as a resumed run \
         once and settled at that first refusal, and only the later prompt called the model"
    );
    assert_eq!(
        committed_rows(&start, &id).await,
        vec![
            "user kept".to_string(),
            "assistant tool use".to_string(),
            "tool results".to_string(),
            "notice Generic".to_string(),
            "user again".to_string(),
            "assistant after the recovery".to_string(),
        ],
        "the kept run stays closed once, with its round kept"
    );
}

#[tokio::test]
async fn a_kept_run_refused_at_the_next_start_is_settled_at_the_first_refusal_head_canonical() {
    a_kept_run_refused_at_the_next_start_is_settled_at_the_first_refusal(true).await;
}

#[tokio::test]
async fn a_kept_run_refused_at_the_next_start_is_settled_at_the_first_refusal_whole_blob() {
    a_kept_run_refused_at_the_next_start_is_settled_at_the_first_refusal(false).await;
}

/// A run WITH a round commit that a graceful requeueing stop kept, whose
/// next start answers its resumed dispatch that the session is unavailable
/// and tears the registration down. That start cannot serve the run, and it
/// keeps it as the stop did: the registration ends, the prompt's row still
/// names its run with no terminal and carries a stop's mark with the default
/// max age, the run's tail stands, and no model is asked. The start after
/// that one resumes the run under its own id from its tail: the input is
/// consumed, the model is asked once, and the transcript holds the run's
/// round once with no interrupted-run notice. RED before: the teardown ended
/// the prompt's input as stopped, and the start after it had no run to
/// resume.
///
/// What this row does not show: a stock surface whose own executor answers a
/// resumed dispatch this way. The step stands in for it.
async fn a_kept_run_answered_session_unavailable_is_kept_and_completes_at_the_start_after(
    head_canonical: bool,
) {
    let root = TempDir::new().expect("temp");
    let stores = DiskStores::new(head_canonical, &root);
    let first_client = Arc::new(ScriptedModel::new());
    let first = stores.open(&root, &first_client);
    let id = materialize_session(&first, meerkat_core::Session::new()).await;
    first_client.push(Step::Tool);
    first_client.push(Step::Held);
    let prompt = Input::Prompt(PromptInput::new("kept", None));
    let kept = prompt.id().clone();
    let (accepted, kept_waiter) = first
        .machine
        .accept_input_with_completion(&id, prompt)
        .await
        .expect("the runtime admits the prompt");
    assert!(accepted.is_accepted());
    tokio::time::timeout(DEADLINE, first_client.entered.acquire())
        .await
        .expect("the run reaches its second model call")
        .expect("model gate")
        .forget();
    let run = tail_run(&first, &id)
        .await
        .expect("the run's round commit stands as the provisional tail");
    graceful_requeue_stop(&first, &id, kept_waiter.expect("the prompt's waiter")).await;
    let stopped = kept_prompt_row(&first, &id, &kept).await;
    assert_eq!(
        (
            stopped.seed.last_run_id.as_ref(),
            stopped.seed.terminal_outcome.as_ref(),
            stopped
                .state
                .stop_requeue
                .as_ref()
                .map(|mark| mark.max_age_ms),
        ),
        (Some(&run), None, Some(900_000)),
        "the stop keeps the prompt bound to its run, marked with the default max age"
    );

    // The next start cannot serve the run.
    let after_the_stop = TempDir::new().expect("temp");
    let restarted = stores.power_cut_copy(&after_the_stop);
    let second_client = Arc::new(ScriptedModel::new());
    let second = restarted.open(&after_the_stop, &second_client);
    let answered = materialize_answering_session_unavailable(
        &second,
        restarted.stored_session(&second, &id).await,
    )
    .await;
    let deadline = tokio::time::Instant::now() + DEADLINE;
    loop {
        let registered = second
            .machine
            .current_session_registration_witnesses()
            .await
            .into_iter()
            .any(|registration| registration.session_id() == &id);
        if !registered && answered.load(Ordering::SeqCst) > 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the teardown ends the registration: registered {registered}, resumed dispatches {}",
            answered.load(Ordering::SeqCst)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let kept_again = kept_prompt_row(&second, &id, &kept).await;
    assert_eq!(
        (
            kept_again.seed.phase,
            kept_again.seed.last_run_id.as_ref(),
            kept_again.seed.terminal_outcome.as_ref(),
            kept_again
                .state
                .stop_requeue
                .as_ref()
                .map(|mark| mark.max_age_ms),
        ),
        (stopped.seed.phase, Some(&run), None, Some(900_000)),
        "the start that cannot serve the run keeps the prompt as the stop left it: bound to its \
         run, with no terminal, marked with the default max age"
    );
    assert_eq!(
        (
            tail_run(&second, &id).await,
            answered.load(Ordering::SeqCst),
            second_client.requests.load(Ordering::SeqCst),
        ),
        (Some(run.clone()), 1, 0),
        "the run's tail stands, the run was dispatched as a resumed run once, and no model was \
         asked"
    );

    // The start after that one serves it.
    let after_the_teardown = TempDir::new().expect("temp");
    let again = restarted.power_cut_copy(&after_the_teardown);
    let resumed_client = Arc::new(ScriptedModel::new());
    resumed_client.push(Step::Text("kept answer"));
    let third = again.open(&after_the_teardown, &resumed_client);
    let opened = try_materialize_session(&third, again.stored_session(&third, &id).await).await;
    let deadline = tokio::time::Instant::now() + DEADLINE;
    let settled = loop {
        let row = kept_prompt_row(&third, &id, &kept).await;
        if row.seed.terminal_outcome.is_some() || tokio::time::Instant::now() >= deadline {
            break row;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(
        (
            settled.seed.phase,
            settled.seed.terminal_outcome,
            settled.seed.last_run_id.as_ref(),
        ),
        (
            InputLifecycleState::Consumed,
            Some(meerkat_runtime::InputTerminalOutcome::Consumed),
            Some(&run),
        ),
        "the start after resumes the kept run under its own id, and its input is consumed"
    );
    opened.expect("the start after opens the session");
    assert_eq!(
        resumed_client.requests.load(Ordering::SeqCst),
        1,
        "the resumed run asks the model once"
    );
    assert_eq!(
        committed_rows(&third, &id).await,
        vec![
            "user kept".to_string(),
            "assistant tool use".to_string(),
            "tool results".to_string(),
            "assistant kept answer".to_string(),
        ],
        "the run completes once, its tool round kept once, with no interrupted-run notice"
    );
}

#[tokio::test]
async fn a_kept_run_answered_session_unavailable_is_kept_and_completes_at_the_start_after_head_canonical()
 {
    a_kept_run_answered_session_unavailable_is_kept_and_completes_at_the_start_after(true).await;
}

#[tokio::test]
async fn a_kept_run_answered_session_unavailable_is_kept_and_completes_at_the_start_after_whole_blob()
 {
    a_kept_run_answered_session_unavailable_is_kept_and_completes_at_the_start_after(false).await;
}

/// PIN, green before and after: the ordinary stop path, which the settlement
/// of a failed resumed run does not take. A run with NO round commit is
/// suspended by a graceful requeueing stop; at the next start every
/// dispatch is refused before it runs. The run has no tail, so nothing is a
/// resumed dispatch: the input is staged again until its attempts are
/// exhausted, and it ends `max_attempts_exhausted` with the failed run's
/// receipt.
///
/// What that reading does not tell: whether the run the stop suspended had
/// already sent a request to the model before the stop. It says how often
/// the runtime staged the input and that the last run failed before it ran;
/// a reader cannot conclude from it that the turn did not act. Ordinary
/// restaging and its stored state are not changed here.
async fn a_run_without_a_round_commit_refused_after_a_stop_ends_at_the_attempt_cap(
    head_canonical: bool,
) {
    let root = TempDir::new().expect("temp");
    let stores = DiskStores::new(head_canonical, &root);
    let first_client = Arc::new(ScriptedModel::new());
    let first = stores.open(&root, &first_client);
    let id = materialize_session(&first, meerkat_core::Session::new()).await;
    first_client.push(Step::Held);
    let prompt = Input::Prompt(PromptInput::new("suspended", None));
    let suspended = prompt.id().clone();
    let (accepted, waiter) = first
        .machine
        .accept_input_with_completion(&id, prompt)
        .await
        .expect("the runtime admits the prompt");
    assert!(accepted.is_accepted());
    tokio::time::timeout(DEADLINE, first_client.entered.acquire())
        .await
        .expect("the run reaches its first model call")
        .expect("model gate")
        .forget();
    assert_eq!(
        tail_run(&first, &id).await,
        None,
        "the run has no round commit"
    );
    graceful_requeue_stop(&first, &id, waiter.expect("the prompt's waiter")).await;
    let stopped = kept_prompt_row(&first, &id, &suspended).await;
    assert_eq!(
        stopped.seed.terminal_outcome, None,
        "the stop keeps the prompt: {:?}",
        stopped.seed
    );
    assert_eq!(
        first_client.requests.load(Ordering::SeqCst),
        1,
        "the suspended run had sent one request to the model"
    );

    let after_the_stop = TempDir::new().expect("temp");
    let restarted = stores.power_cut_copy(&after_the_stop);
    let client = Arc::new(ScriptedModel::new());
    let start = restarted.open(&after_the_stop, &client);
    let refused =
        materialize_refusing_every_dispatch(&start, restarted.stored_session(&start, &id).await)
            .await;

    let ended = ended_row(&start, &id, &suspended).await;
    assert!(
        matches!(
            ended.seed.terminal_outcome,
            Some(meerkat_runtime::InputTerminalOutcome::Abandoned {
                reason: meerkat_runtime::InputAbandonReason::MaxAttemptsExhausted { .. }
            })
        ),
        "the input ends at the attempt cap, not as a failed resumed run's input: {:?}",
        ended.seed
    );
    let receipt = final_receipt(&start, &id, &suspended).await;
    assert!(
        matches!(&receipt, CompletionOutcome::AbandonedWithError { error, .. }
            if error.outcome == Some(meerkat_core::TurnTerminalOutcome::Failed)),
        "the failed run's receipt: {receipt:?}"
    );
    assert_eq!(
        (
            ended.seed.attempt_count,
            refused.load(Ordering::SeqCst),
            client.requests.load(Ordering::SeqCst),
        ),
        (3, 2, 0),
        "three stage attempts in all: one before the stop, two refused dispatches after it, \
         and no request at the next start"
    );
    assert_eq!(tail_run(&start, &id).await, None, "no tail stands");
    assert_eq!(
        public_reading_of(&start, &id, &suspended, None).await,
        serde_json::json!({
            "status": {
                "current_state": "abandoned",
                "terminal_outcome": "abandoned",
                "attempt_count": 3,
                "recovery_count": 0,
                "last_boundary_sequence": null,
                "names_the_run": null,
                "history": [
                    "accepted -> queued (QueueAccepted)",
                    "queued -> staged (StageForRun)",
                    "staged -> queued (recovery: RollbackStaged)",
                    "queued -> staged (StageForRun)",
                    "staged -> queued (ResolveStagedRollback)",
                    "queued -> staged (StageForRun)",
                    "staged -> abandoned (ResolveStagedRollback->Abandon)",
                ],
            },
            "recall": { "outcome": "already_terminal", "terminal": "abandoned" },
            "the_wire_names_a_reason": false,
        }),
        "what a caller reads of an input that ended at the attempt cap"
    );
}

#[tokio::test]
async fn a_run_without_a_round_commit_refused_after_a_stop_ends_at_the_attempt_cap_head_canonical()
{
    a_run_without_a_round_commit_refused_after_a_stop_ends_at_the_attempt_cap(true).await;
}

#[tokio::test]
async fn a_run_without_a_round_commit_refused_after_a_stop_ends_at_the_attempt_cap_whole_blob() {
    a_run_without_a_round_commit_refused_after_a_stop_ends_at_the_attempt_cap(false).await;
}

// ---------------------------------------------------------------------------
// What a caller reads: the status and the recall
// ---------------------------------------------------------------------------

/// What a caller reads of one input: its status, through the projection
/// `session/input_status` answers with ([`crate::surface::wire_input_state`]
/// over the runtime's own read of the input), and the answer of a recall of
/// it (`session/recall_input`'s projection). Reduced to what does not vary
/// between runs: the two classes, the attempt count, whether the status
/// names `run` as the input's last run, and each history step as
/// `from -> to (label)` with the label cut before its arguments. Also
/// whether any abandon reason of the stored row appears anywhere in the
/// status as it is serialized.
async fn public_reading_of(
    start: &Start,
    id: &SessionId,
    input: &meerkat_core::lifecycle::InputId,
    run: Option<&RunId>,
) -> serde_json::Value {
    use meerkat_runtime::SessionServiceRuntimeExt as _;
    let stored = start
        .machine
        .input_state(id, input)
        .await
        .expect("the runtime reads the input's state")
        .expect("the session holds the input");
    let status = serde_json::to_value(
        crate::surface::wire_input_state(stored).expect("the public projection of the state"),
    )
    .expect("the status serializes");
    let serialized = status.to_string();
    let names_a_reason = [
        "resumed_run_failed",
        "never_executed",
        "max_attempts_exhausted",
        "stopped",
    ]
    .iter()
    .any(|reason| serialized.contains(reason));
    let history: Vec<String> = status["history"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    let label = entry["reason"].as_str().unwrap_or("");
                    let label = label.split('(').next().unwrap_or(label);
                    format!(
                        "{} -> {} ({label})",
                        entry["from"].as_str().unwrap_or("?"),
                        entry["to"].as_str().unwrap_or("?"),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let recall = start
        .machine
        .recall_queued_input(id, input)
        .await
        .expect("the recall answers")
        .expect("the session holds the input");
    let recall = serde_json::to_value(
        meerkat_runtime::queued_input_recall_wire::wire_queued_input_recall(&recall)
            .expect("the public projection of the recall"),
    )
    .expect("the recall serializes");
    assert_eq!(
        recall["input_id"],
        serde_json::json!(input.to_string()),
        "the recall answers for the input asked"
    );
    serde_json::json!({
        "status": {
            "current_state": status["current_state"],
            "terminal_outcome": status["terminal_outcome"],
            "attempt_count": status["attempt_count"],
            "recovery_count": status["recovery_count"],
            "last_boundary_sequence": status["last_boundary_sequence"],
            "names_the_run": run.map(|run| status["last_run_id"] == serde_json::json!(run.to_string())),
            "history": history,
        },
        "recall": { "outcome": recall["outcome"], "terminal": recall["terminal"] },
        "the_wire_names_a_reason": names_a_reason,
    })
}

/// The ids of the session's two inputs once both ended: run A's own, which
/// ended with run A, and the prompt queued behind it, which ran.
async fn run_a_input_and_the_prompt_behind(
    start: &Start,
    id: &SessionId,
) -> (
    meerkat_core::lifecycle::InputId,
    meerkat_core::lifecycle::InputId,
) {
    let mut ended_with_run_a = None;
    let mut ran = None;
    for row in start
        .runtime_store
        .load_input_states(&LogicalRuntimeId::for_session(id))
        .await
        .expect("read the input rows")
    {
        if let InputStateRow::Decoded(stored) = row {
            match stored.seed.phase {
                InputLifecycleState::Abandoned => {
                    ended_with_run_a = Some(stored.state.input_id.clone());
                }
                InputLifecycleState::Consumed => ran = Some(stored.state.input_id.clone()),
                _ => {}
            }
        }
    }
    (
        ended_with_run_a.expect("run A's input is the abandoned row"),
        ran.expect("the prompt queued behind run A is the consumed row"),
    )
}

/// What a caller reads of the two inputs of the settled session.
fn the_public_readings_of_the_settled_session() -> serde_json::Value {
    serde_json::json!({
        "the_input_of_the_failed_resumed_run": {
            "status": {
                "current_state": "abandoned",
                "terminal_outcome": "abandoned",
                "attempt_count": 1,
                "recovery_count": 0,
                "last_boundary_sequence": null,
                "names_the_run": true,
                "history": [
                    "accepted -> queued (QueueAccepted)",
                    "queued -> staged (StageForRun)",
                    "staged -> staged (recovery: kept bound to the resumable run)",
                    "staged -> staged (recovery: kept bound to the resumable run)",
                    "staged -> abandoned (Abandon)",
                ],
            },
            "recall": { "outcome": "already_terminal", "terminal": "abandoned" },
            "the_wire_names_a_reason": false,
        },
        "the_prompt_that_ran_behind_it": {
            "status": {
                "current_state": "consumed",
                "terminal_outcome": "completed",
                "attempt_count": 1,
                "recovery_count": 0,
                "last_boundary_sequence": 1,
                "names_the_run": null,
                "history": [
                    "accepted -> queued (QueueAccepted)",
                    "queued -> staged (StageForRun)",
                    "staged -> applied (MarkApplied)",
                    "applied -> applied_pending_consumption (MarkAppliedPendingConsumption)",
                    "applied_pending_consumption -> consumed (Consume)",
                ],
            },
            "recall": { "outcome": "already_terminal", "terminal": "completed" },
            "the_wire_names_a_reason": false,
        },
    })
}

/// The status and the recall of the input of a failed resumed run, read the
/// way a caller reads them: in the process that settled the run, and after
/// a restart by a host that opens the stores and does not load the session.
/// Both read "abandoned", and neither carries the reason. The status's
/// history never shows the input applied, although run A's committed rounds
/// took its content: its last step is staged to abandoned, after the steps
/// in which recovery kept it bound to the resumable run (the history holds
/// that step twice; it is pinned as the product prints it, and why it is
/// recorded twice is not established here). So the status by
/// itself does not say whether the content was carried out; its last run id
/// names the run whose own status and transcript say what happened. The
/// input that ended at the attempt cap (the pin row above) reads the same
/// two classes, with three attempts and no such recovery step. Beside it
/// the ordinary end of the prompt that ran behind it, unchanged. Neither a
/// read nor a recall dispatches anything.
async fn the_status_and_the_recall_of_a_failed_resumed_runs_input(head_canonical: bool) {
    let root = TempDir::new().expect("temp");
    let after_the_cut = TempDir::new().expect("temp");
    let (restarted, id, run_a) =
        power_cut_with_a_prompt_queued_behind_run_a(head_canonical, &root, &after_the_cut).await;
    let client = Arc::new(ScriptedModel::new());
    client.push(Step::Text("answer to behind"));
    let start = restarted.open(&after_the_cut, &client);
    let resumed_dispatches = materialize_refusing_the_resumed_dispatch(
        &start,
        restarted.stored_session(&start, &id).await,
    )
    .await;
    wait_for_committed_rows(
        &start,
        &id,
        &run_a_closed_and_behind_answered(),
        "run A is closed once and the prompt queued behind it runs once",
    )
    .await;
    assert_eq!(
        reading_of_run_a_input(&start, &id).await,
        the_reading_of_a_failed_resumed_runs_input(),
        "the stored reading, with the failed run's receipt made final"
    );
    let (ended_with_run_a, behind) = run_a_input_and_the_prompt_behind(&start, &id).await;

    let in_the_settling_process = serde_json::json!({
        "the_input_of_the_failed_resumed_run":
            public_reading_of(&start, &id, &ended_with_run_a, Some(&run_a)).await,
        "the_prompt_that_ran_behind_it": public_reading_of(&start, &id, &behind, None).await,
    });
    assert_eq!(
        in_the_settling_process,
        the_public_readings_of_the_settled_session(),
        "what a caller reads in the process that settled run A"
    );

    // The power goes out after the settlement; the next host opens the
    // stores and answers from them, with the session not loaded.
    let after_the_settlement = TempDir::new().expect("temp");
    let left = restarted.power_cut_copy(&after_the_settlement);
    let later_client = Arc::new(ScriptedModel::new());
    let later = left.open(&after_the_settlement, &later_client);
    let after_a_restart = serde_json::json!({
        "the_input_of_the_failed_resumed_run":
            public_reading_of(&later, &id, &ended_with_run_a, Some(&run_a)).await,
        "the_prompt_that_ran_behind_it": public_reading_of(&later, &id, &behind, None).await,
    });
    assert_eq!(
        after_a_restart,
        the_public_readings_of_the_settled_session(),
        "what a caller reads after a restart, from the store"
    );
    assert_eq!(
        (
            resumed_dispatches.load(Ordering::SeqCst),
            client.requests.load(Ordering::SeqCst),
            later_client.requests.load(Ordering::SeqCst),
        ),
        (1, 1, 0),
        "the reads and the recalls dispatched nothing: run A was dispatched once and refused, \
         the one model request is the queued prompt's, and the later host asked no model"
    );
}

#[tokio::test]
async fn the_status_and_the_recall_of_a_failed_resumed_runs_input_head_canonical() {
    the_status_and_the_recall_of_a_failed_resumed_runs_input(true).await;
}

#[tokio::test]
async fn the_status_and_the_recall_of_a_failed_resumed_runs_input_whole_blob() {
    the_status_and_the_recall_of_a_failed_resumed_runs_input(false).await;
}

// ---------------------------------------------------------------------------
// Controls of the status: an ordinary stop, and an ordinary failed run retried
// ---------------------------------------------------------------------------

/// CONTROL, unchanged by the settlement of a failed resumed run: what a
/// caller reads of a queued input that an ordinary stop ended. A run is held
/// at its first model call with a prompt queued behind it, and the
/// session's registration is stopped with the default disposition, which
/// ends every input that has not ended.
async fn the_status_of_an_input_an_ordinary_stop_ended(head_canonical: bool) {
    let root = TempDir::new().expect("temp");
    let stores = DiskStores::new(head_canonical, &root);
    let client = Arc::new(ScriptedModel::new());
    let start = stores.open(&root, &client);
    let id = materialize_session(&start, meerkat_core::Session::new()).await;
    client.push(Step::Held);
    let (accepted, _held_waiter) = start
        .machine
        .accept_input_with_completion(&id, Input::Prompt(PromptInput::new("held", None)))
        .await
        .expect("the runtime admits the first prompt");
    assert!(accepted.is_accepted());
    tokio::time::timeout(DEADLINE, client.entered.acquire())
        .await
        .expect("the run reaches its model call")
        .expect("model gate")
        .forget();
    let prompt = Input::Prompt(PromptInput::new("behind", None));
    let behind = prompt.id().clone();
    let (accepted, _behind_waiter) = start
        .machine
        .accept_input_with_completion(&id, prompt)
        .await
        .expect("the runtime admits the prompt queued behind the run");
    assert!(accepted.is_accepted());

    let registration = start
        .machine
        .current_session_registration_witnesses()
        .await
        .into_iter()
        .find(|registration| registration.session_id() == &id)
        .expect("the session's registration");
    let unregistered = start
        .machine
        .unregister_session_registration_until_terminal_with_queued_inputs_if_current(
            &registration,
            meerkat_runtime::UnregisterQueuedInputs::Stop,
        )
        .await
        .expect("the ordinary stop");
    assert!(unregistered, "the stop ends the registration");

    assert_eq!(
        public_reading_of(&start, &id, &behind, None).await,
        serde_json::json!({
            "status": {
                "current_state": "abandoned",
                "terminal_outcome": "abandoned",
                "attempt_count": 0,
                "recovery_count": 0,
                "last_boundary_sequence": null,
                "names_the_run": null,
                "history": [
                    "accepted -> queued (QueueAccepted)",
                    "queued -> abandoned (Abandon)",
                ],
            },
            "recall": { "outcome": "already_terminal", "terminal": "abandoned" },
            "the_wire_names_a_reason": false,
        }),
        "what a caller reads of a queued input an ordinary stop ended"
    );
    assert_eq!(
        client.requests.load(Ordering::SeqCst),
        1,
        "the stopped input was never sent to the model: the one request is the held run's"
    );
}

#[tokio::test]
async fn the_status_of_an_input_an_ordinary_stop_ended_head_canonical() {
    the_status_of_an_input_an_ordinary_stop_ended(true).await;
}

#[tokio::test]
async fn the_status_of_an_input_an_ordinary_stop_ended_whole_blob() {
    the_status_of_an_input_an_ordinary_stop_ended(false).await;
}

/// CONTROL, unchanged by the settlement of a failed resumed run: what a
/// caller reads of an input whose first ordinary dispatch was refused ahead
/// of the session service and that then ran. The run has no tail, so the
/// refusal is an ordinary failure: the input is queued for another attempt,
/// runs, and reads completed.
async fn the_status_of_an_input_whose_first_ordinary_dispatch_failed_and_that_then_ran(
    head_canonical: bool,
) {
    let root = TempDir::new().expect("temp");
    let stores = DiskStores::new(head_canonical, &root);
    let client = Arc::new(ScriptedModel::new());
    client.push(Step::Text("the answer"));
    let start = stores.open(&root, &client);
    let session = meerkat_core::Session::new();
    let id = session.id().clone();
    let refused = materialize_refusing_the_first_dispatch(&start, session).await;
    let prompt = Input::Prompt(PromptInput::new("retried", None));
    let retried = prompt.id().clone();
    let (accepted, _waiter) = start
        .machine
        .accept_input_with_completion(&id, prompt)
        .await
        .expect("the runtime admits the prompt");
    assert!(accepted.is_accepted());
    let ended = ended_row(&start, &id, &retried).await;
    assert_eq!(
        (ended.seed.phase, ended.seed.terminal_outcome.clone()),
        ran_and_consumed(),
        "the input ran after its first dispatch was refused"
    );
    wait_for_committed_rows(
        &start,
        &id,
        &[
            "user retried".to_string(),
            "assistant the answer".to_string(),
        ],
        "the retried run commits its turn",
    )
    .await;
    assert_eq!(
        public_reading_of(&start, &id, &retried, None).await,
        serde_json::json!({
            "status": {
                "current_state": "consumed",
                "terminal_outcome": "completed",
                "attempt_count": 2,
                "recovery_count": 0,
                "last_boundary_sequence": 1,
                "names_the_run": null,
                "history": [
                    "accepted -> queued (QueueAccepted)",
                    "queued -> staged (StageForRun)",
                    "staged -> queued (ResolveStagedRollback)",
                    "queued -> staged (StageForRun)",
                    "staged -> applied (MarkApplied)",
                    "applied -> applied_pending_consumption (MarkAppliedPendingConsumption)",
                    "applied_pending_consumption -> consumed (Consume)",
                ],
            },
            "recall": { "outcome": "already_terminal", "terminal": "completed" },
            "the_wire_names_a_reason": false,
        }),
        "what a caller reads of an input that ran at its second attempt"
    );
    assert_eq!(
        (
            refused.load(Ordering::SeqCst),
            client.requests.load(Ordering::SeqCst)
        ),
        (1, 1),
        "one dispatch was refused, and the model was asked once"
    );
}

#[tokio::test]
async fn the_status_of_an_input_whose_first_ordinary_dispatch_failed_and_that_then_ran_head_canonical()
 {
    the_status_of_an_input_whose_first_ordinary_dispatch_failed_and_that_then_ran(true).await;
}

#[tokio::test]
async fn the_status_of_an_input_whose_first_ordinary_dispatch_failed_and_that_then_ran_whole_blob()
{
    the_status_of_an_input_whose_first_ordinary_dispatch_failed_and_that_then_ran(false).await;
}

// ---------------------------------------------------------------------------
// A resumed run started by a directed input
// ---------------------------------------------------------------------------

/// A peer message that is the input of a directed interaction: the runtime
/// owes the interaction a terminal when the input's run ends.
fn directed_peer_message(
    body: &str,
    interaction: meerkat_core::interaction::InteractionId,
) -> Input {
    use meerkat_runtime::input::{
        InputDurability, InputHeader, InputOrigin, InputVisibility, PeerConvention, PeerInput,
    };
    Input::Peer(PeerInput {
        directed_interaction_id: Some(interaction),
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        sender_taint: None,
        header: InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            // A directed input's id is its interaction's id.
            id: meerkat_core::lifecycle::InputId::from_uuid(interaction.0),
            timestamp: chrono::Utc::now(),
            source: InputOrigin::Peer {
                peer_id: "peer-1".into(),
                display_identity: None,
                // A directed input names the runtime it came from.
                runtime_id: Some(LogicalRuntimeId("peer-runtime-1".to_string())),
            },
            durability: InputDurability::Durable,
            visibility: InputVisibility::default(),
            // A directed input carries its interaction's id as its
            // idempotency key and its correlation id too, as the runtime's
            // admission requires.
            idempotency_key: Some(meerkat_runtime::identifiers::IdempotencyKey(
                interaction.to_string(),
            )),
            supersession_key: None,
            correlation_id: Some(meerkat_runtime::identifiers::CorrelationId(interaction.0)),
            requester: None,
        },
        convention: Some(PeerConvention::Message),
        content: body.into(),
        payload: None,
        handling_mode: None,
        in_reply_to: None,
    })
}

/// The first host: a run started by a directed input holds a round commit
/// and waits on the model when the power goes out. Returns the stores the
/// power cut leaves, the session, the run and the directed input.
async fn power_cut_with_a_directed_run_held(
    head_canonical: bool,
    root: &TempDir,
    after_the_cut: &TempDir,
) -> (
    DiskStores,
    SessionId,
    RunId,
    meerkat_core::lifecycle::InputId,
) {
    let stores = DiskStores::new(head_canonical, root);
    let client = Arc::new(ScriptedModel::new());
    let first = stores.open(root, &client);
    // The first host's executor has the publication capability too: the
    // runtime admits a directed input only to a session that has one.
    let session = meerkat_core::Session::new();
    let id = session.id().clone();
    let _ = materialize_refusing_the_resumed_dispatch_recording(&first, session).await;
    client.push(Step::Tool);
    client.push(Step::Held);
    let directed = directed_peer_message(
        "first",
        meerkat_core::interaction::InteractionId(uuid::Uuid::new_v4()),
    );
    let directed_id = directed.id().clone();
    let (admitted, _waiter) = first
        .machine
        .accept_input_with_completion(&id, directed)
        .await
        .expect("the runtime admits the directed input");
    assert!(admitted.is_accepted());
    tokio::time::timeout(DEADLINE, client.entered.acquire())
        .await
        .expect("the directed run reaches its second model call")
        .expect("model gate")
        .forget();
    let run = tail_run(&first, &id)
        .await
        .expect("the directed run's round commit stands as the provisional tail");
    (stores.power_cut_copy(after_the_cut), id, run, directed_id)
}

/// Wait until the run's tail is closed.
async fn wait_for_the_tail_to_close(start: &Start, id: &SessionId) {
    let deadline = tokio::time::Instant::now() + DEADLINE;
    while tail_run(start, id).await.is_some() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the run's tail is closed"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Wait until the executor was handed at least one interaction terminal.
async fn wait_for_a_publication(published: &Arc<std::sync::Mutex<Vec<String>>>) {
    let deadline = tokio::time::Instant::now() + DEADLINE;
    while published.lock().unwrap().is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the runtime hands the directed input's terminal to the executor"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A resumed run started by a directed input, refused ahead of the session
/// service: the input ends with the failed resumed run, the runtime hands
/// its failed interaction terminal to the executor's publication exactly
/// once, and the input is not dispatched again. A later host that opens
/// what the settlement left publishes nothing more and resumes nothing.
///
/// What this row does not show: who receives the published terminal. The
/// publication capability here is the step's stand-in, which records what
/// the runtime hands it and answers with a receipt; no peer and no tracked
/// turn of a mob listens, and a mob member's own executor is not in the
/// row. Nor does it show a flow step's input, a cut between the hand-over
/// of the terminal and the recording of its receipt, or a publication that
/// fails or is absent and leaves the terminal owed (the stand-in always
/// answers a receipt).
async fn a_refused_resumed_dispatch_of_a_directed_input_publishes_its_failed_terminal_once(
    head_canonical: bool,
) {
    let root = TempDir::new().expect("temp");
    let after_the_cut = TempDir::new().expect("temp");
    let (restarted, id, run, directed) =
        power_cut_with_a_directed_run_held(head_canonical, &root, &after_the_cut).await;

    let client = Arc::new(ScriptedModel::new());
    let start = restarted.open(&after_the_cut, &client);
    let (resumed_dispatches, published) = materialize_refusing_the_resumed_dispatch_recording(
        &start,
        restarted.stored_session(&start, &id).await,
    )
    .await;
    let ended = ended_row(&start, &id, &directed).await;
    assert_eq!(
        (ended.seed.phase, ended.seed.terminal_outcome.clone()),
        run_a_input_ended_with_the_run(),
        "the directed input ends with the failed resumed run"
    );
    assert_eq!(
        ended.seed.last_run_id.as_ref(),
        Some(&run),
        "the directed input was not staged for another run"
    );
    wait_for_the_tail_to_close(&start, &id).await;
    wait_for_a_publication(&published).await;

    client.push(Step::Text("after the recovery"));
    let outcome = turn(&start, &id, "again").await;
    assert!(
        matches!(outcome, Some(CompletionOutcome::Completed(ref run)) if run.text == "after the recovery"),
        "a later ordinary prompt completes: {outcome:?}"
    );
    assert_eq!(
        (
            published.lock().unwrap().clone(),
            resumed_dispatches.load(Ordering::SeqCst),
            client.requests.load(Ordering::SeqCst),
        ),
        (vec![the_failed_terminal_of(&directed)], 1, 1),
        "counted once the later prompt has ended: the directed input's failed terminal was \
         handed to the publication once, the run was dispatched as a resumed run once, and only \
         the later prompt called the model"
    );

    // The power goes out after the settlement. The next host publishes
    // nothing more for the directed input and resumes nothing.
    let after_the_settlement = TempDir::new().expect("temp");
    let left = restarted.power_cut_copy(&after_the_settlement);
    let later_client = Arc::new(ScriptedModel::new());
    let later = left.open(&after_the_settlement, &later_client);
    let (later_resumed, later_published) = materialize_refusing_the_resumed_dispatch_recording(
        &later,
        left.stored_session(&later, &id).await,
    )
    .await;
    later_client.push(Step::Text("on the later host"));
    let outcome = turn(&later, &id, "once more").await;
    assert!(
        matches!(outcome, Some(CompletionOutcome::Completed(ref run)) if run.text == "on the later host"),
        "a prompt on the later host completes: {outcome:?}"
    );
    assert_eq!(
        (
            later_published.lock().unwrap().clone(),
            later_resumed.load(Ordering::SeqCst),
            later_client.requests.load(Ordering::SeqCst),
        ),
        (Vec::<String>::new(), 0, 1),
        "counted once that prompt has ended: the later host published no terminal for the \
         directed input, resumed nothing, and asked the model for its own prompt alone"
    );
}

#[tokio::test]
async fn a_refused_resumed_dispatch_of_a_directed_input_publishes_its_failed_terminal_once_head_canonical()
 {
    a_refused_resumed_dispatch_of_a_directed_input_publishes_its_failed_terminal_once(true).await;
}

#[tokio::test]
async fn a_refused_resumed_dispatch_of_a_directed_input_publishes_its_failed_terminal_once_whole_blob()
 {
    a_refused_resumed_dispatch_of_a_directed_input_publishes_its_failed_terminal_once(false).await;
}

/// The host that refused the directed run's resumed dispatch dies at the
/// settlement boundary, before it handed the input's terminal to the
/// publication. The next host hands it over, once.
async fn a_restart_at_the_settlement_boundary_publishes_the_directed_terminal_once(
    head_canonical: bool,
) {
    let root = TempDir::new().expect("temp");
    let after_the_cut = TempDir::new().expect("temp");
    let (restarted, id, _run, directed) =
        power_cut_with_a_directed_run_held(head_canonical, &root, &after_the_cut).await;

    let second_client = Arc::new(ScriptedModel::new());
    let second = restarted.open(&after_the_cut, &second_client);
    let (reached, release) = second
        .machine
        .arm_runtime_loop_before_failed_resumed_run_tail_close_test_hook(id.clone());
    let (second_resumed, second_published) = materialize_refusing_the_resumed_dispatch_recording(
        &second,
        restarted.stored_session(&second, &id).await,
    )
    .await;
    tokio::time::timeout(DEADLINE, reached)
        .await
        .expect("the second host reaches the settlement boundary")
        .expect("the gate reports");
    let after_the_second_cut = TempDir::new().expect("temp");
    let left_at_the_boundary = restarted.power_cut_copy(&after_the_second_cut);
    assert_eq!(
        (
            second_published.lock().unwrap().clone(),
            second_resumed.load(Ordering::SeqCst),
        ),
        (Vec::<String>::new(), 1),
        "at the boundary the second host had refused the resumed dispatch once and had handed \
         no terminal to the publication yet"
    );

    let client = Arc::new(ScriptedModel::new());
    let start = left_at_the_boundary.open(&after_the_second_cut, &client);
    let (resumed_dispatches, published) = materialize_refusing_the_resumed_dispatch_recording(
        &start,
        left_at_the_boundary.stored_session(&start, &id).await,
    )
    .await;
    let ended = ended_row(&start, &id, &directed).await;
    assert_eq!(
        (ended.seed.phase, ended.seed.terminal_outcome.clone()),
        run_a_input_ended_with_the_run(),
        "the directed input stays as the second host ended it"
    );
    wait_for_the_tail_to_close(&start, &id).await;
    wait_for_a_publication(&published).await;
    client.push(Step::Text("after the recovery"));
    let outcome = turn(&start, &id, "again").await;
    assert!(
        matches!(outcome, Some(CompletionOutcome::Completed(ref run)) if run.text == "after the recovery"),
        "a later ordinary prompt completes: {outcome:?}"
    );
    assert_eq!(
        (
            published.lock().unwrap().clone(),
            resumed_dispatches.load(Ordering::SeqCst),
            client.requests.load(Ordering::SeqCst),
        ),
        (vec![the_failed_terminal_of(&directed)], 0, 1),
        "counted once the later prompt has ended: the next host handed the directed input's \
         failed terminal to the publication once, resumed nothing, and only the later prompt \
         called the model"
    );
    drop(release);
}

#[tokio::test]
async fn a_restart_at_the_settlement_boundary_publishes_the_directed_terminal_once_head_canonical()
{
    a_restart_at_the_settlement_boundary_publishes_the_directed_terminal_once(true).await;
}

#[tokio::test]
async fn a_restart_at_the_settlement_boundary_publishes_the_directed_terminal_once_whole_blob() {
    a_restart_at_the_settlement_boundary_publishes_the_directed_terminal_once(false).await;
}
