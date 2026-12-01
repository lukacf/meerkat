//! Rows of the inbox read: what the queue's owner says of the items it
//! holds and of the items it handed off.

use super::*;

/// A receiver with its peer authority and a runtime finalizer, and two
/// senders it trusts and that trust it.
async fn receiver_with_two_senders(
    prefix: &str,
) -> (
    Arc<CommsRuntime>,
    Arc<CommsRuntime>,
    Arc<CommsRuntime>,
    String,
    Arc<meerkat_runtime::TestPeerIngressRuntimeFinalizer>,
) {
    let suffix = Uuid::new_v4().simple().to_string();
    let receiver_name = format!("{prefix}-receiver-{suffix}");
    let receiver = Arc::new(CommsRuntime::inproc_only(&receiver_name).expect("receiver runtime"));
    let finalizer = install_test_peer_ingress_runtime(receiver.as_ref());
    let mut senders = Vec::new();
    // The receiver has one generated trust owner: the first sender's trust
    // installs it, and the second sender is added under the same owner.
    let mut receiver_owner: Option<Arc<meerkat_runtime::HandleDslAuthority>> = None;
    for label in ["first", "second"] {
        let sender_name = format!("{prefix}-{label}-{suffix}");
        let sender = Arc::new(CommsRuntime::inproc_only(&sender_name).expect("sender runtime"));
        add_trusted_peer_with_generated_authority(
            sender.as_ref(),
            trusted_descriptor(
                &receiver_name,
                receiver.public_key(),
                &format!("inproc://{receiver_name}"),
            ),
        )
        .await;
        let sender_descriptor = trusted_descriptor(
            &sender_name,
            sender.public_key(),
            &format!("inproc://{sender_name}"),
        );
        match receiver_owner.clone() {
            None => {
                receiver_owner = Some(
                    add_trusted_peer_with_generated_authority(receiver.as_ref(), sender_descriptor)
                        .await,
                );
            }
            Some(owner) => {
                let projection = test_projection_add_authority_with_dsl(owner, &sender_descriptor);
                CoreCommsRuntime::apply_trust_mutation(
                    receiver.as_ref(),
                    CommsTrustMutation::AddTrustedPeer {
                        authority: projection.authority,
                        peer: sender_descriptor,
                    },
                )
                .await
                .expect("the receiver trusts the second sender under the same owner");
            }
        }
        senders.push(sender);
    }
    let second = senders.pop().expect("second sender");
    let first = senders.pop().expect("first sender");
    (first, second, receiver, receiver_name, finalizer)
}

/// One plain message from `sender` to the receiver, sent on a task of its
/// own: the send answers only once the receiver's runtime took the item.
fn send_message(
    sender: &Arc<CommsRuntime>,
    receiver: &Arc<CommsRuntime>,
    receiver_name: &str,
    body: &str,
) -> tokio::task::JoinHandle<Result<SendReceipt, SendError>> {
    let sender = Arc::clone(sender);
    let cmd = CommsCommand::PeerMessage {
        objective_id: None,
        content_taint: None,
        blocks: None,
        to: peer_route(receiver_name, receiver.public_key()),
        body: body.to_string(),
        handling_mode: meerkat_core::types::HandlingMode::Queue,
        in_reply_to: None,
    };
    tokio::spawn(async move { CoreCommsRuntime::send(sender.as_ref(), cmd).await })
}

