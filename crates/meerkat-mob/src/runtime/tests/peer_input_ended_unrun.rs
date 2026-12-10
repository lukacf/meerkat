//! The outcome of an accepted peer input that ended before a run finished
//! with it, through real members of a mob: real comms between the members'
//! sessions, the real runtime under each, and the mob's own retirement.
//!
//! Without a run: a member sends a wired peer a plain message, or a request,
//! while that peer's run starts are held, so the input is accepted and
//! queued. The mob then retires the peer, which ends the queued input before
//! any run took it. The sender is told, once, over the wire the two shared:
//! for a message, by one notice of its own runtime that names the peer and
//! no id; for a request, by the request's terminal reply "failed". Nobody
//! else is told, a send refused before admission is a different outcome, and
//! once the two are unwired nothing is sent.
//!
//! Unfinished: a run of the peer takes the message, and the mob retires the
//! peer while that run holds it. The retirement cancels the run, and the
//! sender is told, once, in the words of that other outcome: never that the
//! message ended without a run.

use super::*;

/// Bound for steps that must happen promptly; it only turns a hang into a
/// failure.
pub(super) const STEP: Duration = Duration::from_secs(15);

const SENDER: &str = "l-unrun-sender";
pub(super) const RECEIVER: &str = "l-unrun-receiver";
const BYSTANDER: &str = "l-unrun-bystander";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sent {
    Message,
    Request,
}

pub(super) struct Trio {
    pub(super) handle: MobHandle,
    pub(super) service: Arc<RuntimeBackedRealCommsSessionService>,
    pub(super) sid_sender: SessionId,
    pub(super) sid_receiver: SessionId,
    sid_bystander: SessionId,
    pub(super) sender_comms: Arc<meerkat_comms::CommsRuntime>,
    /// The sender's route to the receiver, resolved while the two are wired.
    to_receiver: PeerRoute,
}

async fn spawn_lead(handle: &MobHandle, identity: &str) -> SessionId {
    handle
        .spawn(
            ProfileName::from("lead"),
            AgentIdentity::from(identity),
            None,
        )
        .await
        .unwrap_or_else(|error| panic!("spawn {identity}: {error}"))
        .bridge_session_id()
        .expect("session-backed")
        .clone()
}

/// Three members, kicked off and idle: the sender, the receiver, and a
/// bystander wired to both of them.
pub(super) async fn wired_trio() -> Trio {
    let (handle, service) =
        create_test_mob_with_runtime_backed_real_comms(sample_definition()).await;
    trio_over(handle, service).await
}

/// The same trio in a mob whose session service keeps durable sessions and
/// whose members' runtimes commit to a store: the mob keeps a member's
/// session where it would on a durable service.
pub(super) async fn wired_trio_with_durable_sessions() -> Trio {
    let (handle, service) =
        create_test_mob_with_durable_sessions_and_real_comms(sample_definition()).await;
    trio_over(handle, service).await
}

async fn trio_over(handle: MobHandle, service: Arc<RuntimeBackedRealCommsSessionService>) -> Trio {
    service.set_keep_alive_turns_complete_immediately(true);
    let sid_sender = spawn_lead(&handle, SENDER).await;
    let sid_receiver = spawn_lead(&handle, RECEIVER).await;
    let sid_bystander = spawn_lead(&handle, BYSTANDER).await;
    for (a, b) in [
        (SENDER, RECEIVER),
        (BYSTANDER, RECEIVER),
        (BYSTANDER, SENDER),
    ] {
        handle
            .wire(AgentIdentity::from(a), AgentIdentity::from(b))
            .await
            .unwrap_or_else(|error| panic!("wire {a} and {b}: {error}"));
    }
    handle
        .wait_for_ready(Some(Duration::from_secs(5)))
        .await
        .expect("the mob is ready");
    handle
        .wait_for_members_kickoff_complete(
            &[
                AgentIdentity::from(SENDER),
                AgentIdentity::from(RECEIVER),
                AgentIdentity::from(BYSTANDER),
            ],
            Some(Duration::from_secs(5)),
        )
        .await
        .expect("the kickoff turns settle");
    let sender_comms = service
        .real_comms(&sid_sender)
        .await
        .expect("the sender's comms");
    let to_receiver = test_peer_route(&*sender_comms, &test_comms_name("lead", RECEIVER)).await;
    Trio {
        handle,
        service,
        sid_sender,
        sid_receiver,
        sid_bystander,
        sender_comms,
        to_receiver,
    }
}

