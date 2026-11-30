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
//! A failure of a resumed run inside the session service's own apply is not
//! this: the service answers a stop itself, in both layouts, and these rows
//! do not go through that answer.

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
        self.inner.publication_handle()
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

    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        let resumed = primitive
            .turn_metadata()
            .and_then(|metadata| metadata.execution_kind)
            == Some(RuntimeExecutionKind::ResumeRun);
        if resumed {
            self.resumed_dispatches.fetch_add(1, Ordering::SeqCst);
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
    Box::pin(crate::surface::materialize_session(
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
                }) as Box<dyn CoreExecutor>
            }
        },
    ))
    .await
    .expect("materialize the session and its refusing executor");
    resumed_dispatches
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

/// The row the settlement leaves for run A's input: it was staged for the
/// resumed dispatch and ends with the run, never queued again.
fn run_a_input_ended_with_the_run() -> StoredEnd {
    (
        InputLifecycleState::Abandoned,
        Some(
            meerkat_runtime::input_state::InputTerminalOutcome::Abandoned {
                reason: meerkat_runtime::input_state::InputAbandonReason::NeverExecuted,
            },
        ),
    )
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
