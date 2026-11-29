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
//! owes nothing. On the sending side the machine admits the answer for a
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

/// The machine's own guards decide which end an abandoned peer input had,
/// from the phase and attempt count reported to it: the report is applied to
/// the session's machine directly, with every phase an input can be in.
/// Queued with no attempt is the unrun end; queued after an attempt, and
/// every phase in which a run holds the input, is the unfinished end; a
/// terminal phase enables no arm, owes nothing and leaves the record.
#[tokio::test]
async fn the_machine_decides_the_end_from_the_reported_phase_and_attempt_count() {
    use crate::meerkat_machine::dsl::InputPhase;
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let authority = {
        let driver = driver_of(&machine, &session_id).await;
        let driver = driver.lock().await;
        driver.shared_dsl_authority()
    };
    let sender = PeerId::new();
    let cases = [
        (InputPhase::Queued, 0, unrun(sender)),
        (InputPhase::Queued, 1, unfinished(sender)),
        (InputPhase::Queued, 3, unfinished(sender)),
        (InputPhase::Staged, 0, unfinished(sender)),
        (InputPhase::Staged, 1, unfinished(sender)),
        (InputPhase::Applied, 1, unfinished(sender)),
        (InputPhase::AppliedPendingConsumption, 1, unfinished(sender)),
        (InputPhase::Consumed, 1, None),
        (InputPhase::Superseded, 0, None),
        (InputPhase::Coalesced, 0, None),
        (InputPhase::Abandoned, 0, None),
    ];
    for kind in [Kind::Request, Kind::Message] {
        for (phase, attempt_count, expected) in cases {
            let interaction = PeerCorrelationId::new();
            match kind {
                Kind::Request => handle
                    .request_received(
                        interaction,
                        meerkat_core::types::HandlingMode::Queue,
                        sender,
                    )
                    .expect("the inbound request is recorded"),
                Kind::Message => handle
                    .message_received(interaction, sender)
                    .expect("the inbound message's sender is recorded"),
            }
            let applied = {
                let mut authority = authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                    &mut *authority,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::PeerInputEnded {
                        corr_id: interaction.into(),
                        sender: dsl_peer(sender),
                        is_request: kind == Kind::Request,
                        phase,
                        attempt_count,
                    },
                )
                .is_ok()
            };
            let record_left = match kind {
                Kind::Request => handle.inbound_state(interaction).is_some(),
                Kind::Message => handle.inbound_message_sender(interaction).is_some(),
            };
            assert_eq!(
                (applied, handle.end_answer_owed(interaction), record_left),
                (expected.is_some(), expected, expected.is_none()),
                "{kind:?} reported as {phase:?} with {attempt_count} attempt(s): (an arm was \
                 enabled, the answer owed, the record left)"
            );
        }
    }
}

/// WHO HOLDS AN ID is one read-only classification by the machine. The signal
/// is applied to the session's machine directly for every holder (nothing; a
/// request of P; a queued message of P; an answer owed to P) and every
/// candidate (from P, from another peer, with no admitted sender; a plain
/// message or not), and exactly one verdict comes back each time.
#[tokio::test]
async fn the_holder_of_an_interaction_id_is_classified_by_the_machine() {
    use crate::meerkat_machine::dsl::{
        InboundPeerIdClaimVerdict, InputPhase, MeerkatMachineEffect, MeerkatMachineInput,
        MeerkatMachineSignal,
    };
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Holder {
        Nothing,
        Request,
        Message,
        OwedAnswer,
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
    ] {
        let interaction = PeerCorrelationId::new();
        match holder {
            Holder::Nothing => {}
            Holder::Request => handle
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
        if holder == Holder::OwedAnswer {
            let mut authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                &mut *authority,
                MeerkatMachineInput::PeerInputEnded {
                    corr_id: interaction.into(),
                    sender: dsl_peer(holder_peer),
                    is_request: false,
                    phase: InputPhase::Queued,
                    attempt_count: 0,
                },
            )
            .expect("the message ended without a run");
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
                    Holder::Message | Holder::OwedAnswer if from_holder && is_message => {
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
