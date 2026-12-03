//! Urgent operator notices
//! ([`crate::input::OperatorNoticeMark::Urgent`]) and the acknowledgement of
//! an input by the member of its session
//! ([`MeerkatMachine::acknowledge_input`]): the member's next turn takes the
//! notice before its other queued inputs, the turn names the notice by its
//! input id, and the stored row reads told and acknowledged.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use chrono::Utc;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;

use crate::input::{InputDurability, InputHeader, InputOrigin, InputVisibility, PromptInput};
use crate::input_acknowledgement::InputAcknowledgement;
use crate::operator_notice::OperatorNoticeState;

const BOUND: Duration = Duration::from_secs(30);

/// One turn the executor ran: the inputs it took and what the model was
/// shown for them.
#[derive(Debug, Clone)]
struct RanTurn {
    input_ids: Vec<InputId>,
    shown: String,
    /// The answers to the two acknowledgements the turn made, one after the
    /// other, when the turn took an input the test asked it to acknowledge.
    acknowledged: Vec<Result<Option<InputAcknowledgement>, String>>,
    /// What the acknowledged input's row read after each of those answers.
    facts_after: Vec<Option<RowFacts>>,
    /// Whether the turn failed after the model was shown its inputs.
    failed: bool,
}

#[derive(Default)]
struct Recorded {
    turns: StdMutex<Vec<RanTurn>>,
    /// The inputs a turn acknowledges when it takes them, as the member's
    /// acknowledgement tool would during that turn.
    acknowledge_in_turn: StdMutex<Vec<InputId>>,
    /// The inputs whose first turn fails after the model was shown them, as
    /// a provider error does. The input is replayed.
    fail_first_turn_of: StdMutex<Vec<InputId>>,
    /// An input sent while the first failing turn runs.
    send_in_failing_turn: StdMutex<Option<Sent>>,
    /// The store whose next lifecycle commit fails, armed right before a
    /// turn's first acknowledgement.
    fail_commit_of_first_acknowledgement: StdMutex<Option<Arc<crate::store::InMemoryRuntimeStore>>>,
    /// While set, a turn waits before it does anything.
    turns_held: StdMutex<bool>,
    turns_released: crate::tokio::sync::Notify,
    owner: StdMutex<Option<(std::sync::Weak<MeerkatMachine>, SessionId)>>,
    ran: crate::tokio::sync::Notify,
}

impl Recorded {
    fn release_turns(&self) {
        *self.turns_held.lock().unwrap() = false;
        self.turns_released.notify_one();
    }
}

struct RecordingExecutor {
    recorded: Arc<Recorded>,
}

