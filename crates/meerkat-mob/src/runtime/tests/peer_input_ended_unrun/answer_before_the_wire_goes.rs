//! The answer for a message a retirement ended leaves before the retirement
//! takes the wire away.
//!
//! A mob's retirement of a member first ends what the member's runtime holds
//! queued, by the exact cancel of each queued input, and some stages later
//! removes the member from its wired peers' trust. A frame from a sender the
//! addressee no longer trusts is dropped at the addressee's inbox. The answer
//! for an ended input is claimed before it is sent and never sent twice, so
//! an answer that is claimed while the wire stands and sent after the trust
//! is gone reaches nobody, for good.
//!
//! The rows hold the answer between its claim and its send
//! (`meerkat_runtime::handles::end_answer_claim_hold`) and read what the
//! retirement does meanwhile. The exact cancel sends what it made owed
//! before it resolves the input's waiter, and the retirement waits for that
//! cancel: while the claimed answer is unsent the retirement does not go on,
//! so it has not taken the wire away, and once the hold is let go the sender
//! is told, once. Before the cancel sent it, the only sender was the
//! input's completion bridge, a task the retirement does not wait for: the
//! retirement returned with the answer claimed and unsent, and the sender
//! was told nothing.
//!
//! The answer's send runs in work the runtime owns and is not cut at the
//! bound of a pass, and the retirement waits for the session's sends in
//! flight, for a bound of its own (a third of a retire's budget), once, in
//! the quiesce that follows the detach of the member's ingress: the
//! retirement quiesces the runtime, detaches the ingress, quiesces again for
//! what the member accepted in between, and waits there.
//! Two rows hold the claim for longer than the bound of a pass. At a
//! retirement the retirement waits and the answer arrives; with that wait
//! taken out the row fails, the retirement returns with the answer claimed
//! and unsent and the sender is shown nothing. At a plain cancel on a
//! session that lives on, the cancel answers at the bound of its pass while
//! the claim is still held, and the answer arrives. The cut of a send
//! itself shows only where the transport is parked, not the claiming
//! thread: those rows are the runtime's.
//!
//! One row holds the claim for longer than a retire's whole budget, as an
//! in-process peer whose queue is full and never drained holds a response:
//! the retirement waits its whole bound once and completes inside the same
//! retire, and the answer, no longer owed, meets a peer that drops it. A
//! retirement that settled stuck and is taken up again quiesces three times
//! and waits once, and a source row pins the wait's one call. A message
//! the member accepts between the retirement's first cancels and the detach
//! of its ingress is ended by the quiesce after the detach, and its sender
//! is told while it still trusts the member. A last row lets
//! three queued messages outlast a retire's budget: the retire answers that
//! the retirement is in progress, the retirement runs on to its end without
//! another retire, and no answer is lost.

use super::*;

/// How long a row gives a retirement to return while the answer stands
/// claimed and unsent, before it reads that it did not.
const HELD: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy)]
enum Retirement {
    /// `retire`.
    Retire,
    /// `respawn`, which retires the member and seats a successor on a new
    /// session.
    RespawnOnANewSession,
}

/// What a retirement left whose answer was held between its claim and its
/// send: (the retirement returned while the answer stood claimed and unsent,
/// the answer still read as owed at the receiver once it was claimed, the
/// retirement's answer, what the sender was shown about the message after
/// the hold was let go).
type Left = (bool, bool, Result<(), String>, Vec<String>);

async fn retirement_with_the_answer_held_between_claim_and_send(retirement: Retirement) -> Left {
    retirement_with_the_answer_held_for(retirement, HELD).await
}

async fn retirement_with_the_answer_held_for(retirement: Retirement, held_for: Duration) -> Left {
    retirement_with_the_answer_held_for_and_its_waits(retirement, held_for)
        .await
        .0
}

/// The same, with how many times the retirement waited its whole named bound
/// for the answer's send in flight and went on.
async fn retirement_with_the_answer_held_for_and_its_waits(
    retirement: Retirement,
    held_for: Duration,
) -> (Left, usize) {
    retirement_with_the_answer_held_at(retirement, MessageAt::Queued, held_for).await
}

/// Where the sender's message stands at the receiver when it is ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MessageAt {
    /// Queued behind held run starts: the retirement's exact cancel ends it.
    Queued,
    /// Held by a run of the receiver: the retirement cancels that run, and
    /// the run's terminal ends the message.
    HeldByARun,
    /// Queued, and recalled just before the retirement: the recall ends it.
    RecalledBeforeTheRetirement,
}

