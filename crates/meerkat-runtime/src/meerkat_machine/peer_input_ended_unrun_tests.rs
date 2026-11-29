//! What a receiver's machine owes the peer that sent an accepted peer input
//! (a request or a plain message) when the runtime ends that input without a
//! run, and what a sender's machine admits as the answer.
//!
//! "Without a run" is the machine's own fact: the queued input is abandoned
//! with no attempt counted. The machine then holds the answer as owed to the
//! peer its ingress recorded (`peer_unrun_answers_owed`) until the shell
//! claims it; an input a run had taken owes nothing. On the sending side the
//! machine admits the answer for a plain message only from the peer the
//! message was sent to, once, and only while the send is on its bounded
//! record.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use std::time::Duration;

use chrono::Utc;
use meerkat_core::PeerCorrelationId;
use meerkat_core::comms::PeerId;
use meerkat_core::handles::PeerInteractionHandle;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::RunPrimitive;

use crate::completion::CompletionHandle;

const BOUND: Duration = Duration::from_secs(30);

/// Which accepted peer input the row queues.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Request,
    Message,
}

/// How the runtime ends the queued input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// `RuntimeControlPlane::reset`: the session lives on.
    Reset,
    /// `RuntimeControlPlane::retire`.
    Retire,
    /// `RuntimeControlPlane::destroy`: the runtime is removed for good.
    Destroy,
    /// The registration's unregister, as a surface's completion cleanup
    /// retires a runtime.
    Unregister,
    /// The exact recall of the one queued input.
    Recall,
}

const ENDS: [End; 5] = [
    End::Reset,
    End::Retire,
    End::Destroy,
    End::Unregister,
    End::Recall,
];

/// A peer input in the queue lane as the comms bridge hands it to the
/// runtime: its header carries the sender's envelope id as the correlation
/// id, which is the id the machine records the peer under.
fn peer_input(kind: Kind, interaction: PeerCorrelationId, from: PeerId) -> Input {
    let id = interaction.as_uuid();
    Input::Peer(crate::input::PeerInput {
        directed_interaction_id: None,
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        sender_taint: None,
        header: crate::input::InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: InputId::new(),
            timestamp: Utc::now(),
            source: crate::input::InputOrigin::Peer {
                peer_id: from.to_string(),
                display_identity: Some("sender".into()),
                runtime_id: Some(LogicalRuntimeId::new("rt:peer:0")),
            },
            durability: crate::input::InputDurability::Durable,
            visibility: crate::input::InputVisibility::default(),
            idempotency_key: Some(crate::identifiers::IdempotencyKey::new(format!(
                "peer-ingress:{from}:{id}"
            ))),
            supersession_key: None,
            correlation_id: Some(crate::identifiers::CorrelationId(id)),
            requester: None,
        },
        convention: Some(match kind {
            Kind::Request => crate::input::PeerConvention::Request {
                request_id: id.to_string(),
                intent: "review".into(),
            },
            Kind::Message => crate::input::PeerConvention::Message,
        }),
        content: meerkat_core::types::ContentInput::Text("When you get to it".into()),
        payload: match kind {
            Kind::Request => Some(serde_json::json!({ "what": "the draft" })),
            Kind::Message => None,
        },
        handling_mode: Some(meerkat_core::types::HandlingMode::Queue),
        in_reply_to: None,
    })
}

/// A session registered with no executor: an accepted input stays queued and
/// no run ever takes it.
async fn idle_session(
    machine: &Arc<MeerkatMachine>,
) -> (SessionId, Arc<dyn PeerInteractionHandle>) {
    let session_id = SessionId::new();
    machine
        .register_session(session_id.clone())
        .await
        .expect("register the session");
    let handle = peer_handle(machine, &session_id).await;
    (session_id, handle)
}

async fn peer_handle(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
) -> Arc<dyn PeerInteractionHandle> {
    Arc::clone(
        machine
            .prepare_bindings(session_id.clone())
            .await
            .expect("the session's bindings")
            .peer_interaction(),
    )
}

/// Record the peer as ingress does (the request's requester, or the
/// message's sender), then hand the input to the runtime.
async fn admit(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    handle: &Arc<dyn PeerInteractionHandle>,
    kind: Kind,
    interaction: PeerCorrelationId,
    from: PeerId,
) -> (InputId, CompletionHandle) {
    match kind {
        Kind::Request => handle
            .request_received(interaction, meerkat_core::types::HandlingMode::Queue, from)
            .expect("the inbound request is recorded"),
        Kind::Message => handle
            .message_received(interaction, from)
            .expect("the inbound message's sender is recorded"),
    }
    accept(machine, session_id, peer_input(kind, interaction, from)).await
}

