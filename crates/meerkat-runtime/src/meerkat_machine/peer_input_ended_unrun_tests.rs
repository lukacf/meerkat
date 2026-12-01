//! What a receiver's machine owes the peer that sent an accepted peer input
//! (a request or a plain message) when the runtime ends that input before a
//! run finished with it, and what a sender's machine admits as the answer.
//!
//! The machine decides from what the driver observed at the abandon. An
//! input that was queued with no attempt counted ended without a run; one a
//! run held, or one queued again after an attempt, ended unfinished. Either
//! way the input's record ends there and the machine holds one answer as
//! owed to the peer its ingress recorded (`peer_end_answers_owed`), with
//! which end it was, until the shell claims it. A request whose record
//! ended can no longer be replied to, and a request that was replied to
//! owes nothing. An answer is owed only for an input the session can no
//! longer act on: an input a committed round had applied, abandoned while
//! the session lives on, owes nothing; its record stands, marked, a reply
//! ends it, and a retire or a destroy turns the mark into the owed
//! unfinished answer. On the sending side the machine admits the answer for a
//! plain message only from the peer the message was sent to, once, and only
//! while the send is on its bounded record.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use std::time::Duration;

use chrono::Utc;
use meerkat_core::PeerCorrelationId;
use meerkat_core::comms::PeerId;
use meerkat_core::handles::PeerInteractionHandle;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::RunPrimitive;
use meerkat_core::{InboundIdClaim, OwedPeerEndAnswer, PeerInputEndOutcome};

use crate::completion::CompletionHandle;

const BOUND: Duration = Duration::from_secs(30);

/// The answer owed to `peer` for an input that ended without a run.
fn unrun(peer: PeerId) -> Option<OwedPeerEndAnswer> {
    Some(OwedPeerEndAnswer {
        addressee: peer,
        outcome: PeerInputEndOutcome::EndedWithoutRun,
    })
}

/// The answer owed to `peer` for an input that was taken up and ended
/// unfinished.
fn unfinished(peer: PeerId) -> Option<OwedPeerEndAnswer> {
    Some(OwedPeerEndAnswer {
        addressee: peer,
        outcome: PeerInputEndOutcome::EndedUnfinished,
    })
}

/// The machine's key for a canonical peer id.
fn dsl_peer(peer: PeerId) -> crate::meerkat_machine::dsl::PeerId {
    crate::meerkat_machine::dsl::PeerId(peer.to_string())
}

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
/// by `end`: the machine owes its sender exactly one answer, for an input
/// that ended without a run, claimable only for that peer and only once. A
/// request's inbound record ends with its input, so the request can no
/// longer be replied to. `End::Destroy` is one of the ends: the destroy
/// abandons the input before the machine is destroyed, and the answer it
/// owes is still claimed afterwards.
async fn an_unrun_end_owes_one_answer(kind: Kind, end: End) {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let interaction = PeerCorrelationId::new();
    let sender = PeerId::new();
    let bystander = PeerId::new();
    let (input_id, waiter) = admit(&machine, &session_id, &handle, kind, interaction, sender).await;
    assert_eq!(
        handle.end_answer_owed(interaction),
        None,
        "{kind:?}/{end:?}: nothing is owed while the input is queued"
    );

    let ended = end_queued(&machine, &session_id, &input_id, end).await;
    assert!(
        answered(waiter).await,
        "{kind:?}/{end:?}: the input's waiter is answered ({ended})"
    );
    assert_eq!(
        (
            handle.end_answer_owed(interaction),
            handle.inbound_state(interaction),
            handle.inbound_message_sender(interaction),
        ),
        (unrun(sender), None, None),
        "{kind:?}/{end:?}: (the answer owed to the peer ingress recorded, a request record \
         left, a message record left) ({ended})"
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
            .end_answer_claimed(interaction, sender)
            .expect_err("a claim after the registration's teardown is refused");
        assert!(
            refused.reason.contains("closed by teardown"),
            "{kind:?}/{end:?}: {refused}"
        );
        return;
    }

    // A request that owes this answer cannot be replied to: no response may
    // be addressed under its id, and the reply itself is refused.
    assert_eq!(
        (
            handle.resolve_response_addressee(interaction, sender).ok(),
            handle.response_replied(interaction).is_err(),
        ),
        (
            Some(meerkat_core::PeerResponseAddresseeVerdict::UnknownRequest),
            true
        ),
        "{kind:?}/{end:?}: (a response's addressee under the id, a reply refused)"
    );
    assert!(
        handle.end_answer_claimed(interaction, bystander).is_err(),
        "{kind:?}/{end:?}: the answer cannot be claimed for another peer"
    );
    assert_eq!(
        handle.end_answer_owed(interaction),
        unrun(sender),
        "{kind:?}/{end:?}: a refused claim leaves the answer owed"
    );
    handle
        .end_answer_claimed(interaction, sender)
        .unwrap_or_else(|error| panic!("{kind:?}/{end:?}: the owed answer is claimed: {error}"));
    assert_eq!(
        (
            handle.end_answer_owed(interaction),
            handle.inbound_state(interaction),
            handle.end_answer_claimed(interaction, sender).is_err(),
            handle.message_input_settled(interaction, sender).ok(),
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

/// A plain message a run held when the runtime ended it is owed the answer
/// for an input that ended unfinished, never the one for an input that ended
/// without a run. A message queued behind that run, which no run took, is
/// owed the unrun answer by the same end.
#[tokio::test]
async fn a_peer_input_a_run_held_when_the_runtime_ended_it_is_owed_the_unfinished_answer() {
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
            handle.end_answer_owed(taken_interaction),
            handle.end_answer_owed(queued_interaction),
        ),
        (unfinished(sender), unrun(sender)),
        "(the message a run had taken, the message no run took)"
    );
}

/// A message whose input ended with nothing owed is settled once, by the
/// peer it came from: a settlement naming another peer under the same id
/// removes nothing. Once settled its sender record is gone, and an end
/// reported for the id afterwards owes nothing.
#[tokio::test]
async fn a_message_record_is_settled_only_for_its_sender_and_then_owes_nothing() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let interaction = PeerCorrelationId::new();
    let sender = PeerId::new();
    let other = PeerId::new();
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
            handle.message_input_settled(interaction, other).ok(),
            handle.inbound_message_sender(interaction),
        ),
        (Some(false), Some(sender)),
        "(a settlement naming another peer, the sender still on record)"
    );
    assert_eq!(
        (
            handle.message_input_settled(interaction, sender).ok(),
            handle.message_input_settled(interaction, sender).ok(),
            handle.inbound_message_sender(interaction),
        ),
        (Some(true), Some(false), None),
        "(settled once, nothing to settle again, the record)"
    );
    machine
        .recall_queued_input(&session_id, &input_id)
        .await
        .expect("recall the queued message");
    assert!(answered(waiter).await);
    assert_eq!(
        handle.end_answer_owed(interaction),
        None,
        "an end with no sender on record owes nothing"
    );
}

