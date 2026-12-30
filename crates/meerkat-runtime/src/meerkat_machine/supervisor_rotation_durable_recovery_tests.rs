//! Rotation recovery through a real SQLite read and a cold runtime registration.
//! The released row carriers are unmodified writer bytes plus one framing LF.
//! Deliberately corrupt variants are made only in each test's private database.
#![cfg(feature = "sqlite-store")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use super::{
    GeneratedSupervisorBinding, GeneratedSupervisorRotationReceipt, MeerkatMachineCommand,
    MeerkatMachineCommandError, SupervisorRotationObservation,
};
use crate as meerkat_runtime;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::SupervisorBinding;
use meerkat_core::types::SessionId;
use meerkat_runtime::store::{
    MachineLifecycleObservation, RuntimeStore, RuntimeStoreError, RuntimeStoreWriteFence,
    RuntimeStoreWriteFenceOutcome, SqliteRuntimeStore, SupervisorAuthoritySnapshot,
    load_runtime_state,
};
use meerkat_runtime::{
    LogicalRuntimeId, MeerkatMachine, RuntimeSessionRegistrationOutcome, RuntimeState,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const WAIT: Duration = Duration::from_secs(10);
const ROWS: [(&str, &[u8]); 4] = [
    (
        "released017_previous.json",
        include_bytes!(
            "../../tests/fixtures/supervisor_rotation_recovery/released017_previous.json"
        ),
    ),
    (
        "released017_next.json",
        include_bytes!("../../tests/fixtures/supervisor_rotation_recovery/released017_next.json"),
    ),
    (
        "released021_previous.json",
        include_bytes!(
            "../../tests/fixtures/supervisor_rotation_recovery/released021_previous.json"
        ),
    ),
    (
        "released021_next.json",
        include_bytes!("../../tests/fixtures/supervisor_rotation_recovery/released021_next.json"),
    ),
];

fn released_rows() -> Vec<(String, Vec<u8>)> {
    let provenance: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/supervisor_rotation_recovery/provenance.json"
    ))
    .unwrap();
    ROWS.into_iter()
        .map(|(name, carrier)| {
            let row = carrier.strip_suffix(b"\n").expect("one framing LF");
            let entry = provenance["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["file"] == name)
                .expect("source receipt");
            assert_eq!(
                format!("{:x}", Sha256::digest(row)),
                entry["sha256"].as_str().unwrap()
            );
            assert_eq!(
                format!("{:x}", Sha256::digest(carrier)),
                entry["file_sha256"].as_str().unwrap()
            );
            (
                entry["runtime_id"].as_str().unwrap().to_owned(),
                row.to_vec(),
            )
        })
        .collect()
}

struct Fixture {
    dir: TempDir,
    path: PathBuf,
    runtime_id: LogicalRuntimeId,
    session_id: SessionId,
}

impl Fixture {
    fn write(runtime_id: &str, bytes: &[u8]) -> Self {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("runtime.sqlite3");
        drop(SqliteRuntimeStore::new(&path).expect("create real current store schema"));
        let connection = rusqlite::Connection::open(&path).unwrap();
        // The writer is deliberately below the encoder: the test must reach
        // the production reader even when current writes would refuse a row.
        assert_eq!(
            connection
                .execute(
                    "INSERT INTO runtime_states (runtime_id, runtime_state_json) VALUES (?1, ?2)",
                    rusqlite::params![runtime_id, bytes],
                )
                .unwrap(),
            1
        );
        drop(connection);
        Self {
            dir,
            path,
            runtime_id: LogicalRuntimeId::new(runtime_id),
            session_id: SessionId::parse(runtime_id.strip_prefix("rt:session:").unwrap()).unwrap(),
        }
    }

    fn open(&self) -> Arc<SqliteRuntimeStore> {
        Arc::new(SqliteRuntimeStore::new(&self.path).expect("cold reopen"))
    }