/// A retirement of the receiver whose answer for the sender's message is
/// held between its claim and its send, for a message that stands at the
/// receiver as `message_at` says.
async fn retirement_with_the_answer_held_at(
    retirement: Retirement,
    message_at: MessageAt,
    held_for: Duration,
) -> (Left, usize) {
    let trio = wired_trio().await;
    match message_at {
        MessageAt::Queued | MessageAt::RecalledBeforeTheRetirement => {
            hold_the_receivers_run_starts(&trio).await;
        }
        MessageAt::HeldByARun => turns_of_the_receiver_run_until_cancelled(&trio).await,
    }
    let sender_baseline = baseline_of(&trio, &trio.sid_sender).await;
    let envelope_id = sent_id(
        send_to_the_receiver(&trio, Sent::Message)
            .await
            .expect("the receiver accepts the message"),
    );
    if message_at == MessageAt::HeldByARun {
        tokio::time::timeout(STEP, async {
            while attempts_at_the_receiver(&trio, envelope_id).await != Some(1) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("a run of the receiver took the message");
    }
    let corr_id = meerkat_core::PeerCorrelationId::from_uuid(envelope_id);
    let receiver_comms = trio
        .service
        .real_comms(&trio.sid_receiver)
        .await
        .expect("the receiver's comms");
    let receiver_handle = CoreCommsRuntime::peer_interaction_handle(&*receiver_comms)
        .expect("the receiver's peer interaction handle");

    let held = meerkat_runtime::handles::end_answer_claim_hold::hold(corr_id);
    if message_at == MessageAt::RecalledBeforeTheRetirement {
        let queued = the_receivers_one_waiting_input(&trio).await;
        trio.service
            .runtime_adapter
            .recall_queued_input(&trio.sid_receiver, &queued)
            .await
            .expect("the recall answers")
            .expect("the recall met the queued message");
        tokio::time::timeout(STEP, held.reached())
            .await
            .expect("the recalled message's answer is claimed");
    }
    let mut retiring = tokio::spawn({
        let handle = trio.handle.clone();
        async move {
            match retirement {
                Retirement::Retire => handle
                    .retire(AgentIdentity::from(RECEIVER))
                    .await
                    .map_err(|error| error.to_string()),
                Retirement::RespawnOnANewSession => handle
                    .respawn(AgentIdentity::from(RECEIVER), None)
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string()),
            }
        }
    });
    if message_at != MessageAt::RecalledBeforeTheRetirement {
        tokio::time::timeout(STEP, held.reached())
            .await
            .expect("the retirement's end of the message has its answer claimed");
    }
    let owed_once_claimed = receiver_handle.end_answer_owed(corr_id).is_some();

    // The answer stands claimed and unsent: does the retirement go on to its
    // end, past the removal of the receiver from the sender's trust?
    let returned_while_held = tokio::time::timeout(held_for, &mut retiring).await;
    held.release();
    let (returned_while_held, retired) = match returned_while_held {
        Ok(retired) => (true, retired.expect("the retirement's task is not dropped")),
        Err(_) => (
            false,
            tokio::time::timeout(Duration::from_mins(1), retiring)
                .await
                .expect("the retirement returns once the answer is sent")
                .expect("the retirement's task is not dropped"),
        ),
    };

    let notice = match message_at {
        MessageAt::HeldByARun => unfinished_message_notice(),
        MessageAt::Queued | MessageAt::RecalledBeforeTheRetirement => message_notice(),
    };
    let _ = the_sender_is_shown(&trio, sender_baseline, &notice).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let shown = shown_since(&trio, &trio.sid_sender, sender_baseline)
        .await
        .into_iter()
        .filter(|text| mentions_the_outcome(text))
        .collect();
    let waits =
        crate::runtime::actor::retirement_stage_test_hooks::owed_answer_send_waits_at_their_bound(
            &trio.sid_receiver,
        );
    (
        (returned_while_held, owed_once_claimed, retired, shown),
        waits,
    )
}

/// From here a turn of the receiver runs until it is cancelled, and a
/// cancelled turn ends as cancelled: a run takes what the receiver is sent
/// and holds it.
async fn turns_of_the_receiver_run_until_cancelled(trio: &Trio) {
    trio.service
        .set_keep_alive_turns_complete_immediately(false);
    trio.service
        .set_cancelled_keep_alive_turns_end_cancelled(true);
    trio.service
        .reset_keep_alive_notifier(&trio.sid_receiver)
        .await;
}

/// The one input that waits at the receiver, by its runtime's own list.
async fn the_receivers_one_waiting_input(trio: &Trio) -> meerkat_core::lifecycle::InputId {
    let waiting = <meerkat_runtime::MeerkatMachine as meerkat_runtime::SessionServiceRuntimeExt>::list_session_inputs(
        &trio.service.runtime_adapter,
        &trio.sid_receiver,
        0,
    )
    .await
    .expect("the receiver's inputs are listed")
    .waiting;
    assert_eq!(
        waiting.len(),
        1,
        "one input waits at the receiver: {waiting:?}"
    );
    waiting[0].input_id.clone()
}

/// What a retirement leaves once it has waited for the held answer: the
/// sender is told once, in the words of `notice`.
fn told_once_in_the_words_of(notice: String) -> Left {
    // The notice is its run's provider-visible prompt and that run's one
    // runtime-authored append: the same text, each once.
    (false, false, Ok(()), vec![notice.clone(), notice])
}

/// The retirement waits for the answer it made owed; the sender is told
/// once, in the words a retirement gives.
fn told_once_after_the_hold() -> Left {
    let notice = message_notice();
    // The notice is its run's provider-visible prompt and that run's one
    // runtime-authored append: the same text, each once.
    (false, false, Ok(()), vec![notice.clone(), notice])
}

/// A RETIREMENT WHOSE ANSWER IS HELD BETWEEN ITS CLAIM AND ITS SEND. A plain
/// message a member sent a peer whose run starts are held is accepted and
/// queued; the mob retires the peer, and the answer for the message is held
/// right after its claim.
///
/// - The retirement does not return while the answer stands claimed and
///   unsent: it has not gone on to remove the receiver from the sender's
///   trust.
/// - The claimed answer no longer reads as owed: nothing else sends it.
/// - Once the hold is let go the retirement returns, and the sender's model
///   is shown the one notice a retirement gives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retirement_does_not_take_the_wire_away_while_its_answer_is_claimed_and_unsent() {
    let _serial = lock_real_comms_tests();
    assert_eq!(
        retirement_with_the_answer_held_between_claim_and_send(Retirement::Retire).await,
        told_once_after_the_hold(),
        "(the retirement returned while the answer stood claimed and unsent, the answer still \
         read as owed once claimed, the retirement's answer, what the sender was shown about \
         the message)"
    );
}

