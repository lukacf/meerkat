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
//! The rows run that form. Of the other form, a successor that keeps the
//! member's session (`respawn_member`, `start_member_respawn`), three rows
//! run what a sender reads. On this module's ordinary service, which keeps
//! no durable sessions, the mob refuses such a respawn before it touches
//! the member, and nothing is ended or sent
//! ([`a_same_session_respawn_refused_without_durable_sessions_ends_and_sends_nothing`]).
//! On a service that reports durable sessions, with store-backed runtimes,
//! the mob carries it out, and the unregister that releases the old
//! incarnation's registration ends the queued message and tells its sender
//! once
//! ([`a_message_queued_at_a_member_respawned_on_its_own_session_is_reported_once`]).
//! Where a run of the member holds the message, the respawn cancels that
//! run, and the sender is told once that the message was taken up and
//! ended before a run finished with it
//! ([`a_message_a_run_held_at_a_same_session_respawn_is_reported_once_as_unfinished`];
//! the fixture's service applies the cancel of that exact run only when a
//! row tells it to, as the machine-owned session service always does).
//! What follows of that form beyond those rows rests on the source alone:
//! the successor's wake, and the branch that keeps a queued input for it.
//! It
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

/// A RESPAWN THAT WOULD KEEP THE MEMBER'S SESSION, ON A SERVICE THAT KEEPS
/// NO DURABLE SESSIONS. A plain message a member sent a peer whose run
/// starts are held is accepted and queued; the mob is asked to respawn the
/// peer on its own session (`respawn_member`). This service keeps no durable
/// sessions, so a kept session would end with its runtime, and the mob
/// refuses the respawn, typed, before it touches the member.
///
/// - Nothing is ended and nothing is sent: the member keeps its session, the
///   sender is shown nothing about its message, and the receiver's model
///   never saw it.
/// - The message is still queued: the retirement that follows ends it
///   without a run, and the sender is then shown the one notice a
///   retirement gives.
///
/// The form the mob does carry out, on a service that reports durable
/// sessions, is the next row's.
#[tokio::test]
async fn a_same_session_respawn_refused_without_durable_sessions_ends_and_sends_nothing() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
    let sender_baseline = baseline_of(&trio, &trio.sid_sender).await;
    let envelope_id = sent_id(
        send_to_the_receiver(&trio, Sent::Message)
            .await
            .expect("the receiver accepts the message"),
    );

    let respawned = tokio::time::timeout(
        Duration::from_mins(1),
        trio.handle.respawn_member(
            AgentIdentity::from(RECEIVER),
            crate::runtime::MemberRespawn::new(),
        ),
    )
    .await
    .expect("the respawn returns")
    .map(|receipt| receipt.identity.to_string())
    .map_err(|error| error.to_string());
    assert!(
        matches!(
            &respawned,
            Err(error) if error.contains(
                "a same-session successor keeps the member's session, which a service that \
                 keeps no durable sessions ends with its runtime"
            )
        ),
        "the respawn is refused for the service's sessions: {respawned:?}"
    );
    let session = the_receivers_current_session(&trio).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        (
            session == trio.sid_receiver,
            outcomes_shown_to_the_sender(&trio, sender_baseline).await,
            the_receiver_was_shown_the_input(&trio).await,
        ),
        (true, Vec::new(), false),
        "after the refused respawn: (the member keeps its session, what the sender was shown \
         about the message, the receiver's model saw the message)"
    );

    retire_the_receiver(&trio)
        .await
        .expect("the receiver is retired");
    let notice = message_notice();
    assert!(
        the_sender_is_shown(&trio, sender_baseline, &notice).await,
        "the sender was not shown the notice at the retirement; it was shown: {:?}",
        shown_since(&trio, &trio.sid_sender, sender_baseline).await,
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    let all_shown = shown_since(&trio, &trio.sid_sender, sender_baseline).await;
    assert_eq!(
        (
            outcomes_shown_to_the_sender(&trio, sender_baseline).await,
            all_shown
                .iter()
                .any(|text| text.contains(&envelope_id.to_string())),
            the_receiver_was_shown_the_input(&trio).await,
        ),
        // The notice is its run's provider-visible prompt and that run's one
        // runtime-authored append: the same text, each once.
        (vec![notice.clone(), notice], false, false),
        "after the retirement: (what the sender was shown about the message, the sender was \
         shown the send's id, the receiver's model saw the message)"
    );
}

