//! Rows of the member inbox read: what one caller is shown of what a member
//! was sent, and what it is not shown.

use super::*;
use crate::{MemberInboxCompleteness, MemberInboxRead, MemberInboxSender, MemberToolAudience};
use meerkat_core::{Observed, PeerIngressKind};

type Labels = std::collections::BTreeMap<String, String>;

/// A host's rule on the roster labels alone: a member whose row carries
/// `kept_for` is hidden from every caller whose own row does not carry the
/// same value, and a caller whose row carries `sees` = `all` is entitled to
/// every member.
struct HideKept;

impl MemberToolAudience for HideKept {
    fn hides(
        &self,
        _mob_id: &MobId,
        _caller: Option<&AgentIdentity>,
        caller_labels: Option<&Labels>,
        _target: &AgentIdentity,
        target_labels: Option<&Labels>,
    ) -> bool {
        let kept_for =
            |labels: Option<&Labels>| labels.and_then(|labels| labels.get("kept_for")).cloned();
        match kept_for(target_labels) {
            Some(group) => kept_for(caller_labels) != Some(group),
            None => false,
        }
    }

    fn shows_every_member_to(
        &self,
        _mob_id: &MobId,
        _caller: Option<&AgentIdentity>,
        caller_labels: Option<&Labels>,
    ) -> bool {
        caller_labels
            .and_then(|labels| labels.get("sees"))
            .is_some_and(|sees| sees == "all")
    }
}

/// One request from `from` to `to` over the members' real comms, accepted by
/// the receiver's runtime: its envelope id.
async fn send_request(
    service: &RealCommsSessionService,
    handle: &MobHandle,
    from: (&str, &SessionId),
    to: &str,
) -> uuid::Uuid {
    let comms = service
        .real_comms(from.1)
        .await
        .expect("the sender's comms");
    let entry = handle
        .get_member(&AgentIdentity::from(to))
        .await
        .unwrap()
        .expect("the receiver is in the roster");
    let to_name = format!(
        "{}/{}/{}",
        handle.mob_id(),
        entry.role,
        entry.agent_identity
    );
    let cmd = meerkat_core::comms::CommsCommand::PeerRequest {
        objective_id: None,
        content_taint: None,
        to: test_peer_route(&*comms, &to_name).await,
        intent: "mob.test_private_intent".to_string(),
        params: serde_json::json!({"private": "private text"}),
        blocks: None,
        handling_mode: meerkat_core::types::HandlingMode::Queue,
        stream: meerkat_core::comms::InputStreamMode::None,
    };
    match CoreCommsRuntime::send(&*comms, cmd)
        .await
        .unwrap_or_else(|error| panic!("{}: the request is sent: {error:?}", from.0))
    {
        meerkat_core::comms::SendReceipt::PeerRequestSent {
            envelope_id,
            delivery: meerkat_core::comms::PeerDeliveryOutcome::DurablyResolved { .. },
            ..
        } => envelope_id,
        other => panic!("{}: expected a resolved request, got: {other:?}", from.0),
    }
}

/// One member of `profile` with `labels`, spawned: its session.
async fn spawn_member(
    handle: &MobHandle,
    name: &str,
    profile: &str,
    labels: &[(&str, &str)],
) -> SessionId {
    let mut spec = SpawnMemberSpec::new(ProfileName::from(profile), AgentIdentity::from(name));
    if !labels.is_empty() {
        spec = spec.with_labels(
            labels
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect(),
        );
    }
    handle
        .spawn_spec(spec)
        .await
        .unwrap_or_else(|error| panic!("spawn {name}: {error:?}"));
    handle
        .resolve_bridge_session_id(&AgentIdentity::from(name))
        .await
        .expect("session-backed")
}

/// The wiring's own notices leave the queue of each of `sessions`.
async fn hand_off_notices(service: &RealCommsSessionService, sessions: &[&SessionId]) {
    for session in sessions {
        let comms = service.real_comms(session).await.expect("comms");
        CoreCommsRuntime::handoff_volatile_peer_input_candidates(&*comms)
            .await
            .expect("volatile hand-off");
    }
}

/// The requests a read shows as delivered: sender and interaction id. The
/// wiring's own notices travel as requests too; they are not meant.
fn delivered_requests(read: &MemberInboxRead) -> Vec<(MemberInboxSender, Option<uuid::Uuid>)> {
    read.delivered
        .value()
        .expect("the queue was read")
        .iter()
        .filter(|row| {
            row.kind == PeerIngressKind::Request
                && row.class == meerkat_core::PeerInputClass::ActionableRequest
        })
        .map(|row| (row.sender.clone(), row.interaction_id.map(|id| id.0)))
        .collect()
}

