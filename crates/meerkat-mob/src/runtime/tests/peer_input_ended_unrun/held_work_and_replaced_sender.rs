//! The behaviours of the outcome that need a real sender and a receiver
//! whose run holds work: real members of a mob, real comms between their
//! sessions in the queue lane, the real runtime under each.
//!
//! - A run of the receiver holds one message and a second is accepted
//!   behind it that no run can take; the mob retires the receiver. The
//!   second message's sender is told that it ended without a run, and the
//!   first is reported as unfinished: each its own disposition, each once.
//! - The same two messages and an ordinary interrupt in place of the
//!   retirement. The receiver's session lives on: nothing is reported for
//!   the message it can still take, its next run takes it, and the receiver
//!   can still send to the sender.
//! - The sender is replaced (the mob respawns it) while its message waits at
//!   the receiver; the receiver is then retired. The replacement is shown
//!   nothing of a message its predecessor sent.
//!
//! The rig's turn is a turn of the test session service: it commits no
//! round. So an input that a committed round had applied before the
//! interrupt, and that the session can still answer, is not driven here;
//! the runtime crate's rows hold that case
//! (`an_applied_request_whose_run_is_cancelled_can_still_be_replied_to`).

use super::*;

/// From here a turn of a member runs until it is cancelled, and a cancelled
/// turn ends as cancelled.
async fn turns_run_until_cancelled(trio: &Trio) {
    trio.service
        .set_keep_alive_turns_complete_immediately(false);
    trio.service
        .set_cancelled_keep_alive_turns_end_cancelled(true);
    trio.service
        .reset_keep_alive_notifier(&trio.sid_receiver)
        .await;
}