#[async_trait::async_trait]
impl CoreExecutor for RecordingExecutor {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        let input_ids = primitive.contributing_input_ids().to_vec();
        let shown = primitive.model_projection_content_input().text_content();
        loop {
            let released = self.recorded.turns_released.notified();
            let held = *self.recorded.turns_held.lock().unwrap();
            if !held {
                break;
            }
            released.await;
        }
        let to_acknowledge = {
            let wanted = self.recorded.acknowledge_in_turn.lock().unwrap();
            input_ids.iter().find(|id| wanted.contains(id)).cloned()
        };
        let owner = self.recorded.owner.lock().unwrap().clone();
        let owner = owner.map(|(machine, session_id)| {
            (
                machine.upgrade().expect("the machine outlives its runs"),
                session_id,
            )
        });
        let mut acknowledged = Vec::new();
        let mut facts_after = Vec::new();
        if let (Some(input_id), Some((machine, session_id))) = (to_acknowledge, owner.as_ref()) {
            let failing_store = self
                .recorded
                .fail_commit_of_first_acknowledgement
                .lock()
                .unwrap()
                .take();
            if let Some(store) = failing_store {
                store.fail_next_machine_lifecycle_commit();
            }
            for _ in 0..2 {
                acknowledged.push(
                    match tokio::time::timeout(
                        BOUND,
                        machine.acknowledge_input(session_id, &input_id),
                    )
                    .await
                    {
                        Ok(Ok(answer)) => Ok(answer),
                        Ok(Err(error)) => Err(error.to_string()),
                        Err(_) => Err("the acknowledgement did not answer inside the turn".into()),
                    },
                );
                facts_after.push(try_facts_of(machine, session_id, &input_id).await);
            }
        }
        let failed = {
            let mut failing = self.recorded.fail_first_turn_of.lock().unwrap();
            match failing.iter().position(|id| input_ids.contains(id)) {
                Some(position) => {
                    failing.remove(position);
                    true
                }
                None => false,
            }
        };
        if failed {
            let sent_meanwhile = self.recorded.send_in_failing_turn.lock().unwrap().take();
            if let (Some(input), Some((machine, session_id))) = (sent_meanwhile, owner.as_ref()) {
                admit(machine, session_id, input).await;
            }
        }
        self.recorded.turns.lock().unwrap().push(RanTurn {
            input_ids: input_ids.clone(),
            shown,
            acknowledged,
            facts_after,
            failed,
        });
        self.recorded.ran.notify_one();
        if failed {
            return Err(CoreExecutorError::apply_failed_runtime_turn(
                "the provider failed",
            ));
        }
        Ok(CoreApplyOutput::with_untyped_snapshot(
            RunBoundaryReceiptDraft {
                run_id,
                boundary: RunApplyBoundary::RunStart,
                contributing_input_ids: input_ids,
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

fn operator_header(source: InputOrigin) -> InputHeader {
    InputHeader {
        ingress_context: None,
        retained_resume: None,
        authority_association: None,
        id: InputId::new(),
        timestamp: Utc::now(),
        source,
        durability: InputDurability::Durable,
        visibility: InputVisibility::default(),
        idempotency_key: None,
        supersession_key: None,
        correlation_id: None,
        requester: None,
    }
}

fn prompt(text: &str) -> Input {
    Input::Prompt(PromptInput::new(text, None))
}

/// What a row sends: an ordinary input, or a prompt through the host's
/// urgent operator notice entry.
#[derive(Debug, Clone)]
enum Sent {
    Ordinary(Input),
    UrgentNotice(Input),
}

impl From<Input> for Sent {
    fn from(input: Input) -> Self {
        Self::Ordinary(input)
    }
}

impl Sent {
    fn id(&self) -> &InputId {
        match self {
            Self::Ordinary(input) | Self::UrgentNotice(input) => input.id(),
        }
    }
}

fn urgent_notice(text: &str) -> Sent {
    Sent::UrgentNotice(prompt(text))
}

async fn served(machine: &Arc<MeerkatMachine>) -> (SessionId, Arc<Recorded>) {
    let session_id = SessionId::new();
    let recorded = served_as(machine, &session_id).await;
    (session_id, recorded)
}

/// Register `session_id` on `machine` with a recording executor.
async fn served_as(machine: &Arc<MeerkatMachine>, session_id: &SessionId) -> Arc<Recorded> {
    served_with(machine, session_id, Arc::new(Recorded::default())).await
}

/// Register `session_id` on `machine` with a recording executor whose turns
/// wait until the test releases them.
async fn served_with_held_turns(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
) -> Arc<Recorded> {
    let recorded = Arc::new(Recorded::default());
    *recorded.turns_held.lock().unwrap() = true;
    served_with(machine, session_id, recorded).await
}

async fn served_with(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    recorded: Arc<Recorded>,
) -> Arc<Recorded> {
    *recorded.owner.lock().unwrap() = Some((Arc::downgrade(machine), session_id.clone()));
    machine
        .register_session_with_executor(
            session_id.clone(),
            Box::new(RecordingExecutor {
                recorded: Arc::clone(&recorded),
            }),
        )
        .await
        .expect("register the recording executor");
    recorded
}

/// Send `sent` the way a host does: an ordinary input through the ordinary
/// entry, a notice through the urgent operator notice entry.
async fn try_admit(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    sent: impl Into<Sent>,
) -> Result<(AcceptOutcome, Option<crate::completion::CompletionHandle>), RuntimeDriverError> {
    match sent.into() {
        Sent::Ordinary(input) => {
            machine
                .accept_input_with_completion(session_id, input)
                .await
        }
        Sent::UrgentNotice(input) => {
            machine
                .accept_operator_notice_with_completion(
                    session_id,
                    input,
                    crate::input::OperatorNoticeMark::Urgent,
                )
                .await
        }
    }
}

async fn admit(machine: &MeerkatMachine, session_id: &SessionId, sent: impl Into<Sent>) -> InputId {
    let sent = sent.into();
    let input_id = sent.id().clone();
    let (outcome, _completion) = try_admit(machine, session_id, sent)
        .await
        .expect("admit the input");
    assert!(outcome.is_accepted(), "{outcome:?}");
    input_id
}

/// What the stored row of an input reads: its notice facts (present only on
/// an urgent operator notice) and when its member acknowledged it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RowFacts {
    notice: Option<OperatorNoticeState>,
    acknowledged_at: Option<chrono::DateTime<Utc>>,
}

/// A notice no run has taken: a notice, not told, not acknowledged.
const WAITING_NOTICE: RowFacts = RowFacts {
    notice: Some(OperatorNoticeState { told_at: None }),
    acknowledged_at: None,
};

/// An ordinary input nobody acknowledged.
const ORDINARY: RowFacts = RowFacts {
    notice: None,
    acknowledged_at: None,
};

async fn facts_of(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    input_id: &InputId,
) -> RowFacts {
    let stored =
        <MeerkatMachine as SessionServiceRuntimeExt>::input_state(machine, session_id, input_id)
            .await
            .expect("input state read")
            .expect("the input's row is readable");
    RowFacts {
        notice: stored.state.operator_notice,
        acknowledged_at: stored.state.acknowledged_at,
    }
}

/// [`facts_of`] for a read made inside a turn: none when the row cannot be
/// read.
async fn try_facts_of(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    input_id: &InputId,
) -> Option<RowFacts> {
    let stored =
        <MeerkatMachine as SessionServiceRuntimeExt>::input_state(machine, session_id, input_id)
            .await
            .ok()??;
    Some(RowFacts {
        notice: stored.state.operator_notice,
        acknowledged_at: stored.state.acknowledged_at,
    })
}

fn ran_input_ids(turns: &[RanTurn]) -> Vec<Vec<InputId>> {
    turns.iter().map(|turn| turn.input_ids.clone()).collect()
}

async fn acknowledge(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    input_id: &InputId,
) -> Option<InputAcknowledgement> {
    tokio::time::timeout(BOUND, machine.acknowledge_input(session_id, input_id))
        .await
        .expect("an acknowledgement never hangs")
        .expect("the acknowledgement answers")
}

async fn wait_for_turns(recorded: &Recorded, count: usize) -> Vec<RanTurn> {
    tokio::time::timeout(BOUND, async {
        loop {
            let ran = recorded.ran.notified();
            {
                let turns = recorded.turns.lock().unwrap();
                if turns.len() >= count {
                    return turns.clone();
                }
            }
            ran.await;
        }
    })
    .await
    .expect("the queued inputs run")
}

/// Wait until `input_id` is terminal, so its row has taken every step of
/// its run.
async fn wait_until_consumed(machine: &MeerkatMachine, session_id: &SessionId, input_id: &InputId) {
    tokio::time::timeout(BOUND, async {
        loop {
            let stored = <MeerkatMachine as SessionServiceRuntimeExt>::input_state(
                machine, session_id, input_id,
            )
            .await
            .expect("input state read")
            .expect("the input's row is readable");
            if stored.seed.terminal_outcome.is_some() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the input reaches its terminal");
}

/// Wait until the STORE holds the terminal row of every one of `input_ids`
/// and no terminal work of the session is still owed there. A row that cuts
/// its process after this (it only stops driving it; its tasks live on in
/// the test's runtime) leaves nothing for that process to write behind the
/// next one's back: a process that really died writes nothing either.
async fn wait_until_settled_in_store(
    store: &crate::store::InMemoryRuntimeStore,
    session_id: &SessionId,
    input_ids: &[&InputId],
) {
    use crate::store::RuntimeStore as _;
    let runtime_id = crate::identifiers::LogicalRuntimeId::for_session(session_id);
    tokio::time::timeout(BOUND, async {
        loop {
            let mut settled = store
                .load_pending_terminal_owner_ids_page(&runtime_id, None, 1)
                .await
                .expect("read the session's owed terminal work")
                .is_empty();
            for input_id in input_ids {
                let stored = store
                    .load_input_state(&runtime_id, input_id)
                    .await
                    .expect("read the input's stored row");
                settled &= stored.is_some_and(|stored| stored.seed.terminal_outcome.is_some());
            }
            if settled {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the store holds the inputs' terminal rows and owes no terminal work");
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

async fn urgent_operator_notice_is_staged_first_and_reads_told_then_acknowledged_on(
    machine: Arc<MeerkatMachine>,
) {
    let (session_id, recorded) = served(&machine).await;

    // Everything below is admitted while run starts are held, so the order
    // the member's turns take the inputs in is the queue's alone.
    machine
        .hold_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("hold run starts");
    let first = admit(&machine, &session_id, prompt("ordinary work, first")).await;
    let second = admit(&machine, &session_id, prompt("ordinary work, second")).await;
    let notice = admit(&machine, &session_id, urgent_notice("stop the rollout")).await;
    let third = admit(&machine, &session_id, prompt("ordinary work, third")).await;
    let later_notice = admit(&machine, &session_id, urgent_notice("and tell the owner")).await;

    // Before any turn: the notices read as notices the member was not told
    // of; ordinary work carries no notice facts.
    assert_eq!(
        facts_of(&machine, &session_id, &notice).await,
        WAITING_NOTICE,
        "an admitted urgent notice reads as a notice the member was not told of yet"
    );
    assert_eq!(facts_of(&machine, &session_id, &first).await, ORDINARY);

    // An input no turn has taken cannot be acknowledged, a notice no more
    // than ordinary work; an input the session does not hold is unknown.
    assert_eq!(
        acknowledge(&machine, &session_id, &notice).await,
        Some(InputAcknowledgement::NotTold {
            input_id: notice.clone()
        })
    );
    assert_eq!(
        acknowledge(&machine, &session_id, &first).await,
        Some(InputAcknowledgement::NotTold {
            input_id: first.clone()
        })
    );
    assert_eq!(
        acknowledge(&machine, &session_id, &InputId::new()).await,
        None
    );
    assert_eq!(
        facts_of(&machine, &session_id, &notice).await,
        WAITING_NOTICE,
        "a refused acknowledgement changes nothing"
    );
    assert_eq!(facts_of(&machine, &session_id, &first).await, ORDINARY);

    // The member acknowledges the first notice, twice, in the turn that
    // tells it of the notice, by the id that turn shows, and the third
    // ordinary input in that input's own turn. It never acknowledges the
    // later notice.
    recorded
        .acknowledge_in_turn
        .lock()
        .unwrap()
        .extend([notice.clone(), third.clone()]);
    machine
        .release_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("release run starts");
    let turns = wait_for_turns(&recorded, 5).await;

    // The turns the member actually ran: the notices first, in the order
    // they were sent, then the ordinary work in its own order.
    assert_eq!(
        turns
            .iter()
            .map(|turn| turn.input_ids.clone())
            .collect::<Vec<_>>(),
        vec![
            vec![notice.clone()],
            vec![later_notice.clone()],
            vec![first.clone()],
            vec![second.clone()],
            vec![third.clone()],
        ],
        "urgent notices run before earlier queued work, first sent first"
    );

    // The turn itself names the notice by its id, under the label a peer
    // delivery is shown with, so the member can acknowledge it without
    // reading anything else.
    assert!(
        turns[0].shown.contains(&format!("Delivery ID: {notice}")),
        "the notice's turn shows its id: {}",
        turns[0].shown
    );
    assert!(turns[0].shown.contains("stop the rollout"));
    assert!(
        !turns[2].shown.contains(&first.to_string()),
        "ordinary work is shown without an id to acknowledge: {}",
        turns[2].shown
    );

    // The acknowledgement made inside the notice's own turn was taken, and
    // the second one in the same turn answered the first.
    let in_turn = turns[0].acknowledged.clone();
    let [
        Ok(Some(InputAcknowledgement::Acknowledged {
            input_id: acknowledged_id,
            acknowledged_at,
        })),
        again,
    ] = in_turn.as_slice()
    else {
        panic!("the member's acknowledgement in the notice's turn is taken: {in_turn:?}");
    };
    assert_eq!(acknowledged_id, &notice);
    assert_eq!(
        again,
        &Ok(Some(InputAcknowledgement::AlreadyAcknowledged {
            input_id: notice.clone(),
            acknowledged_at: *acknowledged_at,
        })),
        "a second acknowledgement answers the first and changes nothing"
    );
    // So was the acknowledgement of an ordinary input in its own turn: the
    // acknowledgement is not the notice's alone.
    assert!(
        matches!(
            turns[4].acknowledged.first(),
            Some(Ok(Some(InputAcknowledgement::Acknowledged { input_id, .. }))) if input_id == &third
        ),
        "an ordinary input a run has taken can be acknowledged: {:?}",
        turns[4].acknowledged
    );
    assert!(turns[1].acknowledged.is_empty());

    // What the operator reads afterwards: the first notice told and
    // acknowledged, the later one told and not acknowledged, the third
    // ordinary input acknowledged with no notice facts.
    wait_until_consumed(&machine, &session_id, &third).await;
    let read = facts_of(&machine, &session_id, &notice).await;
    assert_eq!(read.acknowledged_at, Some(*acknowledged_at));
    assert!(
        read.notice
            .and_then(|notice| notice.told_at)
            .is_some_and(|told_at| told_at <= *acknowledged_at),
        "an acknowledged notice was told no later than it was acknowledged: {read:?}"
    );
    let later = facts_of(&machine, &session_id, &later_notice).await;
    assert!(
        later.notice.is_some_and(|notice| notice.told_at.is_some()),
        "its turn told the member of the later notice: {later:?}"
    );
    assert_eq!(later.acknowledged_at, None);
    assert_eq!(facts_of(&machine, &session_id, &first).await, ORDINARY);
    let acknowledged_ordinary = facts_of(&machine, &session_id, &third).await;
    assert_eq!(acknowledged_ordinary.notice, None);
    assert!(acknowledged_ordinary.acknowledged_at.is_some());
}

#[tokio::test]
async fn urgent_operator_notice_is_staged_first_and_reads_told_then_acknowledged() {
    urgent_operator_notice_is_staged_first_and_reads_told_then_acknowledged_on(Arc::new(
        MeerkatMachine::ephemeral(),
    ))
    .await;
}

#[tokio::test]
async fn urgent_operator_notice_is_staged_first_and_reads_told_then_acknowledged_durably() {
    urgent_operator_notice_is_staged_first_and_reads_told_then_acknowledged_on(
        persistent_machine(),
    )
    .await;
}

/// The acknowledgement and the told notice are facts of the inputs' durable
/// rows: after the process is cut and a new one serves the session over the
/// same store, the read says the same, with the same times. An
/// acknowledgement that arrives then is answered typed: the first time for
/// an acknowledged input, closed for one whose turn ended without an
/// acknowledgement, unknown for an id the session does not hold.
#[tokio::test]
async fn an_acknowledgement_and_a_told_notice_read_the_same_after_a_restart() {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = persistent_machine_over(Arc::clone(&store));
    let (session_id, recorded) = served(&machine).await;
    machine
        .hold_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("hold run starts");
    let notice = admit(&machine, &session_id, urgent_notice("stop the rollout")).await;
    let unacknowledged = admit(&machine, &session_id, urgent_notice("and tell the owner")).await;
    recorded
        .acknowledge_in_turn
        .lock()
        .unwrap()
        .push(notice.clone());
    machine
        .release_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("release run starts");
    wait_for_turns(&recorded, 2).await;
    wait_until_consumed(&machine, &session_id, &unacknowledged).await;

    let acknowledged_before = facts_of(&machine, &session_id, &notice).await;
    let unacknowledged_before = facts_of(&machine, &session_id, &unacknowledged).await;
    let acknowledged_at = acknowledged_before
        .acknowledged_at
        .expect("the notice was acknowledged in its turn");
    assert!(
        acknowledged_before
            .notice
            .is_some_and(|notice| notice.told_at.is_some())
    );
    assert!(
        unacknowledged_before
            .notice
            .is_some_and(|notice| notice.told_at.is_some())
    );
    assert_eq!(unacknowledged_before.acknowledged_at, None);

    // The first process is never driven again, as when it dies. Its store
    // holds both terminal rows and owes nothing first, so it writes nothing
    // behind the next process's back.
    wait_until_settled_in_store(&store, &session_id, &[&notice, &unacknowledged]).await;
    assert_eq!(
        facts_of(&machine, &session_id, &unacknowledged).await,
        unacknowledged_before,
        "nothing changed while the store settled"
    );
    std::mem::forget(machine);
    let restarted = persistent_machine_over(store);
    let _recorded = served_as(&restarted, &session_id).await;

    assert_eq!(
        facts_of(&restarted, &session_id, &notice).await,
        acknowledged_before,
        "the acknowledged notice reads the same after the restart"
    );
    assert_eq!(
        facts_of(&restarted, &session_id, &unacknowledged).await,
        unacknowledged_before,
        "the told, unacknowledged notice reads the same after the restart"
    );
    assert_eq!(
        acknowledge(&restarted, &session_id, &notice).await,
        Some(InputAcknowledgement::AlreadyAcknowledged {
            input_id: notice.clone(),
            acknowledged_at,
        })
    );
    assert_eq!(
        acknowledge(&restarted, &session_id, &unacknowledged).await,
        Some(InputAcknowledgement::Closed {
            input_id: unacknowledged.clone(),
        }),
        "an input whose turn ended without an acknowledgement is closed"
    );
    assert_eq!(
        acknowledge(&restarted, &session_id, &InputId::new()).await,
        None
    );
    assert_eq!(
        facts_of(&restarted, &session_id, &unacknowledged).await,
        unacknowledged_before,
        "a closed acknowledgement writes nothing"
    );
}

/// The notice is the host's: its entry refuses a prompt whose origin is a
/// peer's, a flow's or an external one, a prompt with steer handling (an
/// urgent notice is for the next turn), and an input that is no prompt. A
/// refused send admits nothing.
#[tokio::test]
async fn urgent_operator_notice_mark_is_refused_off_the_hosts_queued_prompt() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, _recorded) = served(&machine).await;
    machine
        .hold_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("hold run starts");

    let prompt_from = |text: &str, source: InputOrigin| {
        let mut prompt = PromptInput::new(text, None);
        prompt.header = operator_header(source);
        Input::Prompt(prompt)
    };
    let from_a_peer = prompt_from(
        "urgent, says a peer",
        InputOrigin::Peer {
            peer_id: "550e8400-e29b-41d4-a716-446655440000".into(),
            display_identity: Some("a peer".into()),
            runtime_id: None,
        },
    );
    let from_a_flow = prompt_from(
        "urgent, says a flow",
        InputOrigin::Flow {
            flow_id: "a-flow".into(),
            step_index: 0,
        },
    );
    let from_outside = prompt_from(
        "urgent, says a webhook",
        InputOrigin::External {
            source_name: "a-webhook".into(),
        },
    );
    let steered = Input::Prompt(PromptInput::new(
        "urgent and now",
        Some(
            meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                handling_mode: Some(meerkat_core::types::HandlingMode::Steer),
                ..Default::default()
            },
        ),
    ));
    let no_prompt =
        Input::Continuation(crate::input::ContinuationInput::detached_background_op_completed());

    for (case, refused) in [
        ("a peer's prompt", from_a_peer),
        ("a flow's prompt", from_a_flow),
        ("an external prompt", from_outside),
        ("a steered prompt", steered),
        ("an input that is no prompt", no_prompt),
    ] {
        let input_id = refused.id().clone();
        let outcome = try_admit(&machine, &session_id, Sent::UrgentNotice(refused)).await;
        assert!(
            matches!(outcome, Err(RuntimeDriverError::ValidationFailed { .. })),
            "{case} sent as the operator's urgent notice is refused: {outcome:?}"
        );
        assert!(
            <MeerkatMachine as SessionServiceRuntimeExt>::input_state(
                &machine,
                &session_id,
                &input_id
            )
            .await
            .expect("input state read")
            .is_none(),
            "{case}: a refused send admits nothing"
        );
    }
}

/// A keyed host send is delivered to the member as a system-origin prompt
/// under its admission key. Sent through the notice entry, it is a notice
/// like the operator's own send: it runs before earlier ordinary work, its
/// turn shows its id, and it reads told.
#[tokio::test]
async fn a_keyed_host_sends_marked_prompt_is_an_urgent_notice_too() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, recorded) = served(&machine).await;
    machine
        .hold_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("hold run starts");
    let ordinary = admit(&machine, &session_id, prompt("ordinary work")).await;
    let keyed = PromptInput::continuation(
        InputId::new(),
        "keyed-urgent-notice",
        "stop the rollout".into(),
        meerkat_core::types::HandlingMode::Queue,
    );
    assert!(matches!(keyed.header.source, InputOrigin::System));
    let notice = admit(
        &machine,
        &session_id,
        Sent::UrgentNotice(Input::Prompt(keyed)),
    )
    .await;
    assert_eq!(
        facts_of(&machine, &session_id, &notice).await,
        WAITING_NOTICE
    );

    machine
        .release_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("release run starts");
    let turns = wait_for_turns(&recorded, 2).await;
    assert_eq!(
        turns
            .iter()
            .map(|turn| turn.input_ids.clone())
            .collect::<Vec<_>>(),
        vec![vec![notice.clone()], vec![ordinary.clone()]],
        "the keyed send's notice runs before the earlier ordinary work"
    );
    assert!(
        turns[0].shown.contains(&format!("Delivery ID: {notice}")),
        "the notice's turn shows its id: {}",
        turns[0].shown
    );
    wait_until_consumed(&machine, &session_id, &ordinary).await;
    assert!(
        facts_of(&machine, &session_id, &notice)
            .await
            .notice
            .is_some_and(|notice| notice.told_at.is_some())
    );
}

/// A notice whose first turn fails for a reason that replays its input (a
/// provider error is enough) keeps its place: it is the next turn again,
/// before a notice sent while that turn ran and before every ordinary queued
/// input.
async fn a_notice_whose_first_turn_fails_is_still_the_next_turn_on(machine: Arc<MeerkatMachine>) {
    let (session_id, recorded) = served(&machine).await;
    machine
        .hold_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("hold run starts");
    let first = admit(&machine, &session_id, prompt("ordinary work, first")).await;
    let notice = admit(&machine, &session_id, urgent_notice("stop the rollout")).await;
    let second = admit(&machine, &session_id, prompt("ordinary work, second")).await;
    let sent_meanwhile = urgent_notice("and tell the owner");
    let later_notice = sent_meanwhile.id().clone();
    recorded
        .fail_first_turn_of
        .lock()
        .unwrap()
        .push(notice.clone());
    *recorded.send_in_failing_turn.lock().unwrap() = Some(sent_meanwhile);
    machine
        .release_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("release run starts");
    let turns = wait_for_turns(&recorded, 5).await;

    assert_eq!(
        ran_input_ids(&turns),
        vec![
            vec![notice.clone()],
            vec![notice.clone()],
            vec![later_notice.clone()],
            vec![first.clone()],
            vec![second.clone()],
        ],
        "the failed notice runs again first, then the later notice, then the ordinary work"
    );
    assert!(turns[0].failed, "the notice's first turn failed");
    assert!(!turns[1].failed);
    assert!(
        turns[1].shown.contains(&format!("Delivery ID: {notice}")),
        "the replayed turn shows the notice's id again: {}",
        turns[1].shown
    );

    wait_until_consumed(&machine, &session_id, &second).await;
    for told in [&notice, &later_notice] {
        let read = facts_of(&machine, &session_id, told).await;
        assert!(
            read.notice.is_some_and(|notice| notice.told_at.is_some()),
            "a turn told the member of the notice: {read:?}"
        );
    }
}

#[tokio::test]
async fn a_notice_whose_first_turn_fails_is_still_the_next_turn() {
    a_notice_whose_first_turn_fails_is_still_the_next_turn_on(
        Arc::new(MeerkatMachine::ephemeral()),
    )
    .await;
}

#[tokio::test]
async fn a_notice_whose_first_turn_fails_is_still_the_next_turn_durably() {
    a_notice_whose_first_turn_fails_is_still_the_next_turn_on(persistent_machine()).await;
}

/// Notices that wait when the process is cut keep their place and their
/// order in the process that serves the session next, and a notice sent
/// after the restart runs behind them and before the ordinary work.
#[tokio::test]
async fn pending_notices_keep_their_place_across_a_restart_ahead_of_a_later_notice() {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = persistent_machine_over(Arc::clone(&store));
    let (session_id, _recorded) = served(&machine).await;
    machine
        .hold_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("hold run starts");
    let ordinary = admit(&machine, &session_id, prompt("ordinary work")).await;
    let first_notice = admit(&machine, &session_id, urgent_notice("stop the rollout")).await;
    let second_notice = admit(&machine, &session_id, urgent_notice("and tell the owner")).await;

    // The first process is never driven again, as when it dies.
    std::mem::forget(machine);
    let restarted = persistent_machine_over(store);
    let recorded = served_with_held_turns(&restarted, &session_id).await;
    for waiting in [&first_notice, &second_notice] {
        assert_eq!(
            facts_of(&restarted, &session_id, waiting).await,
            WAITING_NOTICE,
            "a notice no run took reads the same after the restart"
        );
    }
    let third_notice = admit(
        &restarted,
        &session_id,
        urgent_notice("sent after the restart"),
    )
    .await;
    // A hold the first process took may or may not outlive it; the order
    // below is the queue's either way, because no turn goes on before the
    // third notice is admitted.
    let _ = restarted
        .release_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await;
    recorded.release_turns();
    let turns = wait_for_turns(&recorded, 4).await;
    assert_eq!(
        ran_input_ids(&turns),
        vec![
            vec![first_notice.clone()],
            vec![second_notice],
            vec![third_notice],
            vec![ordinary],
        ],
        "the recovered notices run first in their order, then the new notice, then the work"
    );
    assert!(
        turns[0]
            .shown
            .contains(&format!("Delivery ID: {first_notice}")),
        "a notice recovered from the store is shown with its line and id: {}",
        turns[0].shown
    );
}

/// A queued notice across a stop that requeues. A graceful shutdown of a
/// runtime with a store keeps a session's queued prompts for the next
/// start, a notice among them. At the next start the notice reads as it
/// read before the stop, a notice its member was not told of, and it keeps
/// its place: ahead of the ordinary work admitted before it and ahead of a
/// notice sent after the start.
#[tokio::test]
async fn a_queued_notice_keeps_its_place_across_a_stop_that_requeues() {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = persistent_machine_over(Arc::clone(&store));
    let (session_id, _recorded) = served(&machine).await;
    machine
        .hold_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("hold run starts");
    let ordinary = admit(&machine, &session_id, prompt("ordinary work")).await;
    let notice = admit(&machine, &session_id, urgent_notice("stop the rollout")).await;
    let second_notice = admit(&machine, &session_id, urgent_notice("and tell the owner")).await;

    // The graceful stop of this runtime: queued prompts are requeued.
    assert!(
        matches!(
            machine.graceful_shutdown_queued_inputs(),
            crate::meerkat_machine::UnregisterQueuedInputs::Requeue { .. }
        ),
        "control: a runtime with a store requeues at a graceful shutdown"
    );
    let registration = machine
        .current_session_registration_witness(&session_id)
        .await
        .expect("the session's exact registration");
    let stopped = machine
        .unregister_session_registration_until_terminal_with_queued_inputs_if_current(
            &registration,
            machine.graceful_shutdown_queued_inputs(),
        )
        .await
        .expect("the graceful stop completes");
    assert!(stopped, "the stop unregistered the session");
    drop(machine);

    // The next start, on the same store.
    let restarted = persistent_machine_over(store);
    let recorded = served_with_held_turns(&restarted, &session_id).await;
    for kept in [&notice, &second_notice] {
        assert_eq!(
            facts_of(&restarted, &session_id, kept).await,
            WAITING_NOTICE,
            "a notice kept across the stop reads the same at the next start"
        );
    }
    let later_notice = admit(
        &restarted,
        &session_id,
        urgent_notice("sent after the next start"),
    )
    .await;
    let _ = restarted
        .release_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await;
    recorded.release_turns();
    let turns = wait_for_turns(&recorded, 4).await;
    assert_eq!(
        ran_input_ids(&turns),
        vec![
            vec![notice.clone()],
            vec![second_notice],
            vec![later_notice],
            vec![ordinary],
        ],
        "the kept notices run first in their order, then the later notice, then the work admitted before them"
    );
    assert!(
        turns[0].shown.contains(&format!("Delivery ID: {notice}")),
        "the kept notice is shown with its line and id: {}",
        turns[0].shown
    );
}

/// What the store holds for a notice is the released prompt shape: an
/// ordinary prompt whose first injected context is the notice's line, with
/// no notice member, beside the row's own notice fact. And no input can make
/// itself a notice: a prompt whose stored or sent form names such a member
/// is an ordinary input through the ordinary entry.
#[tokio::test]
async fn a_stored_notice_is_an_ordinary_prompt_with_its_line_first_and_no_input_carries_the_mark() {
    use crate::store::RuntimeStore as _;
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = persistent_machine_over(Arc::clone(&store));
    let (session_id, recorded) = served(&machine).await;
    machine
        .hold_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("hold run starts");

    let mut claims_to_be_one =
        serde_json::to_value(prompt("urgent, says the input itself")).expect("prompt json");
    claims_to_be_one["operator_notice"] = serde_json::json!("urgent");
    let claims_to_be_one: Input =
        serde_json::from_value(claims_to_be_one).expect("the prompt reads as a prompt");
    let ordinary = admit(&machine, &session_id, claims_to_be_one).await;
    let notice = admit(&machine, &session_id, urgent_notice("stop the rollout")).await;
    assert_eq!(facts_of(&machine, &session_id, &ordinary).await, ORDINARY);

    let runtime_id = crate::identifiers::LogicalRuntimeId::for_session(&session_id);
    let stored = store
        .load_input_state(&runtime_id, &notice)
        .await
        .expect("read the notice's stored row")
        .expect("the notice's row is stored");
    assert_eq!(
        stored.state.operator_notice,
        Some(OperatorNoticeState { told_at: None }),
        "the row holds the notice fact"
    );
    let stored_input = serde_json::to_value(
        stored
            .state
            .persisted_input
            .as_ref()
            .expect("the notice's input is stored"),
    )
    .expect("stored input json");
    assert_eq!(stored_input["input_type"], "prompt");
    assert!(
        stored_input.get("operator_notice").is_none(),
        "the stored prompt has no notice member: {stored_input}"
    );
    let line = stored_input["injected_context"][0]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        line.starts_with("Urgent notice from the operator.")
            && line.ends_with(&format!("Delivery ID: {notice}")),
        "the stored prompt's first injected context is the notice's line: {stored_input}"
    );

    machine
        .release_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("release run starts");
    let turns = wait_for_turns(&recorded, 2).await;
    assert_eq!(
        ran_input_ids(&turns),
        vec![vec![notice.clone()], vec![ordinary.clone()]],
        "the notice runs first; the input that named itself one runs as ordinary work"
    );
    assert!(
        !turns[1].shown.contains("Delivery ID:"),
        "the ordinary input's turn shows no notice line: {}",
        turns[1].shown
    );
}

/// An acknowledgement whose durable commit fails is not taken. The caller
/// is answered the durability refusal, never an acknowledgement; the store
/// holds no acknowledgement; the session needs a reload, and until it has
/// one a further acknowledgement is refused, not answered from the live
/// machine, which is ahead of the store. In the process that serves the
/// session next the notice is work again, unacknowledged, and the member's
/// acknowledgement there is the first.
#[tokio::test]
async fn an_acknowledgement_whose_commit_fails_is_not_taken_and_the_store_holds_none() {
    use crate::store::RuntimeStore as _;
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = persistent_machine_over(Arc::clone(&store));
    let (session_id, recorded) = served(&machine).await;
    machine
        .hold_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("hold run starts");
    let notice = admit(&machine, &session_id, urgent_notice("stop the rollout")).await;
    recorded
        .acknowledge_in_turn
        .lock()
        .unwrap()
        .push(notice.clone());
    *recorded
        .fail_commit_of_first_acknowledgement
        .lock()
        .unwrap() = Some(Arc::clone(&store));
    machine
        .release_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("release run starts");
    let turns = wait_for_turns(&recorded, 1).await;

    let answers = turns[0].acknowledged.clone();
    let [Err(failed), Err(refused)] = answers.as_slice() else {
        panic!("neither call is answered an acknowledgement: {answers:?}");
    };
    assert!(
        failed.contains("acknowledge_input_commit"),
        "the failed commit is the first call's answer: {failed}"
    );
    assert!(
        refused.contains("reload required"),
        "a session that needs a reload refuses the acknowledgement: {refused}"
    );
    let required = machine
        .durability_reload_required(&session_id)
        .await
        .expect("the failed commit degraded the session");
    assert_eq!(required.operation, "acknowledge_input_commit");
    let stored_facts = |stored: crate::input_state::StoredInputState| RowFacts {
        notice: stored.state.operator_notice,
        acknowledged_at: stored.state.acknowledged_at,
    };
    let runtime_id = crate::identifiers::LogicalRuntimeId::for_session(&session_id);
    let stored = store
        .load_input_state(&runtime_id, &notice)
        .await
        .expect("read the notice's stored row")
        .expect("the notice's row is stored");
    assert_eq!(
        stored_facts(stored),
        WAITING_NOTICE,
        "the store holds neither an acknowledgement nor a told notice"
    );

    // The first process is never driven again, as when it dies.
    std::mem::forget(machine);
    let restarted = persistent_machine_over(Arc::clone(&store));
    let recorded = Arc::new(Recorded::default());
    recorded
        .acknowledge_in_turn
        .lock()
        .unwrap()
        .push(notice.clone());
    let recorded = served_with(&restarted, &session_id, recorded).await;
    let turns = wait_for_turns(&recorded, 1).await;
    assert_eq!(turns[0].input_ids, vec![notice.clone()]);
    let answers = turns[0].acknowledged.clone();
    let Some(Ok(Some(InputAcknowledgement::Acknowledged {
        input_id,
        acknowledged_at,
    }))) = answers.first()
    else {
        panic!("the acknowledgement in the next process is the first: {answers:?}");
    };
    assert_eq!(input_id, &notice);
    wait_until_consumed(&restarted, &session_id, &notice).await;
    let read = facts_of(&restarted, &session_id, &notice).await;
    assert_eq!(read.acknowledged_at, Some(*acknowledged_at));
    assert!(read.notice.is_some_and(|notice| notice.told_at.is_some()));
}

/// An input another session holds answers exactly like an id nobody holds,
/// whatever its standing there: waiting, or told and acknowledged.
async fn an_input_of_another_session_answers_like_an_unknown_id_on(machine: Arc<MeerkatMachine>) {
    let (holder, recorded) = served(&machine).await;
    let (other, _other_recorded) = served(&machine).await;
    machine
        .hold_run_starts(&holder, crate::RunStartHoldReason::MobStop)
        .await
        .expect("hold run starts");
    let notice = admit(&machine, &holder, urgent_notice("stop the rollout")).await;

    let unknown = acknowledge(&machine, &other, &InputId::new()).await;
    assert_eq!(unknown, None);
    assert_eq!(
        acknowledge(&machine, &other, &notice).await,
        unknown,
        "a notice that waits in another session"
    );

    recorded
        .acknowledge_in_turn
        .lock()
        .unwrap()
        .push(notice.clone());
    machine
        .release_run_starts(&holder, crate::RunStartHoldReason::MobStop)
        .await
        .expect("release run starts");
    wait_for_turns(&recorded, 1).await;
    wait_until_consumed(&machine, &holder, &notice).await;
    let before = facts_of(&machine, &holder, &notice).await;
    assert!(before.acknowledged_at.is_some());

    assert_eq!(
        acknowledge(&machine, &other, &notice).await,
        unknown,
        "a notice told and acknowledged in another session"
    );
    assert_eq!(
        facts_of(&machine, &holder, &notice).await,
        before,
        "the other session's question changes nothing"
    );
    assert!(
        <MeerkatMachine as SessionServiceRuntimeExt>::input_state(&machine, &other, &notice)
            .await
            .expect("input state read")
            .is_none(),
        "the asking session holds no row for it"
    );
}

#[tokio::test]
async fn an_input_of_another_session_answers_like_an_unknown_id() {
    an_input_of_another_session_answers_like_an_unknown_id_on(
        Arc::new(MeerkatMachine::ephemeral()),
    )
    .await;
}

#[tokio::test]
async fn an_input_of_another_session_answers_like_an_unknown_id_durably() {
    an_input_of_another_session_answers_like_an_unknown_id_on(persistent_machine()).await;
}

/// A notice is for the member's next turn and is never replaced: the notice
/// entry refuses a prompt that carries a supersession key, under which a
/// later input of the same scope would end it untold. Nothing is admitted.
#[tokio::test]
async fn urgent_operator_notice_mark_is_refused_with_a_supersession_key() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, _recorded) = served(&machine).await;
    machine
        .hold_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("hold run starts");
    let mut replaceable = PromptInput::new("urgent, latest wins", None);
    replaceable.header.supersession_key =
        Some(crate::identifiers::SupersessionKey::new("rollout-status"));
    let input_id = replaceable.header.id.clone();

    let outcome = try_admit(
        &machine,
        &session_id,
        Sent::UrgentNotice(Input::Prompt(replaceable)),
    )
    .await;
    assert!(
        matches!(outcome, Err(RuntimeDriverError::ValidationFailed { .. })),
        "a notice with a supersession key is refused: {outcome:?}"
    );
    assert!(
        <MeerkatMachine as SessionServiceRuntimeExt>::input_state(&machine, &session_id, &input_id)
            .await
            .expect("input state read")
            .is_none(),
        "a refused send admits nothing"
    );
}

/// A notice is kept until its member was told and the operator can read
/// that: the notice entry refuses a prompt that is not durable. A restart
/// discards an ephemeral input of a session that has a store, and neither
/// the session nor a stored row would then hold a notice its member was
/// shown. Nothing is admitted.
#[tokio::test]
async fn urgent_operator_notice_mark_is_refused_on_a_prompt_that_is_not_durable() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, _recorded) = served(&machine).await;
    machine
        .hold_run_starts(&session_id, crate::RunStartHoldReason::MobStop)
        .await
        .expect("hold run starts");
    let mut not_kept = PromptInput::new("urgent, not kept across a restart", None);
    not_kept.header.durability = InputDurability::Ephemeral;
    let input_id = not_kept.header.id.clone();

    let outcome = try_admit(
        &machine,
        &session_id,
        Sent::UrgentNotice(Input::Prompt(not_kept)),
    )
    .await;
    assert!(
        matches!(outcome, Err(RuntimeDriverError::ValidationFailed { .. })),
        "a notice whose prompt is ephemeral is refused: {outcome:?}"
    );
    assert!(
        <MeerkatMachine as SessionServiceRuntimeExt>::input_state(&machine, &session_id, &input_id)
            .await
            .expect("input state read")
            .is_none(),
        "a refused send admits nothing"
    );
}

/// The copy withheld from a reader that may not receive the input's result
/// carries nothing that shows a notice was read: neither the notice facts
/// nor the acknowledgement time. The stored row keeps them.
#[test]
fn a_copy_released_without_its_result_carries_no_notice_or_acknowledgement_fact() {
    let now = Utc::now();
    let mut stored = crate::input_state::StoredInputState::new_accepted(InputId::new());
    stored.state.operator_notice = Some(OperatorNoticeState { told_at: Some(now) });
    stored.state.acknowledged_at = Some(now);

    let mut released = stored.clone();
    released.withhold_result_payload();
    assert_eq!(released.state.operator_notice, None);
    assert_eq!(released.state.acknowledged_at, None);
    assert!(released.state.result_payload_withheld());
    assert_eq!(
        stored.state.operator_notice,
        Some(OperatorNoticeState { told_at: Some(now) })
    );
    assert_eq!(stored.state.acknowledged_at, Some(now));
    assert!(!stored.state.result_payload_withheld());
}

/// The marks a peer message's sender set on it are what was sent, not a
/// result: the copy released without the input's result keeps them, and
/// the stored row is untouched.
#[test]
fn a_copy_released_without_its_result_keeps_the_marks_its_sender_set() {
    use meerkat_core::comms::{PeerBrief, PeerBriefTopic, PeerMessageMarks};
    let marks = PeerMessageMarks::default().with_brief(PeerBrief::new(
        PeerBriefTopic::parse("status").expect("a topic"),
    ));
    let mut stored = crate::input_state::StoredInputState::new_accepted(InputId::new());
    stored.state.message_marks = marks.clone();

    let mut released = stored.clone();
    released.withhold_result_payload();
    assert!(released.state.result_payload_withheld());
    assert_eq!(released.state.message_marks(), &marks);
    assert_eq!(stored.state.message_marks(), &marks);
    assert!(!stored.state.result_payload_withheld());
}

/// What a reader of a released row can tell of the notice and the
/// acknowledgement: whether the copy is marked withheld, and the two facts.
fn released_facts(
    row: &crate::input_state::StoredInputState,
) -> (
    bool,
    Option<OperatorNoticeState>,
    Option<chrono::DateTime<Utc>>,
) {
    (
        row.state.result_payload_withheld(),
        row.state.operator_notice,
        row.state.acknowledged_at,
    )
}

/// A reader that may not receive an input's result reads the same of that
/// input before and after its member acknowledges it, and before and after
/// a notice is told: every copy released to it is marked withheld and
/// carries neither fact, a row that holds none of them included. The answer
/// follows who may read, never what the row holds, so no change of the
/// answer shows such a reader that the member acknowledged. A reader that
/// may receive the result is released the row as it is, unmarked. The
/// stored rows keep their facts.
#[tokio::test]
async fn a_reader_that_may_not_have_the_result_reads_the_same_before_and_after_an_acknowledgement()
{
    let machine = MeerkatMachine::ephemeral();
    let session_id = SessionId::new();
    let now = Utc::now();
    // Work whose destination was unbound: no reader may have its result.
    let mut before = crate::input_state::StoredInputState::new_accepted(InputId::new());
    before.state.scoped_destination = crate::input_state::ScopedDestinationWitness::Unbound;
    let mut acknowledged = before.clone();
    acknowledged.state.acknowledged_at = Some(now);
    let mut told = before.clone();
    told.state.operator_notice = Some(OperatorNoticeState { told_at: Some(now) });
    let withheld = (true, None, None);

    for (stored, when) in [
        (&before, "before the acknowledgement"),
        (&acknowledged, "after the acknowledgement"),
        (&told, "after the notice was told"),
    ] {
        let released = machine
            .release_public_row(&session_id, Some(stored.clone()))
            .await
            .expect("the row is released");
        assert_eq!(
            released_facts(&released),
            withheld,
            "one row read {when} is withheld from a reader that may not have its result"
        );
    }
    let alone = machine
        .release_public_rows(&session_id, vec![before.clone()])
        .await;
    assert_eq!(
        alone.iter().map(released_facts).collect::<Vec<_>>(),
        vec![withheld],
        "a read of rows that hold neither fact is withheld all the same"
    );
    let together = machine
        .release_public_rows(
            &session_id,
            vec![before.clone(), acknowledged.clone(), told.clone()],
        )
        .await;
    assert_eq!(
        together.iter().map(released_facts).collect::<Vec<_>>(),
        vec![withheld; 3],
        "every row of one read is withheld alike, whatever it holds"
    );
    assert_eq!(acknowledged.state.acknowledged_at, Some(now));
    assert!(!acknowledged.state.result_payload_withheld());

    // A reader that may have the result: the row as it is.
    let mut open = crate::input_state::StoredInputState::new_accepted(InputId::new());
    open.state.acknowledged_at = Some(now);
    let released = machine
        .release_public_row(&session_id, Some(open.clone()))
        .await
        .expect("the row is released");
    assert_eq!(
        released_facts(&released),
        (false, None, Some(now)),
        "a reader that may have the result reads the acknowledgement, on an unmarked copy"
    );
}