/// A request that was replied to owes nothing when its input then ends: the
/// reply ended its record, so the end finds none.
#[tokio::test]
async fn a_replied_request_owes_nothing_when_its_input_ends() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let interaction = PeerCorrelationId::new();
    let requester = PeerId::new();
    let (input_id, waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Request,
        interaction,
        requester,
    )
    .await;
    handle
        .response_replied(interaction)
        .expect("the request is replied to");
    machine
        .recall_queued_input(&session_id, &input_id)
        .await
        .expect("recall the queued request");
    assert!(answered(waiter).await);
    assert_eq!(
        (
            handle.end_answer_owed(interaction),
            handle.inbound_state(interaction)
        ),
        (None, None),
        "(an answer owed for the replied request, its record)"
    );
}

/// The session's driver.
async fn driver_of(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
) -> crate::meerkat_machine::SharedDriver {
    machine
        .sessions
        .read()
        .await
        .get(session_id)
        .expect("the session is registered")
        .driver
        .clone()
}

/// Take the session's queued input into a run, as the runtime loop does when
/// it starts one. The session has no executor, so no loop competes.
async fn take_into_a_run(machine: &Arc<MeerkatMachine>, session_id: &SessionId) -> RunId {
    let driver = driver_of(machine, session_id).await;
    let batch = {
        let guard = driver.lock().await;
        crate::meerkat_machine::driver::machine_authorize_runtime_loop_batch(&guard)
            .expect("the generated runtime-loop batch")
    };
    let run_id = RunId::new();
    let outcome = crate::meerkat_machine::prepare_runtime_loop_batch_start(
        &driver,
        run_id.clone(),
        batch,
        crate::meerkat_machine::RunlessTerminalAnnouncement::default(),
    )
    .await
    .expect("staging the accepted batch succeeds");
    assert!(
        matches!(
            outcome,
            crate::meerkat_machine::driver::RuntimeLoopBatchStart::Started
        ),
        "the run started, got {outcome:?}"
    );
    run_id
}