async fn accept(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    input: Input,
) -> (InputId, CompletionHandle) {
    let input_id = input.id().clone();
    let (outcome, waiter) = machine
        .accept_input_with_completion(session_id, input)
        .await
        .expect("accept the input");
    assert!(outcome.is_accepted());
    (
        input_id,
        waiter.expect("an accepted input has a completion handle"),
    )
}

/// End the session's queued input the way `end` names. Returns what the call
/// answered, for the row's message.
async fn end_queued(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    input_id: &InputId,
    end: End,
) -> String {
    let runtime_id = MeerkatMachine::logical_runtime_id(session_id);
    match end {
        End::Reset => crate::traits::RuntimeControlPlane::reset(machine.as_ref(), &runtime_id)
            .await
            .map(|report| format!("reset, {} abandoned", report.inputs_abandoned))
            .unwrap_or_else(|error| format!("reset failed: {error}")),
        End::Retire => crate::traits::RuntimeControlPlane::retire(machine.as_ref(), &runtime_id)
            .await
            .map(|report| format!("retired, {} abandoned", report.inputs_abandoned))
            .unwrap_or_else(|error| format!("retire failed: {error}")),
        End::Destroy => crate::traits::RuntimeControlPlane::destroy(machine.as_ref(), &runtime_id)
            .await
            .map(|report| format!("destroyed, {} abandoned", report.inputs_abandoned))
            .unwrap_or_else(|error| format!("destroy failed: {error}")),
        End::Unregister => {
            let witness = machine
                .current_session_registration_witness(session_id)
                .await
                .expect("the session is registered");
            match tokio::time::timeout(
                BOUND,
                machine.unregister_session_registration_until_terminal_if_current(&witness),
            )
            .await
            {
                Err(_) => "the unregister did not return".to_string(),
                Ok(Ok(done)) => format!("unregistered {done}"),
                Ok(Err(error)) => format!("unregister failed: {error}"),
            }
        }
        End::Recall => match machine.recall_queued_input(session_id, input_id).await {
            Ok(answer) => format!("recalled: {answer:?}"),
            Err(error) => format!("recall failed: {error}"),
        },
    }
}

/// Whether the waiter was answered at all within the bound: every end here
/// answers it, whatever the outcome's name.
async fn answered(waiter: CompletionHandle) -> bool {
    tokio::time::timeout(BOUND, waiter.try_wait()).await.is_ok()
}

/// The stored record of an ended input, where the session still serves one:
/// its terminal, the attempts counted and whether a run is on record.
async fn stored(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    input_id: &InputId,
) -> String {
    match <MeerkatMachine as SessionServiceRuntimeExt>::input_state(machine, session_id, input_id)
        .await
    {
        Err(error) => format!("read failed: {error}"),
        Ok(None) => "no row".to_string(),
        Ok(Some(stored)) => format!(
            "{:?}, attempts {}, run on record {}",
            stored.seed.phase,
            stored.seed.attempt_count,
            stored.seed.last_run_id.is_some()
        ),
    }
}

/// One accepted peer input of `kind`, queued and never taken by a run, ended
/// by `end`: the machine owes its sender exactly one answer, claimable only
/// for that peer and only once, and a request's inbound record ends with the
/// claim.
async fn an_unrun_end_owes_one_answer(kind: Kind, end: End) {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let interaction = PeerCorrelationId::new();
    let sender = PeerId::new();
    let bystander = PeerId::new();
    let (input_id, waiter) = admit(&machine, &session_id, &handle, kind, interaction, sender).await;
    assert_eq!(
        handle.unrun_answer_owed(interaction),
        None,
        "{kind:?}/{end:?}: nothing is owed while the input is queued"
    );

    let ended = end_queued(&machine, &session_id, &input_id, end).await;
    assert!(
        answered(waiter).await,
        "{kind:?}/{end:?}: the input's waiter is answered ({ended})"
    );
    assert_eq!(
        handle.unrun_answer_owed(interaction),
        Some(sender),
        "{kind:?}/{end:?}: the answer is owed to the peer ingress recorded ({ended})"
    );
    if matches!(end, End::Reset | End::Recall) {
        assert_eq!(
            stored(&machine, &session_id, &input_id).await,
            "Abandoned, attempts 0, run on record false",
            "{kind:?}/{end:?}: the ended input's stored record"
        );
    }

    if end == End::Unregister {
        // The teardown's final stage closed the session's handles. It sends
        // what is owed before that, through the runtime its drain served (a
        // drain row shows it); this session has none, so the entry is left,
        // and a detached holder of the handle can no longer claim it.
        let refused = handle
            .unrun_answer_claimed(interaction, sender)
            .expect_err("a claim after the registration's teardown is refused");
        assert!(
            refused.reason.contains("closed by teardown"),
            "{kind:?}/{end:?}: {refused}"
        );
        return;
    }

    assert!(
        handle.unrun_answer_claimed(interaction, bystander).is_err(),
        "{kind:?}/{end:?}: the answer cannot be claimed for another peer"
    );
    assert_eq!(
        handle.unrun_answer_owed(interaction),
        Some(sender),
        "{kind:?}/{end:?}: a refused claim leaves the answer owed"
    );
    handle
        .unrun_answer_claimed(interaction, sender)
        .unwrap_or_else(|error| panic!("{kind:?}/{end:?}: the owed answer is claimed: {error}"));
    assert_eq!(
        (
            handle.unrun_answer_owed(interaction),
            handle.inbound_state(interaction),
            handle.unrun_answer_claimed(interaction, sender).is_err(),
            handle.message_input_settled(interaction).ok(),
        ),
        (None, None, true, Some(false)),
        "{kind:?}/{end:?}: after the claim (owed, the request's inbound record, a second \
         claim refused, a message record left to settle)"
    );
}