/// Hold the receiver's run starts, as its host does while it recovers the
/// session and as a stopped mob holds its members: what is sent to it is
/// accepted and stays queued, and no run takes it.
///
/// A receiver whose run holds the input is the other case, with a row of
/// its own below: the retirement cancels that run, and an input a run took
/// is never reported as ended without a run.
async fn hold_the_receivers_run_starts(trio: &Trio) {
    trio.service
        .runtime_adapter
        .hold_run_starts(
            &trio.sid_receiver,
            meerkat_runtime::RunStartHoldReason::HostRecovery,
        )
        .await
        .expect("the receiver's run starts are held");
}

pub(super) const BODY: &str = "review the draft when you get to it";

fn command(to: PeerRoute, sent: Sent) -> CommsCommand {
    match sent {
        Sent::Message => CommsCommand::PeerMessage {
            objective_id: None,
            content_taint: None,
            to,
            body: BODY.to_string(),
            blocks: None,
            handling_mode: HandlingMode::Queue,
            in_reply_to: None,
        },
        Sent::Request => CommsCommand::PeerRequest {
            objective_id: None,
            content_taint: None,
            to,
            intent: "review".to_string(),
            params: serde_json::json!({ "what": BODY }),
            blocks: None,
            handling_mode: HandlingMode::Queue,
            stream: meerkat_core::InputStreamMode::None,
        },
    }
}

/// The sender sends `sent` to the receiver in the queue lane.
pub(super) async fn send_to_the_receiver(
    trio: &Trio,
    sent: Sent,
) -> Result<SendReceipt, SendError> {
    tokio::time::timeout(
        STEP,
        CoreCommsRuntime::send(&*trio.sender_comms, command(trio.to_receiver.clone(), sent)),
    )
    .await
    .expect("the send returns")
}

/// The id an accepted send's receipt carries.
pub(super) fn sent_id(receipt: SendReceipt) -> uuid::Uuid {
    match receipt {
        SendReceipt::PeerMessageSent { envelope_id, .. } => envelope_id,
        SendReceipt::PeerRequestSent { interaction_id, .. } => interaction_id.0,
        other => panic!("unexpected receipt {other:?}"),
    }
}

/// How much a session's runs had been shown: (prompts, appends).
pub(super) async fn baseline_of(trio: &Trio, session_id: &SessionId) -> (usize, usize) {
    (
        trio.service.applied_runtime_prompts(session_id).await.len(),
        trio.service
            .applied_runtime_system_appends(session_id)
            .await
            .len(),
    )
}

/// Everything a session's runs were shown since `baseline`, as text: the
/// provider-visible prompt of each run and each runtime-authored append.
pub(super) async fn shown_since(
    trio: &Trio,
    session_id: &SessionId,
    baseline: (usize, usize),
) -> Vec<String> {
    let mut shown: Vec<String> = trio
        .service
        .applied_runtime_prompts(session_id)
        .await
        .iter()
        .skip(baseline.0)
        .map(ContentInput::text_content)
        .collect();
    shown.extend(
        trio.service
            .applied_runtime_system_appends(session_id)
            .await
            .iter()
            .skip(baseline.1)
            .map(|append| append.content.render_text()),
    );
    shown
}

