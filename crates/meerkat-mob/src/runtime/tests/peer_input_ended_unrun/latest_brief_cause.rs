//! What one input of a member replaced, read through the mob for a caller:
//! real members, real comms between their sessions and the real runtime
//! under the receiver.
//!
//! The sender marks two messages as its latest word on one topic while the
//! receiver's run starts are held, so the first is still unread when the
//! second arrives and ends superseded by it. The mob's read then names, for
//! the later input, the earlier one it replaced, and for the earlier one the
//! input that took its place: ids only, read from the receiver's own ledger.

use super::*;
use crate::{MemberInboxCompleteness, MemberInboxSender, MemberInputCause};
use meerkat_core::Observed;
use meerkat_core::comms::{PeerBrief, PeerBriefTopic, PeerMessageMarks};
use meerkat_core::lifecycle::InputId;
use meerkat_runtime::InputTerminalOutcome;

/// The sender sends the receiver one message marked as its latest word on
/// `topic`, in the queue lane.
async fn send_a_brief(trio: &Trio, topic: &str) {
    let marks = PeerMessageMarks::default().with_brief(PeerBrief::new(
        PeerBriefTopic::parse(topic).expect("a topic"),
    ));
    tokio::time::timeout(
        STEP,
        CoreCommsRuntime::send_marked(
            &*trio.sender_comms,
            command(trio.to_receiver.clone(), Sent::Message),
            marks,
            None,
        ),
    )
    .await
    .expect("the send returns")
    .expect("the receiver accepts the brief");
}

/// The receiver's inputs of the sender, as a caller entitled to every member
/// is shown them: (the ones that wait, the ended ones with the input each
/// ended superseded by).
async fn the_senders_inputs(trio: &Trio) -> (Vec<InputId>, Vec<(InputId, Option<InputId>)>) {
    let read = trio
        .handle
        .member_inbox(None, &AgentIdentity::from(RECEIVER), 16)
        .await
        .expect("the receiver's inbox is read");
    let of_the_sender = |sender: &Option<MemberInboxSender>| {
        sender.as_ref() == Some(&MemberInboxSender::Member(AgentIdentity::from(SENDER)))
    };
    let waiting = read
        .waiting
        .value()
        .expect("the ledger was read")
        .iter()
        .filter(|row| of_the_sender(&row.sender))
        .map(|row| row.input_id.clone())
        .collect();
    let ended = read
        .ended_tail
        .value()
        .expect("the ended inputs are read for a caller entitled to every member")
        .iter()
        .filter_map(|row| match &row.terminal_outcome {
            Some(InputTerminalOutcome::Superseded { superseded_by }) => {
                Some((row.input_id.clone(), Some(superseded_by.clone())))
            }
            _ => None,
        })
        .collect();
    (waiting, ended)
}

/// (what the input replaced with whether that is the whole answer, the input
/// that took its place, the delivery it says it answers) of a cause whose
/// input the caller is shown.
fn shown(
    cause: &MemberInputCause,
) -> (
    Option<(Vec<InputId>, bool)>,
    Option<InputId>,
    Option<meerkat_core::interaction::InteractionId>,
) {
    let shown = cause
        .cause
        .value()
        .expect("the ledger was read")
        .as_ref()
        .expect("the caller is shown the input");
    (
        shown
            .replaces
            .value()
            .map(|replaced| (replaced.inputs.clone(), replaced.complete)),
        shown.replaced_by.clone(),
        shown.answers,
    )
}

/// A SENDER'S LATEST WORD AND WHAT IT REPLACED, READ THROUGH THE MOB. The
/// receiver's run starts are held. The sender sends two briefs on one topic:
/// the receiver's session ends the first, unread, as superseded by the
/// second. A caller entitled to every member (this mob states no audience)
/// then reads, for the second input, the first as the one it replaced, and
/// for the first input, the second as the one that took its place; neither
/// message names a delivery it answers. An id the receiver holds no row of
/// reads as not shown, and a member the mob does not hold is refused as
/// such.
///
/// Real: both members' comms and the wire between them, the receiver's
/// runtime and its ledger, the session's own supersede. What the row does
/// not show: a caller under a member tool audience (the read's own rows in
/// `member_inbox` hold that), and a message that names a delivery it
/// answers.
#[tokio::test]
async fn a_caller_reads_what_a_members_latest_brief_replaced() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
    send_a_brief(&trio, "status").await;
    send_a_brief(&trio, "status").await;

    // The receiver's drain admits both: one of the sender's inputs waits
    // and one ended superseded.
    let (latest, earlier) = tokio::time::timeout(STEP, async {
        loop {
            let (waiting, ended) = the_senders_inputs(&trio).await;
            if let ([latest], [(earlier, Some(by))]) = (waiting.as_slice(), ended.as_slice())
                && by == latest
            {
                break (latest.clone(), earlier.clone());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the earlier brief ends superseded by the later one, which waits");

    let receiver = AgentIdentity::from(RECEIVER);
    let of_the_latest = trio
        .handle
        .member_input_cause(None, &receiver, &latest)
        .await
        .expect("the cause of the later brief is read");
    assert_eq!(
        (
            &of_the_latest.member,
            &of_the_latest.input_id,
            of_the_latest.completeness
        ),
        (&receiver, &latest, MemberInboxCompleteness::Complete)
    );
    assert_eq!(
        shown(&of_the_latest),
        (Some((vec![earlier.clone()], true)), None, None),
        "the later brief replaced the earlier one, and nothing took its place"
    );

    let of_the_earlier = trio
        .handle
        .member_input_cause(None, &receiver, &earlier)
        .await
        .expect("the cause of the earlier brief is read");
    assert_eq!(
        shown(&of_the_earlier),
        (Some((Vec::new(), true)), Some(latest.clone()), None),
        "the earlier brief replaced nothing, and the later one took its place"
    );

    // An id the receiver's session holds no row of.
    let unknown = trio
        .handle
        .member_input_cause(None, &receiver, &InputId(uuid::Uuid::new_v4()))
        .await
        .expect("the read is made");
    assert_eq!(unknown.cause, Observed::Observed { value: None });

    // A member the mob does not hold.
    let absent = AgentIdentity::from("l-unrun-nobody");
    assert!(
        matches!(
            trio.handle
                .member_input_cause(None, &absent, &latest)
                .await,
            Err(MobError::MemberNotFound(member)) if member == absent
        ),
        "a member the mob does not hold is refused as such"
    );
}