#[tokio::test]
async fn a_queued_peer_request_the_runtime_ends_unrun_owes_its_requester_one_answer() {
    for end in ENDS {
        an_unrun_end_owes_one_answer(Kind::Request, end).await;
    }
}

#[tokio::test]
async fn a_queued_peer_message_the_runtime_ends_unrun_owes_its_sender_one_answer() {
    for end in ENDS {
        an_unrun_end_owes_one_answer(Kind::Message, end).await;
    }
}

/// Executor whose every apply waits for one permit and ends as stopped when
/// the gate closes: a run takes an input and holds it.
struct HoldingExecutor {
    gate: Arc<crate::tokio::sync::Semaphore>,
    taken: Arc<std::sync::Mutex<Vec<InputId>>>,
}

#[async_trait::async_trait]
impl CoreExecutor for HoldingExecutor {
    async fn apply(
        &mut self,
        _run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        self.taken
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(primitive.contributing_input_ids().iter().cloned());
        let _permit = self
            .gate
            .acquire()
            .await
            .map_err(|_| CoreExecutorError::Stopped)?;
        Err(CoreExecutorError::Stopped)
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

/// A plain message a run had taken when the runtime ended it owes no answer:
/// the abandon counts an attempt, so the machine records no unrun end. The
/// message's sender record stays until the shell settles it. A message queued
/// behind that run, which no run took, is owed its answer by the same end.
#[tokio::test]
async fn a_peer_input_a_run_had_taken_owes_no_answer() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    let gate = Arc::new(crate::tokio::sync::Semaphore::new(0));
    let taken = Arc::new(std::sync::Mutex::new(Vec::new()));
    machine
        .register_session_with_executor(
            session_id.clone(),
            Box::new(HoldingExecutor {
                gate: Arc::clone(&gate),
                taken: Arc::clone(&taken),
            }),
        )
        .await
        .expect("register the session with its executor");
    let handle = peer_handle(&machine, &session_id).await;
    let sender = PeerId::new();

    let taken_interaction = PeerCorrelationId::new();
    let (taken_input, taken_waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        taken_interaction,
        sender,
    )
    .await;
    tokio::time::timeout(BOUND, async {
        while !taken
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&taken_input)
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("a run takes the first message");

    let queued_interaction = PeerCorrelationId::new();
    let (_queued_input, queued_waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        queued_interaction,
        sender,
    )
    .await;

    let witness = machine
        .current_session_registration_witness(&session_id)
        .await
        .expect("the session is registered");
    let unregistering = {
        let machine = Arc::clone(&machine);
        tokio::spawn(async move {
            machine
                .unregister_session_registration_until_terminal_if_current(&witness)
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    gate.close();
    tokio::time::timeout(BOUND, unregistering)
        .await
        .expect("the unregister returns")
        .expect("the unregister does not panic")
        .expect("the unregister succeeds");
    assert!(answered(taken_waiter).await && answered(queued_waiter).await);

    assert_eq!(
        (
            handle.unrun_answer_owed(taken_interaction),
            handle.unrun_answer_owed(queued_interaction),
        ),
        (None, Some(sender)),
        "(the message a run had taken, the message no run took)"
    );
}

/// A message whose input ended with nothing owed is settled once: its sender
/// record ends, and an unrun end reported for the id afterwards owes nothing.
#[tokio::test]
async fn a_settled_message_record_is_gone_and_owes_nothing() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let interaction = PeerCorrelationId::new();
    let sender = PeerId::new();
    let (input_id, waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        interaction,
        sender,
    )
    .await;
    assert_eq!(
        (
            handle.message_input_settled(interaction).ok(),
            handle.message_input_settled(interaction).ok(),
        ),
        (Some(true), Some(false)),
        "(settled once, nothing to settle again)"
    );
    machine
        .recall_queued_input(&session_id, &input_id)
        .await
        .expect("recall the queued message");
    assert!(answered(waiter).await);
    assert_eq!(
        handle.unrun_answer_owed(interaction),
        None,
        "an unrun end with no sender on record owes nothing"
    );
}

/// The machine owes an answer only for an input it holds a peer record for:
/// a peer message admitted with no sender recorded, and an input that is no
/// peer request or message, end unrun and nothing is owed.
#[tokio::test]
async fn an_unrun_end_without_a_peer_record_owes_nothing() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let unrecorded = PeerCorrelationId::new();
    let recorded = PeerCorrelationId::new();
    let sender = PeerId::new();
    let (_unrecorded_input, unrecorded_waiter) = accept(
        &machine,
        &session_id,
        peer_input(Kind::Message, unrecorded, sender),
    )
    .await;
    let (_recorded_input, recorded_waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        recorded,
        sender,
    )
    .await;
    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    crate::traits::RuntimeControlPlane::reset(machine.as_ref(), &runtime_id)
        .await
        .expect("reset");
    assert!(answered(unrecorded_waiter).await && answered(recorded_waiter).await);
    assert_eq!(
        (
            handle.unrun_answer_owed(unrecorded),
            handle.unrun_answer_owed(recorded),
        ),
        (None, Some(sender)),
        "(the message with no sender on record, the control with one)"
    );
}

/// An id an inbound request, an owed answer or an earlier message holds is
/// not recorded as a message again, and an id a queued message or an owed
/// answer holds is not recorded as a request: no later candidate can
/// replace the peer an answer is owed to, or take that answer.
#[tokio::test]
async fn a_message_id_already_on_record_is_not_recorded_again() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let sender = PeerId::new();
    let other = PeerId::new();

    let message = PeerCorrelationId::new();
    let (message_input, _message_waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        message,
        sender,
    )
    .await;
    assert!(
        handle.message_received(message, other).is_err(),
        "a recorded message's id is not recorded for another peer"
    );
    assert!(
        handle
            .request_received(message, meerkat_core::types::HandlingMode::Queue, other)
            .is_err(),
        "a request is not recorded under an id a queued message holds"
    );
    assert_eq!(
        (
            handle.inbound_message_sender(message),
            handle.inbound_state(message)
        ),
        (Some(sender), None),
        "(the message's sender on record, a request on record under its id)"
    );
    let request = PeerCorrelationId::new();
    handle
        .request_received(request, meerkat_core::types::HandlingMode::Queue, sender)
        .expect("the inbound request is recorded");
    assert!(
        handle.message_received(request, other).is_err(),
        "an inbound request's id is not recorded as a message"
    );

    machine
        .recall_queued_input(&session_id, &message_input)
        .await
        .expect("recall the queued message");
    assert_eq!(handle.unrun_answer_owed(message), Some(sender));
    assert!(
        handle.message_received(message, other).is_err(),
        "an id with an owed answer is not recorded as a message"
    );
    assert!(
        handle
            .request_received(message, meerkat_core::types::HandlingMode::Queue, other)
            .is_err(),
        "a request is not recorded under an id with an owed answer"
    );
    assert_eq!(
        handle.unrun_answer_owed(message),
        Some(sender),
        "the answer stays owed to the peer that sent the message"
    );
}

/// RECIPIENT ISOLATION at the machine. The unrun end of an input names the
/// peer the input came from, and it makes an answer owed only where the
/// record under the id is that peer's. A message of another peer admitted
/// under an id that the first peer's queued message holds (with no record of
/// its own, as an input the drain had refused could never be) ends without a
/// run: the first peer is owed nothing, because its own message has not
/// ended, and its record stands. When its own message then ends without a
/// run, it is owed its answer.
#[tokio::test]
async fn an_unrun_end_under_another_peers_id_owes_that_peer_nothing() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let first = PeerId::new();
    let second = PeerId::new();
    let interaction = PeerCorrelationId::new();
    let (first_input, _first_waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        interaction,
        first,
    )
    .await;
    let (second_input, second_waiter) = accept(
        &machine,
        &session_id,
        peer_input(Kind::Message, interaction, second),
    )
    .await;

    machine
        .recall_queued_input(&session_id, &second_input)
        .await
        .expect("recall the second peer's queued message");
    assert!(answered(second_waiter).await);
    assert_eq!(
        (
            handle.unrun_answer_owed(interaction),
            handle.inbound_message_sender(interaction),
        ),
        (None, Some(first)),
        "after the second peer's message ended: (an answer owed under the id, the sender on \
         record under it)"
    );

    machine
        .recall_queued_input(&session_id, &first_input)
        .await
        .expect("recall the first peer's queued message");
    assert_eq!(
        handle.unrun_answer_owed(interaction),
        Some(first),
        "after the first peer's own message ended"
    );
}

/// The sender's side: the answer for a plain message is admitted only from
/// the peer the message was sent to, only once, and only for a send on
/// record. A failed terminal reply for a pending REQUEST is not this
/// transition's to take.
#[tokio::test]
async fn the_answer_for_a_sent_message_is_admitted_only_from_its_addressee_and_once() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (_session_id, handle) = idle_session(&machine).await;
    let addressee = PeerId::new();
    let bystander = PeerId::new();
    let message = PeerCorrelationId::new();
    handle
        .message_sent(message, addressee)
        .expect("the send is recorded");
    assert!(
        handle.message_sent(message, bystander).is_err(),
        "a recorded send's id is not recorded for another addressee"
    );