/// The same for a respawn that seats the successor on a new session: its
/// retirement of the old incarnation waits for the answer it made owed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_respawn_does_not_take_the_wire_away_while_its_answer_is_claimed_and_unsent() {
    let _serial = lock_real_comms_tests();
    assert_eq!(
        retirement_with_the_answer_held_between_claim_and_send(Retirement::RespawnOnANewSession)
            .await,
        told_once_after_the_hold(),
        "(the respawn returned while the answer stood claimed and unsent, the answer still read \
         as owed once claimed, the respawn's answer, what the sender was shown about the message)"
    );
}

/// How long a row holds a claimed answer to outlast the bound of a pass
/// (5 seconds) while it stays under the bound of its transport.
const HELD_PAST_THE_PASS_BOUND: Duration = Duration::from_millis(6_500);

/// A RETIREMENT WHOSE CLAIMED ANSWER OUTLASTS THE BOUND OF A PASS. The same
/// retirement, with the answer held between its claim and its send for
/// longer than a pass waits.
///
/// - The send is not cut at the bound of the pass: once the hold is let go
///   the sender's model is shown the one notice.
/// - The retirement does not return while the answer stands claimed and
///   unsent: it waits for the send in flight before it takes the wire away,
///   so the sender still accepts the receiver's frame when the send ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retirement_waits_for_a_claimed_answer_whose_send_outlasts_the_bound_of_a_pass() {
    let _serial = lock_real_comms_tests();
    assert_eq!(
        retirement_with_the_answer_held_for(Retirement::Retire, HELD_PAST_THE_PASS_BOUND).await,
        told_once_after_the_hold(),
        "(the retirement returned while the answer stood claimed and unsent, the answer still \
         read as owed once claimed, the retirement's answer, what the sender was shown about \
         the message)"
    );
}

