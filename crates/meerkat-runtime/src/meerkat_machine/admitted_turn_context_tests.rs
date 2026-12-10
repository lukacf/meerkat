//! The request-only turn context an admission hands the runtime beside one
//! queued external event
//! ([`MeerkatMachine::accept_queued_external_event_with_turn_context`] and its
//! attachment form): it rides the event's stored row until the event is
//! staged, reaches the staged turn as an appended request context, and is in
//! nothing the turn appends to the conversation.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use std::time::Duration;

use chrono::Utc;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive, TurnRequestContext};
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;
use meerkat_core::types::HandlingMode;

use crate::completion::{CompletionHandle, CompletionOutcome};
use crate::input_state::{InputTerminalOutcome, StoredInputState};

const BOUND: Duration = Duration::from_secs(30);

/// The wake line a schedule host writes for one fired occurrence.
fn wake_line(occurrence: &str) -> String {
    format!(
        "Scheduled wake: {{\"schedule_id\":\"sched_1\",\"occurrence_id\":\"{occurrence}\",\"revision\":2}}"
    )
}

fn context(text: &str) -> TurnRequestContext {
    TurnRequestContext::new(text).expect("a wake line is a turn context")
}

fn header(source: crate::input::InputOrigin, key: &str) -> crate::input::InputHeader {
    crate::input::InputHeader {
        ingress_context: None,
        retained_resume: None,
        authority_association: None,
        id: InputId::new(),
        timestamp: Utc::now(),
        source,
        durability: crate::input::InputDurability::Durable,
        visibility: crate::input::InputVisibility::default(),
        idempotency_key: Some(crate::identifiers::IdempotencyKey::new(key)),
        supersession_key: None,
        correlation_id: None,
        requester: None,
    }
}

/// A scheduled event as a schedule host builds it, under the delivery key
/// `key`, on the lane `handling_mode`.
fn keyed_event(key: &str, handling_mode: HandlingMode) -> Input {
    Input::ExternalEvent(crate::input::ExternalEventInput {
        objective_id: None,
        header: header(
            crate::input::InputOrigin::External {
                source_name: "schedule:sched_1".into(),
            },
            key,
        ),
        event_type: "schedule.fired".into(),
        payload: serde_json::json!({ "key": key }),
        blocks: None,
        handling_mode,
        render_metadata: None,
    })
}

fn queued_event(key: &str) -> Input {
    keyed_event(key, HandlingMode::Queue)
}

/// A prompt under the key `key`; with `caller_context`, a scheduled prompt,
/// whose own turn metadata carries its wake line.
fn keyed_prompt(key: &str, caller_context: Option<&str>) -> Input {
    let turn_metadata = caller_context.map(|caller_context| {
        serde_json::from_value(serde_json::json!({ "transient_turn_context": caller_context }))
            .expect("turn metadata with a caller context")
    });
    Input::Prompt(crate::input::PromptInput {
        injected_context: Vec::new(),
        header: header(crate::input::InputOrigin::Operator, key),
        content: "a scheduled prompt".into(),
        typed_turn_appends: Vec::new(),
        turn_metadata,
    })
}

fn persistent_machine_over(store: Arc<crate::store::InMemoryRuntimeStore>) -> Arc<MeerkatMachine> {
    Arc::new(
        MeerkatMachine::persistent(store, Arc::new(meerkat_store::MemoryBlobStore::new()))
            .expect("persistent machine"),
    )
}

fn persistent_machine() -> Arc<MeerkatMachine> {
    persistent_machine_over(Arc::new(crate::store::InMemoryRuntimeStore::new()))
}

/// Take the session mutation gate and give it back at once, so the accepted
/// boundary work of an admission is done before the test goes on.
async fn take_the_gate_once(machine: &MeerkatMachine, session_id: &SessionId) {
    drop(
        machine
            .session_mutation_gate(session_id)
            .await
            .expect("registered session gate")
            .lock_settled(SettledGateWait::TestFixture)
            .await,
    );
}

/// A session no executor serves: what it accepts stays queued.
async fn registered(machine: &Arc<MeerkatMachine>) -> SessionId {
    let session_id = SessionId::new();
    machine
        .register_session(session_id.clone())
        .await
        .expect("register session");
    session_id
}

/// Admit one queued event beside its turn context.
async fn admit_with_context(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    input: Input,
    line: &str,
) -> (AcceptOutcome, Option<CompletionHandle>) {
    let admitted = machine
        .accept_queued_external_event_with_turn_context(session_id, input, context(line))
        .await
        .expect("the event is admitted beside its turn context");
    take_the_gate_once(machine, session_id).await;
    admitted
}