    assert!(
        handle
            .message_unrun_answer_arrived(message, bystander)
            .is_err(),
        "an answer from a peer the message was not sent to is refused"
    );
    assert!(
        handle
            .message_unrun_answer_arrived(PeerCorrelationId::new(), addressee)
            .is_err(),
        "an answer for a send that is not on record is refused"
    );
    handle
        .message_unrun_answer_arrived(message, addressee)
        .expect("the addressee's answer is admitted after the refusals");
    assert!(
        handle
            .message_unrun_answer_arrived(message, addressee)
            .is_err(),
        "a second answer for the same send is refused"
    );

    let request = PeerCorrelationId::new();
    handle
        .request_sent(request, addressee)
        .expect("the request is recorded");
    assert!(
        handle
            .message_unrun_answer_arrived(request, addressee)
            .is_err(),
        "a pending request's id is no sent message"
    );
    assert_eq!(
        handle.outbound_state(request),
        Some(meerkat_core::OutboundPeerRequestState::Sent),
        "the pending request is untouched"
    );
}

/// How many sends the machine holds on record for the session.
async fn sends_on_record(machine: &Arc<MeerkatMachine>, session_id: &SessionId) -> (usize, usize) {
    let driver = machine
        .sessions
        .read()
        .await
        .get(session_id)
        .expect("the session is registered")
        .driver
        .clone();
    let authority = {
        let driver = driver.lock().await;
        driver.shared_dsl_authority()
    };
    let authority = authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    (
        authority.state().sent_peer_message_addressees_a.len(),
        authority.state().sent_peer_message_addressees_b.len(),
    )
}

