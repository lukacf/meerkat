//! What the supervisor bridge answers for a command larger than one frame of
//! the stream transport to a placed member's host.

use super::*;
use crate::runtime::bridge_protocol::{
    BridgeCommand, BridgeDeliveryPayload, SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
};

/// A delivery to a placed member whose content is larger than one frame is
/// refused as too large, with the limit and its size, before the bridge
/// connects: the listener of the member's host sees no connection.
#[tokio::test]
async fn a_member_input_delivery_over_one_frame_is_refused_as_too_large_before_any_connection() {
    let suffix = uuid::Uuid::new_v4();
    let config = crate::runtime::builder::ControllingAcceptorConfig::new(
        "127.0.0.1:0".parse().expect("loopback address"),
        None,
        Arc::new(NoLocalAcceptorMaterial),
    );
    let bridge = MobSupervisorBridge::new_with_controlling_acceptor(
        &crate::MobId::from(format!("mob/bridge-oversize-delivery-{suffix}")),
        SupervisorAuthorityRecord::generate(SUPERVISOR_BRIDGE_PROTOCOL_VERSION),
        None,
        Some(config),
    )
    .await
    .expect("supervisor bridge should build");
    let member_authority = SupervisorAuthorityRecord::generate(SUPERVISOR_BRIDGE_PROTOCOL_VERSION);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the listener of the member's host");
    let address = listener.local_addr().expect("listener address");
    let member_host = TrustedPeerDescriptor::unsigned_with_pubkey(
        format!("placed-member-{suffix}"),
        member_authority.public_peer_id.clone(),
        *member_authority.keypair().public_key().as_bytes(),
        format!("tcp://{address}"),
    )
    .expect("descriptor of the member's host");
    bridge
        .trust_recipient(&member_host)
        .await
        .expect("trust the member's host");
    let supervisor = bridge
        .supervisor_spec_for_recipient(&member_host)
        .await
        .expect("supervisor descriptor");
    let limit = u64::from(meerkat_comms::transport::MAX_PAYLOAD_SIZE);
    let command = BridgeCommand::DeliverMemberInput(BridgeDeliveryPayload {
        objective_id: None,
        supervisor: supervisor.into(),
        epoch: 1,
        protocol_version: SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
        input_id: uuid::Uuid::new_v4().to_string(),
        transcript_interaction_id: None,
        content: meerkat_core::types::ContentInput::Text(
            "a".repeat(meerkat_comms::transport::MAX_PAYLOAD_SIZE as usize + 1024),
        ),
        handling_mode: HandlingMode::Queue,
        expected_member: None,
        system_prompt: None,
        injected_context: Vec::new(),
        transient_turn_context: None,
        turn: None,
        outcome_tracking: None,
        bounded_result_spec: None,
    });

    let refused = bridge
        .send_bridge_command_with_receipt(&member_host, &command, Duration::from_secs(5))
        .await;

    match refused {
        Err(MobError::CommsError(meerkat_core::comms::SendError::MessageTooLarge {
            limit_bytes,
            actual_bytes,
            largest_attachment,
        })) => {
            assert_eq!(limit_bytes, limit);
            assert!(actual_bytes > limit, "{actual_bytes}");
            assert_eq!(largest_attachment, None, "the delivery has no attachment");
        }
        other => panic!(
            "a delivery over one frame is refused as too large: {:?}",
            other.map(|_| "answered")
        ),
    }
    let connection = tokio::time::timeout(Duration::from_millis(200), listener.accept()).await;
    assert!(
        connection.is_err(),
        "the member's host sees no connection for the refused delivery"
    );
    bridge.shutdown().await;
}