/// Wait until the receiver's runtime has counted `attempts` for the message.
async fn the_receiver_counts(trio: &Trio, envelope_id: uuid::Uuid, attempts: u32) -> bool {
    tokio::time::timeout(STEP, async {
        while attempts_at_the_receiver(trio, envelope_id).await != Some(attempts) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok()
}

/// How often the sender was shown each notice since `baseline`, counted by
/// the runtime-authored appends of its session: (unfinished, without a run).
async fn the_senders_reports(trio: &Trio, baseline: (usize, usize)) -> (usize, usize) {
    let unfinished = unfinished_message_notice();
    let unrun = message_notice();
    let appends: Vec<String> = trio
        .service
        .applied_runtime_system_appends(&trio.sid_sender)
        .await
        .iter()
        .skip(baseline.1)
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
}

/// The rig's knob that keeps a turn running is global, so a turn of the
/// sender for a notice is held as the receiver's turns were. From here turns
/// complete again, and a held turn of one of `sessions` is released as
/// completed, not as cancelled, until the sender was shown `reports`
/// reports or the bound is reached. Returns whether it was shown them.
async fn held_turns_are_released_until(
    trio: &Trio,
    baseline: (usize, usize),
    sessions: &[&SessionId],
    reports: usize,
) -> bool {
    trio.service
        .set_cancelled_keep_alive_turns_end_cancelled(false);
    trio.service.set_keep_alive_turns_complete_immediately(true);
    let shown = tokio::time::timeout(STEP, async {
        loop {
            let (unfinished, unrun) = the_senders_reports(trio, baseline).await;
            if unfinished + unrun >= reports {
                break;
            }
            for session_id in sessions {
                let _ = SessionService::interrupt(&*trio.service, session_id).await;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .is_ok();
    tokio::time::sleep(Duration::from_millis(500)).await;
    shown
}

/// A session's inputs as its runtime lists them, without content: the ones
/// that wait, the ones a run holds, and how each of the last ended ones
/// ended.
async fn inputs_of(trio: &Trio, session_id: &SessionId) -> String {
    let read = <meerkat_runtime::MeerkatMachine as meerkat_runtime::SessionServiceRuntimeExt>::list_session_inputs(
        &trio.service.runtime_adapter,
        session_id,
        meerkat_runtime::session_inputs::SESSION_INPUTS_ENDED_TAIL_DEFAULT,
    )
    .await;
    match read {
        Ok(read) => {
            let standing = |rows: &[meerkat_runtime::session_inputs::SessionInputRow]| {
                rows.iter()
                    .map(|row| {
                        format!(
                            "({:?}, {} attempt(s), from a peer: {})",
                            row.phase,
                            row.attempt_count,
                            row.origin_peer_id().is_some()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!(
                "{} waiting [{}], {} a run holds [{}], the last ended [{}]",
                read.waiting.len(),
                standing(&read.waiting),
                read.running.len(),
                standing(&read.running),
                read.ended_tail
                    .iter()
                    .map(|row| format!(
                        "({:?}, {} attempt(s))",
                        row.terminal_outcome, row.attempt_count
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        Err(error) => format!("not readable ({error})"),
    }
}

/// The facts a missing report for one of the two messages is judged by,
/// late or lost: read from the receiver's machine, the sender's trust and
/// the sender's runtime, with no hold and no wait of their own.
struct AnswerFacts<'a> {
    trio: &'a Trio,
    receiver: Arc<dyn meerkat_core::handles::PeerInteractionHandle>,
    sender: Arc<dyn meerkat_core::handles::PeerInteractionHandle>,
    receiver_peer: meerkat_core::comms::PeerId,
    held: meerkat_core::PeerCorrelationId,
    behind: meerkat_core::PeerCorrelationId,
    baseline: (usize, usize),
}

impl<'a> AnswerFacts<'a> {
    /// Taken before the retirement: the row reads the receiver's machine
    /// after the member is gone, through the handle kept here.
    async fn of(
        trio: &'a Trio,
        held: uuid::Uuid,
        behind: uuid::Uuid,
        baseline: (usize, usize),
    ) -> Self {
        let receiver_comms = trio
            .service
            .real_comms(&trio.sid_receiver)
            .await
            .expect("the receiver's comms");
        Self {
            trio,
            receiver: CoreCommsRuntime::peer_interaction_handle(&*receiver_comms)
                .expect("the receiver's peer interaction handle"),
            sender: CoreCommsRuntime::peer_interaction_handle(&*trio.sender_comms)
                .expect("the sender's peer interaction handle"),
            receiver_peer: receiver_comms.public_key().to_peer_id(),
            held: meerkat_core::PeerCorrelationId::from_uuid(held),
            behind: meerkat_core::PeerCorrelationId::from_uuid(behind),
            baseline,
        }
    }

    /// What stands now. For each message, at the receiver's machine:
    /// whether its input is still on record as not ended, and whether its
    /// answer is owed and unclaimed. An input that ended and whose answer
    /// was claimed reads `false, false`, and that alone does not say the
    /// answer went out: the one that claimed it sent it, is sending it, or
    /// was refused by the wire, and a refused send is not repeated.
    async fn read(&self) -> String {
        let at_the_receiver = |corr_id| {
            format!(
                "(its input has not ended: {}, its answer is owed and unclaimed: {})",
                self.receiver.inbound_message_sender(corr_id).is_some(),
                self.receiver.end_answer_owed(corr_id).is_some()
            )
        };
        format!(
            "at the receiver the held message {}, the message behind it {}; the sender trusts \
             the receiver: {}; the sender's reports (unfinished, without a run): {:?}; the \
             sender's inputs: {}",
            at_the_receiver(self.held),
            at_the_receiver(self.behind),
            self.trio
                .sender_comms
                .trusted_peers_shared()
                .contains(&self.receiver_peer),
            the_senders_reports(self.trio, self.baseline).await,
            inputs_of(self.trio, &self.trio.sid_sender).await
        )
    }

    /// Asked of the sender's machine at a red and only then, because the
    /// asking ends the record it finds: does the machine still hold each
    /// send on record, waiting for the receiver's answer? It ends a send's
    /// record when the receiver's answer for it arrives, so a record that
    /// still stands says no answer for that send reached the sender's
    /// machine. The machine keeps hundreds of sends on record and the row
    /// makes two, so a record that is gone ended with its answer: the answer
    /// reached the sender's machine. That is not yet a report: the record
    /// ends before the notice is admitted to the sender's runtime, and a
    /// notice whose admission fails is lost there. The sender's inputs in
    /// the failure text say which: a notice that waits or that a run holds
    /// is late.
    fn the_senders_records(&self) -> String {
        let record_of = |corr_id| match self
            .sender
            .message_end_answer_arrived(corr_id, self.receiver_peer)
        {
            Ok(()) => "still stood: no answer for it had reached the sender's machine".to_string(),
            Err(error) => format!("was gone ({error}): an answer for it had arrived"),
        };
        format!(
            "the sender's record of the held message {}; of the message behind it {}",
            record_of(self.held),
            record_of(self.behind)
        )
    }
}

/// The session of a member's current incarnation.
async fn current_session_of(trio: &Trio, identity: &str) -> SessionId {
    trio.handle
        .member(&AgentIdentity::from(identity))
        .await
        .expect("the member's handle")
        .status()
        .await
        .expect("the member's status")
        .current_bridge_session_id()
        .cloned()
        .expect("the member's current session")
}

/// HELD WORK, ANOTHER MESSAGE BEHIND IT, A TERMINAL TEARDOWN. A run of the
/// receiver holds the sender's first message. The receiver's run starts are
/// then held, so the second message of the same sender is accepted and
/// waits behind the first with no attempt counted, and no run can take it.
/// The mob retires the receiver.
///
/// - The second message is reported as ended without a run, with exactly
///   the text of [`message_notice`]: no run took it.
/// - The first is reported as unfinished, never as ended without a run.
/// - Each is reported once, nothing names an id of a send, and the
///   bystander, wired to both, is shown nothing of either.
///
/// A missing report prints what tells a late one from a lost one
/// ([`AnswerFacts`]): what the receiver's machine held of each message when
/// the retirement returned and at the end of the wait, whether the sender
/// still trusted the receiver, what the sender's runtime held, and whether
/// the sender's machine had been given an answer for each send.
#[tokio::test]
async fn a_message_accepted_behind_held_work_that_no_run_takes_is_reported_as_ended_without_a_run()
{
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    turns_run_until_cancelled(&trio).await;
    let sender_baseline = baseline_of(&trio, &trio.sid_sender).await;
    let bystander_baseline = baseline_of(&trio, &trio.sid_bystander).await;
    let held = sent_id(
        send_to_the_receiver(&trio, Sent::Message)
            .await
            .expect("the receiver accepts the first message"),
    );
    assert!(
        the_receiver_counts(&trio, held, 1).await,
        "a run of the receiver took the first message"
    );
    hold_the_receivers_run_starts(&trio).await;
    let behind = sent_id(
        send_to_the_receiver(&trio, Sent::Message)
            .await
            .expect("the receiver accepts the second message"),
    );
    assert!(
        the_receiver_counts(&trio, behind, 0).await,
        "the second message waits in the receiver's queue with no attempt counted"
    );
    let facts = AnswerFacts::of(&trio, held, behind, sender_baseline).await;

    let retirement_began = tokio::time::Instant::now();
    retire_the_receiver(&trio)
        .await
        .expect("the receiver is retired");
    let retired_in = retirement_began.elapsed();
    let when_the_retirement_returned = facts.read().await;

    let reported =
        held_turns_are_released_until(&trio, sender_baseline, &[&trio.sid_sender], 2).await;
    let reports = the_senders_reports(&trio, sender_baseline).await;
    let shown = shown_since(&trio, &trio.sid_sender, sender_baseline)
        .await
        .join("\n");
    let at_the_end = facts.read().await;
    assert_eq!(
        (reported, reports),
        (true, (1, 1)),
        "(both reports reached the sender, (the unfinished notice, the without-a-run notice)): \
         the held message is reported unfinished and the one no run took as ended without a \
         run, each once; everything the sender was shown: {shown}\nWHEN THE RETIREMENT \
         RETURNED (after {retired_in:?}): {when_the_retirement_returned}\nAT THE END OF THE \
         WAIT: {at_the_end}\nTHE SENDER'S RECORDS, asked now: {}",
        facts.the_senders_records()
    );
    assert!(
        !shown.contains(&held.to_string()) && !shown.contains(&behind.to_string()),
        "nothing the sender was shown names an id of a send: {shown}"
    );
    let bystander = shown_since(&trio, &trio.sid_bystander, bystander_baseline).await;
    assert!(
        bystander
            .iter()
            .all(|text| !mentions_the_outcome(text) && !text.contains(BODY)),
        "the bystander is shown nothing of either: {bystander:?}"
    );
}

/// HELD WORK, ANOTHER MESSAGE BEHIND IT, AN ORDINARY INTERRUPT. A run of the
/// receiver holds the sender's first message and a second waits behind it.
/// The receiver's turn is interrupted, as a host or an operator interrupts
/// one. Nothing is torn down: the session lives on.
///
/// - Nothing is reported for the second message. The session can still act
///   on it, and its next run takes it.
/// - The receiver can still send to the sender over the wire the two share.
/// - The first message is the one the interrupted run held. The rig's turn
///   committed no round, so the session holds nothing of that message and
///   can no longer act on it: it is reported as unfinished, once, and never
///   as ended without a run.
#[tokio::test]
async fn an_ordinary_interrupt_reports_nothing_for_a_message_the_session_can_still_take() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    turns_run_until_cancelled(&trio).await;
    let sender_baseline = baseline_of(&trio, &trio.sid_sender).await;
    let held = sent_id(
        send_to_the_receiver(&trio, Sent::Message)
            .await
            .expect("the receiver accepts the first message"),
    );
    assert!(
        the_receiver_counts(&trio, held, 1).await,
        "a run of the receiver took the first message"
    );
    let behind = sent_id(
        send_to_the_receiver(&trio, Sent::Message)
            .await
            .expect("the receiver accepts the second message"),
    );
    assert!(
        the_receiver_counts(&trio, behind, 0).await,
        "the second message waits in the receiver's queue with no attempt counted"
    );

    SessionService::interrupt(&*trio.service, &trio.sid_receiver)
        .await
        .expect("the receiver's turn is interrupted");

    assert!(
        the_receiver_counts(&trio, behind, 1).await,
        "the receiver's next run took the second message"
    );
    assert_eq!(
        current_session_of(&trio, RECEIVER).await,
        trio.sid_receiver,
        "the receiver's session lives on"
    );
    let receiver_comms = trio
        .service
        .real_comms(&trio.sid_receiver)
        .await
        .expect("the receiver's comms");
    let to_sender = test_peer_route(&*receiver_comms, &test_comms_name("lead", SENDER)).await;
    let replied = tokio::time::timeout(
        STEP,
        CoreCommsRuntime::send(
            &*receiver_comms,
            CommsCommand::PeerMessage {
                objective_id: None,
                content_taint: None,
                to: to_sender,
                body: "the receiver is still here".to_string(),
                blocks: None,
                handling_mode: HandlingMode::Queue,
                in_reply_to: None,
            },
        ),
    )
    .await
    .expect("the receiver's send returns");
    assert!(
        matches!(replied, Ok(SendReceipt::PeerMessageSent { .. })),
        "the receiver can still send to the sender: {replied:?}"
    );

    let reported = held_turns_are_released_until(
        &trio,
        sender_baseline,
        &[&trio.sid_sender, &trio.sid_receiver],
        1,
    )
    .await;
    let reports = the_senders_reports(&trio, sender_baseline).await;
    let shown = shown_since(&trio, &trio.sid_sender, sender_baseline)
        .await
        .join("\n");
    assert_eq!(
        (reported, reports),
        (true, (1, 0)),
        "(a report reached the sender, (the unfinished notice, the without-a-run notice)): \
         the message the interrupted run held is reported unfinished once, and nothing is \
         reported for the one the session could still take; everything the sender was \
         shown: {shown}"
    );
    assert!(
        !shown.contains("without a run") && !shown.contains("did not process it"),
        "the sender is never told that a message ended without a run: {shown}"
    );
}

/// A REPLACEMENT OF THE SENDER. A member sends a wired peer a plain message
/// while that peer's run starts are held, so the message is accepted and
/// queued. The mob then respawns the sender: its successor is another
/// session. The mob retires the receiver, which ends the queued message
/// without a run.
///
/// - The replacement is shown nothing of it: no notice, no outcome, no
///   text of the message, no id of the send.
/// - Nobody else is told either: the bystander, wired to both, is shown
///   nothing of it.
#[tokio::test]
async fn a_replacement_of_the_sender_is_shown_nothing_of_a_message_its_predecessor_sent() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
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

    tokio::time::timeout(
        Duration::from_mins(1),
        trio.handle.respawn(AgentIdentity::from(SENDER), None),
    )
    .await
    .expect("the respawn returns")
    .expect("the sender is respawned");
    let replacement = current_session_of(&trio, SENDER).await;
    assert_ne!(
        replacement, trio.sid_sender,
        "the replacement has a session of its own"
    );

    retire_the_receiver(&trio)
        .await
        .expect("the receiver is retired");
    tokio::time::sleep(Duration::from_secs(1)).await;

    let shown = shown_since(&trio, &replacement, (0, 0)).await;
    assert!(
        shown.iter().all(|text| {
            !mentions_the_outcome(text)
                && !text.contains(BODY)
                && !text.contains(&envelope_id.to_string())
        }),
        "the replacement is shown nothing of the message its predecessor sent: {shown:?}"
    );
    let bystander = shown_since(&trio, &trio.sid_bystander, bystander_baseline).await;
    assert!(
        bystander
            .iter()
            .all(|text| !mentions_the_outcome(text) && !text.contains(BODY)),
        "the bystander is shown nothing of it: {bystander:?}"
    );
}