/// TAKEN, THEN CANCELLED. A run takes the peer input and is cancelled, through
/// the realization the runtime loop itself calls for a cancelled run. The
/// input is abandoned while the run holds it: its sender is owed the answer
/// for an input that ended unfinished, once, and never the answer for one
/// that ended without a run. A request's record ends there too.
#[tokio::test]
async fn a_peer_input_whose_run_was_cancelled_is_owed_the_unfinished_answer() {
    for kind in [Kind::Request, Kind::Message] {
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let (session_id, handle) = idle_session(&machine).await;
        let interaction = PeerCorrelationId::new();
        let sender = PeerId::new();
        let (input_id, _waiter) =
            admit(&machine, &session_id, &handle, kind, interaction, sender).await;
        let run_id = take_into_a_run(&machine, &session_id).await;
        assert_eq!(
            handle.end_answer_owed(interaction),
            None,
            "{kind:?}: nothing is owed while the run holds the input"
        );

        crate::meerkat_machine::cancel_runtime_loop_run(
            &driver_of(&machine, &session_id).await,
            run_id,
        )
        .await
        .expect("the cancelled run terminalizes");
        assert_eq!(
            (
                stored(&machine, &session_id, &input_id).await,
                handle.end_answer_owed(interaction),
                handle.inbound_state(interaction),
                handle.inbound_message_sender(interaction),
            ),
            (
                "Abandoned, attempts 1, run on record true".to_string(),
                unfinished(sender),
                None,
                None,
            ),
            "{kind:?}: (the stored input, the answer owed, a request record left, a message \
             record left)"
        );
        handle
            .end_answer_claimed(interaction, sender)
            .expect("the owed answer is claimed");
        assert_eq!(
            (
                handle.end_answer_owed(interaction),
                handle.end_answer_claimed(interaction, sender).is_err(),
            ),
            (None, true),
            "{kind:?}: (owed after the claim, a second claim refused)"
        );
    }
}

/// A peer message a run took and gave back (the run failed and its input
/// went back to the queue with the attempt counted) is then ended by a reset
/// while queued: it had been taken up, so its sender is owed the unfinished
/// answer and is not told that nothing ran.
#[tokio::test]
async fn a_peer_input_queued_again_after_an_attempt_is_owed_the_unfinished_answer() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let interaction = PeerCorrelationId::new();
    let sender = PeerId::new();
    let (input_id, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        interaction,
        sender,
    )
    .await;
    let run_id = take_into_a_run(&machine, &session_id).await;
    crate::meerkat_machine::fail_runtime_loop_run(
        &driver_of(&machine, &session_id).await,
        run_id,
        meerkat_core::lifecycle::core_executor::CoreApplyFailureCause::executor_internal(
            "ordinary apply failure",
        ),
        crate::meerkat_machine::FailedRunContributorDisposition::Replayed,
    )
    .await
    .expect("the failed run terminalizes");
    assert_eq!(
        (
            stored(&machine, &session_id, &input_id).await,
            handle.end_answer_owed(interaction),
            handle.inbound_message_sender(interaction),
        ),
        (
            "Queued, attempts 1, run on record false".to_string(),
            None,
            Some(sender)
        ),
        "after the failed run: (the stored input, the answer owed, the sender on record)"
    );

    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    crate::traits::RuntimeControlPlane::reset(machine.as_ref(), &runtime_id)
        .await
        .expect("reset");
    assert_eq!(
        (
            handle.end_answer_owed(interaction),
            handle.inbound_message_sender(interaction),
        ),
        (unfinished(sender), None),
        "after the reset: (the answer owed, the sender on record)"
    );
}

/// What the machine made of one reported end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Made {
    /// An owed answer with this outcome; the record ended.
    Owed(PeerInputEndOutcome),
    /// Nothing owed; the record stands, marked.
    Marked,
    /// No arm: nothing owed, the record stands unmarked.
    Nothing,
}

/// Whether the machine holds the record under `interaction` marked.
fn is_marked(
    authority: &std::sync::Mutex<crate::meerkat_machine::dsl::MeerkatMachineAuthority>,
    interaction: PeerCorrelationId,
) -> bool {
    let key: crate::meerkat_machine::dsl::PeerCorrelationId = interaction.into();
    authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .state()
        .peer_inputs_ended_in_history
        .contains(&key)
}

/// Where the row brings an input before it is abandoned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AbandonedFrom {
    /// Queued, never taken up.
    Queued,
    /// Queued again after a run took it and failed: one attempt counted.
    QueuedAfterAnAttempt,
    /// Staged by a run; no committed round applied it.
    Staged,
    /// Applied by a committed round of its run.
    Applied,
}

/// Abandon exactly `input_ids` with `reason` through the session's driver,
/// as a sweep does; with no input it is the sweep's end alone.
async fn abandon_through_the_driver(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    input_ids: &[InputId],
    reason: crate::input_state::InputAbandonReason,
) {
    let driver = driver_of(machine, session_id).await;
    let mut guard = driver.lock().await;
    match &mut *guard {
        crate::meerkat_machine::DriverEntry::Ephemeral(driver) => {
            driver
                .abandon_inputs(input_ids, reason)
                .expect("the driver abandons the inputs");
        }
        _ => panic!("expected the ephemeral driver"),
    }
}

