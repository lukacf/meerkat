//! Rows for the acknowledgement of an arrival by the id its notice shows
//! ([`super::arrival_acknowledgement`]), on real sessions of a machine with
//! a recording executor: which input of the bound session an id names, that
//! only the bound session is read, and which arrivals count.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use chrono::Utc;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;

use super::arrival_acknowledgement::{ShownArrivalAcknowledgement, session_arrival_acknowledger};
use crate::identifiers::CorrelationId;
use crate::input::{
    InputDurability, InputHeader, InputOrigin, InputVisibility, PeerConvention, PeerInput,
    PromptInput,
};
use crate::input_acknowledgement::InputAcknowledgement;

const BOUND: Duration = Duration::from_secs(30);

/// What the executor of one session saw: the inputs each turn took, in the
/// order the turns started.
#[derive(Default)]
struct Turns {
    taken: StdMutex<Vec<Vec<InputId>>>,
    took: crate::tokio::sync::Notify,
    /// While set, a turn that has taken its inputs waits before it ends.
    held: StdMutex<bool>,
    released: crate::tokio::sync::Notify,
}

impl Turns {
    fn release(&self) {
        *self.held.lock().unwrap() = false;
        self.released.notify_waiters();
    }

    fn hold(&self) {
        *self.held.lock().unwrap() = true;
    }
}

struct HoldingExecutor {
    turns: Arc<Turns>,
}