/// The record of sent messages is bounded: the last 256 sends are always on
/// record, at most 512 are, and an answer for an older send is refused.
#[tokio::test]
async fn the_record_of_sent_messages_holds_the_last_256_and_at_most_512() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let addressee = PeerId::new();
    let sends: Vec<PeerCorrelationId> = (0..600).map(|_| PeerCorrelationId::new()).collect();
    for (index, send) in sends.iter().enumerate() {
        handle
            .message_sent(*send, addressee)
            .unwrap_or_else(|error| panic!("send {} is recorded: {error}", index + 1));
        let (a, b) = sends_on_record(&machine, &session_id).await;
        assert!(
            a <= 256 && b <= 256,
            "after send {}: the two generations hold {a} and {b}",
            index + 1
        );
    }
    assert_eq!(
        sends_on_record(&machine, &session_id).await,
        (88, 256),
        "after 600 sends: sends 513 to 600 in the first generation, 257 to 512 in the second"
    );
    let admitted = |number: usize| {
        handle
            .message_unrun_answer_arrived(sends[number - 1], addressee)
            .is_ok()
    };
    assert_eq!(
        (
            admitted(1),
            admitted(256),
            admitted(257),
            admitted(345),
            admitted(512),
            admitted(513),
            admitted(600),
        ),
        (false, false, true, true, true, true, true),
        "an answer is admitted for send number (1, 256, 257, 345, 512, 513, 600) of 600"
    );
}