/// The machine decides what an abandoned peer input's end owes from its own
/// state for that input: the phase it was abandoned from, its attempt count
/// and the abandon's reason. The driver names only the input. Each case
/// brings a real input to its phase and abandons it through the driver.
///
/// - Abandoned from queued with no attempt: the unrun end, whatever the
///   reason.
/// - Abandoned from queued after an attempt, or from staged: the unfinished
///   end, whatever the reason.
/// - Abandoned after a committed round applied it: the unfinished end only
///   when the reason is one under which the session cannot act any more
///   (retired, destroyed, stopped). Under any other reason nothing is owed
///   and the record stands, marked.
///
/// A marked record then meets a sweep's reason: a reset leaves it marked; a
/// retire makes it the owed unfinished answer and ends record and mark. A
/// report for an input the machine does not hold abandoned enables no arm.
#[tokio::test]
async fn the_machine_decides_the_end_from_its_own_state_for_the_input() {
    use crate::input_state::InputAbandonReason;
    use PeerInputEndOutcome::{EndedUnfinished, EndedWithoutRun};
    let cases = [
        (
            AbandonedFrom::Queued,
            InputAbandonReason::Cancelled,
            Made::Owed(EndedWithoutRun),
        ),
        (
            AbandonedFrom::Queued,
            InputAbandonReason::Retired,
            Made::Owed(EndedWithoutRun),
        ),
        (
            AbandonedFrom::QueuedAfterAnAttempt,
            InputAbandonReason::Reset,
            Made::Owed(EndedUnfinished),
        ),
        (
            AbandonedFrom::Staged,
            InputAbandonReason::Cancelled,
            Made::Owed(EndedUnfinished),
        ),
        (
            AbandonedFrom::Staged,
            InputAbandonReason::Destroyed,
            Made::Owed(EndedUnfinished),
        ),
        (
            AbandonedFrom::Applied,
            InputAbandonReason::Cancelled,
            Made::Marked,
        ),
        (
            AbandonedFrom::Applied,
            InputAbandonReason::Reset,
            Made::Marked,
        ),
        (
            AbandonedFrom::Applied,
            InputAbandonReason::ResumeRefused,
            Made::Marked,
        ),
        (
            AbandonedFrom::Applied,
            InputAbandonReason::Retired,
            Made::Owed(EndedUnfinished),
        ),
        (
            AbandonedFrom::Applied,
            InputAbandonReason::Destroyed,
            Made::Owed(EndedUnfinished),
        ),
        (
            AbandonedFrom::Applied,
            InputAbandonReason::Stopped,
            Made::Owed(EndedUnfinished),
        ),
    ];
    for kind in [Kind::Request, Kind::Message] {
        for (from, reason, expected) in cases.clone() {
            let machine = Arc::new(MeerkatMachine::ephemeral());
            let (session_id, handle) = idle_session(&machine).await;
            let authority = authority_of(&machine, &session_id).await;
            let interaction = PeerCorrelationId::new();
            let sender = PeerId::new();
            let (input_id, _waiter) =
                admit(&machine, &session_id, &handle, kind, interaction, sender).await;
            // A report while the machine holds the input queued, not
            // abandoned, enables no arm.
            let early = {
                let mut authority = authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                    &mut *authority,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::PeerInputEnded {
                        corr_id: interaction.into(),
                        sender: dsl_peer(sender),
                        is_request: kind == Kind::Request,
                        input_id: input_id.to_string(),
                    },
                )
                .is_ok()
            };
            assert!(
                !early && handle.end_answer_owed(interaction).is_none(),
                "{kind:?}: a report for an input that is not abandoned enables no arm"
            );
            match from {
                AbandonedFrom::Queued => {}
                AbandonedFrom::QueuedAfterAnAttempt => {
                    let run_id = take_into_a_run(&machine, &session_id).await;
                    crate::meerkat_machine::fail_runtime_loop_run(
                        &driver_of(&machine, &session_id).await,
                        run_id,
                        meerkat_core::lifecycle::core_executor::CoreApplyFailureCause::executor_internal(
                            "ordinary apply failure",
                        ),
                        crate::meerkat_machine::FailedRunContributorDisposition::Replayed,
                    )
                    .await
                    .expect("the failed run terminalizes");
                }
                AbandonedFrom::Staged => {
                    take_into_a_run(&machine, &session_id).await;
                }
                AbandonedFrom::Applied => {
                    take_into_a_run_and_apply(&machine, &session_id, &input_id).await;
                }
            }
            abandon_through_the_driver(
                &machine,
                &session_id,
                std::slice::from_ref(&input_id),
                reason.clone(),
            )
            .await;

            let record_left = || match kind {
                Kind::Request => handle.inbound_state(interaction).is_some(),
                Kind::Message => handle.inbound_message_sender(interaction).is_some(),
            };
            let made = match (
                handle.end_answer_owed(interaction),
                is_marked(&authority, interaction),
            ) {
                (Some(owed), false) if owed.addressee == sender && !record_left() => {
                    Made::Owed(owed.outcome)
                }
                (None, true) if record_left() => Made::Marked,
                (None, false) if record_left() => Made::Nothing,
                other => panic!(
                    "{kind:?} abandoned from {from:?} for {reason:?}: an incoherent state \
                     {other:?}, record left {}",
                    record_left()
                ),
            };
            assert_eq!(
                made, expected,
                "{kind:?} abandoned from {from:?} for {reason:?}: what the machine made of it"
            );
            if expected != Made::Marked {
                continue;
            }
            // A marked record at a sweep: a reset leaves it, a retire ends it.
            abandon_through_the_driver(&machine, &session_id, &[], InputAbandonReason::Reset).await;
            assert_eq!(
                (
                    is_marked(&authority, interaction),
                    handle.end_answer_owed(interaction),
                    record_left(),
                ),
                (true, None, true),
                "{kind:?}: a reset's sweep leaves the marked record: (marked, owed, the record \
                 left)"
            );
            if kind == Kind::Message {
                assert_eq!(
                    (
                        handle.message_input_settled(interaction, sender).ok(),
                        handle.inbound_message_sender(interaction),
                    ),
                    (Some(false), Some(sender)),
                    "a marked message's record is not settled: (settled, the sender on record)"
                );
            }
            abandon_through_the_driver(&machine, &session_id, &[], InputAbandonReason::Retired)
                .await;
            assert_eq!(
                (
                    is_marked(&authority, interaction),
                    handle.end_answer_owed(interaction),
                    record_left(),
                ),
                (false, unfinished(sender), false),
                "{kind:?}: a retire's sweep makes the marked record the owed unfinished \
                 answer: (marked, owed, the record left)"
            );
        }
    }
}