#[async_trait::async_trait]
impl CoreExecutor for HoldingExecutor {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        let input_ids = primitive.contributing_input_ids().to_vec();
        self.turns.taken.lock().unwrap().push(input_ids.clone());
        self.turns.took.notify_waiters();
        loop {
            let released = self.turns.released.notified();
            if !*self.turns.held.lock().unwrap() {
                break;
            }
            released.await;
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

/// Register a new session whose turns wait, once they have taken their
/// inputs, until the row releases them.
async fn served_holding(machine: &Arc<MeerkatMachine>) -> (SessionId, Arc<Turns>) {
    let session_id = SessionId::new();
    let turns = Arc::new(Turns::default());
    turns.hold();
    machine
        .register_session_with_executor(
            session_id.clone(),
            Box::new(HoldingExecutor {
                turns: Arc::clone(&turns),
            }),
        )
        .await
        .expect("register the holding executor");
    (session_id, turns)
}

fn header(source: InputOrigin, correlation: Option<uuid::Uuid>) -> InputHeader {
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
        correlation_id: correlation.map(CorrelationId::from_uuid),
        requester: None,
    }
}

/// A peer input from a canonical peer whose envelope carried `envelope`.
fn peer(convention: PeerConvention, envelope: uuid::Uuid) -> Input {
    let sender = meerkat_core::comms::PeerId::new().to_string();
    Input::Peer(PeerInput {
        directed_interaction_id: None,
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        sender_taint: None,
        header: header(
            InputOrigin::Peer {
                peer_id: sender.clone(),
                display_identity: Some(sender),
                runtime_id: None,
            },
            Some(envelope),
        ),
        convention: Some(convention),
        content: "a peer says".into(),
        payload: None,
        handling_mode: None,
        in_reply_to: None,
    })
}

fn peer_message(envelope: uuid::Uuid) -> Input {
    peer(PeerConvention::Message, envelope)
}

async fn admit(machine: &MeerkatMachine, session_id: &SessionId, input: Input) -> InputId {
    let input_id = input.id().clone();
    let (outcome, _completion) = machine
        .accept_input_with_completion(session_id, input)
        .await
        .expect("admit the input");
    assert!(outcome.is_accepted(), "{outcome:?}");
    input_id
}

/// Admit `text` as an urgent operator notice, through the host's notice
/// entry: the mark is the entry's argument, and the prompt carries none.
async fn admit_notice(machine: &MeerkatMachine, session_id: &SessionId, text: &str) -> InputId {
    let input = Input::Prompt(PromptInput::new(text, None));
    let input_id = input.id().clone();
    let (outcome, _completion) = machine
        .accept_operator_notice_with_completion(
            session_id,
            input,
            crate::input::OperatorNoticeMark::Urgent,
        )
        .await
        .expect("admit the notice");
    assert!(outcome.is_accepted(), "{outcome:?}");
    input_id
}

/// Wait until a turn of the session has taken every one of `input_ids`.
async fn wait_until_taken(turns: &Turns, input_ids: &[InputId]) {
    tokio::time::timeout(BOUND, async {
        loop {
            let took = turns.took.notified();
            {
                let taken = turns.taken.lock().unwrap();
                if input_ids
                    .iter()
                    .all(|id| taken.iter().any(|turn| turn.contains(id)))
                {
                    return;
                }
            }
            took.await;
        }
    })
    .await
    .expect("a turn takes the inputs");
}

/// Whether the session's live ledger still holds `input_id` with its
/// original input: the fact the reading of a shown id counts by.
async fn held_with_its_original(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    input_id: &InputId,
) -> bool {
    let driver = {
        let sessions = machine.sessions.read().await;
        sessions.get(session_id).map(|entry| entry.driver.clone())
    };
    let Some(driver) = driver else {
        return false;
    };
    let driver = driver.lock().await;
    driver
        .ledger()
        .get(input_id)
        .is_some_and(|state| state.persisted_input.is_some())
}

/// Wait until the session has let go of `input_id`: its row has left the
/// live ledger, or its original input was retired.
async fn wait_until_let_go(machine: &MeerkatMachine, session_id: &SessionId, input_id: &InputId) {
    tokio::time::timeout(BOUND, async {
        while held_with_its_original(machine, session_id, input_id).await {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the session lets go of an input whose turn has ended");
}

async fn acknowledged_at(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    input_id: &InputId,
) -> Option<chrono::DateTime<Utc>> {
    <MeerkatMachine as SessionServiceRuntimeExt>::input_state(machine, session_id, input_id)
        .await
        .expect("input state read")
        .expect("the input's row is readable")
        .state
        .acknowledged_at
}

async fn acknowledge(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    shown: impl std::fmt::Display,
) -> ShownArrivalAcknowledgement {
    tokio::time::timeout(
        BOUND,
        machine.acknowledge_shown_arrival(session_id, &shown.to_string()),
    )
    .await
    .expect("an acknowledgement never hangs")
    .expect("the session answers")
}

/// The input an answer says is acknowledged now.
fn acknowledged_now(answer: &ShownArrivalAcknowledgement) -> Option<&InputId> {
    match answer {
        ShownArrivalAcknowledgement::Answered(InputAcknowledgement::Acknowledged {
            input_id,
            ..
        }) => Some(input_id),
        _ => None,
    }
}

fn persistent_machine() -> Arc<MeerkatMachine> {
    Arc::new(
        MeerkatMachine::persistent(
            Arc::new(crate::store::InMemoryRuntimeStore::new()),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("persistent machine"),
    )
}

/// When the row of `input_id` was acknowledged: none when it carries no
/// acknowledgement. The read must succeed and find the row, on a machine
/// with a store and on one without: a read that fails, or a row that is
/// gone, is not "nothing is recorded".
async fn recorded_acknowledgement(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    input_id: &InputId,
) -> Option<chrono::DateTime<Utc>> {
    <MeerkatMachine as SessionServiceRuntimeExt>::input_state(machine, session_id, input_id)
        .await
        .expect("reading the input's row succeeds")
        .expect("the input's row is still readable")
        .state
        .acknowledged_at
}

/// An input that is shown under no `Delivery ID` is not named by its own id,
/// and that does not change once the session has let go of it: an ordinary
/// prompt's and a request's input id read no such arrival while the session
/// holds their originals, after their originals were retired, and after
/// their rows have left the live ledger. Nothing is recorded on them.
async fn an_input_no_notice_shows_is_never_named_by_its_own_id_on(machine: Arc<MeerkatMachine>) {
    let (session, turns) = served_holding(&machine).await;
    let prompt = admit(
        &machine,
        &session,
        Input::Prompt(PromptInput::new("ordinary work", None)),
    )
    .await;
    wait_until_taken(&turns, std::slice::from_ref(&prompt)).await;
    assert_eq!(
        acknowledge(&machine, &session, prompt.0).await,
        ShownArrivalAcknowledgement::NoSuchArrival,
        "held: {prompt}"
    );

    turns.release();
    let request = admit(
        &machine,
        &session,
        peer(
            PeerConvention::Request {
                request_id: uuid::Uuid::new_v4().to_string(),
                intent: "review".to_string(),
            },
            uuid::Uuid::new_v4(),
        ),
    )
    .await;
    wait_until_taken(&turns, std::slice::from_ref(&request)).await;
    wait_until_let_go(&machine, &session, &prompt).await;
    wait_until_let_go(&machine, &session, &request).await;
    for input_id in [&prompt, &request] {
        assert_eq!(
            acknowledge(&machine, &session, input_id.0).await,
            ShownArrivalAcknowledgement::NoSuchArrival,
            "after the session let go of it: {input_id}"
        );
        assert_eq!(
            recorded_acknowledgement(&machine, &session, input_id).await,
            None,
            "nothing is recorded on an input no notice shows: {input_id}"
        );
    }
}

#[tokio::test]
async fn an_input_no_notice_shows_is_never_named_by_its_own_id() {
    an_input_no_notice_shows_is_never_named_by_its_own_id_on(Arc::new(MeerkatMachine::ephemeral()))
        .await;
}

#[tokio::test]
async fn an_input_no_notice_shows_is_never_named_by_its_own_id_durably() {
    an_input_no_notice_shows_is_never_named_by_its_own_id_on(persistent_machine()).await;
}

/// What an urgent operator notice answers once the session has let go of
/// it, by the notice's own id: the machine's answer for that input, which
/// the row's typed notice fact lets the reading ask for. A notice that was
/// acknowledged in time answers already acknowledged, with the first time.
/// A notice that was let go unacknowledged answers as the machine does for
/// its kind of store.
async fn a_notice_the_session_let_go_of_still_answers_by_its_own_id_on(
    machine: Arc<MeerkatMachine>,
    unacknowledged_reads_closed: bool,
) {
    let (session, turns) = served_holding(&machine).await;
    let in_time = admit_notice(&machine, &session, "stop the rollout").await;
    wait_until_taken(&turns, std::slice::from_ref(&in_time)).await;
    let first = acknowledge(&machine, &session, in_time.0).await;
    let ShownArrivalAcknowledgement::Answered(InputAcknowledgement::Acknowledged {
        acknowledged_at: first_time,
        ..
    }) = first
    else {
        panic!("a notice its turn showed is acknowledged: {first:?}");
    };
    turns.release();
    wait_until_let_go(&machine, &session, &in_time).await;
    let again = acknowledge(&machine, &session, in_time.0).await;
    assert_eq!(
        again,
        ShownArrivalAcknowledgement::Answered(InputAcknowledgement::AlreadyAcknowledged {
            input_id: in_time.clone(),
            acknowledged_at: first_time,
        }),
        "a notice acknowledged in time answers with its first time"
    );

    turns.hold();
    let late = admit_notice(&machine, &session, "read the runbook").await;
    wait_until_taken(&turns, std::slice::from_ref(&late)).await;
    turns.release();
    wait_until_let_go(&machine, &session, &late).await;
    let answer = acknowledge(&machine, &session, late.0).await;
    if unacknowledged_reads_closed {
        assert_eq!(
            answer,
            ShownArrivalAcknowledgement::Answered(InputAcknowledgement::Closed {
                input_id: late.clone(),
            }),
            "a notice whose row left unacknowledged is closed"
        );
        assert_eq!(
            recorded_acknowledgement(&machine, &session, &late).await,
            None
        );
    } else {
        assert_eq!(
            acknowledged_now(&answer),
            Some(&late),
            "a machine without a store keeps the notice's row, which is still acknowledged: \
             {answer:?}"
        );
    }
}

#[tokio::test]
async fn a_notice_the_session_let_go_of_still_answers_by_its_own_id() {
    a_notice_the_session_let_go_of_still_answers_by_its_own_id_on(
        Arc::new(MeerkatMachine::ephemeral()),
        false,
    )
    .await;
}

#[tokio::test]
async fn a_notice_the_session_let_go_of_still_answers_by_its_own_id_durably() {
    a_notice_the_session_let_go_of_still_answers_by_its_own_id_on(persistent_machine(), true).await;
}

/// Two sessions each hold a peer message sent under the same envelope id.
/// One session's acknowledgement by that id is the answer for its own one
/// arrival: it is not ambiguous, and the other session's arrival is not
/// touched and can still be acknowledged there.
async fn an_id_another_session_also_holds_names_this_sessions_one_arrival_on(
    machine: Arc<MeerkatMachine>,
) {
    let (here, here_turns) = served_holding(&machine).await;
    let (there, there_turns) = served_holding(&machine).await;
    let envelope = uuid::Uuid::new_v4();
    let mine = admit(&machine, &here, peer_message(envelope)).await;
    let theirs = admit(&machine, &there, peer_message(envelope)).await;
    wait_until_taken(&here_turns, std::slice::from_ref(&mine)).await;
    wait_until_taken(&there_turns, std::slice::from_ref(&theirs)).await;

    let answer = acknowledge(&machine, &here, envelope).await;
    assert_eq!(acknowledged_now(&answer), Some(&mine), "{answer:?}");
    assert!(acknowledged_at(&machine, &here, &mine).await.is_some());
    assert_eq!(
        acknowledged_at(&machine, &there, &theirs).await,
        None,
        "the other session's arrival under the same id is not touched"
    );

    let answer = acknowledge(&machine, &there, envelope).await;
    assert_eq!(acknowledged_now(&answer), Some(&theirs), "{answer:?}");

    here_turns.release();
    there_turns.release();
}

#[tokio::test]
async fn an_id_another_session_also_holds_names_this_sessions_one_arrival() {
    an_id_another_session_also_holds_names_this_sessions_one_arrival_on(Arc::new(
        MeerkatMachine::ephemeral(),
    ))
    .await;
}

#[tokio::test]
async fn an_id_another_session_also_holds_names_this_sessions_one_arrival_durably() {
    an_id_another_session_also_holds_names_this_sessions_one_arrival_on(persistent_machine()).await;
}

/// The arrivals that count are the ones the session holds now. Two peer
/// messages held under one id are ambiguous, and nothing is recorded for
/// either. Once the session has let go of both, a later arrival under the
/// same id is the only one and is acknowledged; a second acknowledgement
/// while it is held reads already acknowledged; and once the session has let
/// go of that one too, the id names nothing: a late or repeated
/// acknowledgement reads no such arrival.
async fn an_id_used_again_names_the_arrival_the_session_holds_now_on(machine: Arc<MeerkatMachine>) {
    let (session, turns) = served_holding(&machine).await;
    let envelope = uuid::Uuid::new_v4();
    let first = admit(&machine, &session, peer_message(envelope)).await;
    let second = admit(&machine, &session, peer_message(envelope)).await;
    wait_until_taken(&turns, std::slice::from_ref(&first)).await;

    assert_eq!(
        acknowledge(&machine, &session, envelope).await,
        ShownArrivalAcknowledgement::Ambiguous,
        "two arrivals of this session are held under the id"
    );
    for input_id in [&first, &second] {
        assert_eq!(
            acknowledged_at(&machine, &session, input_id).await,
            None,
            "an ambiguous id records nothing"
        );
    }

    turns.release();
    wait_until_let_go(&machine, &session, &first).await;
    wait_until_let_go(&machine, &session, &second).await;

    turns.hold();
    let later = admit(&machine, &session, peer_message(envelope)).await;
    wait_until_taken(&turns, std::slice::from_ref(&later)).await;
    let answer = acknowledge(&machine, &session, envelope).await;
    assert_eq!(
        acknowledged_now(&answer),
        Some(&later),
        "the earlier arrivals no longer count: {answer:?}"
    );
    let again = acknowledge(&machine, &session, envelope).await;
    assert!(
        matches!(
            &again,
            ShownArrivalAcknowledgement::Answered(InputAcknowledgement::AlreadyAcknowledged {
                input_id,
                ..
            }) if input_id == &later
        ),
        "{again:?}"
    );

    turns.release();
    wait_until_let_go(&machine, &session, &later).await;
    assert_eq!(
        acknowledge(&machine, &session, envelope).await,
        ShownArrivalAcknowledgement::NoSuchArrival,
        "nothing the session keeps names a peer arrival by its envelope's id"
    );
}

#[tokio::test]
async fn an_id_used_again_names_the_arrival_the_session_holds_now() {
    an_id_used_again_names_the_arrival_the_session_holds_now_on(Arc::new(
        MeerkatMachine::ephemeral(),
    ))
    .await;
}

#[tokio::test]
async fn an_id_used_again_names_the_arrival_the_session_holds_now_durably() {
    an_id_used_again_names_the_arrival_the_session_holds_now_on(persistent_machine()).await;
}

/// An urgent operator notice is shown under its own input id. Peer messages
/// whose envelopes carry that same id do not make the notice ambiguous and
/// do not take its place: the id names the notice, and the peer messages'
/// rows are not touched.
async fn a_peer_envelope_under_a_notices_id_never_makes_the_notice_ambiguous_on(
    machine: Arc<MeerkatMachine>,
) {
    let (session, turns) = served_holding(&machine).await;
    let notice = admit_notice(&machine, &session, "stop the rollout").await;
    let one = admit(&machine, &session, peer_message(notice.0)).await;
    let other = admit(&machine, &session, peer_message(notice.0)).await;
    wait_until_taken(&turns, std::slice::from_ref(&notice)).await;

    let answer = acknowledge(&machine, &session, notice.0).await;
    assert_eq!(
        acknowledged_now(&answer),
        Some(&notice),
        "the session's own input of that id answers first: {answer:?}"
    );
    for input_id in [&one, &other] {
        assert_eq!(
            acknowledged_at(&machine, &session, input_id).await,
            None,
            "a peer message is never acknowledged in the notice's place"
        );
    }
    turns.release();
}

#[tokio::test]
async fn a_peer_envelope_under_a_notices_id_never_makes_the_notice_ambiguous() {
    a_peer_envelope_under_a_notices_id_never_makes_the_notice_ambiguous_on(Arc::new(
        MeerkatMachine::ephemeral(),
    ))
    .await;
}

#[tokio::test]
async fn a_peer_envelope_under_a_notices_id_never_makes_the_notice_ambiguous_durably() {
    a_peer_envelope_under_a_notices_id_never_makes_the_notice_ambiguous_on(persistent_machine())
        .await;
}

/// Ids that name no arrival of the session read alike: an id only another
/// session holds, an id nobody holds, a request's ids (its envelope's and
/// its request id), the id of an ordinary prompt of the session itself,
/// which is shown under no `Delivery ID`, and text that is no id. None of
/// them records anything, here or in the other session.
async fn ids_that_name_no_arrival_of_the_session_read_alike_on(machine: Arc<MeerkatMachine>) {
    let (here, here_turns) = served_holding(&machine).await;
    let (there, there_turns) = served_holding(&machine).await;
    let elsewhere = uuid::Uuid::new_v4();
    let theirs = admit(&machine, &there, peer_message(elsewhere)).await;
    wait_until_taken(&there_turns, std::slice::from_ref(&theirs)).await;

    let request_envelope = uuid::Uuid::new_v4();
    let request_id = uuid::Uuid::new_v4();
    let request = admit(
        &machine,
        &here,
        peer(
            PeerConvention::Request {
                request_id: request_id.to_string(),
                intent: "review".to_string(),
            },
            request_envelope,
        ),
    )
    .await;
    let prompt = admit(
        &machine,
        &here,
        Input::Prompt(PromptInput::new("ordinary work", None)),
    )
    .await;
    wait_until_taken(&here_turns, std::slice::from_ref(&request)).await;

    for (what, shown) in [
        ("an id only another session holds", elsewhere.to_string()),
        ("the other session's input id", theirs.0.to_string()),
        ("an id nobody holds", uuid::Uuid::new_v4().to_string()),
        ("a request's envelope id", request_envelope.to_string()),
        ("a request's request id", request_id.to_string()),
        ("a request's own input id", request.0.to_string()),
        ("an ordinary prompt's input id", prompt.0.to_string()),
        ("text that is no id", "the second message".to_string()),
        ("nothing", String::new()),
    ] {
        assert_eq!(
            acknowledge(&machine, &here, &shown).await,
            ShownArrivalAcknowledgement::NoSuchArrival,
            "{what} ({shown:?})"
        );
    }
    for (session, input_id) in [(&there, &theirs), (&here, &request), (&here, &prompt)] {
        assert_eq!(
            acknowledged_at(&machine, session, input_id).await,
            None,
            "an id that names no arrival records nothing"
        );
    }
    here_turns.release();
    there_turns.release();
}

#[tokio::test]
async fn ids_that_name_no_arrival_of_the_session_read_alike() {
    ids_that_name_no_arrival_of_the_session_read_alike_on(Arc::new(MeerkatMachine::ephemeral()))
        .await;
}

#[tokio::test]
async fn ids_that_name_no_arrival_of_the_session_read_alike_durably() {
    ids_that_name_no_arrival_of_the_session_read_alike_on(persistent_machine()).await;
}

/// The authority a host attaches is read from the runtime bindings a machine
/// prepared for one session. It is bound to that session: it acknowledges
/// that session's arrival, and an id only another session holds names
/// nothing through it and changes nothing there. Once its machine is gone it
/// answers that the runtime is destroyed, and records nothing.
#[tokio::test]
async fn an_authority_bound_to_one_session_changes_nothing_of_another() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (here, here_turns) = served_holding(&machine).await;
    let (there, there_turns) = served_holding(&machine).await;
    let bindings = machine
        .prepare_bindings(here.clone())
        .await
        .expect("the machine prepares bindings for its session");
    let authority = session_arrival_acknowledger(&bindings)
        .expect("machine-prepared bindings carry the session's authority");
    assert_eq!(authority.session_id(), &here);

    let mine = uuid::Uuid::new_v4();
    let theirs = uuid::Uuid::new_v4();
    let my_input = admit(&machine, &here, peer_message(mine)).await;
    let their_input = admit(&machine, &there, peer_message(theirs)).await;
    wait_until_taken(&here_turns, std::slice::from_ref(&my_input)).await;
    wait_until_taken(&there_turns, std::slice::from_ref(&their_input)).await;

    for shown in [theirs.to_string(), their_input.0.to_string()] {
        assert_eq!(
            authority
                .acknowledge(&shown)
                .await
                .expect("the session answers"),
            ShownArrivalAcknowledgement::NoSuchArrival,
            "another session's id names nothing through this authority"
        );
    }
    assert_eq!(acknowledged_at(&machine, &there, &their_input).await, None);

    let answer = authority
        .acknowledge(&mine.to_string())
        .await
        .expect("the session answers");
    assert_eq!(acknowledged_now(&answer), Some(&my_input), "{answer:?}");

    here_turns.release();
    there_turns.release();
    drop(bindings);
    // Both runtime loops can briefly upgrade their weak handles as the
    // turns finish. Observe the lifetime of the owner the authority uses.
    let owner = Arc::downgrade(&machine.shared);
    drop(machine);
    tokio::time::timeout(BOUND, async {
        while owner.strong_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the authority keeps no runtime owner alive");
    assert!(
        matches!(
            authority.acknowledge(&mine.to_string()).await,
            Err(RuntimeDriverError::Destroyed)
        ),
        "an authority whose machine is gone answers that it is destroyed"
    );
}
