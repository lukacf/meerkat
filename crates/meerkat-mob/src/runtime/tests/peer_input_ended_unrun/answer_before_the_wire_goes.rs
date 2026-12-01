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
//! flight, for a bounded part of its budget, before it detaches the member.
//! Two rows hold the claim for longer than the bound of a pass. At a
//! retirement the retirement waits and the answer arrives; with that wait
//! taken out the row fails, the retirement returns with the answer claimed
//! and unsent and the sender is shown nothing. At a plain cancel on a
//! session that lives on, the cancel answers at the bound of its pass while
//! the claim is still held, and the answer arrives. The cut of a send
//! itself shows only where the transport is parked, not the claiming
//! thread: those rows are the runtime's.
//!
//! One row holds the claim for longer than the retirement's whole budget, as
//! an in-process peer whose queue is full and never drained holds a
//! response: the retirement completes at its first try, and the answer,
//! no longer owed, meets a peer that drops it. A last row lets three queued
//! messages outlast the retirement's budget: the first retire answers that
//! it is in progress, a later one finishes, and no answer is lost.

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
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
    let sender_baseline = baseline_of(&trio, &trio.sid_sender).await;
    let envelope_id = sent_id(
        send_to_the_receiver(&trio, Sent::Message)
            .await
            .expect("the receiver accepts the message"),
    );
    let corr_id = meerkat_core::PeerCorrelationId::from_uuid(envelope_id);
    let receiver_comms = trio
        .service
        .real_comms(&trio.sid_receiver)
        .await
        .expect("the receiver's comms");
    let receiver_handle = CoreCommsRuntime::peer_interaction_handle(&*receiver_comms)
        .expect("the receiver's peer interaction handle");

    let held = meerkat_runtime::handles::end_answer_claim_hold::hold(corr_id);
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
    tokio::time::timeout(STEP, held.reached())
        .await
        .expect("the retirement's end of the queued message has its answer claimed");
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

    let notice = message_notice();
    let _ = the_sender_is_shown(&trio, sender_baseline, &notice).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let shown = shown_since(&trio, &trio.sid_sender, sender_baseline)
        .await
        .into_iter()
        .filter(|text| mentions_the_outcome(text))
        .collect();
    (returned_while_held, owed_once_claimed, retired, shown)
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
///   flight for a bounded part of its budget and then goes on.
/// - The claimed answer is no longer owed, and nothing sends it again.
/// - The retirement removed the receiver from the sender's trust under the
///   send: the answer met a peer that drops it, and the sender is shown
///   nothing. This is the case that is left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retirement_completes_when_a_claimed_answers_send_outlasts_its_budget() {
    let _serial = lock_real_comms_tests();
    assert_eq!(
        retirement_with_the_answer_held_for(Retirement::Retire, HELD_PAST_THE_RETIREMENT_BUDGET)
            .await,
        (true, false, Ok(()), Vec::new()),
        "(the retirement returned while the answer stood claimed and unsent, the answer still \
         read as owed once claimed, the retirement's answer, what the sender was shown about \
         the message)"
    );
}

/// A RETIREMENT THAT RUNS OUT OF ITS BUDGET OVER SEVERAL QUEUED MESSAGES.
/// Three plain messages are queued at a peer whose run starts are held; the
/// mob retires the peer, and each message's answer is held for a while
/// between its claim and its send. The retirement cancels the queued inputs
/// one after another and waits for each, so the three together outlast its
/// budget.
///
/// - The first retire answers that the retirement is in progress. It has
///   removed nothing: the wire stands.
/// - The second retire finishes the retirement.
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

    let first = trio
        .handle
        .retire(AgentIdentity::from(RECEIVER))
        .await
        .map_err(|error| error.to_string());
    for held in letting_go {
        tokio::time::timeout(Duration::from_mins(1), held)
            .await
            .expect("each claimed answer is let go")
            .expect("the task that lets it go is not dropped");
    }
    // A retirement that answered "in progress" is finished by a later
    // retire. How soon the next one is taken up is the mob's own matter:
    // the row asks again until one finishes, inside a bound.
    let mut later = Vec::new();
    let finished = tokio::time::timeout(Duration::from_mins(1), async {
        loop {
            let answer = trio
                .handle
                .retire(AgentIdentity::from(RECEIVER))
                .await
                .map_err(|error| error.to_string());
            let done = answer.is_ok();
            later.push(answer);
            if done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    })
    .await
    .is_ok();
    let second = later
        .last()
        .cloned()
        .unwrap_or(Err("no later retire was made".to_string()));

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
            first
                .as_ref()
                .is_err_and(|error| error.contains("in progress")),
            finished,
            second,
            shown.len(),
            shown.iter().all(|text| *text == notice),
        ),
        // Each notice is its run's provider-visible prompt and that run's one
        // runtime-authored append: the same text, twice for each message.
        (true, true, Ok(()), 6, true),
        "(the first retire answered that the retirement is in progress: {first:?}, a later \
         retire finished inside the row's bound, the last \
         one's answer, how many texts about the three messages the sender was shown, each is \
         the notice); the later retires answered: {later:?}"
    );
}