/// WHO HOLDS AN ID is one read-only classification by the machine. The signal
/// is applied to the session's machine directly for every holder (nothing; a
/// request of P; a queued message of P; an answer owed to P for a message,
/// and one owed to P for a request) and every
/// candidate (from P, from another peer, with no admitted sender; a plain
/// message or not), and exactly one verdict comes back each time.
#[tokio::test]
async fn the_holder_of_an_interaction_id_is_classified_by_the_machine() {
    use crate::meerkat_machine::dsl::{
        InboundPeerIdClaimVerdict, MeerkatMachineEffect, MeerkatMachineSignal,
    };
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Holder {
        Nothing,
        Request,
        Message,
        OwedAnswer,
        OwedRequestAnswer,
    }
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let authority = {
        let driver = driver_of(&machine, &session_id).await;
        let driver = driver.lock().await;
        driver.shared_dsl_authority()
    };
    let holder_peer = PeerId::new();
    let another = PeerId::new();
    for holder in [
        Holder::Nothing,
        Holder::Request,
        Holder::Message,
        Holder::OwedAnswer,
        Holder::OwedRequestAnswer,
    ] {
        let interaction = PeerCorrelationId::new();
        match holder {
            Holder::Nothing => {}
            Holder::Request | Holder::OwedRequestAnswer => handle
                .request_received(
                    interaction,
                    meerkat_core::types::HandlingMode::Queue,
                    holder_peer,
                )
                .expect("the inbound request is recorded"),
            Holder::Message | Holder::OwedAnswer => handle
                .message_received(interaction, holder_peer)
                .expect("the inbound message's sender is recorded"),
        }
        if matches!(holder, Holder::OwedAnswer | Holder::OwedRequestAnswer) {
            // The input is accepted and then ended without a run, so the
            // record above becomes an owed answer.
            let kind = if holder == Holder::OwedRequestAnswer {
                Kind::Request
            } else {
                Kind::Message
            };
            let (input_id, _waiter) = accept(
                &machine,
                &session_id,
                peer_input(kind, interaction, holder_peer),
            )
            .await;
            machine
                .recall_queued_input(&session_id, &input_id)
                .await
                .expect("recall the queued input");
            assert_eq!(
                handle.end_answer_owed(interaction),
                unrun(holder_peer),
                "held by {holder:?}: the answer is owed"
            );
        }
        for (sender, sender_is) in [
            (Some(holder_peer), "the holder"),
            (Some(another), "another peer"),
            (None, "no admitted sender"),
        ] {
            for is_message in [true, false] {
                let verdicts: Vec<InboundPeerIdClaimVerdict> = {
                    let mut authority = authority
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    authority
                        .apply_signal(MeerkatMachineSignal::ResolveInboundPeerIdClaim {
                            corr_id: interaction.into(),
                            sender: sender.map(dsl_peer),
                            is_message,
                        })
                        .expect("exactly one arm is enabled")
                        .into_effects()
                        .into_iter()
                        .filter_map(|effect| match effect {
                            MeerkatMachineEffect::InboundPeerIdClaimResolved { verdict } => {
                                Some(verdict)
                            }
                            _ => None,
                        })
                        .collect()
                };
                let from_holder = sender == Some(holder_peer);
                let expected = match holder {
                    Holder::Nothing => InboundIdClaim::Unclaimed,
                    Holder::Request if from_holder => InboundIdClaim::ClaimedBySender,
                    Holder::Message | Holder::OwedAnswer | Holder::OwedRequestAnswer
                        if from_holder && is_message =>
                    {
                        InboundIdClaim::ClaimedBySender
                    }
                    _ => InboundIdClaim::ClaimedByAnother,
                };
                assert_eq!(
                    verdicts
                        .into_iter()
                        .map(InboundIdClaim::from)
                        .collect::<Vec<_>>(),
                    vec![expected],
                    "held by {holder:?}; a candidate from {sender_is}, a plain message \
                     {is_message}"
                );
            }
        }
    }
}

