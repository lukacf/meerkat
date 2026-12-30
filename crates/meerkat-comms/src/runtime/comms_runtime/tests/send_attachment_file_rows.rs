//! Exercise the real send tools, routing, in-process queue and mark receipt.

use super::*;
use meerkat_core::artifact::{FileRevision, FileRight};
use meerkat_core::comms::{PeerFileAccess, PeerFileMetadata, PeerFileRefusal, PeerId};

fn pin() -> FileRevision {
    serde_json::from_value(json!({"realm":"team","artifact_id":"report","revision":3})).unwrap()
}

struct Lookup {
    denied: Option<PeerId>,
    seen: std::sync::Mutex<Vec<PeerId>>,
}

#[async_trait]
impl PeerFileAccess for Lookup {
    async fn stat(
        &self,
        peer: &PeerId,
        file: &FileRevision,
    ) -> Result<PeerFileMetadata, PeerFileRefusal> {
        self.seen.lock().unwrap().push(*peer);
        if Some(*peer) == self.denied || file != &pin() {
            return Err(PeerFileRefusal::NotReadable);
        }
        Ok(PeerFileMetadata {
            filename: "private.csv".into(),
            media_type: "text/csv".into(),
            size_bytes: 100 << 20,
            rights: vec![FileRight::Read],
        })
    }
}

fn install(pair: &Pair, denied: Option<PeerId>, receiver: bool) -> Arc<Lookup> {
    let host = Arc::new(Lookup {
        denied,
        seen: Default::default(),
    });
    pair.context.router.set_peer_file_access(host.clone());
    if receiver {
        CoreCommsRuntime::set_peer_file_access(pair.receiver.as_ref(), host.clone());
    }
    host
}

#[tokio::test]
async fn send_and_reply_carry_only_a_required_pin_without_a_blob_store() {
    let pair = sender_and_receiver_of_one_process(None).await;
    let host = install(&pair, None, true);
    for is_reply in [false, true] {
        let received = receive(&pair);
        let extra = json!({"attachments":[{"file":pin()}]});
        let sent = if is_reply {
            reply(
                &pair,
                json!({"body":"report","handling_mode":"queue","attachments":extra["attachments"]}),
            )
            .await
        } else {
            send(&pair, "report", extra).await
        }
        .expect("both peers have existing access");
        let (marks, body, image) = taken(received).await;
        assert_eq!(body, "report");
        assert_eq!(image, None);
        assert_eq!(
            serde_json::to_value(&marks).unwrap(),
            json!({"files":[pin()]})
        );
        assert_eq!(sent["marks_delivery"], json!({"taken":["files"]}));
        let mut seen = host.seen.lock().unwrap();
        assert_eq!(
            *seen,
            vec![
                pair.context.router.keypair_arc().public_key().to_peer_id(),
                pair.receiver.public_key().to_peer_id()
            ]
        );
        seen.clear();
    }
}

#[tokio::test]
async fn a_refused_pin_blocks_the_entire_handoff_before_delivery() {
    let pair = sender_and_receiver_of_one_process(Some(senders_store())).await;
    let both = json!({"attachments":[{"blob_id":DOCUMENT},{"file":pin()}]});
    for denied in [
        pair.context.router.keypair_arc().public_key().to_peer_id(),
        pair.receiver.public_key().to_peer_id(),
    ] {
        install(&pair, Some(denied), true);
        let args = send_arguments(&pair, "report", both.clone());
        let refusal = handle_tools_call_typed(
            &pair.context,
            "send_message",
            &args,
            &ToolDispatchContext::default(),
        )
        .await
        .unwrap_err();
        assert_eq!(
            refusal,
            CommsToolCallError::PeerFile(PeerFileRefusal::NotReadable)
        );
        let error = refusal.into_tool_error("send_message");
        assert!(
            error.to_string().contains("peer_file_not_readable"),
            "{error}"
        );
        assert!(!error.to_string().contains("private.csv"));
        let meerkat_core::error::ToolError::ExecutionFailedWithData { data, .. } = error else {
            panic!("expected structured refusal");
        };
        assert_eq!(
            data,
            json!({"refusal":{"code":"peer_file_not_readable"}, "sent":false})
        );
        assert_eq!(pair.receiver_queue_depth().await, 0);
    }
}

#[tokio::test]
async fn refusing_unknown_routes_and_missing_receiver_support_never_drops_the_pin() {
    for pair in [
        sender_and_receiver_of_one_process(None).await,
        sender_and_listening_receiver(None).await,
    ] {
        for stage in ["unbound", "sender-only", "different-hosts"] {
            if stage == "different-hosts" {
                install(&pair, None, true);
            }
            if stage != "unbound" {
                install(&pair, None, false);
            }
            let error = send(&pair, "report", json!({"attachments":[{"file":pin()}]}))
                .await
                .unwrap_err();
            assert!(error.contains("peer_files_unsupported"), "{error}");
            assert_eq!(pair.receiver_queue_depth().await, 0);
        }
    }
}

#[tokio::test]
async fn file_pins_reject_inline_spoofed_metadata_and_non_exact_revisions() {
    let pair = sender_and_receiver_of_one_process(None).await;
    let host = install(&pair, None, true);
    for entry in [
        json!({"file":pin(),"inline":true}),
        json!({"file":pin(),"blob_id":DOCUMENT}),
        json!({"file":pin(),"name":"fake"}),
        json!({"file":{"realm":"team","artifact_id":"report"}}),
        json!({"file":{"realm":"team","artifact_id":"report","revision":0}}),
        json!({"file":{"realm":"team","artifact_id":"report","revision":9007199254740992_u64}}),
    ] {
        send(&pair, "report", json!({"attachments":[entry]}))
            .await
            .unwrap_err();
    }
    assert!(host.seen.lock().unwrap().is_empty());
    assert_eq!(pair.receiver_queue_depth().await, 0);
}