/// The receiver's inbox snapshot once its queue holds `queued` items.
async fn snapshot_with_queued(
    receiver: &Arc<CommsRuntime>,
    queued: usize,
) -> meerkat_core::PeerIngressInboxSnapshot {
    timeout(Duration::from_secs(30), async {
        loop {
            let snapshot = CoreCommsRuntime::peer_ingress_inbox_snapshot(receiver.as_ref())
                .await
                .expect("classified inbox snapshot");
            if snapshot.queue.total_count == queued {
                return snapshot;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the queue reaches the expected depth within 30 s")
}

/// The receiver's runtime takes the queue's head, and the send that waited
/// for it answers as accepted.
async fn deliver_head(
    receiver: &Arc<CommsRuntime>,
    finalizer: &Arc<meerkat_runtime::TestPeerIngressRuntimeFinalizer>,
    send: tokio::task::JoinHandle<Result<SendReceipt, SendError>>,
) {
    spawn_runtime_finalization(Arc::clone(receiver), Arc::clone(finalizer))
        .await
        .expect("the runtime finalizes the exact claim");
    match send.await.expect("the send task ends") {
        Ok(SendReceipt::PeerMessageSent { delivery, .. }) => assert_eq!(
            delivery,
            meerkat_core::comms::PeerDeliveryOutcome::DurablyResolved {
                outcome: meerkat_core::PeerIngressTerminalOutcomeKind::Accepted,
            }
        ),
        other => panic!("expected an accepted peer message, got: {other:?}"),
    }
}

/// The queue's owner says when each queued item entered the queue, and keeps
/// what it handed off as typed rows: the sender, the two clocks and the
/// outcome, each sender's most recent ones in that sender's own entry, and
/// none of the content. It says so
/// through the inbox snapshot; the released queue snapshot answers what it
/// answered.
#[tokio::test]
async fn the_queue_says_when_an_item_was_queued_and_keeps_what_it_delivered_by_sender() {
    let started = meerkat_core::time_compat::SystemTime::now();
    let (first, second, receiver, receiver_name, finalizer) =
        receiver_with_two_senders("inbox-read").await;
    let first_id = crate::router::peer_id_from_pubkey(&first.public_key());
    let second_id = crate::router::peer_id_from_pubkey(&second.public_key());

    // Queued and not yet taken: the entry names its sender and the snapshot
    // says when it entered the queue.
    let send = send_message(&first, &receiver, &receiver_name, "private text one");
    let queued = snapshot_with_queued(&receiver, 1).await;
    let entry = &queued.queue.queued_entries[0];
    assert_eq!(entry.kind, meerkat_core::PeerIngressKind::Message);
    assert_eq!(entry.canonical_peer_id, Some(first_id));
    assert_eq!(
        queued.queued_at.len(),
        1,
        "one clock for the one queued item"
    );
    let enqueued_at = queued
        .enqueued_at(entry.raw_item_id)
        .expect("the snapshot says when the queued item entered the queue");
    assert!(
        enqueued_at >= started && enqueued_at <= meerkat_core::time_compat::SystemTime::now(),
        "the entry says when it entered the queue: {enqueued_at:?}, the row started at {started:?}"
    );
    assert!(queued.recent_delivered_without_sender.is_empty());
    assert!(queued.delivered_by_sender.is_empty());
    // The queue says its own bound beside its depth.
    assert!(
        queued.capacity >= queued.queue.total_count && queued.capacity > 0,
        "depth {} of capacity {}",
        queued.queue.total_count,
        queued.capacity
    );

    // Taken by the runtime: the queue is empty, and the hand-off is a row of
    // its sender's own entry.
    deliver_head(&receiver, &finalizer, send).await;
    let after_one = snapshot_with_queued(&receiver, 0).await;
    assert_eq!(after_one.delivered_by_sender.len(), 1, "one sender");
    assert_eq!(
        after_one.delivered_by_sender[0].recent.len(),
        1,
        "one hand-off, one row"
    );
    assert!(
        after_one.recent_delivered_without_sender.is_empty(),
        "an item with a sender is kept with its sender only"
    );
    let delivered = &after_one.delivered_by_sender[0].recent[0];
    assert_eq!(delivered.raw_item_id, entry.raw_item_id);
    assert_eq!(delivered.kind, meerkat_core::PeerIngressKind::Message);
    assert_eq!(delivered.canonical_peer_id, Some(first_id));
    assert_eq!(delivered.display_name, entry.display_name);
    assert_eq!(delivered.enqueued_at, enqueued_at);
    assert!(delivered.delivered_at >= delivered.enqueued_at);
    assert_eq!(
        delivered.outcome,
        meerkat_core::PeerIngressDeliveredOutcome::Runtime(
            meerkat_core::PeerIngressTerminalOutcomeKind::Accepted
        )
    );
    assert_eq!(
        delivered.runtime_input_id,
        after_one
            .queue
            .last_delivery_correlation
            .as_ref()
            .and_then(|correlation| correlation.runtime_input_id.clone()),
        "the row names the runtime input the item became"
    );
    assert!(delivered.runtime_input_id.is_some());

    // Two more, one from each sender: each sender's rows are its own, and
    // the senders stand by their last hand-off, the oldest first.
    let send = send_message(&second, &receiver, &receiver_name, "private text two");
    snapshot_with_queued(&receiver, 1).await;
    deliver_head(&receiver, &finalizer, send).await;
    let send = send_message(&first, &receiver, &receiver_name, "private text three");
    snapshot_with_queued(&receiver, 1).await;
    deliver_head(&receiver, &finalizer, send).await;

    let after_three = snapshot_with_queued(&receiver, 0).await;
    assert_eq!(
        after_three
            .delivered_by_sender
            .iter()
            .map(|entry| (entry.canonical_peer_id, entry.recent.len()))
            .collect::<Vec<_>>(),
        vec![(second_id, 1), (first_id, 2)]
    );
    assert!(
        after_three.delivered_by_sender.iter().all(|entry| entry
            .recent
            .iter()
            .all(|row| row.canonical_peer_id == Some(entry.canonical_peer_id))),
        "a sender's entry holds that sender's rows only"
    );
    assert_eq!(after_three.delivered_from_uncounted_senders, 0);
    assert_eq!(after_three.queue.terminal_outcomes.accepted, 3);

    // One sender sends more than a sender's bound: its own rows are the most
    // recent ones up to the bound, and the other sender's rows are exactly
    // what they were.
    let entry_of = |snapshot: &meerkat_core::PeerIngressInboxSnapshot,
                    sender: meerkat_core::comms::PeerId| {
        snapshot
            .delivered_by_sender
            .iter()
            .find(|entry| entry.canonical_peer_id == sender)
            .cloned()
    };
    let first_before = entry_of(&after_three, first_id).expect("the first sender has an entry");
    let more = meerkat_core::PEER_INGRESS_RECENT_DELIVERED_PER_SENDER + 3;
    for _ in 0..more {
        let send = send_message(&second, &receiver, &receiver_name, "private text more");
        snapshot_with_queued(&receiver, 1).await;
        deliver_head(&receiver, &finalizer, send).await;
    }
    let after_many = snapshot_with_queued(&receiver, 0).await;
    assert_eq!(
        entry_of(&after_many, first_id),
        Some(first_before),
        "one sender's traffic takes no row from another sender"
    );
    assert_eq!(after_many.delivered_by_sender.len(), 2);
    let second_entry = entry_of(&after_many, second_id).expect("the second sender has an entry");
    assert_eq!(
        second_entry.recent.len(),
        meerkat_core::PEER_INGRESS_RECENT_DELIVERED_PER_SENDER
    );

    // No row holds what was said.
    let said = format!("{:?}", after_many.delivered_by_sender);
    assert!(
        !said.contains("private text"),
        "a delivered row holds no content: {said}"
    );

    // The released read answers what it answered: the queued surface, which
    // the inbox snapshot holds unchanged beside the new facts.
    let released = CoreCommsRuntime::peer_ingress_queue_snapshot(receiver.as_ref())
        .await
        .expect("classified queue snapshot");
    assert_eq!(released, after_many.queue);
}