/// The machine owes an answer only for an input it holds a peer record for:
/// a peer message admitted with no sender recorded ends without a run and
/// nothing is owed; the control beside it, with a sender on record, is owed
/// its answer by the same reset.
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
            handle.end_answer_owed(unrecorded),
            handle.end_answer_owed(recorded),
        ),
        (None, unrun(sender)),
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
    assert_eq!(handle.end_answer_owed(message), unrun(sender));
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
        handle.end_answer_owed(message),
        unrun(sender),
        "the answer stays owed to the peer that sent the message"
    );
}

/// RECIPIENT ISOLATION at the machine. The end of an input names the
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
            handle.end_answer_owed(interaction),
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
        handle.end_answer_owed(interaction),
        unrun(first),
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
            .message_end_answer_arrived(message, bystander)
            .is_err(),
        "an answer from a peer the message was not sent to is refused"
    );
    assert!(
        handle
            .message_end_answer_arrived(PeerCorrelationId::new(), addressee)
            .is_err(),
        "an answer for a send that is not on record is refused"
    );
    handle
        .message_end_answer_arrived(message, addressee)
        .expect("the addressee's answer is admitted after the refusals");
    assert!(
        handle
            .message_end_answer_arrived(message, addressee)
            .is_err(),
        "a second answer for the same send is refused"
    );

    let request = PeerCorrelationId::new();
    handle
        .request_sent(request, addressee)
        .expect("the request is recorded");
    assert!(
        handle
            .message_end_answer_arrived(request, addressee)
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
            .message_end_answer_arrived(sends[number - 1], addressee)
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

/// Take the session's queued input into a run and have a committed round of
/// that run apply it, as a round commit does for the inputs its run wrote
/// into its turn: from here the input's effect is in the session's history.
async fn take_into_a_run_and_apply(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    input_id: &InputId,
) -> RunId {
    let run_id = take_into_a_run(machine, session_id).await;
    let driver = driver_of(machine, session_id).await;
    let mut guard = driver.lock().await;
    match &mut *guard {
        crate::meerkat_machine::DriverEntry::Ephemeral(driver) => driver
            .apply_input(input_id, &run_id)
            .expect("a committed round applies the input"),
        _ => panic!("expected the ephemeral driver"),
    }
    run_id
}

/// The comms runtime a session's drain serves, reduced to what a retire or a
/// destroy needs of it: it answers an ended input as the production runtime
/// does (the machine names the peer and the outcome, the entry is claimed,
/// then the frame is "sent") and records what it sent.
struct RecordingAnswers {
    notify: Arc<crate::tokio::sync::Notify>,
    peer_handle: Arc<dyn PeerInteractionHandle>,
    sent: std::sync::Mutex<Vec<(PeerCorrelationId, PeerId, PeerInputEndOutcome)>>,
}

impl RecordingAnswers {
    /// Install a recording runtime as the runtime the session's drain serves.
    async fn installed(
        machine: &Arc<MeerkatMachine>,
        session_id: &SessionId,
        peer_handle: &Arc<dyn PeerInteractionHandle>,
    ) -> Arc<Self> {
        let runtime = Arc::new(Self {
            notify: Arc::new(crate::tokio::sync::Notify::new()),
            peer_handle: Arc::clone(peer_handle),
            sent: std::sync::Mutex::new(Vec::new()),
        });
        machine
            .test_authorize_direct_comms_drain_runtime(session_id, runtime.clone())
            .await
            .expect("the drain's runtime is installed");
        runtime
    }

    fn sent(&self) -> Vec<(PeerCorrelationId, PeerId, PeerInputEndOutcome)> {
        self.sent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

#[async_trait::async_trait]
impl meerkat_core::agent::CommsRuntime for RecordingAnswers {
    fn inbox_notify(&self) -> Arc<crate::tokio::sync::Notify> {
        self.notify.clone()
    }

    fn peer_interaction_handle(&self) -> Option<Arc<dyn PeerInteractionHandle>> {
        Some(self.peer_handle.clone())
    }

    async fn send_peer_input_end_answer(
        &self,
        in_reply_to: meerkat_core::InteractionId,
    ) -> Result<meerkat_core::comms::SendReceipt, meerkat_core::comms::SendError> {
        let corr_id = PeerCorrelationId::from_uuid(in_reply_to.0);
        let Some(owed) = self.peer_handle.end_answer_owed(corr_id) else {
            return Err(meerkat_core::comms::SendError::Validation(
                "no answer is owed".to_string(),
            ));
        };
        self.peer_handle
            .end_answer_claimed(corr_id, owed.addressee)
            .map_err(|error| meerkat_core::comms::SendError::Validation(error.to_string()))?;
        self.sent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((corr_id, owed.addressee, owed.outcome));
        Ok(meerkat_core::comms::SendReceipt::PeerResponseSent {
            envelope_id: uuid::Uuid::new_v4(),
            in_reply_to,
            delivery: meerkat_core::comms::PeerDeliveryOutcome::Queued,
        })
    }
}

/// The session's machine authority, for reading the mark.
async fn authority_of(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
) -> Arc<std::sync::Mutex<crate::meerkat_machine::dsl::MeerkatMachineAuthority>> {
    let driver = driver_of(machine, session_id).await;
    let driver = driver.lock().await;
    driver.shared_dsl_authority()
}

/// AN INTERRUPT, THEN A REPLY. A committed round of a run applied the
/// request; the run is then cancelled and the session lives on. Nothing is
/// owed at the cancel: the request is in the session's history, its record
/// stands (marked), a response may still be addressed to its requester, and
/// the reply is accepted. The reply ends the record and the mark, and no
/// failure was ever owed.
#[tokio::test]
async fn an_applied_request_whose_run_is_cancelled_can_still_be_replied_to() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let authority = authority_of(&machine, &session_id).await;
    let interaction = PeerCorrelationId::new();
    let requester = PeerId::new();
    let (input_id, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Request,
        interaction,
        requester,
    )
    .await;
    let run_id = take_into_a_run_and_apply(&machine, &session_id, &input_id).await;
    crate::meerkat_machine::cancel_runtime_loop_run(
        &driver_of(&machine, &session_id).await,
        run_id,
    )
    .await
    .expect("the cancelled run terminalizes");
    assert_eq!(
        (
            stored(&machine, &session_id, &input_id).await,
            handle.end_answer_owed(interaction),
            is_marked(&authority, interaction),
            handle.inbound_state(interaction),
            handle
                .resolve_response_addressee(interaction, requester)
                .ok(),
        ),
        (
            "Abandoned, attempts 1, run on record true".to_string(),
            None,
            true,
            Some(meerkat_core::InboundPeerRequestState::Received),
            Some(meerkat_core::PeerResponseAddresseeVerdict::Requester),
        ),
        "after the cancel: (the stored input, an answer owed, marked, the request's record, \
         a response's addressee)"
    );

    handle
        .response_replied(interaction)
        .expect("the session's reply in a later turn is accepted");
    assert_eq!(
        (
            handle.end_answer_owed(interaction),
            is_marked(&authority, interaction),
            handle.inbound_state(interaction),
        ),
        (None, false, None),
        "after the reply: (an answer owed, marked, the request's record)"
    );
    // A retire after the reply finds no mark and owes nothing.
    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    crate::traits::RuntimeControlPlane::retire(machine.as_ref(), &runtime_id)
        .await
        .expect("retire");
    assert_eq!(
        handle.end_answer_owed(interaction),
        None,
        "a retire after the reply owes nothing for the replied request"
    );
}

/// How a marked record's session ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionEnd {
    Retire,
    Destroy,
}

/// AN INTERRUPT, THEN A RETIREMENT WITH NO REPLY IN BETWEEN (and the same
/// with a destroy). A committed round applied the input; its run is
/// cancelled: nothing is owed and nothing is sent at the cancel, and the
/// record stands, marked. A reset in between leaves it so: the session
/// lives on. The session is then retired or destroyed: the marked record
/// becomes the owed unfinished answer and the runtime the session's drain
/// serves sends it, once, at that end and not at the cancel.
#[tokio::test]
async fn an_applied_input_whose_run_is_cancelled_is_answered_when_the_session_ends() {
    for end in [SessionEnd::Retire, SessionEnd::Destroy] {
        for kind in [Kind::Request, Kind::Message] {
            let machine = Arc::new(MeerkatMachine::ephemeral());
            let (session_id, handle) = idle_session(&machine).await;
            let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
            let authority = authority_of(&machine, &session_id).await;
            let interaction = PeerCorrelationId::new();
            let sender = PeerId::new();
            let (input_id, _waiter) =
                admit(&machine, &session_id, &handle, kind, interaction, sender).await;
            let run_id = take_into_a_run_and_apply(&machine, &session_id, &input_id).await;
            crate::meerkat_machine::cancel_runtime_loop_run(
                &driver_of(&machine, &session_id).await,
                run_id,
            )
            .await
            .expect("the cancelled run terminalizes");
            let record_left = || match kind {
                Kind::Request => handle.inbound_state(interaction).is_some(),
                Kind::Message => handle.inbound_message_sender(interaction).is_some(),
            };
            assert_eq!(
                (
                    handle.end_answer_owed(interaction),
                    is_marked(&authority, interaction),
                    record_left(),
                    runtime.sent(),
                ),
                (None, true, true, Vec::new()),
                "{end:?}/{kind:?} at the cancel: (an answer owed, marked, the record left, \
                 answers sent)"
            );

            let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
            crate::traits::RuntimeControlPlane::reset(machine.as_ref(), &runtime_id)
                .await
                .expect("reset");
            assert_eq!(
                (
                    handle.end_answer_owed(interaction),
                    is_marked(&authority, interaction),
                    record_left(),
                    runtime.sent(),
                ),
                (None, true, true, Vec::new()),
                "{end:?}/{kind:?} after a reset: (an answer owed, marked, the record left, \
                 answers sent)"
            );

            match end {
                SessionEnd::Retire => {
                    crate::traits::RuntimeControlPlane::retire(machine.as_ref(), &runtime_id)
                        .await
                        .map(|_| ())
                        .expect("retire");
                }
                SessionEnd::Destroy => {
                    crate::traits::RuntimeControlPlane::destroy(machine.as_ref(), &runtime_id)
                        .await
                        .map(|_| ())
                        .expect("destroy");
                }
            }
            assert_eq!(
                (
                    runtime.sent(),
                    handle.end_answer_owed(interaction),
                    is_marked(&authority, interaction),
                    record_left(),
                    handle.end_answer_claimed(interaction, sender).is_err(),
                ),
                (
                    vec![(interaction, sender, PeerInputEndOutcome::EndedUnfinished)],
                    None,
                    false,
                    false,
                    true
                ),
                "{end:?}/{kind:?} at the session's end: (answers sent, still owed, marked, the \
                 record left, a second claim refused)"
            );
        }
    }
}

/// A DESTROY WHILE A RUN HOLDS AN INPUT. The run had staged the input and no
/// committed round had applied it: the destroy abandons it, its sender is
/// owed the unfinished answer, and the runtime the session's drain serves
/// sends it once.
#[tokio::test]
async fn a_destroy_while_a_run_holds_an_input_answers_it_as_unfinished() {
    for kind in [Kind::Request, Kind::Message] {
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let (session_id, handle) = idle_session(&machine).await;
        let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
        let interaction = PeerCorrelationId::new();
        let sender = PeerId::new();
        let (_input_id, _waiter) =
            admit(&machine, &session_id, &handle, kind, interaction, sender).await;
        let _run_id = take_into_a_run(&machine, &session_id).await;

        let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
        let destroyed = crate::traits::RuntimeControlPlane::destroy(machine.as_ref(), &runtime_id)
            .await
            .expect("destroy");
        assert_eq!(
            (
                destroyed.inputs_abandoned,
                runtime.sent(),
                handle.end_answer_owed(interaction),
            ),
            (
                1,
                vec![(interaction, sender, PeerInputEndOutcome::EndedUnfinished)],
                None
            ),
            "{kind:?}: (inputs the destroy abandoned, answers sent, still owed)"
        );
    }
}

/// THE DURABLE RECOVERY ADOPTION SITE reports through the same function. A
/// writer outside the driver ended a queued peer message in the store as
/// abandoned; the driver adopts that terminal, and the machine is told the
/// end with the phase the input was in here: its sender is owed the answer.
#[tokio::test]
async fn an_abandon_adopted_from_the_store_reports_the_end_like_any_other() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let interaction = PeerCorrelationId::new();
    let sender = PeerId::new();
    let (input_id, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        interaction,
        sender,
    )
    .await;
    let mut row =
        <MeerkatMachine as SessionServiceRuntimeExt>::input_state(&machine, &session_id, &input_id)
            .await
            .expect("read the stored input")
            .expect("the queued input has a stored row");
    row.seed.phase = crate::input_state::InputLifecycleState::Abandoned;
    row.seed.terminal_outcome = Some(crate::input_state::InputTerminalOutcome::Abandoned {
        reason: crate::input_state::InputAbandonReason::Retired,
    });

    let adopted = {
        let driver = driver_of(&machine, &session_id).await;
        let mut guard = driver.lock().await;
        match &mut *guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(driver) => {
                driver.adopt_durable_terminal_input(&row)
            }
            _ => panic!("expected the ephemeral driver"),
        }
    };
    assert_eq!(
        (
            adopted.map_err(|error| error.to_string()),
            handle.end_answer_owed(interaction),
            handle.inbound_message_sender(interaction),
        ),
        (Ok(true), unrun(sender), None),
        "(the adoption, the answer owed, the sender on record)"
    );
}

/// Where a session ends for a marked record: the places, each named in a row.
mod session_ends;

/// A stop that is no unregister answers a marked record.
mod stop_end;

/// The retired sweep answers a record marked after the retire.
mod retired_sweep_end;

/// A retire whose later step fails still sends what it made owed.
mod failed_retire_end;

/// Ends that answer nothing, and answers that stay owed: the explicit gaps.
mod unanswered_ends;

/// The pass that sends what an end made owed is owned by the end itself.
mod pass_owned_by_the_end;

/// A peer input through a run a store fence gap suspended and its resume.
mod suspended_run;

/// A peer input and the ends that are no abandon and no run.
mod superseded_end;

/// The failing paths of a stop, an unregister and a retired sweep.
mod failing_ends;

/// The sends of owed answers run in work the runtime owns and are not cut.
mod sends_in_owned_work;