    fn raw(&self) -> Vec<u8> {
        rusqlite::Connection::open(&self.path)
            .unwrap()
            .query_row(
                "SELECT runtime_state_json FROM runtime_states WHERE runtime_id = ?1",
                [self.runtime_id.0.as_str()],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn close(self) {
        self.dir.close().expect("all fixture owners were released");
    }
}

async fn authority(
    store: &SqliteRuntimeStore,
    id: &LogicalRuntimeId,
) -> SupervisorAuthoritySnapshot {
    match store
        .observe_machine_lifecycle(id)
        .await
        .expect("read stored bytes")
    {
        MachineLifecycleObservation::Decoded { record, .. } => {
            record.supervisor_authority().clone()
        }
        other => panic!("expected a decoded lifecycle, got {other:?}"),
    }
}

// Compare to the independently parsed, hash-pinned wire input, not a second
// production decode: otherwise a lost history entry or swapped descriptor in
// the reader could become the expected result of the later live-state checks.
fn assert_decoded_authority_matches_wire(authority: &SupervisorAuthoritySnapshot, bytes: &[u8]) {
    let row: Value = serde_json::from_slice(bytes).unwrap();
    let wire = &row["supervisor_authority"];
    assert_eq!(wire["kind"], "with_rotation_history");
    assert_eq!(wire["current"]["kind"], "rotation_operation");
    let SupervisorAuthoritySnapshot::WithRotationHistory {
        current,
        terminal_receipts,
    } = authority
    else {
        panic!("the decoded authority must preserve both current and history variants");
    };
    let SupervisorAuthoritySnapshot::RotationOperation(current) = current.as_ref() else {
        panic!("the decoded current operation must retain its variant");
    };
    assert_receipt_matches_wire(current, &wire["current"]["rotation"]);
    let history = wire["terminal_receipts"].as_array().unwrap();
    assert_eq!(
        history.len(),
        1,
        "positive fixtures must contain the distinct older receipt"
    );
    assert_eq!(
        terminal_receipts.len(),
        history.len(),
        "no history receipt may disappear in decoding"
    );
    for raw in history {
        let id = raw["operation_id"].as_str().unwrap();
        assert_ne!(id, current.operation_id().to_string());
        let (_, decoded) = terminal_receipts
            .iter()
            .find(|(key, _)| key.to_string() == id)
            .expect("the wire's exact older operation ID must survive as the history key");
        assert_receipt_matches_wire(decoded, raw);
    }
}

fn assert_receipt_matches_wire(
    receipt: &meerkat_runtime::store::SupervisorRotationReceipt,
    wire: &Value,
) {
    use meerkat_runtime::store::{
        SupervisorRotationPersistencePhase as Phase, SupervisorRotationRejection as Rejection,
    };
    assert_eq!(
        receipt.operation_id().to_string(),
        wire["operation_id"].as_str().unwrap()
    );
    let expected_phase = match wire["phase"].as_str().unwrap() {
        "previous_revoke_pending" => Phase::PreviousRevokePending,
        "next_publish_pending" => Phase::NextPublishPending,
        "completed" => Phase::Completed,
        "rejected" => Phase::Rejected,
        other => panic!("unexpected fixture phase {other}"),
    };
    assert_eq!(receipt.phase(), expected_phase);
    let raw_rejection = wire
        .get("rejection")
        .expect("nullable rejection must be explicitly present");
    let expected_rejection = match raw_rejection {
        Value::Null => None,
        Value::String(value) => Some(match value.as_str() {
            "operation_conflict" => Rejection::OperationConflict,
            "not_bound" => Rejection::NotBound,
            "sender_mismatch" => Rejection::SenderMismatch,
            "target_epoch_not_advanced" => Rejection::TargetEpochNotAdvanced,
            "invalid_target" => Rejection::InvalidTarget,
            "unsupported_protocol_version" => Rejection::UnsupportedProtocolVersion,
            other => panic!("unexpected fixture rejection {other}"),
        }),
        other => panic!("unexpected fixture rejection value {other}"),
    };
    assert_eq!(receipt.rejection(), expected_rejection);
    for (decoded, raw) in [
        (receipt.previous(), &wire["previous"]),
        (receipt.next(), &wire["next"]),
    ] {
        assert_eq!(decoded.name(), raw["name"].as_str().unwrap());
        assert_eq!(decoded.peer_id(), raw["peer_id"].as_str().unwrap());
        assert_eq!(decoded.address(), raw["address"].as_str().unwrap());
        assert_eq!(
            decoded.signing_public_key(),
            raw["signing_public_key"].as_str().unwrap()
        );
        assert_eq!(decoded.epoch(), raw["epoch"].as_u64().unwrap());
    }
}

fn expected_live_receipt(
    receipt: &meerkat_runtime::store::SupervisorRotationReceipt,
) -> GeneratedSupervisorRotationReceipt {
    use super::dsl::{
        SupervisorRotationPhase as Phase, SupervisorRotationRejectionKind as Rejection,
    };
    use meerkat_runtime::store::{
        SupervisorRotationPersistencePhase as StoredPhase,
        SupervisorRotationRejection as StoredRejection,
    };
    let binding =
        |value: &meerkat_runtime::store::SupervisorBindingReceipt| GeneratedSupervisorBinding {
            name: value.name().into(),
            peer_id: value.peer_id().into(),
            address: value.address().into(),
            signing_public_key: value.signing_public_key().into(),
            epoch: value.epoch(),
        };
    GeneratedSupervisorRotationReceipt {
        operation_id: receipt.operation_id().to_string(),
        phase: match receipt.phase() {
            StoredPhase::PreviousRevokePending => Phase::PreviousRevokePending,
            StoredPhase::NextPublishPending => Phase::NextPublishPending,
            StoredPhase::Completed => Phase::Completed,
            StoredPhase::Rejected => Phase::Rejected,
        },
        rejection: receipt.rejection().map(|value| match value {
            StoredRejection::OperationConflict => Rejection::OperationConflict,
            StoredRejection::NotBound => Rejection::NotBound,
            StoredRejection::SenderMismatch => Rejection::SenderMismatch,
            StoredRejection::TargetEpochNotAdvanced => Rejection::TargetEpochNotAdvanced,
            StoredRejection::InvalidTarget => Rejection::InvalidTarget,
            StoredRejection::UnsupportedProtocolVersion => Rejection::UnsupportedProtocolVersion,
        }),
        previous: binding(receipt.previous()),
        next: binding(receipt.next()),
    }
}

async fn valid_cold_recovery(category: &str, case: &str, runtime_id: &str, bytes: &[u8]) {
    let fixture = Fixture::write(runtime_id, bytes);
    let store = fixture.open();
    assert_eq!(
        load_runtime_state(store.as_ref(), &fixture.runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Idle)
    );
    let expected = authority(&store, &fixture.runtime_id).await;
    assert_decoded_authority_matches_wire(&expected, bytes);
    assert_eq!(
        fixture.raw(),
        bytes,
        "a successful read does not rewrite the released row"
    );
    let machine = MeerkatMachine::persistent_without_blobs(store.clone()).unwrap();
    tokio::time::timeout(WAIT, machine.register_session(fixture.session_id.clone()))
        .await
        .expect("bounded cold registration")
        .expect("valid rotation recovery");
    assert!(
        machine
            .meerkat_machine_archive_snapshot(&fixture.session_id)
            .await
            .is_some()
    );
    let SupervisorAuthoritySnapshot::WithRotationHistory {
        current,
        terminal_receipts,
    } = &expected
    else {
        panic!("fixture must exercise both a current operation and retained history");
    };
    let SupervisorAuthoritySnapshot::RotationOperation(current) = current.as_ref() else {
        panic!("current operation");
    };
    assert!(!terminal_receipts.contains_key(&current.operation_id()));
    let live_current = expected_live_receipt(current);
    assert_eq!(
        machine
            .active_supervisor_rotation(&fixture.session_id)
            .await
            .unwrap(),
        Some(live_current),
        "active-current fields must be recovered into the live authority"
    );
    for receipt in std::iter::once(current).chain(terminal_receipts.values()) {
        let expected_live = expected_live_receipt(receipt);
        let observer = if expected_live.phase == super::dsl::SupervisorRotationPhase::Completed {
            &expected_live.next
        } else {
            &expected_live.previous
        };
        assert_eq!(
            machine
                .observe_supervisor_rotation(
                    &fixture.session_id,
                    expected_live.operation_id.clone(),
                    observer
                )
                .await
                .unwrap(),
            SupervisorRotationObservation::Found(expected_live),
            "each recovered live operation must expose its own full receipt"
        );
    }
    let phase = current.phase();
    use meerkat_runtime::store::SupervisorRotationPersistencePhase as Phase;
    let expected_binding = match phase {
        Phase::PreviousRevokePending | Phase::NextPublishPending => SupervisorBinding::Unbound,
        Phase::Completed | Phase::Rejected => {
            let bound = if phase == Phase::Rejected {
                current.previous()
            } else {
                current.next()
            };
            SupervisorBinding::Bound {
                name: bound.name().into(),
                peer_id: bound.peer_id().into(),
                address: bound.address().into(),
                signing_public_key: bound.signing_public_key().into(),
                epoch: bound.epoch(),
            }
        }
    };
    assert_eq!(
        machine.supervisor_binding(&fixture.session_id).await,
        expected_binding
    );
    assert_eq!(
        authority(&store, &fixture.runtime_id).await,
        expected,
        "cold recovery retains each operation's identities, epochs, phase and rejection"
    );
    tokio::time::timeout(WAIT, machine.try_unregister_session(&fixture.session_id))
        .await
        .expect("bounded fixture shutdown")
        .expect("checked unregister");
    drop(machine);
    drop(store);
    fixture.close();
    record_case(category, case, runtime_id, bytes, "recovered");
}

#[tokio::test]
async fn released_pending_rotation_rows_with_other_terminal_history_recover_from_sqlite() {
    for (runtime_id, bytes) in released_rows() {
        valid_cold_recovery(
            "released_compatibility",
            "released-row",
            &runtime_id,
            &bytes,
        )
        .await;
    }
}

#[tokio::test]
async fn terminal_current_and_other_terminal_history_recover_with_distinct_authorities() {
    let (runtime_id, bytes) = released_rows().pop().unwrap();
    for current_phase in ["completed", "rejected"] {
        for older_phase in ["completed", "rejected"] {
            let mut row: Value = serde_json::from_slice(&bytes).unwrap();
            let current = &mut row["supervisor_authority"]["current"]["rotation"];
            current["phase"] = json!(current_phase);
            current["rejection"] = if current_phase == "rejected" {
                json!("invalid_target")
            } else {
                Value::Null
            };
            let older = &mut row["supervisor_authority"]["terminal_receipts"][0];
            older["phase"] = json!(older_phase);
            older["rejection"] = if older_phase == "rejected" {
                json!("invalid_target")
            } else {
                Value::Null
            };
            // Older A@1 -> B@2, current B@2 -> C@3: even a rejected
            // current retains an authority at the completed history's high-water.
            valid_cold_recovery(
                "terminal_distinct_history",
                &format!("current={current_phase},older={older_phase}"),
                &runtime_id,
                &serde_json::to_vec(&row).unwrap(),
            )
            .await;
        }
    }
}

#[tokio::test]
async fn ordinary_binding_change_persists_the_new_binding_and_both_terminal_receipts() {
    use crate::store::SupervisorBindingReceipt;

    let (runtime_id, bytes) = released_rows().pop().unwrap();
    for phase in ["completed", "rejected"] {
        let mut row: Value = serde_json::from_slice(&bytes).unwrap();
        let rotation = &mut row["supervisor_authority"]["current"]["rotation"];
        rotation["phase"] = json!(phase);
        if phase == "rejected" {
            rotation["rejection"] = json!("invalid_target");
        }
        for advance in [false, true] {
            let fixture = Fixture::write(&runtime_id, &serde_json::to_vec(&row).unwrap());
            let store = fixture.open();
            let SupervisorAuthoritySnapshot::WithRotationHistory {
                current,
                mut terminal_receipts,
            } = authority(&store, &fixture.runtime_id).await
            else {
                panic!("expected current and history");
            };
            let SupervisorAuthoritySnapshot::RotationOperation(receipt) = *current else {
                panic!("expected terminal operation");
            };
            let live = expected_live_receipt(&receipt);
            let mut binding = if phase == "completed" {
                live.next
            } else {
                live.previous
            };
            assert!(
                terminal_receipts
                    .insert(receipt.operation_id(), receipt)
                    .is_none()
            );

            let machine = MeerkatMachine::persistent_without_blobs(store.clone()).unwrap();
            let session = &fixture.session_id;
            machine.register_session(session.clone()).await.unwrap();
            if advance {
                binding.epoch += 1;
                machine
                    .stage_supervisor_authorize(
                        session,
                        binding.name.clone(),
                        binding.peer_id.clone(),
                        binding.address.clone(),
                        binding.signing_public_key.clone(),
                        binding.epoch,
                    )
                    .await
                    .unwrap();
            } else {
                binding.address = "inproc://fresh-route".into();
                machine
                    .stage_supervisor_binding_route_refresh(
                        session,
                        binding.clone(),
                        Some(binding.peer_id.clone()),
                    )
                    .await
                    .unwrap();
            }
            machine
                .stage_supervisor_trust_published(session, binding.peer_id.clone(), binding.epoch)
                .await
                .unwrap();
            assert_eq!(
                authority(&store, &fixture.runtime_id).await,
                SupervisorAuthoritySnapshot::WithRotationHistory {
                    current: Box::new(SupervisorAuthoritySnapshot::Bound(
                        SupervisorBindingReceipt::new(
                            binding.name.clone(),
                            binding.peer_id.clone(),
                            binding.address.clone(),
                            binding.signing_public_key.clone(),
                            binding.epoch,
                        )
                    )),
                    terminal_receipts: terminal_receipts.clone(),
                }
            );
            // Reopen the exact committed bytes before unregister can change the row.
            let cold = Fixture::write(&runtime_id, &fixture.raw());
            machine.try_unregister_session(session).await.unwrap();
            drop(machine);
            drop(store);
            fixture.close();

            let restored = MeerkatMachine::persistent_without_blobs(cold.open()).unwrap();
            let session = &cold.session_id;
            restored.register_session(session.clone()).await.unwrap();
            assert!(
                restored
                    .active_supervisor_rotation(session)
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                restored.supervisor_binding(session).await,
                SupervisorBinding::Bound {
                    name: binding.name.clone(),
                    peer_id: binding.peer_id.clone(),
                    address: binding.address.clone(),
                    signing_public_key: binding.signing_public_key.clone(),
                    epoch: binding.epoch,
                }
            );
            for receipt in terminal_receipts.values() {
                assert_eq!(
                    restored
                        .observe_supervisor_rotation(
                            session,
                            receipt.operation_id().to_string(),
                            &binding,
                        )
                        .await
                        .unwrap(),
                    SupervisorRotationObservation::Found(expected_live_receipt(receipt)),
                );
            }
            restored.try_unregister_session(session).await.unwrap();
            drop(restored);
            cold.close();
        }
    }
}

#[tokio::test]
async fn rejected_invalid_target_evidence_is_valid_durable_history_and_current_data() {
    let (runtime_id, bytes) = released_rows().pop().unwrap();
    for rejection in ["invalid_target", "unsupported_protocol_version"] {
        let mut row: Value = serde_json::from_slice(&bytes).unwrap();
        for receipt in [
            "/supervisor_authority/current/rotation",
            "/supervisor_authority/terminal_receipts/0",
        ] {
            let receipt = row.pointer_mut(receipt).unwrap();
            receipt["phase"] = json!("rejected");
            receipt["rejection"] = json!(rejection);
            receipt["next"]["peer_id"] = json!("retained invalid peer evidence");
            receipt["next"]["signing_public_key"] = json!("retained invalid key evidence");
        }
        valid_cold_recovery(
            "valid_rejected_target_evidence",
            rejection,
            &runtime_id,
            &serde_json::to_vec(&row).unwrap(),
        )
        .await;
    }
}

#[derive(Default)]
struct FixtureFence(Mutex<()>);

impl RuntimeStoreWriteFence for FixtureFence {
    fn execute_if_current(
        &self,
        operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + '_>,
    ) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
        let _owned = self.0.lock().unwrap();
        operation()?;
        Ok(RuntimeStoreWriteFenceOutcome::Applied)
    }
}

fn malformed_rows(bytes: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    let base: Value = serde_json::from_slice(bytes).unwrap();
    let mut cases = Vec::new();
    let mut add = |name, row: Value| cases.push((name, serde_json::to_vec(&row).unwrap()));
    let mut row = base.clone();
    row["supervisor_authority"]["terminal_receipts"][0]["operation_id"] =
        row["supervisor_authority"]["current"]["rotation"]["operation_id"].clone();
    add("pending operation also appears in terminal history", row);
    let mut row = base.clone();
    row["supervisor_authority"]["current"]["rotation"]["operation_id"] = json!("not-a-uuid");
    add("invalid operation id", row);
    let mut row = base.clone();
    row["supervisor_authority"]["current"]["rotation"]
        .as_object_mut()
        .unwrap()
        .remove("rejection");
    add("missing required nullable rejection", row);
    let mut row = base.clone();
    row["supervisor_authority"]["terminal_receipts"][0]["phase"] = json!("previous_revoke_pending");
    add("nonterminal receipt in terminal history", row);
    let mut row = base.clone();
    let duplicate = row["supervisor_authority"]["terminal_receipts"][0].clone();
    row["supervisor_authority"]["terminal_receipts"]
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    add("duplicate history operation id", row);
    let mut row = base.clone();
    row["supervisor_authority"]["current"]["rotation"]["next"]["signing_public_key"] =
        json!("not-a-key");
    add("invalid pending target descriptor", row);
    let mut row = base;
    row["supervisor_authority"]["current"]["rotation"]["next"]["epoch"] = json!(2);
    add("nonadvancing pending target epoch", row);
    cases.push(("truncated durable JSON", bytes[..bytes.len() - 1].to_vec()));
    cases
}

#[tokio::test]
async fn malformed_rotation_bytes_are_refused_by_durable_load_and_cold_registration() {
    let mut cases = 0;
    for (runtime_id, original) in released_rows() {
        for (case, bytes) in malformed_rows(&original) {
            assert_malformed_recovery("malformed_released_row", &runtime_id, case, bytes).await;
            cases += 1;
        }
    }
    assert_eq!(cases, 32);
}

async fn assert_malformed_recovery(category: &str, runtime_id: &str, case: &str, bytes: Vec<u8>) {
    let fixture = Fixture::write(runtime_id, &bytes);
    let store = fixture.open();
    let observation = store
        .observe_machine_lifecycle(&fixture.runtime_id)
        .await
        .unwrap();
    let MachineLifecycleObservation::Malformed {
        evidence_digest,
        detail,
        ..
    } = observation
    else {
        panic!("{case}: stored malformed bytes were not classified as malformed");
    };
    assert!(!detail.is_empty(), "{case}");
    assert!(
        matches!(
            load_runtime_state(store.as_ref(), &fixture.runtime_id).await,
            Err(RuntimeStoreError::ReadFailed(_))
        ),
        "{case}: strict durable decoder must refuse"
    );
    assert_eq!(
        fixture.raw(),
        bytes,
        "{case}: failed load must preserve exact bytes"
    );
    let machine = MeerkatMachine::persistent_without_blobs(store.clone()).unwrap();
    let refused = tokio::time::timeout(WAIT, machine.register_session(fixture.session_id.clone()))
        .await
        .expect("bounded ordinary cold recovery")
        .expect_err(case);
    assert!(
        refused
            .to_string()
            .contains("runtime lifecycle evidence cannot be normalized safely"),
        "{case}: {refused}"
    );
    assert!(
        machine
            .meerkat_machine_archive_snapshot(&fixture.session_id)
            .await
            .is_none(),
        "{case}"
    );
    assert_eq!(
        fixture.raw(),
        bytes,
        "{case}: ordinary recovery must not normalize invalid bytes"
    );
    let command_error = tokio::time::timeout(
        WAIT,
        machine.execute_meerkat_machine_command(
            None,
            MeerkatMachineCommand::RegisterSession {
                session_id: fixture.session_id.clone(),
            },
        ),
    )
    .await
    .expect("bounded typed cold registration")
    .expect_err(case);
    let MeerkatMachineCommandError::Driver(crate::RuntimeDriverError::RecoveryRepairBlocked {
        evidence_digest: retained,
        reason,
    }) = command_error
    else {
        panic!("{case}: expected typed durable-recovery refusal, got {command_error}");
    };
    let raw_digest = format!("sha256:{:x}", Sha256::digest(&bytes));
    assert_eq!(
        evidence_digest, raw_digest,
        "{case}: evidence digest identifies the injected bytes"
    );
    assert_eq!(retained.as_deref(), Some(raw_digest.as_str()), "{case}");
    assert_eq!(
        reason, "runtime lifecycle evidence cannot be normalized safely",
        "{case}"
    );
    assert!(
        machine
            .meerkat_machine_archive_snapshot(&fixture.session_id)
            .await
            .is_none(),
        "{case}"
    );
    assert_eq!(
        fixture.raw(),
        bytes,
        "{case}: typed recovery refuses without rewriting"
    );
    let observed = machine
        .observe_cold_runtime_lifecycle(&fixture.session_id)
        .await
        .unwrap();
    let outcome = tokio::time::timeout(
        WAIT,
        machine.register_session_if_runtime_lifecycle_current(
            observed,
            Arc::new(FixtureFence::default()),
        ),
    )
    .await
    .expect("bounded conditional cold recovery");
    let RuntimeSessionRegistrationOutcome::RepairBlocked {
        evidence_digest: retained,
        reason,
    } = outcome
    else {
        panic!("{case}: malformed data did not produce typed RepairBlocked");
    };
    assert_eq!(
        retained.as_deref(),
        Some(evidence_digest.as_str()),
        "{case}"
    );
    assert!(!reason.is_empty(), "{case}");
    assert!(
        machine
            .meerkat_machine_archive_snapshot(&fixture.session_id)
            .await
            .is_none(),
        "{case}"
    );
    assert_eq!(
        fixture.raw(),
        bytes,
        "{case}: conditional recovery must preserve exact bytes"
    );
    drop(machine);
    drop(store);
    fixture.close();
    record_case(
        category,
        case,
        runtime_id,
        &bytes,
        "refused_without_rewrite",
    );
}

#[tokio::test]
async fn terminal_current_cannot_duplicate_its_id_in_the_stored_history() {
    let (runtime_id, bytes) = released_rows().pop().unwrap();
    for phase in ["completed", "rejected"] {
        let mut row: Value = serde_json::from_slice(&bytes).unwrap();
        let current = &mut row["supervisor_authority"]["current"]["rotation"];
        current["phase"] = json!(phase);
        current["rejection"] = if phase == "rejected" {
            json!("invalid_target")
        } else {
            Value::Null
        };
        // Unlike the generated authority's terminal map, the wire's history
        // must not duplicate the separately stored current receipt.
        let duplicate = current.clone();
        row["supervisor_authority"]["terminal_receipts"] = json!([duplicate]);
        assert_malformed_recovery(
            "terminal_current_same_id_refusal",
            &runtime_id,
            phase,
            serde_json::to_vec(&row).unwrap(),
        )
        .await;
    }
}

#[allow(clippy::print_stderr)]
fn record_case(category: &str, case: &str, runtime_id: &str, bytes: &[u8], outcome: &str) {
    eprintln!(
        "ROTATION_DURABLE_CASE {}",
        json!({
            "category": category, "case": case, "runtime_id": runtime_id,
            "raw_sha256": format!("{:x}", Sha256::digest(bytes)), "outcome": outcome,
        })
    );
}
