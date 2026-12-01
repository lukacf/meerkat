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
    let returned_while_held = tokio::time::timeout(HELD, &mut retiring).await;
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