/// The session's row of `input_id`, live or from the store.
async fn row(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    input_id: &InputId,
) -> Option<StoredInputState> {
    <MeerkatMachine as SessionServiceRuntimeExt>::input_state(machine, session_id, input_id)
        .await
        .expect("input state read")
}

/// The turn context the row holds, and the same as its stored form writes it.
fn held_context(row: &StoredInputState) -> (Option<String>, Option<serde_json::Value>) {
    (
        row.state
            .admitted_turn_context
            .as_ref()
            .map(|context| context.as_str().to_string()),
        serde_json::to_value(row)
            .expect("the row's stored form")
            .get("admitted_turn_context")
            .cloned(),
    )
}

/// What one run was handed.
#[derive(Debug, Clone)]
struct SeenRun {
    contributors: Vec<InputId>,
    /// The scalar caller context of the turn (a scheduled prompt's own).
    caller_context: Option<String>,
    /// The request contexts appended after it, in order.
    appended_contexts: Vec<String>,
    /// The primitive as it serializes: its conversation appends and the turn
    /// metadata that crosses a wire. Request-only context is not in it.
    serialized: String,
}

/// Executor whose every apply records what it was handed and waits for one
/// permit.
struct RecordingExecutor {
    session_id: SessionId,
    permits: Arc<crate::tokio::sync::Semaphore>,
    runs: Arc<std::sync::Mutex<Vec<SeenRun>>>,
}

fn run_result(session_id: &SessionId) -> meerkat_core::RunResult {
    serde_json::from_value(serde_json::json!({
        "text": "answer",
        "session_id": session_id,
        "usage": meerkat_core::Usage::default(),
        "turns": 1,
        "tool_calls": 0,
    }))
    .expect("minimal RunResult")
}

#[async_trait::async_trait]
impl CoreExecutor for RecordingExecutor {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        let contributors = primitive.contributing_input_ids().to_vec();
        let metadata = primitive.turn_metadata();
        let seen = SeenRun {
            contributors: contributors.clone(),
            caller_context: metadata
                .and_then(|metadata| metadata.transient_turn_context.as_ref())
                .map(|context| context.as_str().to_string()),
            appended_contexts: metadata
                .map(|metadata| {
                    metadata
                        .transient_turn_context_appends
                        .iter()
                        .map(|context| context.as_str().to_string())
                        .collect()
                })
                .unwrap_or_default(),
            serialized: serde_json::to_string(&primitive).expect("the primitive as JSON"),
        };
        self.runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(seen);
        self.permits
            .acquire()
            .await
            .map_err(|_| CoreExecutorError::Stopped)?
            .forget();
        Ok(CoreApplyOutput::with_run_result(
            RunBoundaryReceiptDraft {
                run_id,
                boundary: RunApplyBoundary::RunStart,
                contributing_input_ids: contributors,
                conversation_digest: None,
                message_count: 0,
            },
            None,
            run_result(&self.session_id),
        ))
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

struct Served {
    machine: Arc<MeerkatMachine>,
    session_id: SessionId,
    permits: Arc<crate::tokio::sync::Semaphore>,
    runs: Arc<std::sync::Mutex<Vec<SeenRun>>>,
}

impl Served {
    async fn new(machine: Arc<MeerkatMachine>) -> Self {
        Self::serving(machine, SessionId::new()).await
    }

    /// Serve `session_id`: a new session, or one the machine's store already
    /// holds, which the registration recovers.
    async fn serving(machine: Arc<MeerkatMachine>, session_id: SessionId) -> Self {
        let permits = Arc::new(crate::tokio::sync::Semaphore::new(0));
        let runs = Arc::new(std::sync::Mutex::new(Vec::new()));
        machine
            .register_session_with_executor(
                session_id.clone(),
                Box::new(RecordingExecutor {
                    session_id: session_id.clone(),
                    permits: Arc::clone(&permits),
                    runs: Arc::clone(&runs),
                }),
            )
            .await
            .expect("register the recording executor");
        Self {
            machine,
            session_id,
            permits,
            runs,
        }
    }

