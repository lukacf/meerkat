//! Restore bytes written by published rkat 0.8.10, then use both live-token
//! admission families. This format does not persist bearer-token maps: the
//! test checks upgrade recovery and subsequent use, not token retention.
#![allow(clippy::expect_used, clippy::panic)]

use super::registered_runtime_authority_from_converged_record_id;
use crate::meerkat_machine::dsl::{self as mm, MeerkatMachineMutator};
use crate::store::MachineLifecycleObservation;
use sha2::{Digest, Sha256};

#[test]
fn live_tokens_work_after_recovery_from_released_0_8_10_lifecycle_bytes() {
    // Nextest supplies the remapped crate directory when an archived test
    // runs on another machine; a compile-time path would name its builder.
    let corpus = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("test runner supplies the crate directory"),
    )
    .join("tests/fixtures/v0_8_10_released_realm/corpus");
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(corpus.join("fixture-manifest.json")).expect("released fixture manifest"),
    )
    .expect("manifest JSON");
    assert_eq!(manifest["producer"]["artifact_origin"], "published_release");
    assert_eq!(manifest["producer"]["binary_version_output"], "rkat 0.8.10");
    assert_eq!(manifest["data_classification"], "synthetic_non_production");
    let database = corpus.join("realm/sessions.sqlite3");
    let bytes = std::fs::read(&database).expect("original released SQLite bytes");
    let digest = format!("{:x}", Sha256::digest(&bytes));
    let file = manifest["files"]
        .as_array()
        .expect("files")
        .iter()
        .find(|file| file["path"] == "realm/sessions.sqlite3")
        .expect("database manifest entry");
    assert_eq!(file["sha256"], digest);
    assert_eq!(
        digest,
        "4cf8aa0a6925e0f2e6465f2838d13e5ba94c8c436796e0d63e6d660de497c74c"
    );
    let connection = rusqlite::Connection::open_with_flags(
        format!("file:{}?mode=ro&immutable=1", database.display()),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )
    .expect("read-only original corpus");
    let (runtime, row): (String, Vec<u8>) = connection
        .query_row(
            "SELECT runtime_id, runtime_state_json FROM runtime_states",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("released lifecycle BLOB");
    assert_eq!(row.len(), 271);
    assert_eq!(
        format!("{:x}", Sha256::digest(&row)),
        "2db7e8cf7d319a7a704e26787978781cab546cb56ea16e97c4592074ee93aadc"
    );
    let MachineLifecycleObservation::Decoded { record, .. } =
        MachineLifecycleObservation::from_raw_record(&row)
    else {
        panic!("released lifecycle must still decode");
    };
    assert_eq!(record.record_version(), 4);
    let session = runtime
        .strip_prefix("rt:session:")
        .expect("released session runtime");
    let recovered = registered_runtime_authority_from_converged_record_id(
        &mm::SessionId::from(session),
        &mm::RuntimeEpochId::from("live-token-upgrade"),
        &record,
    )
    .expect("real cold-recovery helper accepts the released record");
    assert!(
        recovered
            .authority
            .state()
            .live_webrtc_token_channel_by_token
            .is_empty()
    );
    assert!(
        recovered
            .authority
            .state()
            .live_websocket_token_channel_by_token
            .is_empty()
    );
    for webrtc in [true, false] {
        let mut authority =
            mm::MeerkatMachineAuthority::recover_from_state(recovered.authority.state().clone())
                .expect("recovered native authority");
        authority
            .apply(mm::MeerkatMachineInput::ResolveLiveOpenAdmission {
                session_id: session.into(),
                channel_id: "channel".into(),
                llm_identity: mm::SessionLlmIdentity {
                    model: "synthetic".into(),
                    provider: mm::Provider::OpenAI,
                    self_hosted_server_id: None,
                    provider_params_repr: None,
                    auth_binding: None,
                },
                member_turn_reasoning: None,
            })
            .expect("open after recovery");
        let issue = if webrtc {
            mm::MeerkatMachineInput::RecordLiveWebrtcTokenIssued {
                session_id: session.into(),
                channel_id: "channel".into(),
                token: "token".into(),
                issued_at_ms: 1,
                ttl_ms: 2,
            }
        } else {
            mm::MeerkatMachineInput::RecordLiveWebsocketTokenIssued {
                session_id: session.into(),
                channel_id: "channel".into(),
                token: "token".into(),
                issued_at_ms: 1,
                ttl_ms: 2,
            }
        };
        authority.apply(issue).expect("issue after recovery");
        for (sequence, expected_admitted) in [(1, true), (2, false)] {
            let admission = if webrtc {
                mm::MeerkatMachineInput::ResolveLiveWebrtcAnswerAdmission {
                    session_id: session.into(),
                    channel_id: "channel".into(),
                    token: "token".into(),
                    observed_at_ms: 2,
                }
            } else {
                mm::MeerkatMachineInput::ResolveLiveWebsocketTokenAdmission {
                    session_id: session.into(),
                    channel_id: "channel".into(),
                    token: "token".into(),
                    observed_at_ms: 2,
                }
            };
            let result = authority
                .apply(admission)
                .expect("admission after recovery");
            assert_eq!(result.effects().len(), 1);
            let (admitted, rejection, public, actual_sequence) = match &result.effects()[0] {
                mm::MeerkatMachineEffect::LiveWebrtcAnswerAdmissionResolved {
                    admitted,
                    rejection,
                    public_error_class,
                    sequence,
                    ..
                } => (
                    *admitted,
                    rejection.map(|r| format!("{r:?}")),
                    public_error_class.map(|class| format!("{class:?}")),
                    *sequence,
                ),
                mm::MeerkatMachineEffect::LiveWebsocketTokenAdmissionResolved {
                    admitted,
                    rejection,
                    public_error_class,
                    sequence,
                    ..
                } => (
                    *admitted,
                    rejection.map(|r| format!("{r:?}")),
                    public_error_class.map(|class| format!("{class:?}")),
                    *sequence,
                ),
                other => panic!("unexpected admission effect: {other:?}"),
            };
            assert_eq!(admitted, expected_admitted);
            assert_eq!(
                rejection.as_deref(),
                (!expected_admitted).then_some("TokenAlreadyConsumed")
            );
            assert_eq!(
                public.as_deref(),
                (!expected_admitted).then_some(if webrtc {
                    "InvalidParams"
                } else {
                    "InvalidToken"
                })
            );
            assert_eq!(actual_sequence, sequence);
        }
    }
    assert_eq!(
        std::fs::read(database).expect("unchanged original corpus"),
        bytes
    );
}