/// The senders of a read's waiting inputs.
fn waiting_senders(read: &MemberInboxRead) -> Vec<Option<MemberInboxSender>> {
    read.waiting
        .value()
        .expect("the ledger was read")
        .iter()
        .map(|row| row.sender.clone())
        .collect()
}

/// Wait until the runtime of `session` holds no waiting and no running
/// input of the peer `sender`, over three readings in a row: a run has taken
/// every request that sender sent and it has ended. The receiver of this row
/// runs its inputs, so two reads of its inbox by a caller who sees that
/// sender are compared only between such moments. What other senders sent
/// may still wait or run: the caller of this row is not shown it.
async fn settled(
    service: &RealCommsSessionService,
    session: &SessionId,
    sender: meerkat_core::comms::PeerId,
) {
    use meerkat_runtime::SessionServiceRuntimeExt as _;
    tokio::time::timeout(std::time::Duration::from_mins(2), async {
        let mut quiet = 0;
        while quiet < 3 {
            let read = service
                .runtime_adapter
                .list_session_inputs(session, 0)
                .await
                .expect("the runtime lists the session's inputs");
            let busy = read.waiting.iter().chain(&read.running).any(|row| {
                row.origin_peer_id()
                    .and_then(|peer| peer.parse::<uuid::Uuid>().ok())
                    == Some(sender.0)
            });
            quiet = if busy { 0 } else { quiet + 1 };
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the runtime ends the sender's inputs within 120 s");
}

/// An authorized caller reads one member's inbox. A member the caller may
/// not see answers exactly as a name the mob does not hold.
///
/// A caller who is not entitled to every member is answered the same, byte
/// for byte, whatever the senders it may not see do: one of them sending
/// once, sending more rows than the queue keeps for one sender, and a
/// hundred and fifty more of them handing off after the sender it does see,
/// over real comms and a real runtime, their inputs waiting and running
/// while the caller reads. Such a caller is shown what is queued, waiting
/// and running of the sender it sees, with those counts; the delivered rows
/// and the ended inputs read hidden, it is told nothing of what the queue
/// keeps of a sender, and the answer says on every read that it may be
/// incomplete.
///
/// A caller entitled to every member reads the history as the queue and the
/// ledger hold it.
///
/// A viewer whose sight the host states reads as the caller does. In the
/// last scene the hidden sender keeps sending while the viewer reads, and
/// the runtime's ledger is read before and after each of the viewer's
/// reads: a read that an input of that sender waited or ran through is the
/// viewer's answer from before that sender sent.
///
/// This row does not reach the queue's bound on how many senders it keeps
/// delivered rows of: its crowd is smaller than that bound, so the queue
/// keeps rows of every sender here. Two rows do cross it: the join's own
/// row
/// `a_hidden_senders_rows_beyond_every_bound_change_nothing_a_caller_is_shown`
/// (three hundred senders the caller may not see; the answer stays the same
/// when the queue keeps nothing of the sender the caller sees) and the
/// queue record's row
/// `at_the_bound_of_senders_the_oldest_senders_entry_goes_whole`
/// (one sender more than the bound, then ten times the bound; which sender
/// the queue then keeps nothing of, and that it never keeps more).
#[tokio::test]
async fn a_member_inbox_read_shows_a_caller_its_visible_senders_and_nothing_of_a_hidden_one() {
    let _serial = lock_real_comms_tests();
    let mut definition = sample_definition();
    for profile in definition
        .profiles
        .values_mut()
        .filter_map(|b| b.as_inline_mut())
    {
        profile.runtime_mode = crate::MobRuntimeMode::TurnDriven;
    }
    let service = Arc::new(RealCommsSessionService::new());
    let handle = MobBuilder::new(definition, MobStorage::in_memory())
        .with_session_service(service.clone())
        .with_member_tool_audience(Arc::new(HideKept))
        .create()
        .await
        .expect("create mob");

    // The receiver, a sender every caller sees, a sender kept for one group,
    // a caller with no label and a caller entitled to every member.
    let receiver_session = spawn_member(&handle, "w-1", "worker", &[]).await;
    let seen_session = spawn_member(&handle, "l-1", "lead", &[]).await;
    let kept_session = spawn_member(&handle, "l-2", "lead", &[("kept_for", "vault")]).await;
    spawn_member(&handle, "w-2", "worker", &[]).await;
    spawn_member(
        &handle,
        "w-3",
        "worker",
        &[("kept_for", "vault"), ("sees", "all")],
    )
    .await;
    let receiver = AgentIdentity::from("w-1");
    let seen = AgentIdentity::from("l-1");
    let kept = AgentIdentity::from("l-2");
    let caller = AgentIdentity::from("w-2");
    let all_caller = AgentIdentity::from("w-3");
    for sender in [&seen, &kept] {
        handle
            .wire(sender.clone(), receiver.clone())
            .await
            .expect("wire the sender to the receiver");
    }
    hand_off_notices(&service, &[&receiver_session, &seen_session, &kept_session]).await;
    let seen_peer = handle
        .get_member(&seen)
        .await
        .unwrap()
        .expect("the seen sender is in the roster")
        .peer_id()
        .expect("the seen sender has a comms peer id");

    // One request from the sender the caller sees.
    let seen_envelope = send_request(&service, &handle, ("l-1", &seen_session), "w-1").await;
    settled(&service, &receiver_session, seen_peer).await;
    let before = handle
        .member_inbox(Some(&caller), &receiver, 16)
        .await
        .expect("the caller reads the receiver's inbox");

    // The kept sender sends too. The queue's owner holds it...
    let kept_envelope = send_request(&service, &handle, ("l-2", &kept_session), "w-1").await;
    let receiver_queue = || async {
        CoreCommsRuntime::peer_ingress_inbox_snapshot(
            &*service.real_comms(&receiver_session).await.expect("comms"),
        )
        .await
        .expect("the receiver's queue")
    };
    assert!(
        receiver_queue()
            .await
            .delivered_by_sender
            .iter()
            .flat_map(|sender| sender.recent.iter())
            .any(|row| row.interaction_id.map(|id| id.0) == Some(kept_envelope)),
        "the kept sender's request was delivered"
    );
    // ...and the caller who may not see that sender is answered the same as
    // before it sent: no row, no count, no changed word.
    settled(&service, &receiver_session, seen_peer).await;
    let after = handle
        .member_inbox(Some(&caller), &receiver, 16)
        .await
        .expect("the caller reads the receiver's inbox again");
    assert_eq!(
        after, before,
        "a hidden sender changes nothing the caller is shown"
    );
    assert_eq!(format!("{after:?}"), format!("{before:?}"));

    // The heavy case: the kept sender sends more than every bound the queue
    // keeps one sender's rows under.
    let more = meerkat_core::PEER_INGRESS_RECENT_DELIVERED_CAPACITY
        + meerkat_core::PEER_INGRESS_RECENT_DELIVERED_PER_SENDER
        + 1;
    for _ in 0..more {
        send_request(&service, &handle, ("l-2", &kept_session), "w-1").await;
    }
    settled(&service, &receiver_session, seen_peer).await;
    let heavy = handle
        .member_inbox(Some(&caller), &receiver, 16)
        .await
        .expect("the caller reads the receiver's inbox after the kept sender's many");
    assert_eq!(
        heavy, before,
        "a hidden sender's traffic beyond every bound changes nothing the caller is shown"
    );
    assert_eq!(format!("{heavy:?}"), format!("{before:?}"));

    // The crowd: a hundred and fifty more senders the caller may not see
    // each hand off one request, after the sender it does see. That is
    // fewer senders than the queue keeps rows of, so the queue's owner
    // still holds the row of the sender the caller sees.
    let crowd = 150;
    assert!(crowd + 2 < meerkat_core::PEER_INGRESS_SENDERS_WITH_RECENT_DELIVERED);
    for index in 0..crowd {
        let name = format!("k-{index:03}");
        let session = spawn_member(&handle, &name, "lead", &[("kept_for", "vault")]).await;
        handle
            .wire(AgentIdentity::from(name.as_str()), receiver.clone())
            .await
            .unwrap_or_else(|error| panic!("wire {name}: {error:?}"));
        hand_off_notices(&service, &[&receiver_session, &session]).await;
        send_request(&service, &handle, (name.as_str(), &session), "w-1").await;
    }
    let queue = receiver_queue().await;
    let seen_entry = queue
        .delivered_by_sender
        .iter()
        .find(|entry| entry.canonical_peer_id == seen_peer)
        .expect("the queue has an entry for the seen sender");
    assert!(
        seen_entry.recent.len() == 1,
        "the queue keeps the seen sender's row: {seen_entry:?}"
    );
    assert_eq!(
        queue.delivered_by_sender.len(),
        2 + crowd,
        "the queue has an entry for every sender"
    );
    settled(&service, &receiver_session, seen_peer).await;
    let crowded = handle
        .member_inbox(Some(&caller), &receiver, 16)
        .await
        .expect("the caller reads the receiver's inbox after the crowd");
    assert_eq!(
        crowded, before,
        "any number of hidden senders changes nothing the caller is shown"
    );
    assert_eq!(format!("{crowded:?}"), format!("{before:?}"));

    // What that one answer holds. Nothing whose bound is shared between
    // senders: the delivered rows and the ended inputs are hidden, said from
    // who asked, and nothing of what the queue keeps of a sender. What is
    // queued, waiting and running now of the senders it sees: nothing (the
    // seen sender's request has ended; what the kept senders sent may still
    // wait, and is not shown), so the answer names no sender.
    assert_eq!(before.member, receiver);
    assert_eq!(
        before.completeness,
        MemberInboxCompleteness::MayBeIncomplete
    );
    assert_eq!(before.delivered, Observed::Hidden);
    assert_eq!(before.ended_tail, Observed::Hidden);
    assert_eq!(
        before.arriving,
        Observed::Observed { value: Vec::new() },
        "the queue was read and holds nothing"
    );
    assert_eq!(waiting_senders(&before), Vec::new(), "the ledger was read");
    assert_eq!(before.running, Observed::Observed { value: Vec::new() });
    assert!(
        before.senders.is_empty(),
        "no sender the caller sees has anything queued, waiting or running: {:?}",
        before.senders
    );
    let said = format!("{before:?}");
    assert!(
        !said.contains("private text"),
        "no row holds content: {said}"
    );

    // A caller entitled to every member reads the history as it is held:
    // the delivered rows the queue keeps, sender by sender: the seen
    // sender's one, the kept sender's newest (as many as the queue keeps for
    // one sender) and one for each sender of the crowd.
    let all = handle
        .member_inbox(Some(&all_caller), &receiver, 16)
        .await
        .expect("the entitled caller reads the receiver's inbox");
    assert_eq!(all.completeness, MemberInboxCompleteness::Complete);
    assert_eq!(all.senders.len(), 2 + crowd);
    let kept_of = |member: &AgentIdentity| {
        all.senders
            .iter()
            .find(|counts| counts.sender == MemberInboxSender::Member(member.clone()))
            .map(|counts| counts.delivered_kept.clone())
    };
    assert_eq!(kept_of(&seen), Some(Observed::Observed { value: 1 }));
    assert_eq!(
        kept_of(&kept),
        Some(Observed::Observed {
            value: meerkat_core::PEER_INGRESS_RECENT_DELIVERED_PER_SENDER
        }),
        "the queue keeps a sender's most recent rows, however many it sent"
    );
    let requests = delivered_requests(&all);
    assert_eq!(
        requests.len(),
        1 + meerkat_core::PEER_INGRESS_RECENT_DELIVERED_PER_SENDER + crowd,
        "the rows the queue keeps, sender by sender"
    );
    assert!(
        requests.contains(&(MemberInboxSender::Member(seen.clone()), Some(seen_envelope))),
        "the seen sender's row is read as the queue holds it"
    );
    assert!(
        !waiting_senders(&all).contains(&Some(MemberInboxSender::Member(seen.clone()))),
        "the seen sender's request has ended"
    );
    assert!(
        all.ended_tail.value().is_some(),
        "the ledger's tail was read"
    );

    // A member the caller may not see answers exactly as a name the mob does
    // not hold.
    let masked = |name: &AgentIdentity, error: MobError| {
        format!("{error:?}").replace(name.as_str(), "<member>")
    };
    let nobody = AgentIdentity::from("nobody-here");
    let hidden_answer = handle
        .member_inbox(Some(&caller), &kept, 16)
        .await
        .expect_err("a hidden member's inbox is not read");
    let absent_answer = handle
        .member_inbox(Some(&caller), &nobody, 16)
        .await
        .expect_err("an absent member's inbox is not read");
    assert!(matches!(hidden_answer, MobError::MemberNotFound(_)));
    assert_eq!(masked(&kept, hidden_answer), masked(&nobody, absent_answer));

    // The same read for a viewer that is no member, whose sight the host
    // states itself. A sight that hides what the audience hides from the
    // caller, and is not entitled to every member, reads exactly what the
    // caller reads; an entitled sight reads the history; and a member the
    // sight hides answers exactly as a name the mob does not hold.
    settled(&service, &receiver_session, seen_peer).await;
    let viewer = handle
        .member_inbox_seen_by(&HostSight::KeptHidden, &receiver, 16)
        .await
        .expect("the viewer reads the receiver's inbox");
    assert_eq!(viewer, before, "the host's sight reads as the audience's");
    assert_eq!(format!("{viewer:?}"), format!("{before:?}"));
    let entitled_viewer = handle
        .member_inbox_seen_by(&HostSight::Everyone, &receiver, 16)
        .await
        .expect("the entitled viewer reads the receiver's inbox");
    assert_eq!(
        entitled_viewer.completeness,
        MemberInboxCompleteness::Complete
    );
    assert_eq!(
        delivered_requests(&entitled_viewer).len(),
        1 + meerkat_core::PEER_INGRESS_RECENT_DELIVERED_PER_SENDER + crowd
    );
    let hidden_from_viewer = handle
        .member_inbox_seen_by(&HostSight::KeptHidden, &kept, 16)
        .await
        .expect_err("a member the sight hides is not read");
    let absent_for_viewer = handle
        .member_inbox_seen_by(&HostSight::KeptHidden, &nobody, 16)
        .await
        .expect_err("an absent member's inbox is not read");
    assert!(matches!(hidden_from_viewer, MobError::MemberNotFound(_)));
    assert_eq!(
        masked(&kept, hidden_from_viewer),
        masked(&nobody, absent_for_viewer)
    );

    // A hidden sender's request that waits or runs while the viewer reads, read
    // through the entry itself. The kept sender keeps sending to the
    // receiver while the viewer reads again and again, and the runtime's
    // own ledger says, before and after each of the viewer's reads, which
    // of the kept sender's inputs wait or run. A read that one such input
    // waited or ran through (it is there before the read and still there
    // after it) is the viewer's answer with that request held: it is its
    // answer from before that sender sent, by value and by its text.
    let kept_peer = handle
        .get_member(&kept)
        .await
        .unwrap()
        .expect("the kept sender is in the roster")
        .peer_id()
        .expect("the kept sender has a comms peer id");
    let kept_backlog = || async {
        use meerkat_runtime::SessionServiceRuntimeExt as _;
        let read = service
            .runtime_adapter
            .list_session_inputs(&receiver_session, 0)
            .await
            .expect("the runtime lists the receiver's inputs");
        read.waiting
            .iter()
            .chain(&read.running)
            .filter(|row| {
                row.origin_peer_id()
                    .and_then(|peer| peer.parse::<uuid::Uuid>().ok())
                    == Some(kept_peer.0)
            })
            .map(|row| row.input_id.0)
            .collect::<std::collections::BTreeSet<_>>()
    };
    let enough = std::cell::Cell::new(false);
    let sending = async {
        while !enough.get() {
            send_request(&service, &handle, ("l-2", &kept_session), "w-1").await;
        }
    };
    let reading = async {
        let started = std::time::Instant::now();
        let mut reads = 0_u32;
        let mut held = None;
        for _ in 0..10_000 {
            reads += 1;
            let before_the_read = kept_backlog().await;
            let answer = handle
                .member_inbox_seen_by(&HostSight::KeptHidden, &receiver, 16)
                .await
                .expect("the viewer reads the receiver's inbox");
            let after_the_read = kept_backlog().await;
            if before_the_read
                .intersection(&after_the_read)
                .next()
                .is_some()
            {
                held = Some(answer);
                break;
            }
            tokio::task::yield_now().await;
        }
        enough.set(true);
        // How far the scene was from its bounds, for whoever reads a slow run.
        eprintln!(
            "the held read was read {reads} of at most 10000, {:?} into the scene",
            started.elapsed()
        );
        held
    };
    let ((), held) = tokio::time::timeout(std::time::Duration::from_mins(2), async {
        tokio::join!(sending, reading)
    })
    .await
    .expect("the scene ends within 120 s");
    let held =
        held.expect("an input of the kept sender waited or ran through one of the viewer's reads");
    assert_eq!(
        held, before,
        "a hidden sender's input that waits or runs changes nothing the viewer is shown"
    );
    assert_eq!(format!("{held:?}"), format!("{before:?}"));
}

/// A host's own sight for a viewer that is no member of the mob.
enum HostSight {
    /// The viewer is shown no member whose row carries `kept_for`, and is
    /// not entitled to every member.
    KeptHidden,
    /// The viewer is entitled to every member.
    Everyone,
}

impl crate::MemberInboxSight for HostSight {
    fn hides(&self, _member: &AgentIdentity, labels: &Labels) -> bool {
        matches!(self, Self::KeptHidden) && labels.contains_key("kept_for")
    }

    fn shows_every_member(&self) -> bool {
        matches!(self, Self::Everyone)
    }
}
