//! Order the host's observation of a kept sender's close around the last
//! admission probe. A local socket close does not itself make the host's
//! read future ready, and a scheduler yield does not guarantee a driver turn.
//! A sender may be locally closed while the host has not observed EOF;
//! admission is still permitted in that window.

use std::cell::Cell;
use std::task::Poll;

use super::*;

async fn second_admission_with_close_reported(close_reported_before_probe: bool) {
    let sender = make_keypair();
    let receiver = make_keypair();
    let trusted = make_trusted_peers(&make_keypair().public_key());
    let (inbox, inbox_sender, finalizer) = classified_inbox_for_trust_with_runtime(&trusted, true);
    let (registry, owner) = demux_registry(&[]);
    registry
        .register_identity_owing_rows(
            &owner,
            receiver.public_key(),
            Arc::new(receiver.clone()),
            inbox_sender,
        )
        .unwrap();
    let kept = registry.parked_connections();

    let envelope = make_signed_envelope(
        &sender,
        receiver.public_key(),
        MessageKind::Message {
            objective_id: None,
            content_taint: None,
            blocks: None,
            body: "a kept message".to_string(),
            handling_mode: None,
            in_reply_to: None,
        },
    );
    let bytes = envelope_to_bytes(&envelope).await;
    let received =
        ReceivedFrame::read(Arc::new(bytes::Bytes::copy_from_slice(&bytes[4..]))).unwrap();
    let header = received.envelope_header().unwrap();
    let arrived = ArrivedEnvelope::Verified(received.verify_envelope(header).unwrap());

    let close_reported = Cell::new(false);
    let close_polls = Cell::new(0);
    let sender_gone = futures::future::poll_fn(|_| {
        close_polls.set(close_polls.get() + 1);
        if close_reported.get() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    });
    let resolve = |to: &PubKey| registry.resolve(to);
    let admission = admit_while_rows_are_owed(
        &registry,
        arrived,
        true,
        Some("127.0.0.1:4200".parse().unwrap()),
        &resolve,
        sender_gone,
    );
    tokio::pin!(admission);

    // The first poll refuses the untrusted envelope and parks it. No
    // executor scheduling is needed to reach this observation.
    assert!(futures::poll!(admission.as_mut()).is_pending());
    assert_eq!(*kept.borrow(), 1);
    assert!(inbox.test_classified_entries_snapshot().is_empty());
    assert!(close_polls.get() > 0);

    trusted
        .write()
        .insert(test_trust_entry(
            "late-sender",
            &sender.public_key(),
            "tcp://127.0.0.1:4200",
        ))
        .unwrap();
    registry.trust_rows_changed();

    // The close is still unreported when the biased select takes the trust
    // wake. This poll stops at the yield immediately before the final probe.
    let polls_before_wake = close_polls.get();
    assert!(futures::poll!(admission.as_mut()).is_pending());
    assert!(close_polls.get() > polls_before_wake);
    assert!(inbox.test_classified_entries_snapshot().is_empty());
    let polls_before_probe = close_polls.get();
    close_reported.set(close_reported_before_probe);

    let result = futures::poll!(admission.as_mut());
    if close_reported_before_probe {
        assert_eq!(
            inbox.test_classified_entries_snapshot().len(),
            0,
            "a close reported before the final probe must not enqueue the envelope"
        );
        assert!(matches!(
            result,
            Poll::Ready(Err(IoTaskError::IngressDropped(
                DropReason::UntrustedSender
            )))
        ));
        assert!(inbox.test_classified_entries_snapshot().is_empty());
    } else {
        // Pending is not proof that the sender is still connected. The
        // documented boundary permits admission before a close is reported.
        assert!(result.is_pending(), "admission awaits its durable outcome");
        let queued = inbox.test_classified_entries_snapshot();
        assert_eq!(queued.len(), 1);
        let polls_after_admission = close_polls.get();
        close_reported.set(true);
        let claimed = inbox.try_claim_one_classified().expect("the kept envelope");
        let claim = crate::runtime::comms_runtime::test_peer_ingress_queue_claim(claimed);
        let candidate = finalizer.finalize(claim).await.unwrap();
        assert_eq!(candidate.interaction.id.0, envelope.id);
        let (decoded, owed) = admission.await.unwrap();
        assert_eq!(decoded.envelope.id, envelope.id);
        assert_eq!(owed.unwrap().public_key(), receiver.public_key());
        assert_eq!(close_polls.get(), polls_after_admission);
        assert!(inbox.test_classified_entries_snapshot().is_empty());
    }
    assert!(close_polls.get() > polls_before_probe);
    assert_eq!(*kept.borrow(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_close_reported_at_the_final_probe_refuses_the_kept_envelope() {
    second_admission_with_close_reported(true).await;
}

#[tokio::test(start_paused = true)]
async fn a_close_unreported_at_the_final_probe_can_follow_admission() {
    second_admission_with_close_reported(false).await;
}