/// AN EXACT CANCEL ON A SESSION THAT LIVES ON, WITH ITS ANSWER HELD PAST THE
/// BOUND OF A PASS. A plain message is queued at a peer whose run starts are
/// held; the host cancels exactly that input, and nothing is retired. The
/// answer is held between its claim and its send for longer than a pass
/// waits.
///
/// - The cancel answers its caller, as settled.
/// - The send is not cut at the bound of the pass: once the hold is let go
///   the sender's model is shown the one notice, with the wire standing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_exact_cancel_does_not_cut_a_claimed_answer_at_the_bound_of_a_pass() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
    let sender_baseline = baseline_of(&trio, &trio.sid_sender).await;
    let envelope_id = sent_id(
        send_to_the_receiver(&trio, Sent::Message)
            .await
            .expect("the receiver accepts the message"),
    );
    let corr_id = meerkat_core::PeerCorrelationId::from_uuid(envelope_id);
    let sender = trio.sender_comms.public_key().to_peer_id();
    let key = format!("peer-ingress:{sender}:{envelope_id}");
    let input_id = tokio::time::timeout(STEP, async {
        loop {
            if let Ok(Some(stored)) =
                <meerkat_runtime::MeerkatMachine as meerkat_runtime::SessionServiceRuntimeExt>::input_state_by_idempotency_key(
                    &trio.service.runtime_adapter,
                    &trio.sid_receiver,
                    &key,
                )
                .await
            {
                break stored.state.input_id.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the receiver holds the message as an input");

    let held = meerkat_runtime::handles::end_answer_claim_hold::hold(corr_id);
    let cancelling = tokio::spawn({
        let adapter = trio.service.runtime_adapter.clone();
        let session_id = trio.sid_receiver.clone();
        async move {
            adapter
                .cancel_input_if_present(&session_id, &input_id, "the row cancels the message")
                .await
                .map_err(|error| error.to_string())
        }
    });
    tokio::time::timeout(STEP, held.reached())
        .await
        .expect("the cancel's end of the queued message has its answer claimed");
    tokio::time::sleep(HELD_PAST_THE_PASS_BOUND).await;
    // The cancel answered its caller at the bound of its pass, while the
    // claimed answer was still held: its send is not the cancel's to end.
    let answered_while_held = cancelling.is_finished();
    held.release();
    let cancelled = tokio::time::timeout(Duration::from_mins(1), cancelling)
        .await
        .expect("the cancel answers")
        .expect("the cancel's task is not dropped");

    let notice = message_notice();
    let _ = the_sender_is_shown(&trio, sender_baseline, &notice).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let shown: Vec<String> = shown_since(&trio, &trio.sid_sender, sender_baseline)
        .await
        .into_iter()
        .filter(|text| mentions_the_outcome(text))
        .collect();
    assert_eq!(
        (answered_while_held, cancelled, shown),
        // The notice is its run's provider-visible prompt and that run's one
        // runtime-authored append: the same text, each once.
        (true, Ok(true), vec![notice.clone(), notice]),
        "(the cancel had answered while its claimed answer was still held, the cancel's answer, \
         what the sender was shown about the message)"
    );
}

/// How long the last row of this file holds each claimed answer: under the
/// bound of a pass, and long enough that three in a row outlast a
/// retirement's budget (10 seconds in this build).
const HELD_UNDER_THE_PASS_BOUND: Duration = Duration::from_millis(4_500);

/// Longer than a retirement's whole budget (10 seconds in this build).
const HELD_PAST_THE_RETIREMENT_BUDGET: Duration = Duration::from_secs(12);

/// A RETIREMENT WHOSE CLAIMED ANSWER'S SEND NEVER ENDS IN ITS BUDGET. The
/// answer is held between its claim and its send for longer than the
/// retirement's whole budget, as a response is held by an in-process peer
/// whose queue is full and never drained.
///
/// - The retirement completes at its first try: it waits for the send in
///   flight for its whole named bound, once, and then goes on, and what
///   follows the wait ends inside the same retire.
/// - The claimed answer is no longer owed, and nothing sends it again.
/// - The retirement removed the receiver from the sender's trust under the
///   send: the answer met a peer that drops it, and the sender is shown
///   nothing. This is the case that is left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retirement_completes_when_a_claimed_answers_send_outlasts_its_budget() {
    let _serial = lock_real_comms_tests();
    assert_eq!(
        retirement_with_the_answer_held_for_and_its_waits(
            Retirement::Retire,
            HELD_PAST_THE_RETIREMENT_BUDGET
        )
        .await,
        ((true, false, Ok(()), Vec::new()), 1),
        "((the retirement returned while the answer stood claimed and unsent, the answer still \
         read as owed once claimed, the retirement's answer, what the sender was shown about \
         the message), how many times the retirement waited its whole named bound for the \
         send in flight)"
    );
}

/// A RETIREMENT THAT IS TAKEN UP AGAIN WAITS ITS NAMED BOUND ONCE. A
/// retirement whose start is durable and that settled stuck is driven again:
/// it quiesces the member's runtime before its admission, again before the
/// detach, and once more after it. The row makes the first retirement stuck at its session
/// archive, with the answer held between its claim and its send throughout,
/// and drives it again while the send is still in flight.
///
/// - The first retirement waited its whole named bound once and settled
///   stuck.
/// - The retirement that is taken up again waits its whole named bound once,
///   in the quiesce after the detach, and completes. With the wait in
///   more than one of its quiesces it waited more than once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retirement_taken_up_again_waits_for_a_send_in_flight_once() {
    use crate::runtime::actor::retirement_stage_test_hooks as stages;

    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
    let envelope_id = sent_id(
        send_to_the_receiver(&trio, Sent::Message)
            .await
            .expect("the receiver accepts the message"),
    );
    let held = meerkat_runtime::handles::end_answer_claim_hold::hold(
        meerkat_core::PeerCorrelationId::from_uuid(envelope_id),
    );
    let receiver = AgentIdentity::from(RECEIVER);
    stages::fail_next_session_archive(&trio.sid_receiver);

    // Its answer may be "stuck" or, where the stages before the archive
    // took the caller's whole budget, "in progress": the settlement says
    // which end the retirement itself reached.
    let _ = trio.handle.retire(receiver.clone()).await;
    let first = tokio::time::timeout(Duration::from_mins(1), async {
        trio.handle
            .retirement_settlement(&receiver)
            .expect("the retirement published a settlement")
            .settled()
            .await
    })
    .await
    .expect("the first retirement settles");
    let first_settled_stuck = matches!(
        first,
        Some(crate::runtime::RetirementSettlement::Stuck { .. })
    );
    let waits_of_the_first = stages::owed_answer_send_waits_at_their_bound(&trio.sid_receiver);

    // The claimed answer is still held: its send is still in flight.
    let again = tokio::time::timeout(
        Duration::from_mins(1),
        trio.handle.redrive_retirement(receiver.clone()),
    )
    .await
    .expect("the retirement that is taken up again answers")
    .map_err(|error| error.to_string());
    let waits_of_both = stages::owed_answer_send_waits_at_their_bound(&trio.sid_receiver);
    held.release();

    assert_eq!(
        (
            first_settled_stuck,
            waits_of_the_first,
            again,
            waits_of_both.saturating_sub(waits_of_the_first),
        ),
        (true, 1, Ok(()), 1),
        "(the first retirement settled stuck: {first:?}, how many times it waited its whole \
         named bound, the answer of the retirement that was taken up again, how many times \
         that one waited its whole named bound)"
    );
}

/// THE WAIT HAS ONE CALL, IN THE QUIESCE AFTER THE DETACH, AND SO HAS THE
/// SEND OF WHAT IS STILL OWED. The row reads the two source files: the file
/// of the retirement's stages holds the wait and calls it once, where the
/// quiesce is the one after the ingress detach; the file of the shared
/// quiesce function, which the path that ends a session also calls, holds
/// neither the wait nor a call of the runtime's wait under it.
///
/// The runtime's send of what a session still owes before its wire goes
/// ends the session for the records it holds marked, so it runs only for a
/// retirement that ends the session: the stages' file calls it once, in the
/// body of the wait, the shared quiesce's file never, and between the branch
/// of a retirement that keeps the session and the wait's one call that
/// branch returns.
#[test]
fn the_wait_for_sends_in_flight_has_one_call_in_the_quiesce_after_the_detach() {
    const WAIT: &str = "wait_for_owed_peer_end_answer_sends_before_trust_removal(";
    const RUNTIME_WAIT: &str = ".wait_owed_peer_end_answer_sends(";
    const RUNTIME_SEND: &str = ".send_owed_peer_end_answers_before_wire_removal(";
    const AFTER_THE_DETACH: &str = "if quiesce == RetirementQuiesce::AfterDetach {";
    const KEPT_SESSION: &str = "if keeps_session {";
    const KEPT_SESSION_RETURNS: &str = "return Ok(None);";
    let stages = include_str!("../../actor/retirement_io.rs");
    let shared = include_str!("../../provisioner.rs");

    let defined = stages.find(&format!("async fn {WAIT}"));
    let called: Vec<usize> = stages
        .match_indices(WAIT)
        .map(|(at, _)| at)
        .filter(|at| !stages[..*at].ends_with("async fn "))
        .collect();
    // Between the guard and the call stands no closing brace: the call is
    // inside the guard's own block.
    let guarded = called.first().is_some_and(|call| {
        stages[..*call]
            .rfind(AFTER_THE_DETACH)
            .is_some_and(|guard| !stages[guard..*call].contains('}'))
    });
    // Between the wait's definition and the send stands no end of a
    // function: the send is in the wait's own body.
    let sent_in_the_wait = defined.is_some_and(|defined| {
        stages[defined..]
            .find(RUNTIME_SEND)
            .is_some_and(|send| !stages[defined..defined + send].contains("\n}\n"))
    });
    // The nearest branch of a kept session before the wait's call returns
    // before that call.
    let kept_session_returns_first = called.first().is_some_and(|call| {
        stages[..*call]
            .rfind(KEPT_SESSION)
            .is_some_and(|kept| stages[kept..*call].contains(KEPT_SESSION_RETURNS))
    });
    assert_eq!(
        (
            defined.is_some(),
            called.len(),
            guarded,
            stages.matches(RUNTIME_WAIT).count(),
            shared.matches(WAIT).count(),
            shared.matches(RUNTIME_WAIT).count(),
            stages.matches(RUNTIME_SEND).count(),
            sent_in_the_wait,
            shared.matches(RUNTIME_SEND).count(),
            kept_session_returns_first,
        ),
        (true, 1, true, 1, 0, 0, 1, true, 0, true),
        "(the stages' file defines the wait, how many calls of it the file holds, the call \
         stands inside the block of `{AFTER_THE_DETACH}`, how many calls of the runtime's \
         wait the stages' file holds, how often the shared quiesce's file names the wait, how \
         many calls of the runtime's wait that file holds, how many calls of the runtime's \
         send of what is still owed the stages' file holds, that call stands in the wait's \
         body, how many such calls the shared quiesce's file holds, the branch of a kept \
         session before the wait's call returns before it)"
    );
}

/// A RETIRE THAT RUNS OUT OF ITS BUDGET OVER SEVERAL QUEUED MESSAGES. Three
/// plain messages are queued at a peer whose run starts are held; the mob
/// retires the peer, and each message's answer is held for a while between
/// its claim and its send. The retirement cancels the queued inputs one
/// after another and waits for each, so the three together outlast the
/// budget a retire gives its caller.
///
/// - The retire answers that the retirement is in progress.
/// - The retirement is the mob's own from its durable start: the row makes
///   no other retire, and the retirement settles as retired.
/// - Nothing is lost: the sender's model is shown one notice for each of the
///   three messages.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retirement_past_its_budget_over_several_queued_messages_loses_no_answer() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
    let sender_baseline = baseline_of(&trio, &trio.sid_sender).await;
    let mut letting_go = Vec::new();
    for _ in 0..3 {
        let envelope_id = sent_id(
            send_to_the_receiver(&trio, Sent::Message)
                .await
                .expect("the receiver accepts the message"),
        );
        let held = meerkat_runtime::handles::end_answer_claim_hold::hold(
            meerkat_core::PeerCorrelationId::from_uuid(envelope_id),
        );
        letting_go.push(tokio::spawn(async move {
            held.reached().await;
            tokio::time::sleep(HELD_UNDER_THE_PASS_BOUND).await;
            held.release();
        }));
    }

    let receiver = AgentIdentity::from(RECEIVER);
    let retire = trio
        .handle
        .retire(receiver.clone())
        .await
        .map_err(|error| error.to_string());
    for held in letting_go {
        tokio::time::timeout(Duration::from_mins(1), held)
            .await
            .expect("each claimed answer is let go")
            .expect("the task that lets it go is not dropped");
    }
    // No other retire is made: a retire made while the retirement runs would
    // only join it and be answered its stage. The retirement's own
    // settlement says where it ended.
    let settled = tokio::time::timeout(Duration::from_mins(1), async {
        trio.handle
            .retirement_settlement(&receiver)
            .expect("the retirement published a settlement")
            .settled()
            .await
    })
    .await
    .expect("the retirement settles without another retire");

    let notice = message_notice();
    let _ = the_sender_is_shown(&trio, sender_baseline, &notice).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let shown: Vec<String> = shown_since(&trio, &trio.sid_sender, sender_baseline)
        .await
        .into_iter()
        .filter(|text| mentions_the_outcome(text))
        .collect();
    assert_eq!(
        (
            retire
                .as_ref()
                .is_err_and(|error| error.contains("in progress")),
            matches!(settled, Some(crate::runtime::RetirementSettlement::Retired)),
            shown.len(),
            shown.iter().all(|text| *text == notice),
        ),
        // Each notice is its run's provider-visible prompt and that run's one
        // runtime-authored append: the same text, twice for each message.
        (true, true, 6, true),
        "(the retire answered that the retirement is in progress: {retire:?}, the retirement \
         settled as retired with no other retire made: {settled:?}, how many texts about the \
         three messages the sender was shown, each is the notice)"
    );
}