/// A RESPAWN THAT KEEPS THE MEMBER'S SESSION. On a service that reports
/// durable sessions, with members whose runtimes commit to a store, a plain
/// message a member sent a peer whose run starts are held is accepted and
/// queued; the mob respawns the peer on its own session (`respawn_member`).
///
/// - The respawn is carried out: the successor is the member's next
///   incarnation on the same session. No session is retired or destroyed;
///   the old incarnation's registration is released by an unregister.
/// - That unregister ends the queued message without a run, and its pass
///   tells the sender, once, in the words a retirement gives
///   ([`message_notice`]), with no id of the send.
/// - Neither incarnation's model saw the message.
///
/// The row stops at the respawn. This fixture's service reports durable
/// sessions and keeps each session in memory, but it holds no durable
/// snapshot a wake could restore from, so the successor's wake is not run
/// here; and the branch in which the unregister keeps a queued input for
/// the successor's first wake is not reached by it.
#[tokio::test]
async fn a_message_queued_at_a_member_respawned_on_its_own_session_is_reported_once() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio_with_durable_sessions().await;
    hold_the_receivers_run_starts(&trio).await;
    let sender_baseline = baseline_of(&trio, &trio.sid_sender).await;
    let envelope_id = sent_id(
        send_to_the_receiver(&trio, Sent::Message)
            .await
            .expect("the receiver accepts the message"),
    );

    let respawned = tokio::time::timeout(
        Duration::from_mins(1),
        trio.handle.respawn_member(
            AgentIdentity::from(RECEIVER),
            crate::runtime::MemberRespawn::new(),
        ),
    )
    .await
    .expect("the respawn returns")
    .map(|receipt| receipt.identity.to_string())
    .map_err(|error| error.to_string());
    let session = format!(
        "{:?}",
        trio.handle
            .resolve_bridge_session_id(&AgentIdentity::from(RECEIVER))
            .await
    );
    let notice = message_notice();
    assert!(
        the_sender_is_shown(&trio, sender_baseline, &notice).await,
        "the sender was not shown the notice at the respawn ({respawned:?}); it was shown: {:?}",
        shown_since(&trio, &trio.sid_sender, sender_baseline).await,
    );
    tokio::time::sleep(Duration::from_millis(500)).await;

    let all_shown = shown_since(&trio, &trio.sid_sender, sender_baseline).await;
    assert_eq!(
        (
            respawned,
            session.contains(&trio.sid_receiver.to_string()),
            outcomes_shown_to_the_sender(&trio, sender_baseline).await,
            all_shown
                .iter()
                .any(|text| text.contains(&envelope_id.to_string())),
            the_receiver_was_shown_the_input(&trio).await,
        ),
        (
            Ok(RECEIVER.to_string()),
            true,
            // The notice is its run's provider-visible prompt and that run's
            // one runtime-authored append: the same text, each once.
            vec![notice.clone(), notice],
            false,
            false,
        ),
        "(the respawn's answer, the successor keeps the session, what the sender was shown about \
         the message, the sender was shown the send's id, a model of the receiver saw the \
         message)"
    );
}

/// TAKEN, THEN RESPAWNED ON ITS OWN SESSION. On a service that reports
/// durable sessions, with members whose runtimes commit to a store, a run of
/// the peer takes a plain message and stays running; the mob respawns the
/// peer on its own session with no auto-compact floor
/// (`respawn_member` with `with_compaction_floor(None)`), the step a host
/// asks for to take a maintenance floor off a member's seat. The retirement
/// the respawn starts cancels that run.
///
/// This is what a sender reads when its message started a run of a member
/// between a host's last read of that member's work and the host's respawn
/// of it: a host that respawns only a member it read as idle can still meet
/// such a run.
///
/// - The respawn is carried out, and the successor keeps the member's
///   session.
/// - The sender's model is shown one notice, with exactly the text a
///   retirement gives for a message that was taken up
///   ([`unfinished_message_notice`]), and no id of the send: the message
///   may have been processed in part, and the receiver's runtime will not
///   take it up again.
/// - It is never told that the message ended without a run or was not
///   processed.
#[tokio::test]
async fn a_message_a_run_held_at_a_same_session_respawn_is_reported_once_as_unfinished() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio_with_durable_sessions().await;
    trio.service
        .set_keep_alive_turns_complete_immediately(false);
    trio.service
        .set_cancelled_keep_alive_turns_end_cancelled(true);
    // The kept-session retirement cancels the member's exact run, which the
    // machine-owned session service applies; this fixture applies it only
    // when told to.
    trio.service.set_interrupts_exact_runs(true);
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

    let respawned = tokio::time::timeout(
        Duration::from_mins(1),
        trio.handle.respawn_member(
            AgentIdentity::from(RECEIVER),
            crate::runtime::MemberRespawn::new().with_compaction_floor(None),
        ),
    )
    .await
    .expect("the respawn returns")
    .map(|receipt| receipt.identity.to_string())
    .map_err(|error| error.to_string());
    let session = format!(
        "{:?}",
        trio.handle
            .resolve_bridge_session_id(&AgentIdentity::from(RECEIVER))
            .await
    );
    let notice = unfinished_message_notice();
    assert!(
        the_sender_is_shown(&trio, sender_baseline, &notice).await,
        "the sender was not shown the notice at the respawn ({respawned:?}); it was shown: {:?}",
        shown_since(&trio, &trio.sid_sender, sender_baseline).await,
    );
    tokio::time::sleep(Duration::from_millis(500)).await;

    let all_shown = shown_since(&trio, &trio.sid_sender, sender_baseline).await;
    assert_eq!(
        (
            respawned,
            session.contains(&trio.sid_receiver.to_string()),
            outcomes_shown_to_the_sender(&trio, sender_baseline).await,
            all_shown.iter().any(|text| {
                text.contains("without a run")
                    || text.contains("did not process it")
                    || text.contains(&envelope_id.to_string())
            }),
        ),
        (
            Ok(RECEIVER.to_string()),
            true,
            // The notice is its run's provider-visible prompt and that run's
            // one runtime-authored append: the same text, each once.
            vec![notice.clone(), notice],
            false,
        ),
        "(the respawn's answer, the successor keeps the session, what the sender was shown about \
         the message, whether the sender was told that nothing ran or was shown the send's id)"
    );
}
