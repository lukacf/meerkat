//! What a sender reads at a respawn of a worker member that had accepted
//! its input: what it reads at a retirement of that member.
//!
//! A respawn of a worker member starts the member's own retirement and
//! seats a successor on a new session when it settles
//! (`start_respawn_retirement`). The retiring incarnation's runtime ends
//! its inputs as at any retirement, so each accepted input it ended is
//! answered once, with its outcome, over the wire the two shared. The
//! successor has a runtime of its own, which holds none of the retired
//! incarnation's records: it answers nothing for them, its model is shown
//! nothing of them, and a send to it is a new send.
//!
//! The rows run that form only. The other form, a successor that keeps the
//! member's session (an identity entry's member, `start_member_respawn`),
//! is not run here, and what follows of it rests on the source alone. It
//! goes through the same `start_retirement`, whose kept-session branch
//! retires and destroys no session: the member's run starts are held and
//! its current run is cancelled (`retirement_runtime_quiesce`), then the
//! old incarnation's registration is released by an unregister and the
//! session is kept for the successor (`retirement_release_kept_session`).
//! Where the session commits each round, that unregister keeps the
//! eligible queued inputs queued for the successor's first wake; every
//! other input ends stopped. A seat session that no build created has no
//! registration, and a mob without a runtime adapter unregisters none:
//! nothing is ended or sent then.

use super::*;

/// Respawn the receiver, bounded.
async fn respawn_the_receiver(trio: &Trio) {
    tokio::time::timeout(
        Duration::from_mins(1),
        trio.handle.respawn(AgentIdentity::from(RECEIVER), None),
    )
    .await
    .expect("the respawn returns")
    .expect("the receiver is respawned");
}

/// The session of the receiver's current incarnation.
async fn the_receivers_current_session(trio: &Trio) -> SessionId {
    trio.handle
        .member(&AgentIdentity::from(RECEIVER))
        .await
        .expect("the receiver's member handle")
        .status()
        .await
        .expect("the receiver's status")
        .current_bridge_session_id()
        .cloned()
        .expect("the receiver's current session")
}

/// Whether a session's model was ever shown the sent input.
async fn was_shown_the_input(trio: &Trio, session_id: &SessionId) -> bool {
    shown_since(trio, session_id, (0, 0))
        .await
        .iter()
        .any(|text| text.contains(BODY))
}

/// What the sender was shown about an ended input since `baseline`.
async fn outcomes_shown_to_the_sender(trio: &Trio, baseline: (usize, usize)) -> Vec<String> {
    shown_since(trio, &trio.sid_sender, baseline)
        .await
        .into_iter()
        .filter(|text| mentions_the_outcome(text))
        .collect()
}

/// A plain message a member sent a peer whose run starts are held is
/// accepted and queued; the mob respawns the peer.
///
/// - The sender's model is shown one notice, with exactly the text a
///   retirement gives ([`message_notice`]), and no id of the send.
/// - Nobody else is told: the bystander, wired to both, is shown nothing of
///   it.
/// - The successor is another session, and neither its model nor the retired
///   incarnation's was shown the message.
/// - A send to the successor is a new send: it is accepted over the route
///   the sender now holds for the receiver, and nothing more is reported.
#[tokio::test]
async fn a_message_queued_at_a_member_the_mob_respawns_is_reported_once_to_its_sender_alone() {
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

    respawn_the_receiver(&trio).await;

    let notice = message_notice();
    assert!(
        the_sender_is_shown(&trio, sender_baseline, &notice).await,
        "the sender was not shown the notice; it was shown: {:?}",
        shown_since(&trio, &trio.sid_sender, sender_baseline).await,
    );
    let successor = the_receivers_current_session(&trio).await;
    assert_ne!(
        successor, trio.sid_receiver,
        "the successor has a session of its own"
    );

    // A send to the successor, over the route the sender holds for the
    // receiver now.
    let to_successor =
        test_peer_route(&*trio.sender_comms, &test_comms_name("lead", RECEIVER)).await;
    let resent = tokio::time::timeout(
        STEP,
        CoreCommsRuntime::send(
            &*trio.sender_comms,
            CommsCommand::PeerMessage {
                objective_id: None,
                content_taint: None,
                to: to_successor,
                body: "a new message for the successor".to_string(),
                blocks: None,
                handling_mode: HandlingMode::Queue,
                in_reply_to: None,
            },
        ),
    )
    .await
    .expect("the send returns");
    assert!(
        matches!(resent, Ok(SendReceipt::PeerMessageSent { .. })),
        "a send to the successor is accepted as a new send: {resent:?}"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;

    let shown = outcomes_shown_to_the_sender(&trio, sender_baseline).await;
    assert_eq!(
        shown,
        // The notice is its run's provider-visible prompt and that run's one
        // runtime-authored append: the same text, each once.
        vec![notice.clone(), notice.clone()],
        "what the sender was shown about its messages"
    );
    let all_shown = shown_since(&trio, &trio.sid_sender, sender_baseline).await;
    assert!(
        all_shown
            .iter()
            .all(|text| !text.contains(&envelope_id.to_string())),
        "nothing the sender was shown names the send's id: {all_shown:?}"
    );
    let bystander = shown_since(&trio, &trio.sid_bystander, bystander_baseline).await;
    assert!(
        bystander
            .iter()
            .all(|text| !mentions_the_outcome(text) && !text.contains(BODY)),
        "the bystander is shown nothing of it: {bystander:?}"
    );
    assert_eq!(
        (
            the_receiver_was_shown_the_input(&trio).await,
            was_shown_the_input(&trio, &successor).await,
        ),
        (false, false),
        "(the retired incarnation's model saw the message, the successor's model saw it)"
    );
}

/// TAKEN, THEN RESPAWNED. A run of the peer takes the message and stays
/// running; the mob respawns the peer, and the retirement the respawn starts
/// cancels that run.
///
/// - The sender's model is shown one notice, with exactly the text a
///   retirement gives for a message that was taken up
///   ([`unfinished_message_notice`]), and no id of the send.
/// - It is never told that the message ended without a run or was not
///   processed.
/// - The successor's model is shown nothing of the message.
#[tokio::test]
async fn a_message_a_members_run_held_when_the_mob_respawns_it_is_reported_once_as_unfinished() {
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

    respawn_the_receiver(&trio).await;

    let notice = unfinished_message_notice();
    assert!(
        the_sender_is_shown(&trio, sender_baseline, &notice).await,
        "the sender was not shown the notice; it was shown: {:?}",
        shown_since(&trio, &trio.sid_sender, sender_baseline).await,
    );
    tokio::time::sleep(Duration::from_millis(500)).await;

    let shown = outcomes_shown_to_the_sender(&trio, sender_baseline).await;
    assert_eq!(
        shown,
        vec![notice.clone(), notice.clone()],
        "what the sender was shown about the message"
    );
    let all_shown = shown_since(&trio, &trio.sid_sender, sender_baseline).await;
    assert!(
        all_shown.iter().all(|text| {
            !text.contains("without a run")
                && !text.contains("did not process it")
                && !text.contains(&envelope_id.to_string())
        }),
        "the sender is not told that nothing ran, and is shown no id of the send: {all_shown:?}"
    );
    let successor = the_receivers_current_session(&trio).await;
    assert_eq!(
        (
            successor != trio.sid_receiver,
            was_shown_the_input(&trio, &successor).await,
        ),
        (true, false),
        "(the successor has a session of its own, its model saw the message)"
    );
}