/// A MESSAGE THE MEMBER ACCEPTS BETWEEN THE RETIREMENT'S FIRST CANCELS AND
/// ITS INGRESS DETACH. A first message is queued at a peer whose run starts
/// are held; the mob retires the peer, and the retirement is held where it
/// is about to detach the member's ingress: its first cancels have returned
/// and the ingress is still attached. The sender sends a second message,
/// the receiver accepts it and holds it as an input, and the retirement is
/// let go.
///
/// - The retirement completes.
/// - The sender's model is shown one notice for each of the two messages:
///   the quiesce after the detach ends the second one, the detach is of the
///   ingress only, so the member's own send still leaves, and it leaves
///   while its sender still trusts the member.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_accepted_before_the_ingress_detach_is_answered_to_its_sender() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
    let sender_baseline = baseline_of(&trio, &trio.sid_sender).await;
    send_to_the_receiver(&trio, Sent::Message)
        .await
        .expect("the receiver accepts the first message");
    let receiver = AgentIdentity::from(RECEIVER);
    let detach =
        crate::runtime::actor::retirement_stage_hold::install(&receiver, "retire-ingress-detach");
    let retiring = tokio::spawn({
        let handle = trio.handle.clone();
        async move {
            handle
                .retire(receiver)
                .await
                .map_err(|error| error.to_string())
        }
    });
    // The retirement's first cancels have returned and it is about to detach
    // the ingress: what the member accepts from here on is not theirs to end.
    let at_the_detach = tokio::time::timeout(Duration::from_secs(30), detach.entered())
        .await
        .is_ok();

    let second = send_to_the_receiver(&trio, Sent::Message)
        .await
        .map(sent_id)
        .map_err(|error| format!("{error:?}"));
    let sender = trio.sender_comms.public_key().to_peer_id();
    let held_as_an_input = match &second {
        Ok(envelope_id) => {
            let key = format!("peer-ingress:{sender}:{envelope_id}");
            tokio::time::timeout(STEP, async {
                loop {
                    if let Ok(Some(_)) =
                        <meerkat_runtime::MeerkatMachine as meerkat_runtime::SessionServiceRuntimeExt>::input_state_by_idempotency_key(
                            &trio.service.runtime_adapter,
                            &trio.sid_receiver,
                            &key,
                        )
                        .await
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .is_ok()
        }
        Err(_) => false,
    };
    detach.release();
    let retired = tokio::time::timeout(Duration::from_mins(1), retiring)
        .await
        .expect("the retirement returns")
        .expect("the retirement's task is not dropped");

    let notice = message_notice();
    let _ = the_sender_is_shown(&trio, sender_baseline, &notice).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let shown: Vec<String> = shown_since(&trio, &trio.sid_sender, sender_baseline)
        .await
        .into_iter()
        .filter(|text| mentions_the_outcome(text))
        .collect();
    assert_eq!(
        (
            at_the_detach,
            second.is_ok(),
            held_as_an_input,
            retired,
            shown.len(),
            shown.iter().all(|text| *text == notice),
        ),
        // Each notice is its run's provider-visible prompt and that run's one
        // runtime-authored append: the same text, twice for each message.
        (true, true, true, Ok(()), 4, true),
        "(the retirement reached its ingress detach, the receiver accepted the second message: \
         {second:?}, the receiver held it as an input before the detach, the retirement's \
         answer, how many texts about the two messages the sender was shown, each is the notice)"
    );
}

/// How long the rows below hold an answer between its claim and its send:
/// less than the retirement's own wait for sends in flight, so a retirement
/// that waits for the send is still waiting when the hold is let go.
const HELD_UNDER_THE_WAIT: Duration = Duration::from_secs(2);

const LEFT: &str = "(the retirement returned while the answer stood claimed and unsent, the \
                    answer still read as owed once it was claimed, the retirement's answer, \
                    what the sender was shown about the message after the hold was let go)";

/// A MESSAGE A RUN HELD, ITS ANSWER HELD BETWEEN ITS CLAIM AND ITS SEND. A
/// run of the receiver holds the sender's message; the mob retires the
/// receiver, which cancels that run, and the run's terminal ends the
/// message. Its answer is held right after its claim, whoever claims it.
///
/// - The retirement does not return while the answer stands claimed and
///   unsent: it has not gone on to remove the receiver from the sender's
///   trust.
/// - Once the hold is let go the retirement returns, and the sender's model
///   is shown the one notice of a message that ended unfinished.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retirement_does_not_take_the_wire_away_while_the_answer_for_a_run_held_message_is_unsent()
 {
    let _serial = lock_real_comms_tests();
    let (left, _waits) = retirement_with_the_answer_held_at(
        Retirement::Retire,
        MessageAt::HeldByARun,
        HELD_UNDER_THE_WAIT,
    )
    .await;
    assert_eq!(
        left,
        told_once_in_the_words_of(unfinished_message_notice()),
        "{LEFT}"
    );
}

/// A MESSAGE RECALLED JUST BEFORE THE RETIREMENT. A queued message of the
/// sender is recalled at the receiver, and the answer the recall made owed
/// is held right after its claim; the mob then retires the receiver.
///
/// - The retirement does not return while the answer stands claimed and
///   unsent.
/// - Once the hold is let go the retirement returns, and the sender's model
///   is shown the one notice of a message that ended without a run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retirement_does_not_take_the_wire_away_while_the_answer_for_a_recalled_message_is_unsent()
 {
    let _serial = lock_real_comms_tests();
    let (left, _waits) = retirement_with_the_answer_held_at(
        Retirement::Retire,
        MessageAt::RecalledBeforeTheRetirement,
        HELD_UNDER_THE_WAIT,
    )
    .await;
    assert_eq!(left, told_once_in_the_words_of(message_notice()), "{LEFT}");
}

/// THE OBSERVER HAS NOT LOOKED YET. A run of the receiver holds the sender's
/// message; the observer of that message's end is held before it looks for
/// an answer to send; the mob retires the receiver.
///
/// - The retirement itself sends the answer the run's terminal made owed,
///   before it removes the receiver from the sender's trust: the sender's
///   model is shown the one notice of a message that ended unfinished.
/// - The observer, once let go, finds nothing owed and sends nothing: the
///   sender is shown the notice once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retirement_answers_a_run_held_message_whose_observer_has_not_looked_yet() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    turns_of_the_receiver_run_until_cancelled(&trio).await;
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
    let corr_id = meerkat_core::PeerCorrelationId::from_uuid(envelope_id);
    let observer = meerkat_runtime::handles::end_answer_claim_hold::hold_the_observer(corr_id);

    let retired = retire_the_receiver(&trio)
        .await
        .map_err(|error| error.to_string());
    let observer_was_held = observer.was_reached();
    let notice = unfinished_message_notice();
    let _ = the_sender_is_shown(&trio, sender_baseline, &notice).await;
    observer.release();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let shown: Vec<String> = shown_since(&trio, &trio.sid_sender, sender_baseline)
        .await
        .into_iter()
        .filter(|text| mentions_the_outcome(text))
        .collect();
    assert_eq!(
        (retired, observer_was_held, shown),
        // The notice is its run's provider-visible prompt and that run's one
        // runtime-authored append: the same text, each once.
        (Ok(()), true, vec![notice.clone(), notice]),
        "(the retirement's answer, the observer was held before its look when the retirement \
         returned, what the sender was shown about the message)"
    );
}

/// A MESSAGE THE MEMBER ACCEPTS BETWEEN THE RETIREMENT'S FIRST CANCELS AND
/// ITS INGRESS DETACH, ITS ANSWER HELD BETWEEN ITS CLAIM AND ITS SEND. As in
/// the row of a message accepted before the ingress detach: a first message
/// is queued, the retirement is held where it is about to detach the
/// member's ingress, the sender sends a second message and the receiver
/// holds it as an input. The answer for the second message is then held
/// right after its claim, whoever claims it, and the retirement is let go:
/// the cancels that follow the detach end the second message.
///
/// - The retirement does not return while that answer stands claimed and
///   unsent: it has not gone on to remove the receiver from the sender's
///   trust. After the detach the session's drain serves no comms runtime, so
///   the cancel's own pass has none to send through; the answer is claimed
///   by the retirement's send of what the session still owes or by the
///   observer of the input's end, and either send is counted for the
///   session.
/// - Once the hold is let go the retirement returns, and the sender's model
///   is shown one notice for each of the two messages.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retirement_does_not_take_the_wire_away_while_the_answer_for_a_message_accepted_before_the_detach_is_unsent()
 {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
    let sender_baseline = baseline_of(&trio, &trio.sid_sender).await;
    send_to_the_receiver(&trio, Sent::Message)
        .await
        .expect("the receiver accepts the first message");
    let receiver = AgentIdentity::from(RECEIVER);
    let detach =
        crate::runtime::actor::retirement_stage_hold::install(&receiver, "retire-ingress-detach");
    let mut retiring = tokio::spawn({
        let handle = trio.handle.clone();
        async move {
            handle
                .retire(receiver)
                .await
                .map_err(|error| error.to_string())
        }
    });
    let at_the_detach = tokio::time::timeout(Duration::from_secs(30), detach.entered())
        .await
        .is_ok();

    let second = sent_id(
        send_to_the_receiver(&trio, Sent::Message)
            .await
            .expect("the receiver accepts the second message"),
    );
    let sender = trio.sender_comms.public_key().to_peer_id();
    let key = format!("peer-ingress:{sender}:{second}");
    let held_as_an_input = tokio::time::timeout(STEP, async {
        loop {
            if let Ok(Some(_)) =
                <meerkat_runtime::MeerkatMachine as meerkat_runtime::SessionServiceRuntimeExt>::input_state_by_idempotency_key(
                    &trio.service.runtime_adapter,
                    &trio.sid_receiver,
                    &key,
                )
                .await
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok();
    let held = meerkat_runtime::handles::end_answer_claim_hold::hold(
        meerkat_core::PeerCorrelationId::from_uuid(second),
    );
    detach.release();
    let claimed = tokio::time::timeout(STEP, held.reached()).await.is_ok();

    // The second message's answer stands claimed and unsent: does the
    // retirement go on to its end, past the removal of the receiver from
    // the sender's trust?
    let returned_while_held = tokio::time::timeout(HELD_UNDER_THE_WAIT, &mut retiring).await;
    held.release();
    let (returned_while_held, retired) = match returned_while_held {
        Ok(retired) => (true, retired.expect("the retirement's task is not dropped")),
        Err(_) => (
            false,
            tokio::time::timeout(Duration::from_mins(1), retiring)
                .await
                .expect("the retirement returns once the answer is sent")
                .expect("the retirement's task is not dropped"),
        ),
    };

    let notice = message_notice();
    let _ = the_sender_is_shown(&trio, sender_baseline, &notice).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let shown: Vec<String> = shown_since(&trio, &trio.sid_sender, sender_baseline)
        .await
        .into_iter()
        .filter(|text| mentions_the_outcome(text))
        .collect();
    assert_eq!(
        (
            at_the_detach,
            held_as_an_input,
            claimed,
            returned_while_held,
            retired,
            shown.len(),
            shown.iter().all(|text| *text == notice),
        ),
        // Each notice is its run's provider-visible prompt and that run's one
        // runtime-authored append: the same text, twice for each message.
        (true, true, true, false, Ok(()), 4, true),
        "(the retirement reached its ingress detach, the receiver held the second message as \
         an input before the detach, the second message's answer was claimed, the retirement \
         returned while that answer stood claimed and unsent, the retirement's answer, how \
         many texts about the two messages the sender was shown, each is the notice)"
    );
}
