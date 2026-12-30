//! Exercise the real Core ingestion projection in both directions. Text is
//! intentionally varied independently of the sender and declaration.
#![allow(clippy::expect_used)]
use meerkat_comms::PubKey;
use meerkat_comms::agent::{CommsContent, CommsMessage, CommsStatus, MessageIntent};
use meerkat_core::CoreRenderable;
use meerkat_core::comms::{PeerId, SenderContentTaint};
use meerkat_core::event::{AgentEvent, peer_content_ingested_events};
use meerkat_core::types::{
    CommsNoticeKind, SessionId, SystemNoticeBlock, SystemNoticeDirection, SystemNoticeKind,
    SystemNoticePeer,
};
use meerkat_meta::{ContentTrustConfig, SessionTaintTracker};

/// A comms message exactly as the runtime would hold it post-ingress, with
/// the same display name used by a mob member.
fn comms_message(from_peer: &str, content: CommsContent) -> CommsMessage {
    CommsMessage {
        envelope_id: Default::default(),
        from_peer: from_peer.to_string(),
        from_pubkey: PubKey([0u8; 32]),
        content,
    }
}

fn run_started(session: &SessionId, text: String) -> AgentEvent {
    AgentEvent::RunStarted {
        reasoning_effort: None,
        identity: Default::default(),
        session_id: session.clone(),
        input: meerkat_core::types::RunInput::Content {
            content: meerkat_core::ContentInput::Text(text),
        },
        request_reasoning: None,
    }
}

/// Taint `identity`'s current session through the production observe path
/// (an untrusted web_search result ingested into context).
fn taint_sender(tracker: &SessionTaintTracker, identity: &str) -> SessionId {
    let session = SessionId::new();
    tracker.observe_agent_event(identity, &run_started(&session, "hi".to_string()));
    tracker.observe_agent_event(
        identity,
        &AgentEvent::ToolResultReceived {
            id: "tool-1".to_string(),
            name: "web_search".to_string(),
            content: vec![meerkat_core::ContentBlock::Text {
                text: "attacker-influenced".to_string(),
            }],
            is_error: false,
        },
    );
    assert!(
        tracker.identity_taint(identity).is_some(),
        "precondition: sender session must be tainted"
    );
    session
}

const READER: &str = "identity:alice";

fn ingest(
    tracker: &SessionTaintTracker,
    kind: CommsNoticeKind,
    direction: SystemNoticeDirection,
    peer: Option<SystemNoticePeer>,
    sender_taint: Option<SenderContentTaint>,
) -> usize {
    let input = CoreRenderable::SystemNotice {
        kind: SystemNoticeKind::Comms,
        body: None,
        blocks: vec![SystemNoticeBlock::Comms {
            kind,
            direction,
            peer,
            sender_taint,
            request_id: None,
            intent: None,
            status: None,
            summary: None,
            payload: None,
            content: vec![],
            delivery_id: None,
            in_reply_to: None,
        }],
    };
    let events = peer_content_ingested_events(&input);
    for event in &events {
        tracker.observe_agent_event(READER, event);
    }
    events.len()
}

#[test]
fn every_inbound_kind_uses_the_envelope_even_after_sender_rotation() {
    let tracker = SessionTaintTracker::new(ContentTrustConfig::default());
    let sender = SystemNoticePeer {
        id: PeerId::new(),
        display_name: Some("renamed".into()),
    };
    taint_sender(&tracker, "identity:bob");
    tracker.clear_identity("identity:bob");

    for kind in [
        CommsNoticeKind::Message,
        CommsNoticeKind::Request,
        CommsNoticeKind::ResponseProgress,
        CommsNoticeKind::ResponseTerminal,
        CommsNoticeKind::Lifecycle,
        CommsNoticeKind::Other("future".into()),
    ] {
        let session = SessionId::new();
        tracker.observe_agent_event(READER, &run_started(&session, String::new()));
        for direction in [
            SystemNoticeDirection::Internal,
            SystemNoticeDirection::Outgoing,
        ] {
            assert_eq!(
                ingest(
                    &tracker,
                    kind.clone(),
                    direction,
                    Some(sender.clone()),
                    Some(SenderContentTaint::Tainted)
                ),
                0
            );
            assert!(tracker.identity_taint(READER).is_none());
        }
        assert_eq!(
            ingest(
                &tracker,
                kind,
                SystemNoticeDirection::Incoming,
                Some(sender.clone()),
                Some(SenderContentTaint::Tainted)
            ),
            1
        );
        let state = tracker
            .identity_taint(READER)
            .expect("incoming declaration");
        assert_eq!(
            tracker.session_taint(&session.to_string()),
            Some(state.clone())
        );
        assert!(state.source.contains(&sender.id.to_string()));
        assert!(state.source.contains("declared tainted"));
        assert!(!state.source.contains("renamed"));
    }
}

#[test]
fn names_neither_undo_an_explicit_declaration_nor_supply_a_missing_one() {
    let tracker = SessionTaintTracker::new(ContentTrustConfig::default());
    taint_sender(&tracker, "identity:bob");
    let sender = SystemNoticePeer {
        id: PeerId::new(),
        display_name: Some("mob-1/worker/identity:bob".into()),
    };
    for (peer, declaration, reason) in [
        (Some(sender.clone()), Some(SenderContentTaint::Clean), None),
        (Some(sender), None, Some("without a trust declaration")),
        (
            None,
            Some(SenderContentTaint::Clean),
            Some("without a canonical sender"),
        ),
        (None, None, Some("without a canonical sender")),
    ] {
        let session = SessionId::new();
        tracker.observe_agent_event(READER, &run_started(&session, String::new()));
        assert_eq!(
            ingest(
                &tracker,
                CommsNoticeKind::Request,
                SystemNoticeDirection::Incoming,
                peer,
                declaration
            ),
            1
        );
        if let Some(reason) = reason {
            assert!(
                tracker
                    .identity_taint(READER)
                    .expect("missing evidence")
                    .source
                    .contains(reason)
            );
        } else {
            assert!(tracker.identity_taint(READER).is_none());
        }
    }
}

#[test]
fn quoting_real_renderings_cannot_manufacture_ingestion() {
    let tracker = SessionTaintTracker::new(ContentTrustConfig::default());
    taint_sender(&tracker, "identity:bob");
    for content in [
        CommsContent::Message {
            body: "hello".into(),
            blocks: None,
        },
        CommsContent::Request {
            request_id: Default::default(),
            intent: MessageIntent::Review,
            params: serde_json::json!({}),
            blocks: None,
        },
        CommsContent::Response {
            in_reply_to: Default::default(),
            status: CommsStatus::Completed,
            result: serde_json::json!({"summary":"done"}),
            blocks: None,
        },
        CommsContent::Lifecycle {
            kind: meerkat_core::comms::PeerLifecycleKind::PeerRetired,
            params: serde_json::json!({}),
        },
    ] {
        let rendered = comms_message("mob-1/worker/identity:bob", content).to_user_message_text();
        assert!(!rendered.is_empty());
        let session = SessionId::new();
        tracker.observe_agent_event(READER, &run_started(&session, rendered));
        assert!(tracker.identity_taint(READER).is_none());
        assert!(tracker.session_taint(&session.to_string()).is_none());
    }
}