    fn runs(&self) -> Vec<SeenRun> {
        self.runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    async fn until_runs(&self, count: usize) {
        tokio::time::timeout(BOUND, async {
            while self.runs().len() < count {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the executor is handed its runs");
    }

    /// The run that took `input_id`.
    fn run_of(&self, input_id: &InputId) -> SeenRun {
        self.runs()
            .into_iter()
            .find(|run| run.contributors.contains(input_id))
            .unwrap_or_else(|| panic!("no run took {input_id}: {:?}", self.runs()))
    }

    async fn admit_with_context(&self, input: Input, line: &str) -> (InputId, CompletionHandle) {
        let input_id = input.id().clone();
        let (outcome, handle) = self
            .machine
            .accept_queued_external_event_with_turn_context(&self.session_id, input, context(line))
            .await
            .expect("the event is admitted beside its turn context");
        assert!(outcome.is_accepted());
        (
            input_id,
            handle.expect("an accepted input has a completion handle"),
        )
    }

    async fn admit(&self, input: Input) -> (InputId, CompletionHandle) {
        let input_id = input.id().clone();
        let (outcome, handle) = self
            .machine
            .accept_input_with_completion(&self.session_id, input)
            .await
            .expect("the input is admitted");
        assert!(outcome.is_accepted());
        (
            input_id,
            handle.expect("an accepted input has a completion handle"),
        )
    }

    async fn terminal(&self, input_id: &InputId) -> Option<InputTerminalOutcome> {
        row(&self.machine, &self.session_id, input_id)
            .await
            .and_then(|stored| stored.seed.terminal_outcome)
    }
}

async fn completed(what: &str, waiter: CompletionHandle) {
    let outcome = tokio::time::timeout(BOUND, waiter.try_wait())
        .await
        .unwrap_or_else(|_| panic!("{what} reaches its terminal"))
        .expect("the wait answers an outcome");
    assert!(
        matches!(outcome, CompletionOutcome::Completed(_)),
        "{what} ran to its end: {outcome:?}"
    );
}

// ---------------------------------------------------------------------------
// Only a queued external event takes a turn context
// ---------------------------------------------------------------------------

fn assert_refused(
    what: &str,
    answer: Result<(AcceptOutcome, Option<CompletionHandle>), RuntimeDriverError>,
) {
    match answer {
        Err(RuntimeDriverError::ValidationFailed { reason }) => {
            assert!(
                reason.contains("queued external event"),
                "{what} is refused for what it is: {reason}"
            );
        }
        Err(other) => panic!("{what} is refused as invalid, not with: {other:?}"),
        Ok((outcome, _)) => panic!(
            "{what} must not be admitted beside a turn context (accepted: {})",
            outcome.is_accepted()
        ),
    }
}

/// Both admissions refuse anything that is not an external event on the queue
/// lane, before anything is admitted: a prompt has its own context slot, and
/// a steer event joins a running turn, where a row's context is not read.
#[tokio::test]
async fn the_turn_context_admissions_refuse_a_prompt_and_a_steer_event() {
    let served = Served::new(Arc::new(MeerkatMachine::ephemeral())).await;
    let witness = served
        .machine
        .current_executor_attachment_witness(&served.session_id)
        .await
        .expect("a served session has an executor attachment");
    let line = wake_line("occ_refused");
    for (what, input) in [
        ("a prompt", keyed_prompt("refused-prompt", None)),
        (
            "a steer event",
            keyed_event("refused-steer-event", HandlingMode::Steer),
        ),
    ] {
        let input_id = input.id().clone();
        assert_refused(
            what,
            served
                .machine
                .accept_queued_external_event_with_turn_context(
                    &served.session_id,
                    input.clone(),
                    context(&line),
                )
                .await,
        );
        assert_refused(
            what,
            served
                .machine
                .accept_queued_external_event_with_turn_context_for_attachment_and_member_residency(
                    &witness,
                    input,
                    None,
                    context(&line),
                )
                .await,
        );
        assert!(
            row(&served.machine, &served.session_id, &input_id)
                .await
                .is_none(),
            "{what} left no row"
        );
    }
    served.permits.add_permits(8);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        served.runs().is_empty(),
        "nothing was admitted, nothing ran"
    );
}

// ---------------------------------------------------------------------------
// The context rides the row into the staged turn
// ---------------------------------------------------------------------------

/// A queued event admitted beside a turn context: its row holds the context
/// while it waits, the turn that takes it is handed the context as an
/// appended request context, the context is in nothing of the primitive that
/// serializes (its conversation appends included), and the row holds no
/// context once it is terminal.
async fn the_context_reaches_the_staged_turn(machine: Arc<MeerkatMachine>) {
    let served = Served::new(machine).await;
    // A first run holds the session, so the event waits in its queue.
    let (holder, holder_waiter) = served.admit(queued_event("holds-the-session")).await;
    served.until_runs(1).await;
    let line = wake_line("occ_staged");
    let (event, event_waiter) = served
        .admit_with_context(queued_event("event-with-context"), &line)
        .await;
    let waiting = row(&served.machine, &served.session_id, &event)
        .await
        .expect("the queued event has a row");
    assert_eq!(
        held_context(&waiting),
        (Some(line.clone()), Some(serde_json::json!(line))),
        "the queued row holds the context, and its stored form writes it"
    );
    // Admitted while a turn runs, the event is not delivered inside that
    // turn: the machine gives a queue-lane input no delivery at a running
    // turn's boundary, so it waits, with its context, for the next turn.
    assert_eq!(
        waiting.seed.phase,
        crate::input_state::InputLifecycleState::Queued
    );
    assert_eq!(
        waiting
            .state
            .runtime_semantics
            .and_then(|semantics| semantics.live_boundary_delivery()),
        None,
        "a queue-lane event has no delivery inside the running turn"
    );

    served.permits.add_permits(8);
    completed("the holder", holder_waiter).await;
    completed("the event", event_waiter).await;
    let run = served.run_of(&event);
    assert_eq!(run.contributors, vec![event.clone()]);
    assert_eq!(
        run.appended_contexts,
        vec![line.clone()],
        "the event's turn is handed the admitted context"
    );
    assert_eq!(run.caller_context, None);
    assert!(
        !run.serialized.contains("occ_staged"),
        "the context is request-only: {}",
        run.serialized
    );
    let holder_run = served.run_of(&holder);
    assert!(
        holder_run.appended_contexts.is_empty(),
        "an event admitted without a context brings none: {holder_run:?}"
    );

    assert_eq!(
        served.terminal(&event).await,
        Some(InputTerminalOutcome::Consumed)
    );
    let ended = row(&served.machine, &served.session_id, &event)
        .await
        .expect("the consumed event keeps its row");
    assert_eq!(
        held_context(&ended).1,
        None,
        "a terminal row's stored form holds no context"
    );
}

#[tokio::test]
async fn ephemeral_admitted_turn_context_reaches_the_events_staged_turn() {
    the_context_reaches_the_staged_turn(Arc::new(MeerkatMachine::ephemeral())).await;
}

#[tokio::test]
async fn persistent_admitted_turn_context_reaches_the_events_staged_turn() {
    the_context_reaches_the_staged_turn(persistent_machine()).await;
}

/// The store's own row of `input_id`.
async fn stored_row(
    store: &crate::store::InMemoryRuntimeStore,
    session_id: &SessionId,
    input_id: &InputId,
) -> Option<StoredInputState> {
    store
        .load_input_state(&LogicalRuntimeId::for_session(session_id), input_id)
        .await
        .expect("read the input's stored row")
}

/// A restart between the admission and the staging keeps the context: the
/// store's row holds it, the next process recovers the event with it and the
/// turn that takes the event is handed it. Once the event is consumed the
/// store's row holds none.
#[tokio::test]
async fn an_admitted_turn_context_survives_a_restart_between_admission_and_staging() {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = persistent_machine_over(Arc::clone(&store));
    let session_id = registered(&machine).await;
    let line = wake_line("occ_restart");
    let event = queued_event("event-admitted-before-the-restart");
    let event_id = event.id().clone();
    let (outcome, _waiter) = admit_with_context(&machine, &session_id, event, &line).await;
    assert!(outcome.is_accepted());
    let stored = stored_row(&store, &session_id, &event_id)
        .await
        .expect("the queued event is stored");
    assert_eq!(
        held_context(&stored),
        (Some(line.clone()), Some(serde_json::json!(line))),
        "the store's row holds the context"
    );
    // The process ends here, with the session still registered.
    drop(machine);

    let restarted = persistent_machine_over(Arc::clone(&store));
    let served = Served::serving(restarted, session_id.clone()).await;
    served.permits.add_permits(8);
    let (_later, later_waiter) = served
        .admit(queued_event("admitted-after-the-restart"))
        .await;
    completed("an event admitted after the restart", later_waiter).await;
    let run = served.run_of(&event_id);
    assert_eq!(
        run.appended_contexts,
        vec![line.clone()],
        "the recovered event's turn is handed the context: {run:?}"
    );
    assert_eq!(
        served.terminal(&event_id).await,
        Some(InputTerminalOutcome::Consumed)
    );
    let ended = stored_row(&store, &session_id, &event_id)
        .await
        .expect("the consumed event keeps its stored row");
    assert_eq!(
        held_context(&ended),
        (None, None),
        "the consumed event's stored row holds no context"
    );
}

// ---------------------------------------------------------------------------
// Several contexts in one turn
// ---------------------------------------------------------------------------

/// Two scheduled events that wait together are taken by one turn, and both
/// contexts are appended to it in admission order: nothing is refused for
/// carrying two contexts. A scheduled prompt that waits behind them is
/// never batched with an event (the machine gives a prompt a turn of its
/// own), so its turn carries its own caller context and no event's.
async fn several_contexts_share_one_turn(machine: Arc<MeerkatMachine>) {
    let served = Served::new(machine).await;
    let (_holder, holder_waiter) = served.admit(queued_event("holds-the-session")).await;
    served.until_runs(1).await;
    let (first_line, second_line, prompt_line) = (
        wake_line("occ_first"),
        wake_line("occ_second"),
        wake_line("occ_prompt"),
    );
    let (first, first_waiter) = served
        .admit_with_context(queued_event("first-event"), &first_line)
        .await;
    let (second, second_waiter) = served
        .admit_with_context(queued_event("second-event"), &second_line)
        .await;
    let (prompt, prompt_waiter) = served
        .admit(keyed_prompt("scheduled-prompt", Some(&prompt_line)))
        .await;

    served.permits.add_permits(16);
    completed("the holder", holder_waiter).await;
    completed("the first event", first_waiter).await;
    completed("the second event", second_waiter).await;
    completed("the scheduled prompt", prompt_waiter).await;

    let runs = served.runs();
    assert_eq!(
        runs.iter()
            .skip(1)
            .map(|run| run.contributors.clone())
            .collect::<Vec<_>>(),
        vec![vec![first.clone(), second.clone()], vec![prompt.clone()]],
        "the two events share one turn and the prompt has its own: {runs:?}"
    );
    assert_eq!(
        runs[1].appended_contexts,
        vec![first_line, second_line],
        "both events' contexts, in admission order"
    );
    assert_eq!(runs[1].caller_context, None);
    assert_eq!(
        runs[2].caller_context,
        Some(prompt_line),
        "the scheduled prompt keeps its own context"
    );
    assert!(
        runs[2].appended_contexts.is_empty(),
        "no event's context reaches the prompt's turn: {runs:?}"
    );
}

#[tokio::test]
async fn ephemeral_two_events_share_one_turn_with_both_contexts_and_a_prompt_keeps_its_own() {
    several_contexts_share_one_turn(Arc::new(MeerkatMachine::ephemeral())).await;
}

#[tokio::test]
async fn persistent_two_events_share_one_turn_with_both_contexts_and_a_prompt_keeps_its_own() {
    several_contexts_share_one_turn(persistent_machine()).await;
}

// ---------------------------------------------------------------------------
// A redelivery is a plain duplicate
// ---------------------------------------------------------------------------

/// The same event delivered again under its key with another context is a
/// duplicate of the first admission: nothing is admitted, the first row
/// keeps the first context, and the turn is handed that one only.
async fn a_redelivery_keeps_the_first_context(machine: Arc<MeerkatMachine>) {
    let served = Served::new(machine).await;
    let (_holder, holder_waiter) = served.admit(queued_event("holds-the-session")).await;
    served.until_runs(1).await;
    let (first_line, second_line) = (wake_line("occ_delivered"), wake_line("occ_redelivered"));
    let (first, first_waiter) = served
        .admit_with_context(queued_event("delivered-twice"), &first_line)
        .await;

    let again = queued_event("delivered-twice");
    let again_id = again.id().clone();
    let (outcome, _joined) = served
        .machine
        .accept_queued_external_event_with_turn_context(
            &served.session_id,
            again,
            context(&second_line),
        )
        .await
        .expect("the redelivery answers");
    match outcome {
        AcceptOutcome::Deduplicated { existing_id, .. } => assert_eq!(existing_id, first),
        other => panic!(
            "the redelivery is a duplicate of the first admission (accepted: {})",
            other.is_accepted()
        ),
    }
    assert!(
        row(&served.machine, &served.session_id, &again_id)
            .await
            .is_none(),
        "the redelivery left no row of its own"
    );
    let kept = row(&served.machine, &served.session_id, &first)
        .await
        .expect("the first admission's row");
    assert_eq!(
        held_context(&kept).0,
        Some(first_line.clone()),
        "the first admission's context stands"
    );

    served.permits.add_permits(8);
    completed("the holder", holder_waiter).await;
    completed("the event", first_waiter).await;
    let run = served.run_of(&first);
    assert_eq!(run.appended_contexts, vec![first_line]);
}

#[tokio::test]
async fn ephemeral_redelivery_under_the_same_key_keeps_the_first_turn_context() {
    a_redelivery_keeps_the_first_context(Arc::new(MeerkatMachine::ephemeral())).await;
}

#[tokio::test]
async fn persistent_redelivery_under_the_same_key_keeps_the_first_turn_context() {
    a_redelivery_keeps_the_first_context(persistent_machine()).await;
}

// ---------------------------------------------------------------------------
// A row an older release rewrote
// ---------------------------------------------------------------------------

/// A queued event's stored row that the released 0.9.19 row form rewrote
/// holds no context any more (that form writes the members it knows; see
/// `crate::input_state::released_v0_9_19_stored_row`, which stands in for
/// it). The next process of this release recovers the event from that row,
/// stages it with no context, and the event runs.
#[tokio::test]
async fn a_row_rewritten_without_its_turn_context_is_staged_with_none_and_runs() {
    use crate::input_state::released_v0_9_19_stored_row as released;
    assert_eq!(released::fixture_sha256(), released::FIXTURE_SHA256);

    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = persistent_machine_over(Arc::clone(&store));
    let session_id = registered(&machine).await;
    let line = wake_line("occ_rewritten");
    let event = queued_event("event-whose-row-is-rewritten");
    let event_id = event.id().clone();
    let (outcome, _waiter) = admit_with_context(&machine, &session_id, event, &line).await;
    assert!(outcome.is_accepted());
    let stored = stored_row(&store, &session_id, &event_id)
        .await
        .expect("the queued event is stored");
    let stored = serde_json::to_vec(&stored).expect("the row's stored form");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&stored).expect("the stored form is JSON")["admitted_turn_context"],
        serde_json::json!(line),
        "this release wrote the context into the row"
    );
    let rewritten: StoredInputState = serde_json::from_slice(
        &released::rewrite(&stored).expect("the released form reads past the key"),
    )
    .expect("this release reads the rewritten row");
    assert_eq!(held_context(&rewritten), (None, None));
    drop(machine);
    store
        .persist_input_state(
            &LogicalRuntimeId::for_session(&session_id),
            &crate::input_state::InputStatePersistenceRecord::stored_row_for_test(rewritten)
                .expect("a store record of the rewritten row"),
        )
        .await
        .expect("the store takes the rewritten row");

    let restarted = persistent_machine_over(Arc::clone(&store));
    let served = Served::serving(restarted, session_id.clone()).await;
    served.permits.add_permits(8);
    let (_later, later_waiter) = served
        .admit(queued_event("admitted-after-the-rewrite"))
        .await;
    completed("an event admitted after the rewrite", later_waiter).await;
    let run = served.run_of(&event_id);
    assert!(
        run.appended_contexts.is_empty(),
        "the rewritten row brings no context: {run:?}"
    );
    assert_eq!(
        served.terminal(&event_id).await,
        Some(InputTerminalOutcome::Consumed),
        "the event still runs"
    );
}

/// An event admitted beside its turn context whose later step fails answers
/// that step's error, as a released accept answers it: the admission's
/// answer carries no completion beside an error, and the error is the
/// step's own, not an internal error that reports an accept result nobody
/// expected. The event stands admitted, so the same event under its key is
/// a duplicate afterwards.
#[tokio::test]
async fn an_event_admitted_beside_turn_context_whose_later_step_fails_answers_that_steps_error() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = registered(&machine).await;
    let line = wake_line("occ-1");

    machine.arm_test_accept_fault_after_admission(TestAcceptFaultAfterAdmission::Stage);
    let error = machine
        .accept_queued_external_event_with_turn_context(
            &session_id,
            queued_event("occ-1"),
            context(&line),
        )
        .await
        .expect_err("the failed step's error is answered");
    let (again, _completion) =
        admit_with_context(&machine, &session_id, queued_event("occ-1"), &line).await;

    let text = error.to_string();
    assert_eq!(
        (
            text.contains("stage failed after admission"),
            text.contains("unexpected accept result"),
            again.is_deduplicated(),
        ),
        (true, false, true),
        "the error names the failed step; it is not the internal error of an accept result \
         nobody expected; the same event under its key is a duplicate: {error}; {again:?}"
    );
}