/// Wait until something the sender was shown since `baseline` holds `needle`.
async fn the_sender_is_shown(trio: &Trio, baseline: (usize, usize), needle: &str) -> bool {
    tokio::time::timeout(STEP, async {
        loop {
            if shown_since(trio, &trio.sid_sender, baseline)
                .await
                .iter()
                .any(|text| text.contains(needle))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok()
}

/// Whether the receiver's model was ever shown the sent input.
pub(super) async fn the_receiver_was_shown_the_input(trio: &Trio) -> bool {
    shown_since(trio, &trio.sid_receiver, (0, 0))
        .await
        .iter()
        .any(|text| text.contains(BODY))
}

pub(super) async fn retire_the_receiver(trio: &Trio) -> Result<(), MobError> {
    tokio::time::timeout(
        Duration::from_mins(1),
        trio.handle.retire(AgentIdentity::from(RECEIVER)),
    )
    .await
    .expect("the retirement returns")
}

/// The words every form of either outcome carries, in a notice or in a
/// reply.
const OUTCOME_WORDS: [&str; 4] = [
    "ended without a run",
    "ended_without_run",
    "ended before a run finished with it",
    "ended_unfinished",
];

pub(super) fn mentions_the_outcome(text: &str) -> bool {
    OUTCOME_WORDS.iter().any(|words| text.contains(words))
}

/// The notice a sender's model is shown for a message that ended without a
/// run, for this receiver.
fn message_notice() -> String {
    let receiver = test_comms_name("lead", RECEIVER);
    format!(
        "A message you sent to {receiver} was accepted by its runtime and then ended without a \
         run. {receiver} did not process it and will not."
    )
}

/// A plain message a member sent a peer whose run starts are held is accepted
/// and queued; the mob retires the peer.
///
/// - The sender's model is shown one notice, with exactly the text of
///   [`message_notice`], and no id of the send.
/// - Once: a second retirement of the same member tells nothing again.
/// - Nobody else is told: the bystander, wired to both, is shown nothing of
///   it, and the mob's event log holds nothing of it.
/// - A refusal before admission is another outcome: a send to the retired
///   peer fails as a send, with its typed error, and no notice follows it.
#[tokio::test]
async fn a_message_queued_at_a_member_the_mob_retires_is_reported_once_to_its_sender_alone() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
    let sender_baseline = baseline_of(&trio, &trio.sid_sender).await;
    let bystander_baseline = baseline_of(&trio, &trio.sid_bystander).await;
    let envelope_id = sent_id(
        send_to_the_receiver(&trio, Sent::Message)
            .await
            .expect("the receiver accepts the message"),
    );
    assert!(
        !the_receiver_was_shown_the_input(&trio).await,
        "the message waits in the receiver's queue"
    );

    retire_the_receiver(&trio)
        .await
        .expect("the receiver is retired");

    let notice = message_notice();
    assert!(
        the_sender_is_shown(&trio, sender_baseline, &notice).await,
        "the sender was not shown the notice; it was shown: {:?}; the receiver was shown \
         the message: {}",
        shown_since(&trio, &trio.sid_sender, sender_baseline).await,
        the_receiver_was_shown_the_input(&trio).await
    );

    // A second retirement of the member, and a send to it now that it is
    // gone: neither tells the sender anything more.
    let second_retirement = retire_the_receiver(&trio).await;
    let refused = send_to_the_receiver(&trio, Sent::Message).await;
    assert!(
        matches!(refused, Err(SendError::PeerNotFound(_))),
        "a send to the retired peer is refused before admission, as a send: {refused:?} (the \
         second retirement answered {second_retirement:?})"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;

    let shown = shown_since(&trio, &trio.sid_sender, sender_baseline).await;
    assert_eq!(
        shown
            .iter()
            .filter(|text| mentions_the_outcome(text))
            .map(String::as_str)
            .collect::<Vec<_>>(),
        // The notice is its run's provider-visible prompt and that run's one
        // runtime-authored append: the same text, each once.
        vec![notice.as_str(), notice.as_str()],
        "what the sender was shown about the message: {shown:?}"
    );
    assert!(
        shown
            .iter()
            .all(|text| !text.contains(&envelope_id.to_string())),
        "nothing the sender was shown names the send's id: {shown:?}"
    );
    let bystander = shown_since(&trio, &trio.sid_bystander, bystander_baseline).await;
    assert!(
        bystander
            .iter()
            .all(|text| !mentions_the_outcome(text) && !text.contains(BODY)),
        "the bystander is shown nothing of it: {bystander:?}"
    );
    let events = trio
        .handle
        .events()
        .replay_all()
        .await
        .expect("replay the mob's events");
    assert!(
        events.iter().all(|event| {
            let event = format!("{event:?}");
            !mentions_the_outcome(&event) && !event.contains(&envelope_id.to_string())
        }),
        "the mob's event log holds nothing of it"
    );
    assert!(
        !the_receiver_was_shown_the_input(&trio).await,
        "the receiver's model never saw the message"
    );
}

/// A request a member sent a peer whose run starts are held is accepted and
/// queued; the mob retires the peer; the sender's pending request is answered by its
/// terminal reply "failed", whose result says the request ended without a
/// run, and the sender's machine no longer holds the request as pending. It
/// is answered once, and the bystander is shown nothing of it.
#[tokio::test]
async fn a_request_queued_at_a_member_the_mob_retires_is_answered_failed_once_to_its_requester() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
    let sender_baseline = baseline_of(&trio, &trio.sid_sender).await;
    let bystander_baseline = baseline_of(&trio, &trio.sid_bystander).await;
    let request_id = sent_id(
        send_to_the_receiver(&trio, Sent::Request)
            .await
            .expect("the receiver accepts the request"),
    );
    let corr_id = meerkat_core::PeerCorrelationId::from_uuid(request_id);
    let sender_peer_handle = CoreCommsRuntime::peer_interaction_handle(&*trio.sender_comms)
        .expect("the sender's peer interaction handle");
    assert_eq!(
        sender_peer_handle.outbound_state(corr_id),
        Some(meerkat_core::OutboundPeerRequestState::Sent),
        "the request is pending at the sender"
    );

    retire_the_receiver(&trio)
        .await
        .expect("the receiver is retired");

    assert!(
        the_sender_is_shown(&trio, sender_baseline, "ended_without_run").await,
        "the sender was not shown the failed reply; it was shown: {:?}; the receiver was \
         shown the request: {}",
        shown_since(&trio, &trio.sid_sender, sender_baseline).await,
        the_receiver_was_shown_the_input(&trio).await
    );
    let _ = retire_the_receiver(&trio).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let shown = shown_since(&trio, &trio.sid_sender, sender_baseline).await;
    let replies: Vec<&String> = shown
        .iter()
        .filter(|text| text.contains("Peer terminal response from"))
        .collect();
    assert!(
        !replies.is_empty()
            && replies.iter().all(|reply| {
                reply.contains(&format!("Request ID: {request_id}"))
                    && reply.contains("Status: failed")
                    && reply.contains("ended_without_run")
                    && reply.contains("It was not processed.")
            }),
        "the reply as the sender's model reads it: {shown:?}"
    );
    let runs_shown_the_reply = trio
        .service
        .applied_runtime_prompts(&trio.sid_sender)
        .await
        .iter()
        .skip(sender_baseline.0)
        .filter(|prompt| prompt.text_content().contains("ended_without_run"))
        .count();
    assert_eq!(
        runs_shown_the_reply, 1,
        "one run of the sender is shown the reply: {shown:?}"
    );
    assert_eq!(
        sender_peer_handle.outbound_state(corr_id),
        None,
        "the sender's machine holds the request as pending no longer"
    );
    let bystander = shown_since(&trio, &trio.sid_bystander, bystander_baseline).await;
    assert!(
        bystander
            .iter()
            .all(|text| !mentions_the_outcome(text) && !text.contains(BODY)),
        "the bystander is shown nothing of it: {bystander:?}"
    );
    assert!(
        !the_receiver_was_shown_the_input(&trio).await,
        "the receiver's model never saw the request"
    );
}

/// Nothing is sent after an unwire: the two members are unwired while the
/// message is still queued at the receiver, and the mob then retires the
/// receiver. The queued message ends without a run as before, and the sender
/// is shown nothing.
#[tokio::test]
async fn nothing_is_reported_for_a_queued_message_once_the_two_members_are_unwired() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
    let sender_baseline = baseline_of(&trio, &trio.sid_sender).await;
    send_to_the_receiver(&trio, Sent::Message)
        .await
        .expect("the receiver accepts the message");

    tokio::time::timeout(
        STEP,
        trio.handle
            .unwire(AgentIdentity::from(SENDER), AgentIdentity::from(RECEIVER)),
    )
    .await
    .expect("the unwire returns")
    .expect("the two are unwired");
    retire_the_receiver(&trio)
        .await
        .expect("the receiver is retired");

    tokio::time::sleep(Duration::from_secs(1)).await;
    let shown = shown_since(&trio, &trio.sid_sender, sender_baseline).await;
    assert!(
        shown.iter().all(|text| !mentions_the_outcome(text)),
        "the sender is shown nothing about the message: {shown:?}"
    );
    assert!(
        !the_receiver_was_shown_the_input(&trio).await,
        "the receiver's model never saw the message"
    );
}

/// The notice a sender's model is shown for a message that was taken up and
/// ended unfinished, for this receiver.
fn unfinished_message_notice() -> String {
    let receiver = test_comms_name("lead", RECEIVER);
    format!(
        "A message you sent to {receiver} was accepted by its runtime and taken up there, and \
         it ended before a run finished with it. {receiver} may have processed it in part; its \
         runtime will not take it up again."
    )
}

/// How many attempts the receiver's runtime has counted for the message's
/// input, read by the key the comms bridge admits a peer delivery under.
/// `None` while the input is not readable.
async fn attempts_at_the_receiver(trio: &Trio, envelope_id: uuid::Uuid) -> Option<u32> {
    let sender = trio.sender_comms.public_key().to_peer_id();
    let key = format!("peer-ingress:{sender}:{envelope_id}");
    <meerkat_runtime::MeerkatMachine as meerkat_runtime::SessionServiceRuntimeExt>::input_state_by_idempotency_key(
        &trio.service.runtime_adapter,
        &trio.sid_receiver,
        &key,
    )
    .await
    .ok()
    .flatten()
    .map(|stored| stored.seed.attempt_count)
}

/// TAKEN, THEN CANCELLED. A member sends a wired peer a plain message; a run
/// of the peer takes it and stays running; the mob retires the peer, and the
/// retirement cancels that run. The cancelled turn ends as the real session
/// service ends one, so the runtime realizes a cancelled run and abandons
/// the message its run held.
///
/// - The sender's model is shown one notice, with exactly the text of
///   [`unfinished_message_notice`], and no id of the send.
/// - It is never told that the message ended without a run or was not
///   processed: the receiver's run had taken it.
/// - Nobody else is told: the bystander, wired to both, is shown nothing of
///   it.
#[tokio::test]
async fn a_message_a_members_run_held_when_the_mob_retires_it_is_reported_once_as_unfinished() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    // From here a turn of the receiver runs until it is cancelled, and a
    // cancelled turn ends as cancelled.
    trio.service
        .set_keep_alive_turns_complete_immediately(false);
    trio.service
        .set_cancelled_keep_alive_turns_end_cancelled(true);
    trio.service
        .reset_keep_alive_notifier(&trio.sid_receiver)
        .await;
    let sender_baseline = baseline_of(&trio, &trio.sid_sender).await;
    let bystander_baseline = baseline_of(&trio, &trio.sid_bystander).await;
    let envelope_id = sent_id(
        send_to_the_receiver(&trio, Sent::Message)
            .await
            .expect("the receiver accepts the message"),
    );
    tokio::time::timeout(STEP, async {
        while attempts_at_the_receiver(&trio, envelope_id).await != Some(1) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("a run of the receiver took the message");

    retire_the_receiver(&trio)
        .await
        .expect("the receiver is retired");

    let notice = unfinished_message_notice();
    assert!(
        the_sender_is_shown(&trio, sender_baseline, &notice).await,
        "the sender was not shown the notice; it was shown: {:?}",
        shown_since(&trio, &trio.sid_sender, sender_baseline).await,
    );
    tokio::time::sleep(Duration::from_millis(500)).await;

    let shown = shown_since(&trio, &trio.sid_sender, sender_baseline).await;
    assert_eq!(
        shown
            .iter()
            .filter(|text| mentions_the_outcome(text))
            .map(String::as_str)
            .collect::<Vec<_>>(),
        // The notice is its run's provider-visible prompt and that run's one
        // runtime-authored append: the same text, each once.
        vec![notice.as_str(), notice.as_str()],
        "what the sender was shown about the message: {shown:?}"
    );
    assert!(
        shown.iter().all(|text| {
            !text.contains("without a run")
                && !text.contains("did not process it")
                && !text.contains(&envelope_id.to_string())
        }),
        "the sender is not told that nothing ran, and is shown no id of the send: {shown:?}"
    );
    let bystander = shown_since(&trio, &trio.sid_bystander, bystander_baseline).await;
    assert!(
        bystander
            .iter()
            .all(|text| !mentions_the_outcome(text) && !text.contains(BODY)),
        "the bystander is shown nothing of it: {bystander:?}"
    );
}

/// THE CASE FIRST MEASURED. A run of the receiver holds the sender's first
/// message; a second message of the same sender waits in the queue behind
/// it, with no attempt counted; the mob retires the receiver. The retirement
/// cancels the run that holds the first message, and the receiver's loop
/// may take the second into a run of its own before the retirement cancels
/// that one too.
///
/// - Each of the two messages is reported to the sender exactly once,
///   counted by the runtime-authored append its notice makes in the
///   sender's session.
/// - The held message is reported as unfinished. The one behind it is
///   reported by what the receiver did with it: as ended without a run if
///   nothing took it, as unfinished if the loop took it into a run that the
///   retirement then cancelled. The row prints which.
/// - No report says both things, and nothing names an id of a send.
#[tokio::test]
async fn a_message_queued_behind_a_held_one_when_the_mob_retires_the_member_is_reported_once() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    trio.service
        .set_keep_alive_turns_complete_immediately(false);
    trio.service
        .set_cancelled_keep_alive_turns_end_cancelled(true);
    trio.service
        .reset_keep_alive_notifier(&trio.sid_receiver)
        .await;
    let sender_baseline = baseline_of(&trio, &trio.sid_sender).await;
    let held = sent_id(
        send_to_the_receiver(&trio, Sent::Message)
            .await
            .expect("the receiver accepts the first message"),
    );
    tokio::time::timeout(STEP, async {
        while attempts_at_the_receiver(&trio, held).await != Some(1) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("a run of the receiver took the first message");
    let behind = sent_id(
        send_to_the_receiver(&trio, Sent::Message)
            .await
            .expect("the receiver accepts the second message"),
    );
    tokio::time::timeout(STEP, async {
        while attempts_at_the_receiver(&trio, behind).await != Some(0) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the second message waits in the receiver's queue with no attempt counted");

    retire_the_receiver(&trio)
        .await
        .expect("the receiver is retired");

    let unfinished = unfinished_message_notice();
    let unrun = message_notice();
    // Each report is one runtime-authored append of the sender's session,
    // whether its notice opened a run or joined one.
    let reports = async || {
        let appends: Vec<String> = trio
            .service
            .applied_runtime_system_appends(&trio.sid_sender)
            .await
            .iter()
            .skip(sender_baseline.1)
            .map(|append| append.content.render_text())
            .collect();
        (
            appends
                .iter()
                .filter(|text| text.contains(unfinished.as_str()))
                .count(),
            appends
                .iter()
                .filter(|text| text.contains(unrun.as_str()))
                .count(),
        )
    };
    // The rig's knob that keeps a turn running is global: the sender's own
    // turn for the first notice is held like the receiver's turns were, and
    // the second notice waits behind it. The receiver is gone, so from here
    // turns complete again, and a held turn of the sender is released as
    // completed, not as cancelled.
    trio.service
        .set_cancelled_keep_alive_turns_end_cancelled(false);
    trio.service.set_keep_alive_turns_complete_immediately(true);
    let reported = tokio::time::timeout(STEP, async {
        loop {
            let (unfinished_count, unrun_count) = reports().await;
            if unfinished_count + unrun_count >= 2 {
                break;
            }
            SessionService::interrupt(&*trio.service, &trio.sid_sender)
                .await
                .expect("release a held turn of the sender");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    let (unfinished_count, unrun_count) = reports().await;
    let shown = shown_since(&trio, &trio.sid_sender, sender_baseline)
        .await
        .join("\n");
    eprintln!(
        "OBSERVED: the sender's reports: the unfinished notice {unfinished_count} time(s), the \
         without-a-run notice {unrun_count} time(s)"
    );
    assert!(
        reported.is_ok(),
        "the sender was not shown a report for each of the two messages: the unfinished notice \
         {unfinished_count} time(s), the without-a-run notice {unrun_count} time(s); everything \
         it was shown: {shown}"
    );
    assert_eq!(
        unfinished_count + unrun_count,
        2,
        "two messages, each reported once: {shown}"
    );
    assert!(
        unfinished_count >= 1,
        "the held message is reported as unfinished: {shown}"
    );
    assert!(
        !shown.contains(&held.to_string()) && !shown.contains(&behind.to_string()),
        "nothing the sender was shown names an id of a send: {shown}"
    );
}

/// What a sender reads at a respawn of the member that accepted its input.
mod respawn;

/// Held work with a message behind it, an ordinary interrupt, and a
/// replacement of the sender.
mod held_work_and_replaced_sender;

/// A retirement does not take the wire away while the answer it made owed is
/// claimed and unsent.
mod answer_before_the_wire_goes;

/// What a sender's latest word on a topic replaced, read through the mob.
mod latest_brief_cause;
