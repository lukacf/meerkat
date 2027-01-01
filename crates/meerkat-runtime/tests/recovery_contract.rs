// The shared rigs here use the crate's test faults and test-only readers:
// the target needs `test-support`, as the crate's test command passes it.
#![cfg(feature = "test-support")]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
//! Phase 0 external-boundary contract tests for runtime receipt/replay recovery.
//!
//! These exercise the real runtime store implementations and both runtime
//! drivers through one outside-in recovery matrix.

use std::sync::Arc;

use chrono::Utc;
use meerkat_core::BlobStore;
use meerkat_core::lifecycle::run_primitive::RunApplyBoundary;
use meerkat_core::lifecycle::{InputId, RunBoundaryReceipt, RunId};
use meerkat_core::types::SessionId;
#[cfg(feature = "sqlite-store")]
use meerkat_core::{IncrementalSessionStore as _, SessionStore as _};
use meerkat_runtime::SessionServiceRuntimeExt;
use meerkat_runtime::identifiers::LogicalRuntimeId;
use meerkat_runtime::input::{
    Input, InputDurability, InputHeader, InputOrigin, InputVisibility, PromptInput,
};
use meerkat_runtime::input_state::{
    InputLifecycleState, InputState, InputStatePersistenceRecord, InputStateSeed,
    InputTerminalOutcome, StoredInputState,
};
use meerkat_runtime::runtime_state::RuntimeState;
use meerkat_runtime::store::{
    InMemoryRuntimeStore, RuntimeStore, SerializedSessionSnapshot, load_runtime_state,
};
use meerkat_runtime::{EphemeralRuntimeDriver, MeerkatMachine};
use meerkat_store::MemoryBlobStore;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use uuid::Uuid;

#[cfg(feature = "sqlite-store")]
use meerkat_runtime::store::{
    PreparedHeadCanonicalProvisionalTail, PreparedRuntimeSessionCommit, SqliteRuntimeStore,
};
#[cfg(feature = "sqlite-store")]
use meerkat_store::SqliteSessionStore;

struct StoreHarness {
    name: &'static str,
    store: Arc<dyn RuntimeStore>,
    _tempdir: Option<TempDir>,
}

fn supported_store_harnesses() -> Vec<StoreHarness> {
    #[allow(unused_mut)]
    let mut harnesses = vec![StoreHarness {
        name: "memory",
        store: Arc::new(InMemoryRuntimeStore::new()),
        _tempdir: None,
    }];

    #[cfg(feature = "sqlite-store")]
    {
        let tempdir = TempDir::new().unwrap();
        let db_path = tempdir.path().join("runtime.sqlite3");
        let store = Arc::new(SqliteRuntimeStore::new(&db_path).unwrap());
        harnesses.push(StoreHarness {
            name: "sqlite",
            store,
            _tempdir: Some(tempdir),
        });
    }

    harnesses
}

fn memory_blob_store() -> Arc<dyn BlobStore> {
    Arc::new(MemoryBlobStore::new())
}

#[cfg(feature = "sqlite-store")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shared_sqlite_resume_observation_does_not_wait_for_an_unrelated_writer() {
    shared_sqlite_held_writer_read_probe(1024 * 1024, std::time::Duration::from_secs(1)).await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "explicit 136MB held-writer WholeBlob read; requires the exclusive native validation slot"]
async fn shared_sqlite_large_whole_blob_read_under_held_writer() {
    shared_sqlite_held_writer_read_probe(135_790_000, std::time::Duration::from_mins(1)).await;
}

#[cfg(feature = "sqlite-store")]
async fn shared_sqlite_held_writer_read_probe(
    payload_bytes: usize,
    cold_read_budget: std::time::Duration,
) {
    let fixture_started = std::time::Instant::now();
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("runtime.sqlite3");
    let store = Arc::new(SqliteRuntimeStore::new(&path).unwrap());
    let mut session = meerkat_core::Session::new();
    session.push(meerkat_core::types::Message::User(
        meerkat_core::types::UserMessage::text("x".repeat(payload_bytes)),
    ));
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    assert_eq!(commit_probe_session(&store, &session).await, 1);
    drop(session);
    let fixture_elapsed = fixture_started.elapsed();
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    let cold_started = std::time::Instant::now();
    let reader = tokio::spawn({
        let store = store.clone();
        async move {
            let observation = store.load_session_resume_observation(&runtime_id).await?;
            let snapshot = store
                .load_committed_whole_blob_snapshot(&runtime_id)
                .await?
                .expect("committed WholeBlob body");
            assert_eq!(snapshot.session().messages().len(), 1);
            assert!(snapshot.bytes().len() >= payload_bytes);
            eprintln!(
                "sqlite held-writer probe: payload_bytes={payload_bytes}, stored_body_bytes={}, decoded_messages={}, setup={fixture_elapsed:?}, cold_read={:?}",
                snapshot.bytes().len(),
                snapshot.session().messages().len(),
                cold_started.elapsed(),
            );
            Ok::<_, meerkat_runtime::RuntimeStoreError>(observation)
        }
    });
    let mut reader = reader;
    let observed = tokio::time::timeout(cold_read_budget, &mut reader).await;
    let cold_elapsed = cold_started.elapsed();
    // Release the writer even on failure: no detached test SQL may outlive
    // the fixture or consume the production 60-second busy budget.
    conn.execute_batch("ROLLBACK").unwrap();
    match observed {
        Ok(result) => assert!(result.unwrap().unwrap().session_authority().is_some()),
        Err(_) => {
            reader.await.unwrap().unwrap();
            panic!(
                "resume observation or WholeBlob materialization waited for an unrelated WAL writer"
            );
        }
    }
    assert!(cold_elapsed < cold_read_budget, "{cold_elapsed:?}");
}

#[cfg(feature = "sqlite-store")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shared_sqlite_concurrent_cold_resume_and_unregister_settle() {
    shared_sqlite_cold_resume_probe(&[1024 * 1024; 17], 3, false).await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit 562MB WholeBlob concurrency probe; requires the exclusive native validation slot"]
async fn shared_sqlite_large_whole_blob_cold_resume_and_unregister_settle() {
    // Rounded decimal-MB observations, each increased by 0.01MB. This is
    // synthetic byte pressure, not a copy of consumer transcripts or proof
    // of their message/input-state distribution. The observed vector totals
    // 561.94MB; this upper-rounded fixture totals 562.11MB.
    const PAYLOAD_BYTES: [usize; 17] = [
        135_790_000,
        133_550_000,
        98_830_000,
        49_390_000,
        32_760_000,
        25_640_000,
        21_140_000,
        10_250_000,
        9_810_000,
        8_700_000,
        8_400_000,
        7_110_000,
        7_080_000,
        4_940_000,
        4_070_000,
        2_710_000,
        1_940_000,
    ];
    shared_sqlite_cold_resume_probe(&PAYLOAD_BYTES, 3, true).await;
}

#[cfg(feature = "sqlite-store")]
async fn commit_probe_session(store: &SqliteRuntimeStore, session: &meerkat_core::Session) -> u64 {
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    // Match PersistentSessionService's WholeBlob control-snapshot path:
    // seal the typed session, then use the prepared boundary store contract.
    let committed = meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(
        session.clone(),
    ))
    .unwrap();
    let result = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(committed),
        )
        .await
        .unwrap();
    let authority = result.authority().unwrap().whole_blob().unwrap();
    assert_eq!(authority.session_id(), session.id());
    authority.store_revision()
}

#[cfg(feature = "sqlite-store")]
#[derive(Debug)]
struct ColdResumeProbeMeasurement {
    index: usize,
    body_started: std::time::Duration,
    body_finished: std::time::Duration,
    registered: std::time::Duration,
}

#[cfg(feature = "sqlite-store")]
async fn shared_sqlite_cold_resume_probe(
    payload_bytes: &[usize],
    writes_per_session: usize,
    require_largest_load_overlap: bool,
) {
    use std::time::{Duration, Instant};

    let fixture_started = Instant::now();
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("runtime.sqlite3");
    let store = Arc::new(SqliteRuntimeStore::new(&path).unwrap());
    let seeder =
        MeerkatMachine::persistent(store.clone(), memory_blob_store()).expect("persistent machine");
    let mut sessions = Vec::new();
    for &bytes in payload_bytes {
        let mut session = meerkat_core::Session::new();
        session.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("x".repeat(bytes)),
        ));
        assert_eq!(commit_probe_session(&store, &session).await, 1);
        seeder.register_session(session.id().clone()).await.unwrap();
        // Join the exact registration's teardown until terminal: the plain
        // unregister returns `UnregisterInProgress` once its 2 s caller grace
        // elapses while the saga keeps running, which a loaded parallel run
        // reaches, and the store is reopened below.
        let registration = seeder
            .current_session_registration_witness(session.id())
            .await
            .unwrap();
        assert!(
            seeder
                .unregister_session_registration_until_terminal_if_current(&registration)
                .await
                .unwrap()
        );
        sessions.push(session.id().clone());
    }
    drop(seeder);
    drop(store);
    let fixture_elapsed = fixture_started.elapsed();
    let fixture_body_bytes: u64 = {
        let conn = rusqlite::Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        conn.query_row(
            "SELECT sum(length(session_snapshot)) FROM runtime_whole_blob_bodies",
            [],
            |row| row.get(0),
        )
        .unwrap()
    };
    eprintln!(
        "sqlite probe fixture: sessions={}, payload_bytes={}, stored_body_bytes={fixture_body_bytes}, input_rows=0, setup={fixture_elapsed:?}",
        payload_bytes.len(),
        payload_bytes.iter().sum::<usize>(),
    );

    // Reopening and both cold-load/registration substeps count toward this
    // stage. Fixture construction, subsequent writes and cleanup do not.
    let cold_started = Instant::now();
    let store = Arc::new(SqliteRuntimeStore::new(&path).unwrap());
    let machine = Arc::new(
        MeerkatMachine::persistent(store.clone(), memory_blob_store()).expect("persistent machine"),
    );
    let barrier = Arc::new(tokio::sync::Barrier::new(sessions.len()));
    let mut tasks = tokio::task::JoinSet::new();
    for (index, session_id) in sessions.into_iter().enumerate() {
        let store = store.clone();
        let machine = machine.clone();
        let barrier = barrier.clone();
        tasks.spawn(async move {
            barrier.wait().await;
            let runtime_id = LogicalRuntimeId::for_session(&session_id);
            let observed = store
                .load_session_resume_observation(&runtime_id)
                .await
                .unwrap();
            assert!(observed.session_authority().is_some());
            let body_started = cold_started.elapsed();
            let snapshot = store
                .load_committed_whole_blob_snapshot(&runtime_id)
                .await
                .unwrap()
                .unwrap();
            let session = snapshot.session().clone();
            assert_eq!(session.id(), &session_id);
            drop(snapshot);
            let body_finished = cold_started.elapsed();
            let bindings = machine
                .prepare_bindings(session.id().clone())
                .await
                .unwrap();
            let registration = machine
                .current_session_registration_witness(&session_id)
                .await
                .unwrap();
            assert_eq!(registration.epoch_id(), bindings.epoch_id());
            let measurement = ColdResumeProbeMeasurement {
                index,
                body_started,
                body_finished,
                registered: cold_started.elapsed(),
            };
            eprintln!("sqlite probe cold member: {measurement:?}");
            (session, registration, measurement)
        });
    }
    let mut resumed = tokio::time::timeout(
        Duration::from_mins(1).saturating_sub(cold_started.elapsed()),
        async {
            let mut resumed = Vec::new();
            while let Some(result) = tasks.join_next().await {
                resumed.push(result.unwrap());
            }
            resumed
        },
    )
    .await
    .expect("all cold materializations and registrations must complete within 60 seconds");
    let cold_elapsed = cold_started.elapsed();
    assert_eq!(resumed.len(), payload_bytes.len());
    assert!(cold_elapsed < Duration::from_mins(1), "{cold_elapsed:?}");
    resumed.sort_by_key(|(_, _, measurement)| measurement.index);
    if require_largest_load_overlap {
        assert!(payload_bytes[0] >= payload_bytes[1]);
        let first = &resumed[0].2;
        let second = &resumed[1].2;
        assert!(
            first.body_started < second.body_finished && second.body_started < first.body_finished,
            "largest WholeBlob cold loads must overlap: {first:?}; {second:?}",
        );
    }
    assert!(
        resumed
            .iter()
            .all(|(_, _, measurement)| measurement.registered < Duration::from_mins(1))
    );
    eprintln!(
        "sqlite probe cold stage: registered={}, elapsed={cold_elapsed:?}, setup_excluded={fixture_elapsed:?}",
        resumed.len(),
    );

    let post_started = Instant::now();
    let mut tasks = tokio::task::JoinSet::new();
    for (mut session, registration, _) in resumed {
        let store = store.clone();
        let machine = machine.clone();
        tasks.spawn(async move {
            let runtime_id = LogicalRuntimeId::for_session(session.id());
            for index in 0..writes_per_session {
                session.push(meerkat_core::types::Message::User(
                    meerkat_core::types::UserMessage::text(format!("resumed write {index}")),
                ));
                assert_eq!(
                    commit_probe_session(&store, &session).await,
                    u64::try_from(index + 2).unwrap(),
                );
            }
            let writes_finished = post_started.elapsed();
            assert!(machine
                .unregister_session_registration_until_terminal_if_current(&registration)
                .await.unwrap());
            let cleanup_finished = post_started.elapsed();
            assert!(
                store
                    .load_ops_lifecycle(&runtime_id)
                    .await
                    .unwrap()
                    .is_none()
            );
            let durable = store
                .load_committed_whole_blob_snapshot(&runtime_id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                durable.session().messages().len(),
                writes_per_session + 1,
            );
            assert!(!machine.contains_session(session.id()).await);
            eprintln!(
                "sqlite probe post member: runtime_id={runtime_id}, writes_finished={writes_finished:?}, cleanup_finished={cleanup_finished:?}, verified={:?}",
                post_started.elapsed(),
            );
            (runtime_id, registration.epoch_id().clone())
        });
    }
    let settled = tokio::time::timeout(
        Duration::from_mins(1).saturating_sub(post_started.elapsed()),
        async {
            let mut settled = Vec::new();
            while let Some(result) = tasks.join_next().await {
                settled.push(result.unwrap());
            }
            settled
        },
    )
    .await
    .expect("post-resume writes, exact cleanup and verification must settle within 60 seconds");
    assert_eq!(settled.len(), payload_bytes.len());
    let conn = rusqlite::Connection::open(&path).unwrap();
    for (runtime_id, epoch) in settled {
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM runtime_retired_ops_epochs WHERE runtime_id = ?1 AND epoch_id = ?2",
                rusqlite::params![runtime_id.to_string(), epoch.to_string()],
                |row| row.get::<_, u32>(0),
            ).unwrap(),
            1,
        );
    }
    assert!(post_started.elapsed() < Duration::from_mins(1));
    eprintln!(
        "sqlite probe post stage: writes_per_session={writes_per_session}, elapsed={:?}; cold_resume_elapsed={cold_elapsed:?}",
        post_started.elapsed(),
    );
}

fn make_runtime_id(label: &str) -> LogicalRuntimeId {
    LogicalRuntimeId::new(format!("recovery-{label}-{}", Uuid::now_v7()))
}

fn make_prompt(text: &str) -> Input {
    make_prompt_admitted_at(text, Utc::now())
}

/// [`make_prompt`] admitted at `admitted_at`, the payload's timestamp.
fn make_prompt_admitted_at(text: &str, admitted_at: chrono::DateTime<Utc>) -> Input {
    Input::Prompt(PromptInput {
        injected_context: Vec::new(),
        header: InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: InputId::new(),
            timestamp: admitted_at,
            source: InputOrigin::Operator,
            durability: InputDurability::Durable,
            visibility: InputVisibility::default(),
            idempotency_key: None,
            supersession_key: None,
            correlation_id: None,
            requester: None,
        },
        content: text.into(),
        typed_turn_appends: Vec::new(),
        turn_metadata: None,
    })
}

#[derive(serde::Serialize)]
struct CompactionCommitFingerprintFixture<'a> {
    selection: &'a meerkat_core::TranscriptRewriteSelection,
    original_span_digest: &'a str,
    replacement_digest: &'a str,
    messages_before: usize,
    messages_after: usize,
    actor: &'a Option<String>,
}

fn compaction_commit_fingerprint(commit: &meerkat_core::TranscriptRewriteCommit) -> String {
    use std::fmt::Write as _;

    let canonical = serde_json::to_vec(&CompactionCommitFingerprintFixture {
        selection: &commit.selection,
        original_span_digest: &commit.original_span_digest,
        replacement_digest: &commit.replacement_digest,
        messages_before: commit.messages_before,
        messages_after: commit.messages_after,
        actor: &commit.actor,
    })
    .unwrap();
    let mut fingerprint = String::from("sha256:");
    for byte in Sha256::digest(canonical) {
        write!(&mut fingerprint, "{byte:02x}").unwrap();
    }
    fingerprint
}

/// Test-only supported-floor encoder. Full-body materialization is deliberate
/// here: it constructs exact released 0.8.10 ingress bytes, never a current
/// runtime persistence path.
fn encode_as_released_0810_compaction_fixture(
    session: &meerkat_core::Session,
) -> serde_json::Value {
    let history = session
        .validated_transcript_history_state()
        .unwrap()
        .expect("fixture rewrite graph exists");
    assert_eq!(
        history.digest_format(),
        3,
        "fixture source must exercise the current transcript format"
    );
    assert_eq!(history.commit_count(), 1, "fixture has one rewrite");
    let commit = history.last_commit().expect("fixture rewrite commit");
    let (start, end) = commit.selection.bounds();
    let mut released_commit = serde_json::to_value(commit).unwrap();
    released_commit
        .as_object_mut()
        .unwrap()
        .remove("rewrite_generation");
    released_commit["selection"] = serde_json::json!({
        "type": "compaction_message_range",
        "range": { "start": start, "end": end }
    });
    let released_graph = serde_json::json!({
        "head": history.head(),
        "commits": [released_commit],
        "revisions": [
            history.materialize_revision(&commit.parent_revision).unwrap(),
            history.materialize_revision(&commit.revision).unwrap(),
        ],
        "digest_format": 2,
    });
    let mut encoded = serde_json::to_value(session).unwrap();
    encoded["version"] = serde_json::json!(2);
    encoded["metadata"][meerkat_core::SESSION_TRANSCRIPT_HISTORY_STATE_KEY] = released_graph;
    encoded["metadata"]
        .as_object_mut()
        .unwrap()
        .remove(meerkat_core::SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY);
    encoded
}

fn make_session_with_compaction_intent() -> (
    meerkat_core::Session,
    meerkat_core::CompactionProjectionIntent,
) {
    let mut session = meerkat_core::Session::new();
    session.push(meerkat_core::types::Message::User(
        meerkat_core::types::UserMessage::text("verbose context one"),
    ));
    session.push(meerkat_core::types::Message::User(
        meerkat_core::types::UserMessage::text("verbose context two"),
    ));
    let parent = session.transcript_revision().unwrap();
    session
        .commit_transcript_rewrite(
            meerkat_core::TranscriptRewriteSelection::MessageRange { start: 0, end: 2 },
            vec![meerkat_core::types::Message::User(
                meerkat_core::types::UserMessage::compaction_summary("compacted context"),
            )],
            meerkat_core::TranscriptRewriteReason::new("compaction"),
            Some("runtime-store-conformance".to_string()),
            Some(parent),
        )
        .unwrap();

    // The persisted selection is the compaction-specific wire variant used by
    // runtime-store validation. Keep this fixture in the shared suite so both
    // backends exercise the exact same transaction input.
    let encoded = encode_as_released_0810_compaction_fixture(&session);
    let encoded = serde_json::to_vec(&encoded).unwrap();
    let imported = meerkat_core::import_released_0810_session(&encoded)
        .expect("released 0.8.10 compaction fixture imports");
    let (mut session, _import_receipt) = imported.into_parts();
    let commit = session
        .validated_transcript_history_state()
        .unwrap()
        .unwrap()
        .last_commit()
        .unwrap()
        .clone();
    let commit_fingerprint = compaction_commit_fingerprint(&commit);
    let intent = meerkat_core::CompactionProjectionIntent {
        projection: serde_json::from_value(serde_json::json!({
            "session_id": session.id(),
            "parent_revision": &commit.parent_revision,
            "revision": &commit.revision,
            "commit_fingerprint": commit_fingerprint,
        }))
        .unwrap(),
        summary_tokens: 5,
        messages_before: 2,
        messages_after: 1,
        summary_source: None,
        estimated_history_tokens_after: None,
        instruction_snapshot: None,
    };
    session
        .add_compaction_projection_intent(intent.clone())
        .unwrap();
    (session, intent)
}

fn make_receipt(
    run_id: RunId,
    contributing_input_ids: Vec<InputId>,
    sequence: u64,
) -> RunBoundaryReceipt {
    RunBoundaryReceipt {
        run_id,
        boundary: RunApplyBoundary::RunStart,
        contributing_input_ids,
        conversation_digest: None,
        message_count: 0,
        sequence,
        owner_contributions: Vec::new(),
    }
}

fn stamp_runtime_metadata(state: &mut InputState, input: &Input) {
    let policy = meerkat_runtime::DefaultPolicyTable::resolve(input, true);
    let policy_version = policy.policy_version;
    state.runtime_semantics = Some(
        meerkat_runtime::ingress_types::RuntimeInputSemantics::try_from_generated_admission(
            input, true,
        )
        .expect("generated admission semantics"),
    );
    state.policy = Some(meerkat_runtime::input_state::PolicySnapshot {
        version: policy_version,
        decision: policy,
    });
}

fn applied_pending_state(input: &Input, run_id: &RunId, sequence: u64) -> StoredInputState {
    let mut state = InputState::new_accepted(input.id().clone());
    state.persisted_input = Some(input.clone());
    state.durability = Some(InputDurability::Durable);
    stamp_runtime_metadata(&mut state, input);
    // Simulate Accepted → Queued → Staged → Applied → AppliedPendingConsumption
    // by seeding the DSL-owned phase + run association alongside the shell.
    // The recovery path normalises these to a recovered phase based on the
    // persisted boundary receipt; the history chain is not material to
    // recovery.
    StoredInputState {
        state,
        seed: InputStateSeed {
            phase: InputLifecycleState::AppliedPendingConsumption,
            last_run_id: Some(run_id.clone()),
            last_boundary_sequence: Some(sequence),
            terminal_outcome: None,
            attempt_count: 1,
            admission_sequence: None,
            recovery_lane: Some(meerkat_core::types::HandlingMode::Queue),
        },
    }
}

/// A durably accepted content row never bound to any run: the current
/// never-started-input shape. Recovery must retain it for ordinary redelivery,
/// not infer consumption from its presence beside a completed candidate.
fn accepted_unbound_state(input: &Input) -> StoredInputState {
    let mut state = InputState::new_accepted(input.id().clone());
    state.persisted_input = Some(input.clone());
    state.durability = Some(InputDurability::Durable);
    stamp_runtime_metadata(&mut state, input);
    StoredInputState {
        state,
        seed: InputStateSeed {
            recovery_lane: Some(meerkat_core::types::HandlingMode::Queue),
            ..InputStateSeed::new_accepted()
        },
    }
}

fn persistable(stored: StoredInputState) -> InputStatePersistenceRecord {
    let mut driver = EphemeralRuntimeDriver::new(make_runtime_id("persistence-record"));
    driver
        .recover_input_state_persistence_record(stored)
        .expect("test input-state seed should pass generated recovery authority")
}

fn sorted_id_strings(ids: impl IntoIterator<Item = InputId>) -> Vec<String> {
    let mut ids = ids.into_iter().map(|id| id.to_string()).collect::<Vec<_>>();
    ids.sort();
    ids
}

#[tokio::test]
async fn recovery_store_contract_applies_machine_owned_receipts_across_supported_backends() {
    for harness in supported_store_harnesses() {
        let session = meerkat_core::Session::new();
        let runtime_id = LogicalRuntimeId::for_session(session.id());
        let session_snapshot = serde_json::to_vec(&session).unwrap();
        let run_id = RunId::new();
        let first = make_prompt("first contribution");
        let second = make_prompt("second contribution");
        let first_id = first.id().clone();
        let second_id = second.id().clone();
        let receipt = RunBoundaryReceipt {
            run_id: run_id.clone(),
            boundary: RunApplyBoundary::RunStart,
            contributing_input_ids: vec![first_id.clone(), second_id.clone()],
            conversation_digest: Some(format!("{}-machine-digest", harness.name)),
            message_count: 2,
            sequence: 0,
            owner_contributions: Vec::new(),
        };

        harness
            .store
            .atomic_apply(
                &runtime_id,
                Some(SerializedSessionSnapshot {
                    session_snapshot: session_snapshot.clone().into(),
                }),
                receipt.clone(),
                vec![
                    persistable(applied_pending_state(&first, &run_id, 0)),
                    persistable(applied_pending_state(&second, &run_id, 0)),
                ],
                None,
            )
            .await
            .unwrap();

        assert_eq!(
            receipt.sequence, 0,
            "{}: first authoritative receipt should start at sequence zero",
            harness.name
        );
        assert_eq!(
            receipt.contributing_input_ids,
            vec![first_id.clone(), second_id.clone()],
            "{}: authoritative receipt should preserve contributor order",
            harness.name
        );
        assert!(
            receipt.conversation_digest.is_some(),
            "{}: receipt should preserve the machine-owned digest",
            harness.name
        );
        assert_eq!(
            receipt.message_count, 2,
            "{}: receipt should preserve the machine-owned message count",
            harness.name
        );

        let loaded_receipt = harness
            .store
            .load_boundary_receipt(&runtime_id, &run_id, 0)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            loaded_receipt, receipt,
            "{}: stored receipt should round-trip without drift",
            harness.name
        );

        let first_state = harness
            .store
            .load_input_state(&runtime_id, &first_id)
            .await
            .unwrap()
            .unwrap();
        let second_state = harness
            .store
            .load_input_state(&runtime_id, &second_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            first_state.seed.last_run_id,
            Some(run_id.clone()),
            "{}: first contributor should record the authoritative run id",
            harness.name
        );
        assert_eq!(
            first_state.seed.last_boundary_sequence,
            Some(0),
            "{}: first contributor should record the authoritative boundary sequence",
            harness.name
        );
        assert_eq!(
            second_state.seed.last_run_id,
            Some(run_id.clone()),
            "{}: second contributor should record the authoritative run id",
            harness.name
        );
        assert_eq!(
            second_state.seed.last_boundary_sequence,
            Some(0),
            "{}: second contributor should record the authoritative boundary sequence",
            harness.name
        );

        let second_receipt = harness
            .store
            .atomic_apply(
                &runtime_id,
                Some(SerializedSessionSnapshot {
                    session_snapshot: session_snapshot.clone().into(),
                }),
                RunBoundaryReceipt {
                    run_id: run_id.clone(),
                    boundary: RunApplyBoundary::Immediate,
                    contributing_input_ids: vec![second_id.clone()],
                    conversation_digest: Some(format!("{}-second-digest", harness.name)),
                    message_count: 1,
                    sequence: 1,
                    owner_contributions: Vec::new(),
                },
                vec![persistable(applied_pending_state(&second, &run_id, 1))],
                None,
            )
            .await;
        assert!(
            second_receipt.is_ok(),
            "{}: second machine-owned atomic apply should succeed",
            harness.name
        );
        let second_receipt = harness
            .store
            .load_boundary_receipt(&runtime_id, &run_id, 1)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            second_receipt.sequence, 1,
            "{}: the durable store should preserve the next machine-owned receipt sequence",
            harness.name
        );
    }
}

#[tokio::test]
async fn compaction_outbox_transaction_contract_is_shared_across_supported_backends() {
    for harness in supported_store_harnesses() {
        assert!(
            harness.store.supports_compaction_projection_outbox(),
            "{}: supported runtime store must advertise the compaction outbox it implements",
            harness.name
        );

        let (session, intent) = make_session_with_compaction_intent();
        let runtime_id = LogicalRuntimeId::for_session(session.id());
        let pending_snapshot = serde_json::to_vec(&session).unwrap();
        harness
            .store
            .atomic_apply(
                &runtime_id,
                Some(SerializedSessionSnapshot {
                    session_snapshot: pending_snapshot.clone().into(),
                }),
                make_receipt(RunId::new(), Vec::new(), 1),
                Vec::new(),
                Some(session.id().clone()),
            )
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "{}: compaction snapshot and outbox must commit atomically: {error}",
                    harness.name
                )
            });
        assert_eq!(
            harness
                .store
                .load_pending_compaction_projections(&runtime_id)
                .await
                .unwrap(),
            vec![intent.clone()],
            "{}: committed compaction intent must be recoverable from the outbox",
            harness.name
        );

        harness
            .store
            .mark_compaction_projection_finalized(&runtime_id, &intent.projection)
            .await
            .unwrap();
        harness
            .store
            .mark_compaction_projection_finalized(&runtime_id, &intent.projection)
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "{}: compaction finalization acknowledgement must be idempotent: {error}",
                    harness.name
                )
            });
        assert!(
            harness
                .store
                .load_pending_compaction_projections(&runtime_id)
                .await
                .unwrap()
                .is_empty(),
            "{}: finalized compaction must leave no pending projection",
            harness.name
        );
        let finalized_snapshot = harness
            .store
            .load_session_snapshot(&runtime_id)
            .await
            .unwrap()
            .expect("finalized session snapshot");
        let replay_run_id = RunId::new();
        let replay_error = harness
            .store
            .atomic_apply(
                &runtime_id,
                Some(SerializedSessionSnapshot {
                    session_snapshot: pending_snapshot.clone().into(),
                }),
                make_receipt(replay_run_id.clone(), Vec::new(), 2),
                Vec::new(),
                Some(session.id().clone()),
            )
            .await
            .expect_err("finalized compaction tombstone must reject stale atomic replay");
        assert!(
            replay_error
                .to_string()
                .contains("finalized compaction intent"),
            "{}: stale replay must fail for the finalized-intent reason, got {replay_error}",
            harness.name
        );
        assert!(
            harness
                .store
                .load_boundary_receipt(&runtime_id, &replay_run_id, 2)
                .await
                .unwrap()
                .is_none(),
            "{}: rejected replay must roll back its boundary receipt",
            harness.name
        );
        assert_eq!(
            harness
                .store
                .load_session_snapshot(&runtime_id)
                .await
                .unwrap(),
            Some(finalized_snapshot),
            "{}: rejected replay must preserve the finalized snapshot",
            harness.name
        );

        harness
            .store
            .commit_session_snapshot(
                &runtime_id,
                SerializedSessionSnapshot {
                    session_snapshot: pending_snapshot.into(),
                },
            )
            .await
            .expect_err("non-boundary writes must not bypass a finalized compaction tombstone");
    }
}

#[tokio::test]
async fn recovery_requeues_a_stored_staged_input_without_a_run() {
    for harness in supported_store_harnesses() {
        let session_id = SessionId::new();
        let runtime_id = LogicalRuntimeId::for_session(&session_id);
        let input = make_prompt("staged without a run");
        let mut row = accepted_unbound_state(&input);
        row.seed.phase = InputLifecycleState::Staged;
        row.seed.attempt_count = 1;
        // Seed the stored phase directly. The migration helper would
        // normalize it before the registration under test.
        let record = InputStatePersistenceRecord::stored_row_for_test(row).unwrap();
        harness
            .store
            .persist_input_state(&runtime_id, &record)
            .await
            .unwrap();

        let machine =
            MeerkatMachine::persistent(harness.store.clone(), memory_blob_store()).unwrap();
        machine.register_session(session_id.clone()).await.unwrap();
        let recovered = machine
            .input_state(&session_id, input.id())
            .await
            .unwrap()
            .unwrap();
        let stored = harness
            .store
            .load_input_state(&runtime_id, input.id())
            .await
            .unwrap()
            .unwrap();
        for seed in [&recovered.seed, &stored.seed] {
            assert_eq!(seed.phase, InputLifecycleState::Queued, "{}", harness.name);
            assert!(seed.last_run_id.is_none());
        }
    }
}

#[tokio::test]
async fn recovery_persistent_driver_contract_replays_missing_receipts_and_persists_retire_across_supported_backends()
 {
    for harness in supported_store_harnesses() {
        let session_id = SessionId::new();
        let runtime_id = LogicalRuntimeId::for_session(&session_id);
        let run_id = RunId::new();
        let first = make_prompt("first recovery replay");
        let second = make_prompt("second recovery replay");
        let first_id = first.id().clone();
        let second_id = second.id().clone();
        let expected_ids = sorted_id_strings(vec![first_id.clone(), second_id.clone()]);

        harness
            .store
            .persist_input_state(
                &runtime_id,
                &persistable(applied_pending_state(&first, &run_id, 0)),
            )
            .await
            .unwrap();
        harness
            .store
            .persist_input_state(
                &runtime_id,
                &persistable(applied_pending_state(&second, &run_id, 0)),
            )
            .await
            .unwrap();

        let machine = MeerkatMachine::persistent(harness.store.clone(), memory_blob_store())
            .expect("persistent machine");
        machine
            .register_session(session_id.clone())
            .await
            .expect("registration-authorized recovery must adopt replayable contributors");
        assert_eq!(
            sorted_id_strings(machine.list_active_inputs(&session_id).await.unwrap()),
            expected_ids,
            "{}: both contributors should remain active after replay recovery",
            harness.name
        );

        for input_id in [&first_id, &second_id] {
            let recovered = machine
                .input_state(&session_id, input_id)
                .await
                .unwrap()
                .expect("machine should expose recovered input state");
            assert_eq!(
                recovered.seed.phase,
                InputLifecycleState::Queued,
                "{}: missing receipts should roll applied contributors back to queued",
                harness.name
            );
            let stored = harness
                .store
                .load_input_state(&runtime_id, input_id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                stored.seed.phase,
                InputLifecycleState::Queued,
                "{}: recovered replay state should be persisted back to the store",
                harness.name
            );
        }

        let retire_report = meerkat_runtime::RuntimeControlPlane::retire(&machine, &runtime_id)
            .await
            .unwrap();
        assert_eq!(
            retire_report.inputs_pending_drain, 0,
            "{}: retire without an executor must not promise a future drain",
            harness.name
        );
        assert_eq!(
            retire_report.inputs_abandoned, 2,
            "{}: retire without an executor must terminalize both replayable contributors",
            harness.name
        );
    }
}

#[tokio::test]
async fn recovery_contract_normalizes_every_dead_process_phase_to_fresh_idle() {
    for harness in supported_store_harnesses() {
        for recovered_state in [
            RuntimeState::Retired,
            RuntimeState::Stopped,
            RuntimeState::Destroyed,
        ] {
            let session_id = SessionId::new();
            let runtime_id = LogicalRuntimeId::for_session(&session_id);
            let seeder = MeerkatMachine::persistent(harness.store.clone(), memory_blob_store())
                .expect("persistent machine");
            seeder
                .register_session(session_id.clone())
                .await
                .expect("register session");
            match recovered_state {
                RuntimeState::Retired => {
                    meerkat_runtime::RuntimeControlPlane::retire(&seeder, &runtime_id)
                        .await
                        .unwrap();
                }
                RuntimeState::Stopped => {
                    // Join the exact registration's stop until terminal: the
                    // plain stop returns `RuntimeStopInProgress` once its
                    // caller grace elapses while the stop keeps running.
                    let registration = seeder
                        .current_session_registration_witness(&session_id)
                        .await
                        .expect("seeded registration is current");
                    assert!(
                        seeder
                            .stop_runtime_executor_until_terminal_if_current(
                                &registration,
                                "seed stopped projection",
                            )
                            .await
                            .unwrap()
                    );
                }
                RuntimeState::Destroyed => {
                    meerkat_runtime::RuntimeControlPlane::destroy(&seeder, &runtime_id)
                        .await
                        .unwrap();
                }
                other => panic!("unexpected seeded projection state: {other}"),
            }
            drop(seeder);

            let machine = MeerkatMachine::persistent(harness.store.clone(), memory_blob_store())
                .expect("persistent machine");
            machine
                .register_session(session_id.clone())
                .await
                .expect("cold registration must replace the dead process shell");
            assert_eq!(
                machine.runtime_state(&session_id).await.unwrap(),
                RuntimeState::Idle,
                "{}: persisted {recovered_state} is observation of a dead process, not restorable authority",
                harness.name
            );
            assert_eq!(
                load_runtime_state(harness.store.as_ref(), &runtime_id)
                    .await
                    .unwrap(),
                Some(RuntimeState::Idle),
                "{}: persisted {recovered_state} must converge to a fresh unbound Idle shell",
                harness.name
            );
        }
    }
}

#[tokio::test]
async fn recovery_persistent_driver_contract_consumes_committed_boundary_contributors_across_supported_backends()
 {
    for harness in supported_store_harnesses() {
        let session = meerkat_core::Session::new();
        let session_id = session.id().clone();
        let runtime_id = LogicalRuntimeId::for_session(&session_id);
        let session_snapshot = serde_json::to_vec(&session).unwrap();
        let run_id = RunId::new();
        let first = make_prompt("first committed contribution");
        let second = make_prompt("second committed contribution");
        let first_id = first.id().clone();
        let second_id = second.id().clone();
        let receipt = make_receipt(run_id.clone(), vec![first_id.clone(), second_id.clone()], 0);

        harness
            .store
            .atomic_apply(
                &runtime_id,
                Some(SerializedSessionSnapshot {
                    session_snapshot: session_snapshot.into(),
                }),
                receipt.clone(),
                vec![
                    persistable(applied_pending_state(&first, &run_id, 0)),
                    persistable(applied_pending_state(&second, &run_id, 0)),
                ],
                None,
            )
            .await
            .unwrap();

        let machine = MeerkatMachine::persistent(harness.store.clone(), memory_blob_store())
            .expect("persistent machine");
        machine
            .register_session(session_id.clone())
            .await
            .expect("registration-authorized recovery must consume committed contributors");

        assert!(
            machine
                .list_active_inputs(&session_id)
                .await
                .unwrap()
                .is_empty(),
            "{}: committed contributors should not remain active after recovery",
            harness.name
        );
        assert_eq!(
            load_runtime_state(harness.store.as_ref(), &runtime_id)
                .await
                .unwrap(),
            Some(RuntimeState::Idle),
            "{}: recovery should persist the runtime back to an idle lifecycle state",
            harness.name
        );

        for input_id in [&first_id, &second_id] {
            let recovered = machine
                .input_state(&session_id, input_id)
                .await
                .unwrap()
                .expect("consumed contributor must remain queryable");
            assert_eq!(
                recovered.seed.phase,
                InputLifecycleState::Consumed,
                "{}: committed contributors should recover as consumed",
                harness.name
            );
            assert_eq!(
                recovered.seed.terminal_outcome,
                Some(InputTerminalOutcome::Consumed),
                "{}: committed contributors should recover with a consumed terminal outcome",
                harness.name
            );

            let stored = harness
                .store
                .load_input_state(&runtime_id, input_id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                stored.seed.phase,
                InputLifecycleState::Consumed,
                "{}: consumed recovery state should be persisted back to the store",
                harness.name
            );
        }

        let loaded_receipt = harness
            .store
            .load_boundary_receipt(&runtime_id, &run_id, 0)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            loaded_receipt.contributing_input_ids,
            vec![first_id.clone(), second_id.clone()],
            "{}: committed receipt should preserve contributor ordering through recovery",
            harness.name
        );
    }
}

/// Level 3 - the durable-tail recovery boundary is all-or-nothing.
///
/// A recovered durable tail commits through the SAME `atomic_apply` boundary
/// as an ordinary completed run: the recovered session snapshot (revision N+1
/// content over the committed revision N head), the recovered run's boundary
/// receipt, and the input-state terminalization records become visible
/// together. Typed store authority, not this retired compatibility verb, owns
/// successor CAS.
#[tokio::test]
async fn atomic_apply_recovery_boundary_commits_visible_effects_together() {
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, UserMessage,
    };

    for harness in supported_store_harnesses() {
        let name = harness.name;

        // Committed authority head at revision N: the last boundary that
        // actually committed before shutdown.
        let mut committed = meerkat_core::Session::new();
        let runtime_id = LogicalRuntimeId::for_session(committed.id());
        committed.push(Message::User(UserMessage::text(
            "committed turn".to_string(),
        )));
        let committed_snapshot = serde_json::to_vec(&committed).unwrap();
        harness
            .store
            .atomic_apply(
                &runtime_id,
                Some(SerializedSessionSnapshot {
                    session_snapshot: committed_snapshot.clone().into(),
                }),
                make_receipt(RunId::new(), vec![], 0),
                vec![],
                Some(committed.id().clone()),
            )
            .await
            .unwrap();

        // The durable tail: revision N+1 content — a completed turn whose
        // boundary commit lost the race with shutdown.
        let mut recovered = committed.clone();
        recovered.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "durable tail reply".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: meerkat_core::types::TranscriptMessageIdentity::default(),
            created_at: meerkat_core::types::message_timestamp_now(),
            assistant_message_id: None,
        }));
        let recovered_snapshot = serde_json::to_vec(&recovered).unwrap();

        let recovered_run = RunId::new();
        let recovered_input = InputId::new();
        let recovered_receipt = RunBoundaryReceipt {
            run_id: recovered_run.clone(),
            boundary: RunApplyBoundary::RunStart,
            contributing_input_ids: vec![recovered_input.clone()],
            conversation_digest: Some(format!("{name}-recovered-boundary-digest")),
            message_count: recovered.messages().len(),
            sequence: 1,
            owner_contributions: Vec::new(),
        };
        // Input-state terminalization: the recovered run's input closes
        // Consumed. Recovery TERMINALIZES the original input; it never
        // requeues it.
        let terminalized = StoredInputState {
            state: InputState::new_accepted(recovered_input.clone()),
            seed: InputStateSeed {
                phase: InputLifecycleState::Consumed,
                last_run_id: Some(recovered_run.clone()),
                last_boundary_sequence: Some(1),
                terminal_outcome: Some(InputTerminalOutcome::Consumed),
                attempt_count: 1,
                admission_sequence: None,
                recovery_lane: None,
            },
        };

        harness
            .store
            .atomic_apply(
                &runtime_id,
                Some(SerializedSessionSnapshot {
                    session_snapshot: recovered_snapshot.clone().into(),
                }),
                recovered_receipt.clone(),
                vec![persistable(terminalized)],
                Some(recovered.id().clone()),
            )
            .await
            .unwrap_or_else(|err| {
                panic!("{name}: the recovered boundary must commit atomically: {err}")
            });

        // ALL visible together: snapshot, receipt, terminalized input.
        assert_eq!(
            harness
                .store
                .load_session_snapshot(&runtime_id)
                .await
                .unwrap(),
            Some(Arc::new(recovered_snapshot.clone())),
            "{name}: recovered snapshot must be the durable head"
        );
        assert_eq!(
            harness
                .store
                .load_boundary_receipt(&runtime_id, &recovered_run, 1)
                .await
                .unwrap(),
            Some(recovered_receipt),
            "{name}: the recovered run's boundary receipt must be durable"
        );
        let rows = harness
            .store
            .load_input_states_strict(&runtime_id)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1, "{name}: exactly the terminalized input row");
        assert_eq!(rows[0].state.input_id, recovered_input);
        assert_eq!(rows[0].seed.phase, InputLifecycleState::Consumed);
        assert_eq!(
            rows[0].seed.terminal_outcome,
            Some(InputTerminalOutcome::Consumed),
            "{name}: recovery must terminalize, not requeue"
        );
        assert_eq!(rows[0].seed.last_run_id, Some(recovered_run));
    }
}

#[tokio::test]
async fn whole_blob_provisional_recovery_promotes_store_owned_candidate() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, TranscriptMessageIdentity,
        UserMessage,
    };
    use meerkat_runtime::recovery::{DurableTailRecoveryOutcome, recover_durable_tail};
    use meerkat_runtime::store::{PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalTail};

    let store = InMemoryRuntimeStore::new();
    let run_id = RunId::new();
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("committed input")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.whole_blob())
        .cloned()
        .expect("initial boundary returns WholeBlob store authority");

    let mut candidate = committed;
    candidate.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::Text {
            text: "durable whole-blob reply".to_string(),
            meta: None,
        }],
        stop_reason: Some(StopReason::EndTurn),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    let candidate = BoundSessionCommit::sealed(Arc::new(candidate)).unwrap();
    let provisional = store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(
                committed_authority,
                run_id.clone(),
                1,
                &candidate,
            )
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(provisional.candidate_sequence(), 1);

    let DurableTailRecoveryOutcome::Committed {
        recovered,
        boundary_sequence,
        ..
    } = recover_durable_tail(&store, &session_id)
        .await
        .expect("store-owned WholeBlob provisional tail recovers")
    else {
        panic!("WholeBlob provisional tail must commit");
    };
    assert_eq!(boundary_sequence, 1);
    let Some(Message::BlockAssistant(last)) = recovered.messages().last() else {
        panic!("recovered WholeBlob tail must retain the assistant reply");
    };
    assert_eq!(last.identity.run_id.as_ref(), Some(&run_id));
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_none(),
        "successful recovery promotes and clears the provisional candidate"
    );
}

/// Seed a session whose run answered and whose end-of-run save landed, but
/// whose boundary did not: a committed prompt, the run's completed tail as
/// the store's provisional tail, and the run's input applied and waiting for
/// that missing boundary. Returns the session, its runtime and the input.
async fn seed_completed_run_with_pending_input(
    store: &InMemoryRuntimeStore,
) -> (SessionId, LogicalRuntimeId, Input) {
    let (session_id, runtime_id, input, _run_id) =
        seed_run_with_pending_input(store, RunTail::Completed).await;
    (session_id, runtime_id, input)
}

/// How a run whose boundary is missing left its tail.
#[derive(Clone, Copy, Debug)]
enum RunTail {
    /// The run answered, and its end-of-run save landed.
    Completed,
    /// The run was cut after a tool round: its call is answered, and no
    /// final answer followed.
    Interrupted,
}

/// A WholeBlob session whose run `tail` stands as the provisional tail,
/// with the run's prompt applied and waiting for the missing boundary.
async fn seed_run_with_pending_input(
    store: &InMemoryRuntimeStore,
    tail: RunTail,
) -> (SessionId, LogicalRuntimeId, Input, RunId) {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, ToolResult,
        TranscriptMessageIdentity, UserMessage,
    };
    use meerkat_runtime::store::{PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalTail};

    let run_id = RunId::new();
    let input = make_prompt("the run's prompt");
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("the run's prompt")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.whole_blob())
        .cloned()
        .expect("initial boundary returns WholeBlob store authority");

    // The run's rows landed; its boundary did not.
    let mut answered = committed;
    match tail {
        RunTail::Completed => answered.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "the answer".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
            created_at: meerkat_core::types::message_timestamp_now(),
            assistant_message_id: None,
        })),
        RunTail::Interrupted => {
            answered.push(Message::BlockAssistant(BlockAssistantMessage {
                blocks: vec![AssistantBlock::ToolUse {
                    id: "cut-call".to_string(),
                    name: "cut_tool".to_string(),
                    args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
                    meta: None,
                }],
                stop_reason: Some(StopReason::ToolUse),
                identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
                created_at: meerkat_core::types::message_timestamp_now(),
                assistant_message_id: None,
            }));
            answered.push(Message::tool_results(vec![ToolResult::new(
                "cut-call".to_string(),
                "the tool's result".to_string(),
                false,
            )]));
        }
    }
    store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(
                committed_authority,
                run_id.clone(),
                1,
                &BoundSessionCommit::sealed(Arc::new(answered)).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    store
        .persist_input_state(
            &runtime_id,
            &persistable(applied_pending_state(&input, &run_id, 1)),
        )
        .await
        .unwrap();
    (session_id, runtime_id, input, run_id)
}

/// The stored phase and terminal outcome of `input_id`'s row.
async fn stored_terminal(
    store: &InMemoryRuntimeStore,
    runtime_id: &LogicalRuntimeId,
    input_id: &InputId,
) -> Option<(InputLifecycleState, Option<InputTerminalOutcome>)> {
    store
        .load_input_states_strict(runtime_id)
        .await
        .unwrap()
        .into_iter()
        .find(|row| &row.state.input_id == input_id)
        .map(|row| (row.seed.phase, row.seed.terminal_outcome))
}

const CONSUMED_ROW: Option<(InputLifecycleState, Option<InputTerminalOutcome>)> = Some((
    InputLifecycleState::Consumed,
    Some(InputTerminalOutcome::Consumed),
));

/// The retire after an archive's settle leaves the input that settle's
/// recovery consumed consumed.
///
/// The archive takes its runtime lease on a session no start registered
/// again. The lease's registration recovers the run's input as pending: its
/// run's boundary receipt is missing, so the input goes back to the queue,
/// still naming the run. The archive's recovery then commits the run's
/// completed tail and consumes that input at the store level, outside the
/// lease's driver. The retire under the same lease adopts that terminal
/// before it counts and sweeps the pending inputs, so it abandons nothing:
/// the row stays consumed, and the sweep stages no runtime-terminated carrier
/// for it (a directed input would otherwise tell its sender that work which
/// ran was terminated). RED before: the retire's sweep abandoned the input as
/// retired over the consumed row. Unrun: written while Cargo is not run.
#[tokio::test]
async fn the_retire_after_an_archive_settle_leaves_the_inputs_its_recovery_consumed() {
    use meerkat_runtime::recovery::{
        DurableTailRecoveryDisposition, DurableTailRecoveryOutcome,
        recover_durable_tail_for_session_archive,
    };

    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, runtime_id, input) = seed_completed_run_with_pending_input(&store).await;

    let machine =
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine");
    let deadline = meerkat_core::time_compat::Instant::now() + std::time::Duration::from_secs(10);
    let mut scope = machine
        .prepare_session_archive_scope_before(&session_id, deadline)
        .await
        .expect("the archive prepares");
    assert!(
        scope.lease().is_some(),
        "a durable session requires retirement"
    );

    assert!(matches!(
        recover_durable_tail_for_session_archive(&scope, &SessionId::new()).await,
        Err(meerkat_runtime::recovery::DurableTailRecoveryError::InvalidEvidence(_))
    ));
    let (DurableTailRecoveryOutcome::Committed { disposition, .. }, _) =
        recover_durable_tail_for_session_archive(&scope, &session_id)
            .await
            .expect("the archive's recovery answers")
    else {
        panic!("the archive's recovery must commit the run's completed tail");
    };
    assert_eq!(disposition, DurableTailRecoveryDisposition::CommitCompleted);
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        CONSUMED_ROW,
        "the recovery consumes the run's input"
    );

    let report = machine
        .retire_session_with_archive_lease_before(scope.take_lease().unwrap(), deadline)
        .await
        .expect("the archive's runtime retire commits");
    assert_eq!(
        report.inputs_abandoned, 0,
        "the retire adopts the consumed input instead of abandoning it"
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        CONSUMED_ROW,
        "the retire leaves the consumed input consumed: its sweep abandons nothing, so no \
         runtime-terminated carrier is staged for it"
    );
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Retired)
    );
    assert!(matches!(
        recover_durable_tail_for_session_archive(&scope, &session_id).await,
        Err(meerkat_runtime::recovery::DurableTailRecoveryError::InvalidEvidence(_))
    ));
}

/// A live retire after a store-owned recovery committed a hosted session's
/// tail leaves the input that recovery consumed consumed.
///
/// The session's runtime is registered, and its driver holds the run's input
/// as pending: the run's boundary receipt is missing, so the registration
/// requeued it, still naming the run. An observation of the hosted session
/// then settles the run's completed tail with the same store-owned recovery
/// a restart runs; it consumes that input at the store level, outside the
/// registered driver, and nothing reloads that driver. The live retire adopts
/// the consumed terminal before it counts and sweeps the pending inputs, so
/// it abandons nothing and the row stays consumed. RED before: the live
/// retire's sweep abandoned the input as retired over the consumed row.
/// Unrun: written while Cargo is not run.
#[tokio::test]
async fn a_live_retire_after_a_recovery_commit_leaves_the_inputs_it_consumed() {
    use meerkat_runtime::recovery::{
        DurableTailRecoveryDisposition, DurableTailRecoveryOutcome, recover_durable_tail,
    };

    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, runtime_id, input) = seed_completed_run_with_pending_input(&store).await;

    let machine =
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine");
    machine
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers");
    assert!(
        machine
            .list_active_inputs(&session_id)
            .await
            .unwrap()
            .contains(input.id()),
        "the registered driver holds the run's input as pending"
    );

    let DurableTailRecoveryOutcome::Committed { disposition, .. } =
        recover_durable_tail(store.as_ref(), &session_id)
            .await
            .expect("the recovery answers")
    else {
        panic!("the recovery must commit the run's completed tail");
    };
    assert_eq!(disposition, DurableTailRecoveryDisposition::CommitCompleted);
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        CONSUMED_ROW,
        "the recovery consumes the run's input"
    );

    let deadline = meerkat_core::time_compat::Instant::now() + std::time::Duration::from_secs(10);
    let report = machine
        .retire_runtime_control_plane_before(&runtime_id, deadline)
        .await
        .expect("the live retire commits");
    assert_eq!(
        report.inputs_abandoned, 0,
        "the live retire adopts the consumed input instead of abandoning it"
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        CONSUMED_ROW,
        "the live retire leaves the consumed input consumed: its sweep abandons nothing, so \
         no runtime-terminated carrier is staged for it"
    );
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Retired)
    );
}

/// The registration recovers a run's input as pending, and then the
/// store-owned recovery commits the run's tail (a restart's materialization
/// recovers after its registration): the recovery consumes the input and
/// stages its terminal batch in the store while the registered driver still
/// holds the input queued. The executor's attach starts the runtime loop,
/// whose startup drain adopts the store's terminals before it reads the
/// pending batches: the attach succeeds, the input's receipt reads
/// finalized for the run (completed without a result, or cancelled for an
/// interrupted tail), nothing is left to run, and no run takes the input
/// again. RED before: the startup drain found the store's pending owner
/// still queued in the live shell and refused the start as corrupt. Unrun:
/// written while Cargo is not run.
#[tokio::test]
async fn an_attach_after_a_recovery_commit_finalizes_the_consumed_inputs_receipt() {
    use meerkat_runtime::completion::CompletionOutcome;
    use meerkat_runtime::recovery::{
        DurableTailRecoveryDisposition, DurableTailRecoveryOutcome, recover_durable_tail,
    };
    use meerkat_runtime::terminal_status::{
        InputTerminalReceiptRead, InputTerminalReceiptScope, InteractionSelector,
    };

    for tail in [RunTail::Completed, RunTail::Interrupted] {
        let store = Arc::new(InMemoryRuntimeStore::new());
        let (session_id, runtime_id, input, run_id) =
            seed_run_with_pending_input(&store, tail).await;
        let machine = Arc::new(
            MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
                .expect("persistent machine"),
        );
        machine
            .register_session(session_id.clone())
            .await
            .expect("the session's runtime registers");
        assert!(
            machine
                .list_active_inputs(&session_id)
                .await
                .unwrap()
                .contains(input.id()),
            "{tail:?}: the registered driver holds the run's input as pending"
        );

        let DurableTailRecoveryOutcome::Committed { disposition, .. } =
            recover_durable_tail(store.as_ref(), &session_id)
                .await
                .expect("the recovery answers")
        else {
            panic!("{tail:?}: the recovery must commit the run's tail");
        };
        assert_eq!(
            disposition,
            match tail {
                RunTail::Completed => DurableTailRecoveryDisposition::CommitCompleted,
                RunTail::Interrupted => DurableTailRecoveryDisposition::RepairAndCommitInterrupted,
            }
        );
        assert_eq!(
            stored_terminal(&store, &runtime_id, input.id()).await,
            CONSUMED_ROW,
            "{tail:?}: the recovery consumes the run's input"
        );

        let runs = RecordedRuns::default();
        machine
            .ensure_session_with_executor(session_id.clone(), Box::new(runs.clone()))
            .await
            .expect("the attach starts: its startup drain adopts the store's terminals first");
        let read = machine
            .input_terminal_receipt(
                &session_id,
                InteractionSelector::InputId(input.id().clone()),
            )
            .await
            .expect("the input's receipt reads")
            .expect("the input has a receipt");
        let InputTerminalReceiptRead::Finalized(receipt) = read.report else {
            panic!(
                "{tail:?}: the startup drain finalizes the input's receipt, not {:?}",
                read.report
            );
        };
        assert_eq!(receipt.terminal(), &InputTerminalOutcome::Consumed);
        assert!(
            matches!(
                (tail, receipt.outcome()),
                (
                    RunTail::Completed,
                    CompletionOutcome::CompletedWithoutResult
                ) | (RunTail::Interrupted, CompletionOutcome::Cancelled)
            ),
            "{tail:?}: {:?}",
            receipt.outcome()
        );
        assert!(
            matches!(
                receipt.scope(),
                InputTerminalReceiptScope::Run { run_id: scoped } if *scoped == run_id
            ),
            "{tail:?}: the receipt is the recovered run's: {:?}",
            receipt.scope()
        );
        assert!(
            machine
                .list_active_inputs(&session_id)
                .await
                .unwrap()
                .is_empty(),
            "{tail:?}: nothing is left to run"
        );
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(
            runs.applied().is_empty(),
            "{tail:?}: no run takes the input again: {:?}",
            runs.applied()
        );
        assert_eq!(
            stored_terminal(&store, &runtime_id, input.id()).await,
            CONSUMED_ROW,
            "{tail:?}: the input stays consumed"
        );
    }
}

#[tokio::test]
async fn whole_blob_interrupted_recovery_installs_one_sealed_repair_artifact() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, ToolResult,
        TranscriptMessageIdentity, UserMessage,
    };
    use meerkat_runtime::recovery::{DurableTailRecoveryOutcome, recover_durable_tail};
    use meerkat_runtime::store::{PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalTail};

    let store = InMemoryRuntimeStore::new();
    let run_id = RunId::new();
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("invoke durable tool")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.whole_blob())
        .cloned()
        .expect("initial boundary returns WholeBlob store authority");

    let mut interrupted = committed;
    interrupted.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::ToolUse {
            id: "durable-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }],
        stop_reason: Some(StopReason::ToolUse),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    interrupted.push(Message::tool_results(vec![ToolResult::new(
        "durable-call".to_string(),
        "durable result".to_string(),
        false,
    )]));
    let interrupted_message_count = interrupted.messages().len();
    let candidate = BoundSessionCommit::sealed(Arc::new(interrupted)).unwrap();
    store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(committed_authority, run_id, 1, &candidate)
                .unwrap(),
        )
        .await
        .unwrap();

    let DurableTailRecoveryOutcome::Committed { recovered, .. } =
        recover_durable_tail(&store, &session_id)
            .await
            .expect("interrupted WholeBlob candidate recovers through sealed repair")
    else {
        panic!("interrupted WholeBlob candidate must commit");
    };
    assert_eq!(recovered.messages().len(), interrupted_message_count + 1);
    assert!(
        matches!(recovered.messages().last(), Some(Message::SystemNotice(_))),
        "repair appends exactly one deterministic interruption notice"
    );
    let stored = store
        .load_session_snapshot(&runtime_id)
        .await
        .unwrap()
        .expect("repaired WholeBlob body is committed");
    let stored = meerkat_core::Session::from_persisted_bytes(stored.as_slice()).unwrap();
    assert_eq!(
        stored.messages(),
        recovered.messages(),
        "the store installs the exact sealed repair artifact returned by recovery"
    );
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_none(),
        "repaired recovery consumes the exact provisional candidate"
    );
}

/// A stored WholeBlob tail of one run over a committed prompt: one assistant
/// row under `label`, holding the call `stored-call` when `with_call`, and
/// that call's result when `with_result`. Answers the store, the session,
/// the run and the session's rows as stored.
async fn a_stored_tail_whose_assistant_row_is_labelled(
    label: meerkat_core::types::StopReason,
    with_call: bool,
    with_result: bool,
) -> (
    InMemoryRuntimeStore,
    SessionId,
    RunId,
    Vec<meerkat_core::types::Message>,
) {
    a_stored_tail_of_one_round(label, with_call, with_result, false).await
}

/// [`a_stored_tail_whose_assistant_row_is_labelled`], followed when
/// `with_final_reply` by the run's final reply: an assistant row with text,
/// no call and an end-of-turn label.
async fn a_stored_tail_of_one_round(
    label: meerkat_core::types::StopReason,
    with_call: bool,
    with_result: bool,
    with_final_reply: bool,
) -> (
    InMemoryRuntimeStore,
    SessionId,
    RunId,
    Vec<meerkat_core::types::Message>,
) {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, ToolResult, TranscriptMessageIdentity,
        UserMessage,
    };
    use meerkat_runtime::store::{PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalTail};

    let store = InMemoryRuntimeStore::new();
    let run_id = RunId::new();
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("invoke a tool")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.whole_blob())
        .cloned()
        .expect("initial boundary returns WholeBlob store authority");

    let mut stored = committed;
    let blocks = if with_call {
        vec![AssistantBlock::ToolUse {
            id: "stored-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }]
    } else {
        vec![AssistantBlock::Text {
            text: "a reply with no call".to_string(),
            meta: None,
        }]
    };
    stored.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks,
        stop_reason: Some(label),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    if with_result {
        stored.push(Message::tool_results(vec![ToolResult::new(
            "stored-call".to_string(),
            "durable result".to_string(),
            false,
        )]));
    }
    if with_final_reply {
        stored.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "the run's final reply".to_string(),
                meta: None,
            }],
            stop_reason: Some(meerkat_core::types::StopReason::EndTurn),
            identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
            created_at: meerkat_core::types::message_timestamp_now(),
            assistant_message_id: None,
        }));
    }
    let rows = stored.messages().to_vec();
    let candidate = BoundSessionCommit::sealed(Arc::new(stored)).unwrap();
    store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(
                committed_authority,
                run_id.clone(),
                1,
                &candidate,
            )
            .unwrap(),
        )
        .await
        .unwrap();
    (store, session_id, run_id, rows)
}

/// The live loop runs the calls of every assistant row it commits, whatever
/// stop label the provider gave the row, so a stored row that holds calls and
/// their results is a tool boundary of its run. Ordinary recovery commits the
/// tail as an interrupted run: every stored row is kept as written and one
/// interruption notice follows.
async fn a_stored_row_with_calls_and_their_results_recovers_as_a_tool_boundary(
    label: meerkat_core::types::StopReason,
) {
    use meerkat_core::types::Message;
    use meerkat_runtime::recovery::{DurableTailRecoveryOutcome, recover_durable_tail};

    let (store, session_id, _run_id, stored_rows) =
        a_stored_tail_whose_assistant_row_is_labelled(label, true, true).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);

    let outcome = recover_durable_tail(&store, &session_id)
        .await
        .expect("ordinary recovery reads the stored tail");
    let DurableTailRecoveryOutcome::Committed { recovered, .. } = outcome else {
        panic!(
            "a row with calls and their results under {label:?} is a tool boundary, \
             but ordinary recovery did not commit it"
        );
    };
    assert_eq!(
        &recovered.messages()[..stored_rows.len()],
        stored_rows.as_slice(),
        "every stored row is kept as written, its label included"
    );
    assert_eq!(recovered.messages().len(), stored_rows.len() + 1);
    assert!(
        matches!(recovered.messages().last(), Some(Message::SystemNotice(_))),
        "the repair appends exactly one interruption notice"
    );
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_none(),
        "the recovery consumes the exact stored tail"
    );
}

#[tokio::test]
async fn a_stored_row_with_calls_under_an_end_of_turn_label_and_their_results_is_recovered() {
    a_stored_row_with_calls_and_their_results_recovers_as_a_tool_boundary(
        meerkat_core::types::StopReason::EndTurn,
    )
    .await;
}

#[tokio::test]
async fn a_stored_row_with_calls_under_a_cut_off_label_and_their_results_is_recovered() {
    a_stored_row_with_calls_and_their_results_recovers_as_a_tool_boundary(
        meerkat_core::types::StopReason::MaxTokens,
    )
    .await;
}

/// A stored row that holds calls and no result is an incomplete tool round:
/// whether a call ran is unknown, so ordinary recovery holds the tail and
/// writes nothing, whatever the row's label. The operator's dry run reports
/// the row as the tool boundary it is, with its unanswered call.
async fn a_stored_row_with_calls_and_no_result_is_still_held(
    label: meerkat_core::types::StopReason,
) {
    use meerkat_runtime::recovery::{
        DurableTailRecoveryOutcome, HeldTailResolution, recover_durable_tail,
        resolve_held_durable_tail,
    };

    let (store, session_id, run_id, stored_rows) =
        a_stored_tail_whose_assistant_row_is_labelled(label, true, false).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);

    assert!(
        matches!(
            recover_durable_tail(&store, &session_id).await.unwrap(),
            DurableTailRecoveryOutcome::Held
        ),
        "ordinary recovery holds a row with calls and no result under {label:?}"
    );
    let HeldTailResolution::Ambiguous(plan) = resolve_held_durable_tail(&store, &session_id, None)
        .await
        .expect("the dry run reads the held tail")
    else {
        panic!("a row with calls and no result is held as ambiguous");
    };
    assert_eq!(plan.run_id, run_id);
    assert_eq!(plan.facts.dangling_calls, vec!["stored-call".to_string()]);
    assert!(!plan.facts.rows_after_terminal_reply);
    assert_eq!(plan.messages_before, stored_rows.len());
    assert_eq!(
        plan.facts.last_stop, "tool_use",
        "the report names a row with calls as a tool boundary, whatever its label"
    );
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_some(),
        "neither ordinary recovery nor the dry run writes anything"
    );
}

#[tokio::test]
async fn a_stored_row_with_calls_under_an_end_of_turn_label_and_no_result_is_still_held() {
    a_stored_row_with_calls_and_no_result_is_still_held(meerkat_core::types::StopReason::EndTurn)
        .await;
}

#[tokio::test]
async fn a_stored_row_with_calls_under_a_cut_off_label_and_no_result_is_still_held() {
    a_stored_row_with_calls_and_no_result_is_still_held(meerkat_core::types::StopReason::MaxTokens)
        .await;
}

/// A row without calls reads as before: under a cut-off label it ended its
/// run in a way recovery does not classify, so the tail is held and the
/// report names the label's class.
#[tokio::test]
async fn a_stored_row_without_calls_under_a_cut_off_label_is_held_as_before() {
    use meerkat_runtime::recovery::{
        DurableTailRecoveryOutcome, HeldTailResolution, recover_durable_tail,
        resolve_held_durable_tail,
    };

    let (store, session_id, _run_id, _stored_rows) = a_stored_tail_whose_assistant_row_is_labelled(
        meerkat_core::types::StopReason::MaxTokens,
        false,
        false,
    )
    .await;

    assert!(
        matches!(
            recover_durable_tail(&store, &session_id).await.unwrap(),
            DurableTailRecoveryOutcome::Held
        ),
        "ordinary recovery holds a cut-off reply with no call"
    );
    let HeldTailResolution::Ambiguous(plan) = resolve_held_durable_tail(&store, &session_id, None)
        .await
        .expect("the dry run reads the held tail")
    else {
        panic!("a cut-off reply with no call is held as ambiguous");
    };
    assert_eq!(plan.facts.last_stop, "other");
    assert!(plan.facts.dangling_calls.is_empty());
}

/// A run that went on after such a round and gave its final reply is a
/// completed run: the round's row is a tool boundary inside it, so the final
/// reply is the tail's one terminal row. Ordinary recovery commits the run as
/// complete, with every stored row kept as written and nothing added.
#[tokio::test]
async fn a_final_reply_after_a_round_labelled_end_of_turn_completes_the_run() {
    use meerkat_runtime::recovery::{DurableTailRecoveryOutcome, recover_durable_tail};

    let (store, session_id, _run_id, stored_rows) =
        a_stored_tail_of_one_round(meerkat_core::types::StopReason::EndTurn, true, true, true)
            .await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);

    let outcome = recover_durable_tail(&store, &session_id)
        .await
        .expect("ordinary recovery reads the stored tail");
    let DurableTailRecoveryOutcome::Committed {
        disposition,
        recovered,
        ..
    } = &outcome
    else {
        panic!("a final reply after a round with calls and their results commits: {outcome:?}");
    };
    assert_eq!(format!("{disposition:?}"), "CommitCompleted");
    assert_eq!(
        recovered.messages(),
        stored_rows.as_slice(),
        "every stored row is kept as written and nothing is added"
    );
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_none(),
        "the recovery consumes the exact stored tail"
    );
}

/// The live loop refuses a response under a refusal, a content filter or a
/// filled context window whole: it commits no row of it and runs none of its
/// calls, because such a stop can cut a call mid-input. A stored row with
/// calls under one of these labels is therefore no tool round of this loop,
/// and recovery reads it as before: it ended its run in a way recovery does
/// not classify, its results are rows after a terminal reply, and the tail is
/// held with nothing written.
#[tokio::test]
async fn a_stored_row_with_calls_under_a_label_the_loop_refuses_whole_is_held_as_before() {
    use meerkat_core::types::StopReason;
    use meerkat_runtime::recovery::{
        DurableTailRecoveryOutcome, HeldTailResolution, recover_durable_tail,
        resolve_held_durable_tail,
    };

    for label in [
        StopReason::Refusal,
        StopReason::ContentFilter,
        StopReason::ContextWindowExceeded,
    ] {
        let (store, session_id, _run_id, _stored_rows) =
            a_stored_tail_whose_assistant_row_is_labelled(label, true, true).await;
        let runtime_id = LogicalRuntimeId::for_session(&session_id);

        assert!(
            matches!(
                recover_durable_tail(&store, &session_id).await.unwrap(),
                DurableTailRecoveryOutcome::Held
            ),
            "ordinary recovery holds a row with calls under {label:?}"
        );
        let HeldTailResolution::Ambiguous(plan) =
            resolve_held_durable_tail(&store, &session_id, None)
                .await
                .expect("the dry run reads the held tail")
        else {
            panic!("a row with calls under {label:?} is held as ambiguous");
        };
        assert_eq!(plan.facts.last_stop, "other", "{label:?}");
        assert!(plan.facts.rows_after_terminal_reply, "{label:?}");
        assert!(plan.facts.dangling_calls.is_empty(), "{label:?}");
        assert!(
            store
                .load_whole_blob_provisional_tail(&runtime_id)
                .await
                .unwrap()
                .is_some(),
            "{label:?}: neither ordinary recovery nor the dry run writes anything"
        );
    }
}

/// What a kill after a round's second commit leaves in `store` when the
/// round's assistant row holds its call under `label`: the row and its result
/// in the run's tail, the run cursor awaiting the model and binding the run's
/// input, and that input applied and bound to the run. Answers the session,
/// the run, the run's input and the session's rows as stored.
async fn a_kept_run_whose_committed_round_is_labelled(
    store: &InMemoryRuntimeStore,
    label: meerkat_core::types::StopReason,
) -> (SessionId, RunId, Input, Vec<meerkat_core::types::Message>) {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, ToolResult, TranscriptMessageIdentity,
        UserMessage,
    };
    use meerkat_runtime::store::{PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalTail};

    let input = make_prompt("the run's prompt");
    let run_id = RunId::new();
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("the run's prompt")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.whole_blob())
        .cloned()
        .expect("initial boundary returns WholeBlob store authority");

    let mut round = committed;
    round.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::ToolUse {
            id: "round-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }],
        stop_reason: Some(label),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: Some(
            serde_json::from_value(serde_json::Value::String(Uuid::now_v7().to_string())).unwrap(),
        ),
    }));
    round.push(Message::tool_results(vec![ToolResult::new(
        "round-call".to_string(),
        "round result".to_string(),
        false,
    )]));
    let rows = round.messages().to_vec();
    round
        .set_run_cursor(&meerkat_core::SessionRunCursor::new(
            run_id.clone(),
            vec![input.id().clone()],
            0,
            meerkat_core::RunResumePoint::AwaitingModel,
        ))
        .unwrap();
    store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(
                committed_authority,
                run_id.clone(),
                1,
                &BoundSessionCommit::sealed(Arc::new(round)).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    store
        .persist_input_state(
            &runtime_id,
            &kept_row(
                &input,
                &run_id,
                InputLifecycleState::AppliedPendingConsumption,
                None,
            ),
        )
        .await
        .unwrap();
    (session_id, run_id, input, rows)
}

/// A durable run killed after a round whose assistant row holds its call
/// under an end-of-turn label is the open run it was: ordinary recovery
/// continues it and writes nothing, every stored row is kept as written, and
/// the next registration resumes the run once, with its input.
#[tokio::test]
async fn a_kept_run_whose_committed_round_was_labelled_end_of_turn_resumes_at_the_next_start() {
    use meerkat_runtime::recovery::{DurableTailRecoveryOutcome, recover_durable_tail};

    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input, stored_rows) = a_kept_run_whose_committed_round_is_labelled(
        &store,
        meerkat_core::types::StopReason::EndTurn,
    )
    .await;

    let outcome = recover_durable_tail(&*store, &session_id)
        .await
        .expect("ordinary recovery reads the stored tail");
    let DurableTailRecoveryOutcome::Continue {
        candidate,
        run_id: continued,
        ..
    } = outcome
    else {
        panic!(
            "a committed round with calls and their results under an end-of-turn label is an \
             open run, but ordinary recovery did not continue it"
        );
    };
    assert_eq!(continued, run_id);
    assert_eq!(
        candidate.messages(),
        stored_rows.as_slice(),
        "every stored row is kept as written, its label included"
    );

    let (_machine, admission, runs) =
        a_runtime_held_at_the_kept_runs_resume(&store, &session_id, &run_id).await;
    admission.release();
    assert_eq!(
        wait_for_applied(&runs, 1).await,
        vec![input.id().clone()],
        "the resumed run takes its input once"
    );
}

/// A WholeBlob run whose final boundary compacts saves its end as a
/// cursor-less re-base: the committed base and the tail are one document. A
/// crash before the boundary commit leaves that tail. Recovery reads it as a
/// strict continuation with no run rows and no cursor, repairs it as an
/// interrupted run and terminalizes the run's bound input: the document keeps
/// every row the run wrote, exactly once, plus one interruption notice, and
/// the input never runs again. Unrun until the candidate's validation.
#[tokio::test]
async fn whole_blob_closing_rebase_after_a_final_compaction_recovers_as_interrupted() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, TranscriptMessageIdentity,
        UserMessage,
    };
    use meerkat_runtime::recovery::{
        DurableTailRecoveryDisposition, DurableTailRecoveryOutcome, recover_durable_tail,
    };
    use meerkat_runtime::store::{
        PreparedRuntimeSessionCommit, PreparedWholeBlobRunRebase,
        VerifiedCommittedWholeBlobPayload, WholeBlobRunRebaseOutcome,
    };

    let store = InMemoryRuntimeStore::new();
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("earlier context")));
    committed.push(Message::User(UserMessage::text("more earlier context")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap();

    // The run: one prompt and its answer, then a compaction at its final
    // boundary. No round commit came after the compaction.
    let run_id = RunId::new();
    let input = make_prompt("the question");
    let mut live = committed;
    live.push(Message::User(UserMessage::text("the question")));
    live.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::Text {
            text: "the answer".to_string(),
            meta: None,
        }],
        stop_reason: Some(StopReason::EndTurn),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    let parent = live.transcript_revision().unwrap();
    let commit = live
        .commit_transcript_rewrite(
            meerkat_core::TranscriptRewriteSelection::MessageRange { start: 0, end: 2 },
            vec![Message::User(UserMessage::compaction_summary(
                "earlier context, compacted",
            ))],
            meerkat_core::TranscriptRewriteReason::new("compaction"),
            Some("closing-rebase".to_string()),
            Some(parent),
        )
        .unwrap();
    let compacted_messages = live.messages().to_vec();

    // The run's input is bound to it, pending consumption by its boundary.
    store
        .persist_input_state(
            &runtime_id,
            &persistable(applied_pending_state(&input, &run_id, 1)),
        )
        .await
        .unwrap();

    // The end-of-run save: no cursor, written as a re-base with no earlier
    // tail (a single-turn run takes no round commit).
    let base = store
        .load_committed_whole_blob_snapshot(&runtime_id)
        .await
        .unwrap()
        .unwrap();
    let payload = VerifiedCommittedWholeBlobPayload::from_committed(&session_id, base).unwrap();
    let rebase = PreparedWholeBlobRunRebase::prepare(
        payload,
        None,
        run_id.clone(),
        live,
        std::slice::from_ref(&commit),
    )
    .unwrap();
    let WholeBlobRunRebaseOutcome::Applied {
        committed: rebased,
        tail,
    } = store
        .commit_prepared_whole_blob_run_rebase(&runtime_id, rebase.store_parts())
        .await
        .unwrap()
    else {
        panic!("the closing save re-bases");
    };
    assert_eq!(tail.candidate_blob_sha256(), rebased.blob_sha256());

    // The process crashes before the boundary commit; the restart recovers.
    let DurableTailRecoveryOutcome::Committed {
        disposition,
        recovered,
        ..
    } = recover_durable_tail(&store, &session_id)
        .await
        .expect("the closing save recovers")
    else {
        panic!("the closing save must commit as an interrupted run");
    };
    assert_eq!(
        disposition,
        DurableTailRecoveryDisposition::RepairAndCommitInterrupted
    );
    // Nothing lost or duplicated: the compacted document, then one notice.
    let messages = recovered.messages();
    assert_eq!(messages.len(), compacted_messages.len() + 1);
    assert_eq!(
        &messages[..compacted_messages.len()],
        compacted_messages.as_slice()
    );
    assert!(matches!(messages.last(), Some(Message::SystemNotice(_))));
    let stored = store
        .load_session_snapshot(&runtime_id)
        .await
        .unwrap()
        .expect("the repaired body is committed");
    let stored = meerkat_core::Session::from_persisted_bytes(stored.as_slice()).unwrap();
    assert_eq!(stored.messages(), messages);
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_none(),
        "the recovery consumes the tail"
    );
    // The run's input is terminal: it never runs again.
    let rows = store.load_input_states_strict(&runtime_id).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(&rows[0].state.input_id, input.id());
    assert_eq!(rows[0].seed.phase, InputLifecycleState::Consumed);
    assert_eq!(
        rows[0].seed.terminal_outcome,
        Some(InputTerminalOutcome::Consumed)
    );
}

/// A run settled without resuming repairs its own tail through the
/// run-guarded drive, as crash recovery would; a guard naming another run
/// leaves the tail untouched.
#[tokio::test]
async fn run_guarded_recovery_repairs_only_the_named_runs_tail() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, ToolResult,
        TranscriptMessageIdentity, UserMessage,
    };
    use meerkat_runtime::recovery::{DurableTailRecoveryOutcome, recover_durable_tail_for_run};
    use meerkat_runtime::store::{PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalTail};

    let store = InMemoryRuntimeStore::new();
    let run_id = RunId::new();
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("invoke durable tool")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.whole_blob())
        .cloned()
        .expect("initial boundary returns WholeBlob store authority");

    let mut interrupted = committed;
    interrupted.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::ToolUse {
            id: "durable-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }],
        stop_reason: Some(StopReason::ToolUse),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    interrupted.push(Message::tool_results(vec![ToolResult::new(
        "durable-call".to_string(),
        "durable result".to_string(),
        false,
    )]));
    let interrupted_message_count = interrupted.messages().len();
    let candidate = BoundSessionCommit::sealed(Arc::new(interrupted)).unwrap();
    store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(
                committed_authority,
                run_id.clone(),
                1,
                &candidate,
            )
            .unwrap(),
        )
        .await
        .unwrap();

    assert!(
        recover_durable_tail_for_run(&store, &session_id, &RunId::new())
            .await
            .expect("a guard naming another run is not an error")
            .is_none(),
        "another run's guard answers None"
    );
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_some(),
        "another run's guard leaves the tail untouched"
    );

    let Some(DurableTailRecoveryOutcome::Committed { recovered, .. }) =
        recover_durable_tail_for_run(&store, &session_id, &run_id)
            .await
            .expect("the named run's tail recovers")
    else {
        panic!("the named run's interrupted tail must commit");
    };
    assert_eq!(recovered.messages().len(), interrupted_message_count + 1);
    assert!(matches!(
        recovered.messages().last(),
        Some(Message::SystemNotice(_))
    ));
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_none(),
        "the repair consumes the named run's tail"
    );
}

/// The archive of a session that is ending never continues a run. Over a
/// continuable tail (a round's first commit whose staged call lives only in
/// the run cursor, the run's input still bound to it), ordinary recovery
/// continues the run and writes nothing. The archive's recovery judges the
/// quiescent runtime retired, so the machine repairs the tail and commits it
/// as interrupted: the staged message is written with an outcome-unknown
/// result for its call, then the interruption notice; the cursor is dropped,
/// the tail consumed, the run's input consumed in the same commit, and the
/// missing lifecycle row created `Idle`. RED before: the archive ran ordinary
/// recovery, which answered `Continue` there. Unrun: written while Cargo is
/// not run.
#[tokio::test]
async fn an_archive_over_a_continuable_tail_commits_it_as_interrupted() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, TranscriptMessageIdentity,
        UserMessage,
    };
    use meerkat_runtime::recovery::{
        DurableTailRecoveryDisposition, DurableTailRecoveryOutcome, recover_durable_tail,
        recover_durable_tail_for_session_archive,
    };
    use meerkat_runtime::store::{PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalTail};

    let store = Arc::new(InMemoryRuntimeStore::new());
    let run_id = RunId::new();
    let input = make_prompt("the run's prompt");
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("the run's prompt")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let machine =
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine");
    let deadline = meerkat_core::time_compat::Instant::now() + std::time::Duration::from_secs(10);
    let stale = machine
        .prepare_session_archive_scope_before(&session_id, deadline)
        .await
        .expect("an absent runtime can be observed");
    assert!(stale.lease().is_none());
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.whole_blob())
        .cloned()
        .expect("initial boundary returns WholeBlob store authority");

    // Round zero's first commit: the staged call lives only in the run
    // cursor, which binds the run's input.
    let staged = BlockAssistantMessage {
        blocks: vec![AssistantBlock::ToolUse {
            id: "staged-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }],
        stop_reason: Some(StopReason::ToolUse),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: Some(
            serde_json::from_value(serde_json::Value::String(
                "0190b5f0-0000-7000-8000-000000000003".to_string(),
            ))
            .unwrap(),
        ),
    };
    let mut round = committed.clone();
    round
        .set_run_cursor(&meerkat_core::SessionRunCursor::new(
            run_id.clone(),
            vec![input.id().clone()],
            0,
            meerkat_core::RunResumePoint::ToolsPending {
                assistant_message: staged.clone(),
            },
        ))
        .unwrap();
    store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(
                committed_authority,
                run_id.clone(),
                1,
                &BoundSessionCommit::sealed(Arc::new(round)).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    store
        .persist_input_state(
            &runtime_id,
            &persistable(applied_pending_state(&input, &run_id, 1)),
        )
        .await
        .unwrap();

    // Ordinary recovery continues the open run and writes nothing.
    let DurableTailRecoveryOutcome::Continue {
        run_id: continued, ..
    } = recover_durable_tail(store.as_ref(), &session_id)
        .await
        .expect("ordinary recovery answers")
    else {
        panic!("ordinary recovery must continue the open run");
    };
    assert_eq!(continued, run_id);
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_some(),
        "a continuation writes nothing"
    );

    // The earlier absence is no longer valid. Only the fresh preparation
    // can settle this tail, even though the lifecycle row is still clean.
    assert!(matches!(
        recover_durable_tail_for_session_archive(&stale, &session_id).await,
        Err(meerkat_runtime::recovery::DurableTailRecoveryError::InvalidEvidence(_))
    ));
    let scope = machine
        .prepare_session_archive_scope_before(&session_id, deadline)
        .await
        .expect("the archive prepares");
    assert!(
        scope.lease().is_some(),
        "a durable session requires retirement"
    );

    // The archive's recovery commits the same tail as interrupted.
    let (
        DurableTailRecoveryOutcome::Committed {
            disposition,
            recovered,
            ..
        },
        _,
    ) = recover_durable_tail_for_session_archive(&scope, &session_id)
        .await
        .expect("the archive's recovery answers")
    else {
        panic!("an archive must commit a continuable tail as interrupted");
    };
    assert_eq!(
        disposition,
        DurableTailRecoveryDisposition::RepairAndCommitInterrupted
    );
    let messages = recovered.messages();
    assert_eq!(messages.len(), 4, "prompt, staged call, its result, notice");
    assert_eq!(&messages[..1], committed.messages());
    assert!(matches!(
        &messages[1],
        Message::BlockAssistant(message)
            if message.assistant_message_id == staged.assistant_message_id
    ));
    assert!(matches!(
        &messages[2],
        Message::ToolResults { results, .. }
            if results.len() == 1
                && results[0].tool_use_id == "staged-call"
                && results[0].is_error
    ));
    assert!(matches!(messages.last(), Some(Message::SystemNotice(_))));
    assert!(
        recovered.try_run_cursor().unwrap().is_none(),
        "the commit drops the run cursor"
    );
    let stored = store
        .load_session_snapshot(&runtime_id)
        .await
        .unwrap()
        .expect("the repaired body is committed");
    let stored = meerkat_core::Session::from_persisted_bytes(stored.as_slice()).unwrap();
    assert_eq!(stored.messages(), messages);
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_none(),
        "the archive's recovery consumes the tail"
    );
    // The run's input is terminal in the same commit: it never runs again.
    let rows = store.load_input_states_strict(&runtime_id).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(&rows[0].state.input_id, input.id());
    assert_eq!(rows[0].seed.phase, InputLifecycleState::Consumed);
    assert_eq!(
        rows[0].seed.terminal_outcome,
        Some(InputTerminalOutcome::Consumed)
    );
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Idle)
    );
}

/// What a graceful stop that kept a durable run leaves in `store`: the run's
/// continuable tail (round zero's first commit, its staged call only in the
/// run cursor, which binds the run's input) and the run's input bound to it in
/// `kept_phase`. Returns the session, the run and the run's input.
async fn a_kept_run(
    store: &InMemoryRuntimeStore,
    kept_phase: InputLifecycleState,
) -> (SessionId, RunId, Input) {
    a_kept_run_of(store, kept_phase, make_prompt("the run's prompt"), None).await
}

/// [`a_kept_run`] whose kept input is `input`, its row carrying the stop's
/// requeue mark `stop_requeue` when given.
async fn a_kept_run_of(
    store: &InMemoryRuntimeStore,
    kept_phase: InputLifecycleState,
    input: Input,
    stop_requeue: Option<meerkat_runtime::input_state::StopRequeueMark>,
) -> (SessionId, RunId, Input) {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, TranscriptMessageIdentity,
        UserMessage,
    };
    use meerkat_runtime::store::{PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalTail};

    let run_id = RunId::new();
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("the run's prompt")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.whole_blob())
        .cloned()
        .expect("initial boundary returns WholeBlob store authority");

    // The kept run: round zero's first commit, the staged call in the run
    // cursor, which binds the run's input.
    let staged = BlockAssistantMessage {
        blocks: vec![AssistantBlock::ToolUse {
            id: "kept-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }],
        stop_reason: Some(StopReason::ToolUse),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: Some(
            serde_json::from_value(serde_json::Value::String(
                "0190b5f0-0000-7000-8000-000000000004".to_string(),
            ))
            .unwrap(),
        ),
    };
    let mut round = committed.clone();
    round
        .set_run_cursor(&meerkat_core::SessionRunCursor::new(
            run_id.clone(),
            vec![input.id().clone()],
            0,
            meerkat_core::RunResumePoint::ToolsPending {
                assistant_message: staged,
            },
        ))
        .unwrap();
    store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(
                committed_authority,
                run_id.clone(),
                1,
                &BoundSessionCommit::sealed(Arc::new(round)).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    store
        .persist_input_state(
            &runtime_id,
            &kept_row(&input, &run_id, kept_phase, stop_requeue),
        )
        .await
        .unwrap();
    (session_id, run_id, input)
}

/// The row of a kept run's input: bound to `run_id` in `phase`, Staged,
/// Applied or AppliedPendingConsumption. A staged row is packaged as stored:
/// the persistence record of a staged row normalizes it back to the queue,
/// as for a run nothing resumes.
fn kept_row(
    input: &Input,
    run_id: &RunId,
    phase: InputLifecycleState,
    stop_requeue: Option<meerkat_runtime::input_state::StopRequeueMark>,
) -> InputStatePersistenceRecord {
    let mut row = applied_pending_state(input, run_id, 1);
    // What admission stamps on a directed input: its idempotency key and its
    // directed attribution, which binds its interaction terminal.
    row.state.idempotency_key = input.header().idempotency_key.clone();
    row.state.directed_run_started_attribution =
        meerkat_runtime::input_state::DirectedRunStartedAttribution::from_input(input)
            .expect("the input's directed shape validates");
    row.state.stop_requeue = stop_requeue;
    match phase {
        InputLifecycleState::AppliedPendingConsumption => persistable(row),
        InputLifecycleState::Applied => {
            row.seed.phase = InputLifecycleState::Applied;
            persistable(row)
        }
        InputLifecycleState::Staged => {
            row.seed.phase = InputLifecycleState::Staged;
            row.seed.last_boundary_sequence = None;
            InputStatePersistenceRecord::stored_row_for_test(row)
                .expect("a staged row passes the stored-seed authority")
        }
        other => panic!("a kept run holds its input staged or applied, not {other:?}"),
    }
}

/// [`a_kept_run`] with the run's input applied and pending consumption, and
/// `queued_row`, the row of a content input queued behind the run.
async fn a_kept_run_beside_a_queued_input(
    store: &InMemoryRuntimeStore,
    queued_row: StoredInputState,
) -> (SessionId, RunId, Input) {
    let (session_id, run_id, input) =
        a_kept_run(store, InputLifecycleState::AppliedPendingConsumption).await;
    store
        .persist_input_state(
            &LogicalRuntimeId::for_session(&session_id),
            &persistable(queued_row),
        )
        .await
        .unwrap();
    (session_id, run_id, input)
}

/// The archive of a session no start registered again ends the work the
/// session's runtime kept for a later start, then commits the kept run's tail
/// as interrupted.
///
/// The store holds what a graceful stop that kept a durable run leaves (see
/// [`a_kept_run_beside_a_queued_input`]), with a content input queued behind
/// the run that names an earlier run. The tail's cursor does not list it,
/// but nothing proves it is not in the tail, so the archive's recovery holds
/// the tail beside it. The archive's lease registers the runtime from durable
/// state, the run marked resumable again and the queued input queued. Ending
/// the unresumed work abandons both inputs as cancelled through the lease's
/// driver. The archive's recovery then commits the tail as interrupted with
/// nothing left to terminalize, and the retire under the same lease leaves
/// both inputs cancelled. RED before: nothing ended that work, so the archive
/// ended with the held tail.
#[tokio::test]
async fn an_archive_ends_the_unresumed_work_then_commits_the_kept_runs_tail_as_interrupted() {
    use meerkat_core::types::Message;
    use meerkat_runtime::input_state::InputAbandonReason;
    use meerkat_runtime::recovery::{
        DurableTailRecoveryDisposition, DurableTailRecoveryOutcome,
        recover_durable_tail_for_session_archive,
    };

    let store = Arc::new(InMemoryRuntimeStore::new());
    let queued = make_prompt("an input queued behind the run");
    let (session_id, run_id, input) = a_kept_run_beside_a_queued_input(
        &store,
        queued_state(
            &queued,
            Some(&RunId::new()),
            meerkat_core::types::HandlingMode::Queue,
        ),
    )
    .await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);

    let machine =
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine");
    let deadline = meerkat_core::time_compat::Instant::now() + std::time::Duration::from_secs(10);
    let mut scope = machine
        .prepare_session_archive_scope_before(&session_id, deadline)
        .await
        .expect("the archive prepares");
    assert!(
        scope.lease().is_some(),
        "a durable session requires retirement"
    );

    // The archive's recovery alone holds the tail beside the queued input.
    let (held, _) = recover_durable_tail_for_session_archive(&scope, &session_id)
        .await
        .expect("the archive's recovery answers");
    assert!(
        matches!(held, DurableTailRecoveryOutcome::Held),
        "a continuable tail beside a queued input naming another run holds"
    );

    assert_eq!(
        machine.resumable_run_id(&session_id).await,
        Some(run_id.clone()),
        "the lease's registration keeps the run resumable"
    );

    let ended = machine
        .end_unresumed_work_with_archive_lease_before(
            scope.lease().unwrap(),
            "session archived",
            deadline,
        )
        .await
        .expect("the unresumed work ends");
    assert_eq!(
        sorted_id_strings(ended),
        sorted_id_strings([input.id().clone(), queued.id().clone()]),
        "the kept run's input and the queued input end"
    );
    assert_eq!(
        machine.resumable_run_id(&session_id).await,
        None,
        "the run is no longer kept"
    );
    let cancelled = Some((
        InputLifecycleState::Abandoned,
        Some(InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::Cancelled,
        }),
    ));
    let terminal_of = |rows: &[StoredInputState], input_id: &InputId| {
        rows.iter()
            .find(|row| &row.state.input_id == input_id)
            .map(|row| (row.seed.phase, row.seed.terminal_outcome.clone()))
    };
    let rows = store.load_input_states_strict(&runtime_id).await.unwrap();
    assert_eq!(terminal_of(&rows, input.id()), cancelled);
    assert_eq!(terminal_of(&rows, queued.id()), cancelled);

    // The archive's recovery now commits the tail as interrupted.
    let (
        DurableTailRecoveryOutcome::Committed {
            disposition,
            recovered,
            ..
        },
        _,
    ) = recover_durable_tail_for_session_archive(&scope, &session_id)
        .await
        .expect("the archive's recovery answers")
    else {
        panic!("the archive must commit the kept run's tail as interrupted");
    };
    assert_eq!(
        disposition,
        DurableTailRecoveryDisposition::RepairAndCommitInterrupted
    );
    let messages = recovered.messages();
    assert_eq!(messages.len(), 4, "prompt, staged call, its result, notice");
    assert!(matches!(messages.last(), Some(Message::SystemNotice(_))));
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_none(),
        "the archive's recovery consumes the tail"
    );

    // The retire under the same lease writes nothing over the inputs.
    machine
        .retire_session_with_archive_lease_before(scope.take_lease().unwrap(), deadline)
        .await
        .expect("the archive's runtime retire commits");
    let rows = store.load_input_states_strict(&runtime_id).await.unwrap();
    assert_eq!(terminal_of(&rows, input.id()), cancelled);
    assert_eq!(terminal_of(&rows, queued.id()), cancelled);
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Retired)
    );
}

/// What a graceful stop that kept a durable run leaves, archived in the
/// order a session archive runs: the archive's lease registers the runtime
/// (the run's input recovered, still bound to the kept run), the archive's
/// own recovery then commits the kept run's tail as interrupted and consumes
/// that input outside the lease's driver, and the archive observes the
/// lease's pending terminals before it retires. The observation adopts the
/// recovery's terminal before it scans, finds no runless carrier, and the
/// retire commits with the input consumed. A pin of that order; the scan
/// itself runs only for a lease whose driver is stopped, retired or
/// destroyed.
#[tokio::test]
async fn a_kept_run_archived_after_its_lease_registers_retires_with_its_input_consumed() {
    use meerkat_runtime::recovery::{
        DurableTailRecoveryDisposition, DurableTailRecoveryOutcome,
        recover_durable_tail_for_session_archive,
    };

    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) = a_kept_run(&store, InputLifecycleState::Staged).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let machine =
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine");
    let deadline = meerkat_core::time_compat::Instant::now() + std::time::Duration::from_secs(10);
    let mut scope = machine
        .prepare_session_archive_scope_before(&session_id, deadline)
        .await
        .expect("the archive prepares");
    assert!(
        scope.lease().is_some(),
        "a durable session requires retirement"
    );
    assert_eq!(
        machine.resumable_run_id(&session_id).await,
        Some(run_id),
        "instrument: the lease's registration keeps the run resumable"
    );

    let (DurableTailRecoveryOutcome::Committed { disposition, .. }, _) =
        recover_durable_tail_for_session_archive(&scope, &session_id)
            .await
            .expect("the archive's recovery answers")
    else {
        panic!("the archive's recovery commits the kept run's tail");
    };
    assert_eq!(
        disposition,
        DurableTailRecoveryDisposition::RepairAndCommitInterrupted
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        CONSUMED_ROW,
        "the archive's recovery consumes the kept run's input"
    );

    let pending = machine
        .session_archive_lease_has_pending_terminals(scope.lease().unwrap())
        .await
        .expect("the archive observes its lease's pending terminals");
    assert!(!pending, "no runless carrier is owed");
    machine
        .retire_session_with_archive_lease_before(scope.take_lease().unwrap(), deadline)
        .await
        .expect("the archive's runtime retire commits");
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        CONSUMED_ROW,
        "the retire leaves the input consumed"
    );
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Retired)
    );
}

/// The archive of a session no start registered again commits the kept
/// run's tail at once beside an input queued behind the run that names no
/// run.
///
/// The store is the one [`a_kept_run_beside_a_queued_input`] leaves, with a
/// queued input that names no run. The tail's run cursor binds the run's own
/// input and not the queued one, which names no run: it is not in the tail.
/// So the archive's first recovery commits the tail as interrupted, consuming
/// the run's input with it as for a kept run with nothing queued, and leaves
/// the queued input queued. The archive's lease adopts the durable terminal,
/// and the retire under it ends the queued input as a retire ends its queue
/// (abandoned, retired). RED before the cursor attribution: the first
/// recovery held the tail beside the queued input.
#[tokio::test]
async fn an_archive_commits_the_kept_runs_tail_at_once_beside_a_queued_input_naming_no_run() {
    use meerkat_core::types::Message;
    use meerkat_runtime::input_state::InputAbandonReason;
    use meerkat_runtime::recovery::{
        DurableTailRecoveryDisposition, DurableTailRecoveryOutcome,
        recover_durable_tail_for_session_archive,
    };

    let store = Arc::new(InMemoryRuntimeStore::new());
    let queued = make_prompt("an input queued behind the run");
    let (session_id, _run_id, input) = a_kept_run_beside_a_queued_input(
        &store,
        queued_state(&queued, None, meerkat_core::types::HandlingMode::Queue),
    )
    .await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);

    let machine =
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine");
    let deadline = meerkat_core::time_compat::Instant::now() + std::time::Duration::from_secs(10);
    let mut scope = machine
        .prepare_session_archive_scope_before(&session_id, deadline)
        .await
        .expect("the archive prepares");
    assert!(
        scope.lease().is_some(),
        "a durable session requires retirement"
    );

    let (
        DurableTailRecoveryOutcome::Committed {
            disposition,
            recovered,
            ..
        },
        _,
    ) = recover_durable_tail_for_session_archive(&scope, &session_id)
        .await
        .expect("the archive's recovery answers")
    else {
        panic!("the archive's first recovery commits the kept run's tail");
    };
    assert_eq!(
        disposition,
        DurableTailRecoveryDisposition::RepairAndCommitInterrupted
    );
    let messages = recovered.messages();
    assert_eq!(messages.len(), 4, "prompt, staged call, its result, notice");
    assert!(matches!(messages.last(), Some(Message::SystemNotice(_))));
    let terminal_of = |rows: &[StoredInputState], input_id: &InputId| {
        rows.iter()
            .find(|row| &row.state.input_id == input_id)
            .map(|row| (row.seed.phase, row.seed.terminal_outcome.clone()))
    };
    let rows = store.load_input_states_strict(&runtime_id).await.unwrap();
    assert_eq!(
        terminal_of(&rows, input.id()),
        Some((
            InputLifecycleState::Consumed,
            Some(InputTerminalOutcome::Consumed)
        )),
        "the run's input is consumed with its tail"
    );
    assert_eq!(
        terminal_of(&rows, queued.id()),
        Some((InputLifecycleState::Queued, None)),
        "the queued input stays queued"
    );

    assert!(
        !machine
            .session_archive_lease_has_pending_terminals(scope.lease().unwrap())
            .await
            .expect("the lease adopts the durable terminal")
    );
    machine
        .retire_session_with_archive_lease_before(scope.take_lease().unwrap(), deadline)
        .await
        .expect("the archive's runtime retire commits");
    let rows = store.load_input_states_strict(&runtime_id).await.unwrap();
    assert_eq!(
        terminal_of(&rows, input.id()),
        Some((
            InputLifecycleState::Consumed,
            Some(InputTerminalOutcome::Consumed)
        ))
    );
    assert_eq!(
        terminal_of(&rows, queued.id()),
        Some((
            InputLifecycleState::Abandoned,
            Some(InputTerminalOutcome::Abandoned {
                reason: InputAbandonReason::Retired,
            })
        )),
        "the retire ends the queued input with its queue"
    );
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Retired)
    );
}

const RETIRED_ROW: Option<(InputLifecycleState, Option<InputTerminalOutcome>)> = Some((
    InputLifecycleState::Abandoned,
    Some(InputTerminalOutcome::Abandoned {
        reason: meerkat_runtime::input_state::InputAbandonReason::Retired,
    }),
));

/// Holds every resume of a kept run at its admission until released, then
/// lets it continue.
struct HeldResume {
    asked: tokio::sync::Notify,
    released: tokio::sync::watch::Sender<bool>,
}

impl HeldResume {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            asked: tokio::sync::Notify::new(),
            released: tokio::sync::watch::channel(false).0,
        })
    }

    fn release(&self) {
        self.released.send_replace(true);
    }
}

#[async_trait::async_trait]
impl meerkat_runtime::resumed_run_admission::ResumedRunAdmission for HeldResume {
    async fn admit_resumed_run(
        &self,
        _request: &meerkat_runtime::resumed_run_admission::ResumedRunAdmissionRequest,
    ) -> meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision {
        self.asked.notify_one();
        let mut released = self.released.subscribe();
        let _ = released.wait_for(|released| *released).await;
        meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision::Continue
    }
}

/// Completes every run it is asked to apply and records the inputs each
/// contributed.
#[derive(Clone, Default)]
struct RecordedRuns(Arc<std::sync::Mutex<Vec<InputId>>>);

impl RecordedRuns {
    fn applied(&self) -> Vec<InputId> {
        self.0.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl meerkat_core::lifecycle::core_executor::CoreExecutor for RecordedRuns {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: meerkat_core::lifecycle::run_primitive::RunPrimitive,
    ) -> Result<
        meerkat_core::lifecycle::core_executor::CoreApplyOutput,
        meerkat_core::lifecycle::core_executor::CoreExecutorError,
    > {
        let contributing = primitive.contributing_input_ids().to_vec();
        self.0.lock().unwrap().extend(contributing.iter().cloned());
        Ok(
            meerkat_core::lifecycle::core_executor::CoreApplyOutput::with_untyped_snapshot(
                meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: contributing,
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ),
        )
    }

    async fn cancel_after_boundary(
        &mut self,
        _reason: String,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(
        &mut self,
        _reason: String,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        Ok(())
    }
}

/// A runtime registered from `store` with `run_id` kept resumable, an
/// executor attached, and the run's resume held at its admission: the
/// runtime loop has asked and waits.
async fn a_runtime_held_at_the_kept_runs_resume(
    store: &Arc<InMemoryRuntimeStore>,
    session_id: &SessionId,
    run_id: &RunId,
) -> (Arc<MeerkatMachine>, Arc<HeldResume>, RecordedRuns) {
    let machine = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    machine
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers");
    assert_eq!(
        machine.resumable_run_id(session_id).await,
        Some(run_id.clone()),
        "the registration keeps the run resumable"
    );
    let admission = HeldResume::new();
    let registration = machine
        .current_session_registration_witness(session_id)
        .await
        .expect("the registration");
    machine
        .bind_resumed_run_admission(&registration, Arc::clone(&admission) as _)
        .await
        .expect("bind the admission");
    let runs = RecordedRuns::default();
    {
        let asked = admission.asked.notified();
        tokio::pin!(asked);
        asked.as_mut().enable();
        machine
            .ensure_session_with_executor(session_id.clone(), Box::new(runs.clone()))
            .await
            .expect("attach the executor");
        tokio::time::timeout(std::time::Duration::from_secs(5), &mut asked)
            .await
            .expect("the runtime loop asks the admission before it resumes the run");
    }
    (machine, admission, runs)
}

/// A retire before the resume of a kept run whose input is `kept_phase` ends
/// that input itself: once, as retired, with a finalized receipt, and the
/// run never resumes.
async fn a_retire_before_the_resume_ends_the_kept_runs_input(kept_phase: InputLifecycleState) {
    use meerkat_runtime::terminal_status::{InputTerminalReceiptRead, InteractionSelector};

    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) = a_kept_run(&store, kept_phase).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let (machine, admission, runs) =
        a_runtime_held_at_the_kept_runs_resume(&store, &session_id, &run_id).await;

    let report = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        machine.retire_runtime_control_plane(&runtime_id),
    )
    .await
    .expect("the retire answers")
    .expect("the retire commits");
    admission.release();
    assert_eq!(
        (report.inputs_abandoned, report.inputs_pending_drain),
        (1, 0),
        "{kept_phase:?}: the retire ends the run's input itself, leaving nothing to its drain: \
         {report:?}"
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        RETIRED_ROW,
        "{kept_phase:?}: the run's input ends as retired"
    );
    let read = machine
        .input_terminal_receipt(
            &session_id,
            InteractionSelector::InputId(input.id().clone()),
        )
        .await
        .expect("the input's receipt reads")
        .expect("the input has a receipt");
    let InputTerminalReceiptRead::Finalized(receipt) = read.report else {
        panic!(
            "{kept_phase:?}: a waiter reads the input's finalized terminal, not {:?}",
            read.report
        );
    };
    assert_eq!(
        receipt.terminal(),
        &InputTerminalOutcome::Abandoned {
            reason: meerkat_runtime::input_state::InputAbandonReason::Retired,
        }
    );
    assert_eq!(receipt.run_id(), None, "a runtime termination ends it");

    // The released resume finds the run ended: nothing runs the input or ends
    // it a second time.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        RETIRED_ROW,
        "{kept_phase:?}: nothing ends the input a second time"
    );
    assert!(
        runs.applied().is_empty(),
        "{kept_phase:?}: the ended run never resumes: {:?}",
        runs.applied()
    );
    assert_eq!(machine.resumable_run_id(&session_id).await, None);
}

/// A retire before the resume of a kept run ends the run's staged input as
/// retired. The registration kept the run resumable, so its staged input
/// stayed bound to it instead of going back to the queue; the run does not
/// resume past the retire, and the retired drain runs only queued inputs.
/// RED before: the retire left the input to that drain (pending drain 1),
/// and it stayed staged with no terminal.
#[tokio::test]
async fn a_retire_before_the_resume_ends_the_kept_runs_staged_input_as_retired() {
    a_retire_before_the_resume_ends_the_kept_runs_input(InputLifecycleState::Staged).await;
}

/// [`a_retire_before_the_resume_ends_the_kept_runs_staged_input_as_retired`]
/// for an input a committed round of the run applied. RED before: it stayed
/// applied with no terminal.
#[tokio::test]
async fn a_retire_before_the_resume_ends_the_kept_runs_applied_input_as_retired() {
    a_retire_before_the_resume_ends_the_kept_runs_input(InputLifecycleState::Applied).await;
}

/// [`a_retire_before_the_resume_ends_the_kept_runs_staged_input_as_retired`]
/// for an input applied and pending its consumption at the run's end. RED
/// before: it stayed applied pending consumption with no terminal.
#[tokio::test]
async fn a_retire_before_the_resume_ends_the_kept_runs_applied_pending_input_as_retired() {
    a_retire_before_the_resume_ends_the_kept_runs_input(
        InputLifecycleState::AppliedPendingConsumption,
    )
    .await;
}

/// A retire before the resume of a kept run leaves an input queued behind
/// the run, which names no run, to the retired drain, as before. The run's
/// input is terminal, so its tail no longer reads as continuable, and the
/// store-owned recovery the session runs for a turn that ended without its
/// boundary commit closes it as interrupted. The drain then runs the queued
/// input, and nothing of the ended run. RED before: the retire left the
/// run's own input to the drain too (pending drain 2), where it stayed
/// applied pending consumption with no terminal.
#[tokio::test]
async fn a_retire_before_the_resume_drains_an_input_queued_behind_the_kept_run() {
    use meerkat_runtime::recovery::{
        DurableTailRecoveryDisposition, DurableTailRecoveryOutcome, recover_durable_tail,
    };

    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let (machine, admission, runs) =
        a_runtime_held_at_the_kept_runs_resume(&store, &session_id, &run_id).await;
    let queued = make_prompt("an input queued behind the kept run");
    let (outcome, waiter) = machine
        .accept_input_with_completion(&session_id, queued.clone())
        .await
        .expect("the queued input is accepted");
    assert!(outcome.is_accepted());
    let waiter = waiter.expect("an accepted input has a waiter");

    let report = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        machine.retire_runtime_control_plane(&runtime_id),
    )
    .await
    .expect("the retire answers")
    .expect("the retire commits");
    assert_eq!(
        (report.inputs_abandoned, report.inputs_pending_drain),
        (1, 1),
        "the retire ends the run's input and leaves the queued one to its drain: {report:?}"
    );
    let DurableTailRecoveryOutcome::Committed { disposition, .. } =
        recover_durable_tail(store.as_ref(), &session_id)
            .await
            .expect("the recovery answers")
    else {
        panic!("the recovery closes the ended run's tail");
    };
    assert_eq!(
        disposition,
        DurableTailRecoveryDisposition::RepairAndCommitInterrupted
    );
    admission.release();
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(10), waiter.wait())
        .await
        .expect("the drain answers the queued input")
        .expect("its waiter resolves");
    assert!(
        !matches!(
            outcome,
            meerkat_runtime::completion::CompletionOutcome::RuntimeTerminated { .. }
        ),
        "the drain runs the queued input: {outcome:?}"
    );
    assert_eq!(
        runs.applied(),
        vec![queued.id().clone()],
        "the drain runs the queued input and nothing of the ended run"
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, queued.id()).await,
        CONSUMED_ROW
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        RETIRED_ROW
    );
}

/// A respawn on the session after a retire before a kept run's resume never
/// runs the input the retire ended. The retired runtime unregisters, and the
/// session registers again from the store: the input is terminal, so the
/// run's tail no longer reads as continuable, no run is kept resumable, and
/// the attached executor runs nothing. RED before: the retire left the input
/// bound to the ended run with no terminal, and only the unregister ended it,
/// as stopped.
#[tokio::test]
async fn a_respawn_after_a_retire_before_the_resume_never_runs_the_input_it_ended() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let (machine, admission, runs) =
        a_runtime_held_at_the_kept_runs_resume(&store, &session_id, &run_id).await;
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        machine.retire_runtime_control_plane(&runtime_id),
    )
    .await
    .expect("the retire answers")
    .expect("the retire commits");
    admission.release();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    machine
        .unregister_session(&session_id)
        .await
        .expect("the retired runtime unregisters");

    machine
        .register_session(session_id.clone())
        .await
        .expect("the respawn registers the session again");
    assert_eq!(
        machine.resumable_run_id(&session_id).await,
        None,
        "the respawn keeps no run of the retired runtime resumable"
    );
    assert!(
        !machine
            .list_active_inputs(&session_id)
            .await
            .unwrap()
            .contains(input.id()),
        "the input the retire ended is not pending after the respawn"
    );
    let respawned = RecordedRuns::default();
    machine
        .ensure_session_with_executor(session_id.clone(), Box::new(respawned.clone()))
        .await
        .expect("attach the respawned executor");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(
        runs.applied().is_empty() && respawned.applied().is_empty(),
        "nothing runs the retired run's input: {:?} then {:?}",
        runs.applied(),
        respawned.applied()
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        RETIRED_ROW,
        "the input stays as the retire ended it"
    );
}

/// An operator resolves a tail recovery holds as ambiguous (a call the
/// transcript shows without its result): the dry run writes nothing, and the
/// repair keeps every row, answers the call as outcome unknown, appends a
/// notice naming the verb and the candidate, and clears the tail.
#[tokio::test]
async fn operator_resolves_a_held_tail_through_the_store_traits() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, TranscriptMessageIdentity,
        UserMessage,
    };
    use meerkat_runtime::recovery::{
        DurableTailRecoveryOutcome, HeldTailRepairVerdict, HeldTailResolution,
        recover_durable_tail, resolve_held_durable_tail,
    };
    use meerkat_runtime::store::{PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalTail};

    let store = InMemoryRuntimeStore::new();
    let run_id = RunId::new();
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("invoke a tool")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.whole_blob())
        .cloned()
        .expect("initial boundary returns WholeBlob store authority");

    let mut held = committed;
    held.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::ToolUse {
            id: "held-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }],
        stop_reason: Some(StopReason::ToolUse),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    let held_message_count = held.messages().len();
    let candidate = BoundSessionCommit::sealed(Arc::new(held)).unwrap();
    store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(
                committed_authority,
                run_id.clone(),
                1,
                &candidate,
            )
            .unwrap(),
        )
        .await
        .unwrap();

    assert!(
        matches!(
            recover_durable_tail(&store, &session_id).await.unwrap(),
            DurableTailRecoveryOutcome::Held
        ),
        "ordinary recovery holds a tail with a dangling call"
    );

    let HeldTailResolution::Ambiguous(plan) = resolve_held_durable_tail(&store, &session_id, None)
        .await
        .expect("the dry run reads the held tail")
    else {
        panic!("a dangling-call tail is held as ambiguous");
    };
    assert_eq!(plan.verdict, HeldTailRepairVerdict::WouldRepair);
    assert_eq!(plan.run_id, run_id);
    assert_eq!(plan.closed_calls, vec!["held-call".to_string()]);
    assert_eq!(plan.facts.dangling_calls, vec!["held-call".to_string()]);
    assert_eq!(plan.messages_before, held_message_count);
    assert_eq!(plan.messages_after, held_message_count + 2);
    assert!(plan.runtime_quiescent);
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_some(),
        "the dry run writes nothing"
    );

    let HeldTailResolution::Ambiguous(rejected) =
        resolve_held_durable_tail(&store, &session_id, Some("wrong-review"))
            .await
            .unwrap()
    else {
        panic!("an unrelated plan token must be refused");
    };
    assert_eq!(rejected.verdict, HeldTailRepairVerdict::Refused);

    let HeldTailResolution::Ambiguous(applied) =
        resolve_held_durable_tail(&store, &session_id, Some(&plan.plan_token))
            .await
            .expect("the repair applies")
    else {
        panic!("the held tail is still ambiguous when applied");
    };
    assert_eq!(applied.candidate_id, plan.candidate_id);
    assert_eq!(
        applied.verdict,
        HeldTailRepairVerdict::Repaired {
            boundary_sequence: 1
        }
    );
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_none(),
        "the repair consumes the held tail"
    );
    let stored = store
        .load_session_snapshot(&runtime_id)
        .await
        .unwrap()
        .expect("the repaired body is committed");
    let stored = meerkat_core::Session::from_persisted_bytes(stored.as_slice()).unwrap();
    let messages = stored.messages();
    assert_eq!(messages.len(), held_message_count + 2);
    let Message::ToolResults { results, .. } = &messages[held_message_count] else {
        panic!("the dangling call's result follows its call");
    };
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].tool_use_id, "held-call");
    assert!(results[0].is_error);
    assert!(results[0].text_content().contains("outcome_uncertain"));
    let Message::SystemNotice(notice) = &messages[held_message_count + 1] else {
        panic!("the operator's notice ends the repaired document");
    };
    let body = notice.body.as_deref().unwrap_or_default();
    assert!(body.contains("resolve-held-tail"));
    assert!(body.contains(&plan.candidate_id));

    assert!(matches!(
        recover_durable_tail(&store, &session_id).await.unwrap(),
        DurableTailRecoveryOutcome::AlreadyAligned { .. }
    ));
    assert_eq!(
        resolve_held_durable_tail(&store, &session_id, None)
            .await
            .unwrap(),
        HeldTailResolution::NoTail
    );
}

/// A host stopped the session's runtime and ended before it unregistered:
/// the lifecycle row stays `Stopped` (no current run, no unregister in
/// progress), and the session's tail is held as ambiguous. The operator verb
/// runs over the store alone and never registers the runtime. The dry run
/// reads that row as the `Idle` row a start's registration normalizes it to,
/// reports the normalization and writes nothing: the row stays `Stopped`
/// and the tail stays. The applied repair commits the tail as interrupted
/// and writes the `Idle` row with it. RED before: the verb read the row as
/// not quiescent and refused the repair. Unrun: written while Cargo is not
/// run.
#[tokio::test]
async fn operator_resolves_a_held_tail_over_a_runtime_a_host_left_stopped() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, TranscriptMessageIdentity,
        UserMessage,
    };
    use meerkat_runtime::recovery::{
        HeldTailRepairVerdict, HeldTailResolution, resolve_held_durable_tail,
    };
    use meerkat_runtime::store::{PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalTail};

    let store = Arc::new(InMemoryRuntimeStore::new());
    let run_id = RunId::new();
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("invoke a tool")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);

    // A host stops the session's runtime and ends before it unregisters.
    {
        let host =
            MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
                .expect("persistent machine");
        host.register_session(session_id.clone())
            .await
            .expect("register the session");
        let registration = host
            .current_session_registration_witness(&session_id)
            .await
            .expect("the registration is current");
        assert!(
            host.stop_runtime_executor_until_terminal_if_current(&registration, "host stop")
                .await
                .unwrap()
        );
    }
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Stopped),
        "the ended host leaves the lifecycle row Stopped"
    );

    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.whole_blob())
        .cloned()
        .expect("initial boundary returns WholeBlob store authority");
    let mut held = committed;
    held.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::ToolUse {
            id: "held-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }],
        stop_reason: Some(StopReason::ToolUse),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(
                committed_authority,
                run_id.clone(),
                1,
                &BoundSessionCommit::sealed(Arc::new(held)).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();

    let HeldTailResolution::Ambiguous(plan) =
        resolve_held_durable_tail(store.as_ref(), &session_id, None)
            .await
            .expect("the dry run reads the held tail")
    else {
        panic!("a dangling-call tail is held as ambiguous");
    };
    assert_eq!(plan.verdict, HeldTailRepairVerdict::WouldRepair);
    assert!(plan.runtime_quiescent);
    assert!(plan.normalizes_stopped_lifecycle);
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_some(),
        "the dry run leaves the tail"
    );
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Stopped),
        "the dry run leaves the row Stopped"
    );

    let HeldTailResolution::Ambiguous(applied) =
        resolve_held_durable_tail(store.as_ref(), &session_id, Some(&plan.plan_token))
            .await
            .expect("the repair applies")
    else {
        panic!("the held tail is still ambiguous when applied");
    };
    assert_eq!(applied.candidate_id, plan.candidate_id);
    assert_eq!(
        applied.verdict,
        HeldTailRepairVerdict::Repaired {
            boundary_sequence: 1
        }
    );
    assert!(applied.normalizes_stopped_lifecycle);
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_none(),
        "the repair consumes the held tail"
    );
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Idle),
        "the repair writes the Idle row a start would normalize the Stopped row to"
    );
}

/// A tail recovery does not hold (an interrupted run that ordinary recovery
/// repairs) is not the operator's: nothing is written.
#[tokio::test]
async fn operator_leaves_a_tail_that_is_not_held() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, ToolResult,
        TranscriptMessageIdentity, UserMessage,
    };
    use meerkat_runtime::recovery::{
        DurableTailRecoveryClass, HeldTailResolution, resolve_held_durable_tail,
    };
    use meerkat_runtime::store::{PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalTail};

    let store = InMemoryRuntimeStore::new();
    let run_id = RunId::new();
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("invoke a tool")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.whole_blob())
        .cloned()
        .expect("initial boundary returns WholeBlob store authority");
    let mut interrupted = committed;
    interrupted.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::ToolUse {
            id: "answered-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }],
        stop_reason: Some(StopReason::ToolUse),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    interrupted.push(Message::tool_results(vec![ToolResult::new(
        "answered-call".to_string(),
        "durable result".to_string(),
        false,
    )]));
    let candidate = BoundSessionCommit::sealed(Arc::new(interrupted)).unwrap();
    store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(committed_authority, run_id, 1, &candidate)
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(
        resolve_held_durable_tail(&store, &session_id, None)
            .await
            .unwrap(),
        HeldTailResolution::NotHeld {
            class: DurableTailRecoveryClass::InterruptedRepairableCandidate
        }
    );
    assert!(matches!(
        resolve_held_durable_tail(&store, &session_id, Some("obsolete-plan"))
            .await
            .unwrap(),
        HeldTailResolution::HeldOtherwise { .. }
    ));
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_some(),
        "a tail that is not held is left to ordinary recovery"
    );
}

/// An interrupted tail next to an unbound content input row is held by
/// ordinary recovery for its input evidence. The operator verb reports that
/// hold and writes nothing; it does not answer that ordinary recovery
/// resolves it.
#[tokio::test]
async fn operator_reports_a_tail_ordinary_recovery_holds_for_its_inputs() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, ToolResult,
        TranscriptMessageIdentity, UserMessage,
    };
    use meerkat_runtime::recovery::{
        DurableTailRecoveryOutcome, HeldTailResolution, recover_durable_tail,
        resolve_held_durable_tail,
    };
    use meerkat_runtime::store::{PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalTail};

    let store = InMemoryRuntimeStore::new();
    let run_id = RunId::new();
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("invoke a tool")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.whole_blob())
        .cloned()
        .expect("initial boundary returns WholeBlob store authority");
    let mut interrupted = committed;
    interrupted.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::ToolUse {
            id: "answered-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }],
        stop_reason: Some(StopReason::ToolUse),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    interrupted.push(Message::tool_results(vec![ToolResult::new(
        "answered-call".to_string(),
        "durable result".to_string(),
        false,
    )]));
    let candidate = BoundSessionCommit::sealed(Arc::new(interrupted)).unwrap();
    store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(committed_authority, run_id, 1, &candidate)
                .unwrap(),
        )
        .await
        .unwrap();
    let unbound = make_prompt("a queued prompt no run is bound to");
    store
        .persist_input_state(&runtime_id, &persistable(accepted_unbound_state(&unbound)))
        .await
        .unwrap();

    assert!(
        matches!(
            recover_durable_tail(&store, &session_id).await.unwrap(),
            DurableTailRecoveryOutcome::Held
        ),
        "ordinary recovery holds an interrupted tail beside an unbound content row"
    );
    let HeldTailResolution::HeldOtherwise { reason } =
        resolve_held_durable_tail(&store, &session_id, Some("stale"))
            .await
            .expect("the operator reads the held tail")
    else {
        panic!("a tail ordinary recovery holds for its inputs is held otherwise");
    };
    assert!(reason.contains("input rows"));
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_some(),
        "nothing is written"
    );
}

/// Evidence that cannot be verified (a tail whose assistant row names
/// another run than its store-issued provisional run) is an error to the
/// operator verb, and nothing is written: quarantined evidence has no
/// operator path.
#[tokio::test]
async fn operator_refuses_a_quarantined_tail() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, TranscriptMessageIdentity,
        UserMessage,
    };
    use meerkat_runtime::recovery::resolve_held_durable_tail;
    use meerkat_runtime::store::{PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalTail};

    let store = InMemoryRuntimeStore::new();
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("invoke a tool")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.whole_blob())
        .cloned()
        .expect("initial boundary returns WholeBlob store authority");
    let mut forked = committed;
    forked.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::ToolUse {
            id: "forked-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }],
        stop_reason: Some(StopReason::ToolUse),
        identity: TranscriptMessageIdentity::default().with_run_id(RunId::new()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    let candidate = BoundSessionCommit::sealed(Arc::new(forked)).unwrap();
    store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(
                committed_authority,
                RunId::new(),
                1,
                &candidate,
            )
            .unwrap(),
        )
        .await
        .unwrap();

    assert!(
        resolve_held_durable_tail(&store, &session_id, Some("stale"))
            .await
            .is_err(),
        "unverifiable evidence is an error, never a repair"
    );
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_some(),
        "nothing is written"
    );
}

#[tokio::test]
async fn whole_blob_recovery_uses_latest_same_run_candidate_sequence() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, ToolResult,
        TranscriptMessageIdentity, UserMessage,
    };
    use meerkat_runtime::recovery::{DurableTailRecoveryOutcome, recover_durable_tail};
    use meerkat_runtime::store::{PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalTail};

    let store = InMemoryRuntimeStore::new();
    let run_id = RunId::new();
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("invoke durable tool")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.whole_blob())
        .cloned()
        .expect("initial boundary returns WholeBlob store authority");

    let mut first_candidate = committed;
    first_candidate.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::ToolUse {
            id: "durable-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }],
        stop_reason: Some(StopReason::ToolUse),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    let first = store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(
                committed_authority.clone(),
                run_id.clone(),
                1,
                &BoundSessionCommit::sealed(Arc::new(first_candidate.clone())).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(first.candidate_sequence(), 1);

    let mut latest_candidate = first_candidate;
    latest_candidate.push(Message::tool_results(vec![ToolResult::new(
        "durable-call".to_string(),
        "durable result".to_string(),
        false,
    )]));
    latest_candidate.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::Text {
            text: "latest durable reply".to_string(),
            meta: None,
        }],
        stop_reason: Some(StopReason::EndTurn),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    let latest = store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(
                committed_authority,
                run_id,
                2,
                &BoundSessionCommit::sealed(Arc::new(latest_candidate.clone())).unwrap(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(latest.candidate_sequence(), 2);

    let DurableTailRecoveryOutcome::Committed { recovered, .. } =
        recover_durable_tail(&store, &session_id)
            .await
            .expect("latest same-run WholeBlob candidate recovers")
    else {
        panic!("latest same-run WholeBlob candidate must commit");
    };
    assert_eq!(
        recovered.messages().last(),
        latest_candidate.messages().last(),
        "recovery promotes the latest candidate, not the first provisional body"
    );
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_none(),
        "latest candidate promotion consumes the provisional authority"
    );
}

/// The HeadCanonical recovery profile uses one SQLite transaction to own
/// runtime authority, exact physical rows/head CAS, the 0.8.10 receipt
/// migration, lifecycle/input fences, and the recovered boundary.
///
/// Encountering one genuinely unbound content row must not discard other
/// rows the adopted tail consumed under an exact run binding.
#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn head_canonical_recovery_uses_only_store_owned_source_and_migrates_floor_receipt() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::session_store::PreparedHeadCanonicalMutation;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, UserMessage,
    };
    use meerkat_runtime::recovery::{DurableTailRecoveryOutcome, recover_durable_tail};

    let tempdir = TempDir::new().unwrap();
    let db_path = tempdir.path().join("head-canonical-recovery.sqlite3");
    let store = SqliteRuntimeStore::new_head_canonical(&db_path).unwrap();
    let session_store = SqliteSessionStore::open(&db_path).unwrap();
    let candidate_run = RunId::new();

    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text(
        "committed turn".to_string(),
    )));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);

    let mutation = PreparedHeadCanonicalMutation::prepare(&committed, None).unwrap();
    let document = BoundSessionCommit::sealed(Arc::new(committed.clone()))
        .unwrap()
        .with_head_canonical_mutation(mutation)
        .unwrap();
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(document),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.head_canonical())
        .cloned()
        .expect("initial boundary returns HeadCanonical store authority");
    committed = session_store
        .load(&session_id)
        .await
        .unwrap()
        .expect("initial canonical materialization");

    let staged_prompt = make_prompt("staged for the candidate run");
    let receipt_prompt = make_prompt("named by the committed mid-run receipt");
    let retained_prompt = make_prompt("genuinely unbound retained input");
    let staged_id = staged_prompt.id().clone();
    let receipt_id = receipt_prompt.id().clone();
    let retained_id = retained_prompt.id().clone();

    // This is the exact supported-floor shape: a real sequence-1 receipt
    // whose conversation digest field was absent. Recovery must derive that
    // digest from its store-owned physical transcript and enrich this exact
    // row inside the eventual recovery transaction.
    let floor_receipt = RunBoundaryReceipt {
        run_id: candidate_run.clone(),
        boundary: RunApplyBoundary::RunCheckpoint,
        contributing_input_ids: vec![receipt_id.clone()],
        conversation_digest: None,
        message_count: committed.messages().len(),
        sequence: 1,
        owner_contributions: Vec::new(),
    };
    store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::success(
                None,
                floor_receipt,
                vec![
                    persistable(applied_pending_state(&staged_prompt, &candidate_run, 1)),
                    persistable(accepted_unbound_state(&receipt_prompt)),
                    persistable(accepted_unbound_state(&retained_prompt)),
                ],
                Some(session_id.clone()),
            ),
        )
        .await
        .unwrap();
    let retained_before = store
        .load_input_state(&runtime_id, &retained_id)
        .await
        .unwrap()
        .unwrap();
    for input_id in [&staged_id, &receipt_id] {
        assert!(
            store
                .load_input_state(&runtime_id, input_id)
                .await
                .unwrap()
                .unwrap()
                .state
                .persisted_input
                .is_some(),
            "pre-recovery staged/accepted contributors must retain attribution and redelivery bytes"
        );
    }

    // Advance only the physical canonical head. Runtime authority deliberately
    // remains at `committed`, exactly modelling the lost boundary race.
    let mut physical_head = committed.clone();
    physical_head.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::Text {
            text: "durable tail reply".to_string(),
            meta: None,
        }],
        stop_reason: Some(StopReason::EndTurn),
        identity: meerkat_core::types::TranscriptMessageIdentity::default()
            .with_run_id(candidate_run.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    let observed_head = session_store
        .load_head(&session_id)
        .await
        .unwrap()
        .expect("committed physical head");
    let physical_mutation =
        PreparedHeadCanonicalMutation::prepare(&physical_head, Some(observed_head)).unwrap();
    let provisional = store
        .write_prepared_head_canonical_provisional_tail(
            &runtime_id,
            PreparedHeadCanonicalProvisionalTail::prepare(
                committed_authority,
                candidate_run.clone(),
                physical_mutation.successor_head(),
                physical_mutation.successor_head_token(),
                &physical_head,
            )
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(provisional.candidate_sequence(), 1);
    session_store
        .apply_prepared_head_canonical_mutation(&physical_mutation)
        .await
        .unwrap();

    // The public API accepts only the store and session identity. Every
    // Authority, row, class, run, digest, provisional sequence, and CAS facts
    // come from the opaque store-owned source.
    let outcome = recover_durable_tail(&store, &session_id)
        .await
        .unwrap_or_else(|error| panic!("head-canonical recovery must commit: {error}"));
    let recovered = match outcome {
        DurableTailRecoveryOutcome::Committed {
            disposition,
            boundary_sequence,
            recovered,
        } => {
            assert_eq!(format!("{disposition:?}"), "CommitCompletedRetainInputs");
            assert_eq!(boundary_sequence, 2);
            *recovered
        }
        other => panic!("head-canonical recovery did not commit: {other:?}"),
    };
    let conversation_digest = recovered.transcript_content_digest().unwrap();

    for (label, input_id) in [
        ("staging-bound", &staged_id),
        ("receipt-bound", &receipt_id),
    ] {
        let stored = store
            .load_input_state(&runtime_id, input_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            stored.seed.phase,
            InputLifecycleState::Consumed,
            "the {label} row was proved consumed and must be terminalized"
        );
        assert_eq!(
            stored.seed.terminal_outcome,
            Some(InputTerminalOutcome::Consumed)
        );
        assert_eq!(stored.seed.last_run_id, Some(candidate_run.clone()));
        assert_eq!(stored.seed.last_boundary_sequence, Some(2));
        assert!(
            stored.state.persisted_input.is_some(),
            "the {label} row keeps its payload while the receipt its recovered boundary staged \
             is pending"
        );
    }
    // The recovered boundary staged one run batch for its two contributors:
    // its owner, the first contributor in canonical order, owns the pending
    // receipt the next drain finalizes.
    let pending_owners = store
        .load_pending_terminal_owner_ids_page(&runtime_id, None, 16)
        .await
        .unwrap();
    assert_eq!(
        [&staged_id, &receipt_id]
            .into_iter()
            .filter(|input_id| pending_owners.contains(*input_id))
            .count(),
        1,
        "one pending receipt batch owns both contributors"
    );

    let retained_after = store
        .load_input_state(&runtime_id, &retained_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retained_after.seed, retained_before.seed);
    assert_eq!(retained_after.seed.last_run_id, None);
    assert_eq!(retained_after.seed.terminal_outcome, None);
    assert_eq!(
        serde_json::to_value(retained_after.state.persisted_input.as_ref()).unwrap(),
        serde_json::to_value(retained_before.state.persisted_input.as_ref()).unwrap(),
        "accepted-unconsumed content remains byte-for-byte redeliverable"
    );
    assert!(retained_after.state.persisted_input.is_some());

    // Reopen the durable store: the terminal facts and the staged receipts
    // persist, while the unrelated accepted input still carries its exact
    // redelivery material.
    let restarted_store = SqliteRuntimeStore::new_head_canonical(&db_path).unwrap();
    for input_id in [&staged_id, &receipt_id] {
        let restarted = restarted_store
            .load_input_state(&runtime_id, input_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(restarted.seed.phase, InputLifecycleState::Consumed);
        assert_eq!(
            restarted.seed.terminal_outcome,
            Some(InputTerminalOutcome::Consumed)
        );
        assert!(restarted.state.persisted_input.is_some());
    }
    let restarted_retained = restarted_store
        .load_input_state(&runtime_id, &retained_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(restarted_retained.seed.phase, InputLifecycleState::Queued);
    assert!(restarted_retained.state.persisted_input.is_some());

    let migrated_floor_receipt = store
        .load_boundary_receipt(&runtime_id, &candidate_run, 1)
        .await
        .unwrap()
        .expect("supported-floor receipt remains durable");
    assert_eq!(
        migrated_floor_receipt.conversation_digest,
        Some(
            recovered
                .transcript_prefix_digest(committed.messages().len())
                .unwrap()
        )
    );
    let recovered_receipt = store
        .load_boundary_receipt(&runtime_id, &candidate_run, 2)
        .await
        .unwrap()
        .expect("recovered receipt is durable");
    assert_eq!(
        sorted_id_strings(recovered_receipt.contributing_input_ids.clone()),
        sorted_id_strings(vec![staged_id, receipt_id])
    );
    assert_eq!(
        recovered_receipt.conversation_digest,
        Some(conversation_digest)
    );
    assert_eq!(recovered_receipt.message_count, recovered.messages().len());

    let stored_recovered = session_store
        .load(&session_id)
        .await
        .unwrap()
        .expect("recovered physical head");
    assert_eq!(
        meerkat_core::session_store::session_projection_cas_token(&stored_recovered).unwrap(),
        meerkat_core::session_store::session_projection_cas_token(&recovered).unwrap()
    );
    let authority = store
        .load_session_boundary_authority(&runtime_id)
        .await
        .unwrap()
        .expect("recovered runtime authority");
    let authority = authority
        .head_canonical()
        .expect("recovered authority remains HeadCanonical");
    assert_eq!(
        authority.committed_head_token(),
        meerkat_core::session_head_cas_token(authority.boundary_head()).unwrap()
    );
    assert_eq!(
        load_runtime_state(&store, &runtime_id).await.unwrap(),
        Some(RuntimeState::Idle)
    );

    let aligned = recover_durable_tail(&store, &session_id)
        .await
        .expect("an already-committed recovery must converge");
    let DurableTailRecoveryOutcome::AlreadyAligned { recovered: aligned } = aligned else {
        panic!("equal store-owned authority/head must return AlreadyAligned");
    };
    assert_eq!(
        meerkat_core::session_store::session_projection_cas_token(aligned.as_ref()).unwrap(),
        meerkat_core::session_store::session_projection_cas_token(&recovered).unwrap()
    );
    assert!(
        store
            .load_boundary_receipt(&runtime_id, &candidate_run, 3)
            .await
            .unwrap()
            .is_none(),
        "benign alignment must not mint a phantom recovery boundary"
    );
}

/// An aligned recovery source is returned as the committed session body, so
/// it must carry the same physical-head checks as a direct materialization of
/// that head: a stray row beyond the head (with no provisional intent that
/// could own it) fails closed in the recovery itself, exactly as
/// `materialize_head` does.
#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn head_canonical_aligned_recovery_rejects_a_stray_row_beyond_the_head() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::session_store::PreparedHeadCanonicalMutation;
    use meerkat_core::types::{Message, UserMessage};
    use meerkat_runtime::recovery::{DurableTailRecoveryOutcome, recover_durable_tail};

    let tempdir = TempDir::new().unwrap();
    let db_path = tempdir
        .path()
        .join("head-canonical-aligned-stray-row.sqlite3");
    let store = SqliteRuntimeStore::new_head_canonical(&db_path).unwrap();
    let session_store = SqliteSessionStore::open(&db_path).unwrap();

    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("committed input")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let root = PreparedHeadCanonicalMutation::prepare(&committed, None).unwrap();
    let document = BoundSessionCommit::sealed(Arc::new(committed.clone()))
        .unwrap()
        .with_head_canonical_mutation(root)
        .unwrap();
    store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(document),
        )
        .await
        .unwrap();
    let DurableTailRecoveryOutcome::AlreadyAligned { .. } =
        recover_durable_tail(&store, &session_id).await.unwrap()
    else {
        panic!("an untouched committed head is aligned");
    };

    let head = session_store
        .load_head(&session_id)
        .await
        .unwrap()
        .expect("committed physical head");
    let connection = rusqlite::Connection::open(&db_path).unwrap();
    let planted = connection
        .execute(
            "INSERT INTO session_strand_messages
                 (session_id, strand, seq, message_json, created_at_ms)
             SELECT session_id, strand, ?3, message_json, created_at_ms
             FROM session_strand_messages
             WHERE session_id = ?1 AND strand = ?2 AND seq = 0",
            rusqlite::params![
                session_id.to_string(),
                head.strand.as_str(),
                i64::try_from(head.message_count).unwrap()
            ],
        )
        .unwrap();
    assert_eq!(planted, 1, "instrument honesty: one stray row planted");
    drop(connection);

    assert!(
        session_store.materialize_head(&head).await.is_err(),
        "direct materialization rejects a stray physical row"
    );
    assert!(
        recover_durable_tail(&store, &session_id).await.is_err(),
        "an aligned recovery source must reject the same stray physical row"
    );
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn head_canonical_incomplete_intent_is_discarded_without_advancing_the_session() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::session_store::PreparedHeadCanonicalMutation;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, TranscriptMessageIdentity,
        UserMessage,
    };
    use meerkat_runtime::recovery::{DurableTailRecoveryOutcome, recover_durable_tail};

    let tempdir = TempDir::new().unwrap();
    let db_path = tempdir
        .path()
        .join("head-canonical-incomplete-intent.sqlite3");
    let store = SqliteRuntimeStore::new_head_canonical(&db_path).unwrap();
    let session_store = SqliteSessionStore::open(&db_path).unwrap();
    let run_id = RunId::new();

    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("committed input")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let root = PreparedHeadCanonicalMutation::prepare(&committed, None).unwrap();
    let document = BoundSessionCommit::sealed(Arc::new(committed.clone()))
        .unwrap()
        .with_head_canonical_mutation(root)
        .unwrap();
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(document),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.head_canonical())
        .cloned()
        .expect("root HeadCanonical authority");
    committed = session_store
        .load(&session_id)
        .await
        .unwrap()
        .expect("root canonical materialization");

    let mut candidate = committed.clone();
    candidate.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::Text {
            text: "candidate that was never physically applied".to_string(),
            meta: None,
        }],
        stop_reason: Some(StopReason::EndTurn),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    let observed = session_store
        .load_head(&session_id)
        .await
        .unwrap()
        .expect("committed physical head");
    let candidate_mutation =
        PreparedHeadCanonicalMutation::prepare(&candidate, Some(observed)).unwrap();
    assert!(
        PreparedHeadCanonicalProvisionalTail::prepare(
            committed_authority.clone(),
            run_id.clone(),
            candidate_mutation.successor_head(),
            "head-cas:wrong-token",
            &candidate,
        )
        .is_err(),
        "a caller cannot mint an intent whose token differs from its exact successor head"
    );
    let incomplete = store
        .write_prepared_head_canonical_provisional_tail(
            &runtime_id,
            PreparedHeadCanonicalProvisionalTail::prepare(
                committed_authority,
                run_id,
                candidate_mutation.successor_head(),
                candidate_mutation.successor_head_token(),
                &candidate,
            )
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(incomplete.candidate_sequence(), 1);

    let DurableTailRecoveryOutcome::AlreadyAligned { recovered } =
        recover_durable_tail(&store, &session_id)
            .await
            .expect("recovery discards an unapplied first intent and reloads")
    else {
        panic!("unapplied first intent must converge to the committed base");
    };
    assert_eq!(recovered.messages(), committed.messages());
    assert!(
        store
            .load_head_canonical_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_none(),
        "the exact unapplied intent is removed"
    );
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn head_canonical_recovery_uses_latest_same_run_physical_candidate() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::session_store::PreparedHeadCanonicalMutation;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, ToolResult,
        TranscriptMessageIdentity, UserMessage,
    };
    use meerkat_runtime::recovery::{DurableTailRecoveryOutcome, recover_durable_tail};

    let tempdir = TempDir::new().unwrap();
    let db_path = tempdir
        .path()
        .join("head-canonical-latest-same-run.sqlite3");
    let store = SqliteRuntimeStore::new_head_canonical(&db_path).unwrap();
    let session_store = SqliteSessionStore::open(&db_path).unwrap();
    let run_id = RunId::new();

    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("invoke durable tool")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let root = PreparedHeadCanonicalMutation::prepare(&committed, None).unwrap();
    let document = BoundSessionCommit::sealed(Arc::new(committed.clone()))
        .unwrap()
        .with_head_canonical_mutation(root)
        .unwrap();
    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(document),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.head_canonical())
        .cloned()
        .expect("root HeadCanonical authority");
    committed = session_store
        .load(&session_id)
        .await
        .unwrap()
        .expect("root canonical materialization");

    let mut first_candidate = committed;
    first_candidate.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::ToolUse {
            id: "durable-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }],
        stop_reason: Some(StopReason::ToolUse),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    let observed = session_store
        .load_head(&session_id)
        .await
        .unwrap()
        .expect("root physical head");
    let first_mutation =
        PreparedHeadCanonicalMutation::prepare(&first_candidate, Some(observed)).unwrap();
    let first = store
        .write_prepared_head_canonical_provisional_tail(
            &runtime_id,
            PreparedHeadCanonicalProvisionalTail::prepare(
                committed_authority.clone(),
                run_id.clone(),
                first_mutation.successor_head(),
                first_mutation.successor_head_token(),
                &first_candidate,
            )
            .unwrap(),
        )
        .await
        .unwrap();
    session_store
        .apply_prepared_head_canonical_mutation(&first_mutation)
        .await
        .unwrap();
    assert_eq!(first.candidate_sequence(), 1);

    let observed = session_store
        .load_head(&session_id)
        .await
        .unwrap()
        .expect("first physical head");
    let mut latest_candidate = session_store
        .load(&session_id)
        .await
        .unwrap()
        .expect("first physical materialization");
    latest_candidate.push(Message::tool_results(vec![ToolResult::new(
        "durable-call".to_string(),
        "durable result".to_string(),
        false,
    )]));
    latest_candidate.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::Text {
            text: "latest durable reply".to_string(),
            meta: None,
        }],
        stop_reason: Some(StopReason::EndTurn),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    let latest_mutation =
        PreparedHeadCanonicalMutation::prepare(&latest_candidate, Some(observed)).unwrap();
    let latest = store
        .write_prepared_head_canonical_provisional_tail(
            &runtime_id,
            PreparedHeadCanonicalProvisionalTail::prepare(
                committed_authority,
                run_id.clone(),
                latest_mutation.successor_head(),
                latest_mutation.successor_head_token(),
                &latest_candidate,
            )
            .unwrap(),
        )
        .await
        .unwrap();
    session_store
        .apply_prepared_head_canonical_mutation(&latest_mutation)
        .await
        .unwrap();
    assert_eq!(latest.candidate_sequence(), 2);
    assert_eq!(
        latest.physical_store_revision(),
        first.physical_store_revision() + 1
    );

    let DurableTailRecoveryOutcome::Committed {
        recovered,
        boundary_sequence,
        ..
    } = recover_durable_tail(&store, &session_id)
        .await
        .expect("latest same-run physical candidate recovers")
    else {
        panic!("latest same-run physical candidate must commit");
    };
    assert_eq!(boundary_sequence, 1);
    assert_eq!(
        recovered.messages().last(),
        latest_candidate.messages().last(),
        "recovery commits the latest physical candidate, not the first provisional write"
    );
    assert!(
        store
            .load_head_canonical_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .is_none(),
        "successful recovery promotes and clears the provisional authority"
    );
}

#[cfg(feature = "sqlite-store")]
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleasedRealmFixtureManifest {
    schema_version: u32,
    fixture_id: String,
    data_classification: String,
    producer: ReleasedRealmFixtureProducer,
    realm: ReleasedRealmFixtureLayout,
    files: Vec<ReleasedRealmFixtureFile>,
    expected: ReleasedRealmFixtureExpectations,
}

#[cfg(feature = "sqlite-store")]
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleasedRealmFixtureProducer {
    artifact_origin: String,
    product: String,
    meerkat_version: String,
    binary_name: String,
    binary_version_output: String,
    binary_sha256: String,
    source_release: String,
    capture_receipt_path: String,
    capture_receipt_sha256: String,
}

#[cfg(feature = "sqlite-store")]
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleasedRealmFixtureLayout {
    root: String,
    realm_id: String,
    manifest: String,
    sqlite_database: String,
    pre_upgrade_ledgers: Vec<ReleasedRealmFixtureLedger>,
}

#[cfg(feature = "sqlite-store")]
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleasedRealmFixtureLedger {
    domain: String,
    version: i64,
}

#[cfg(feature = "sqlite-store")]
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleasedRealmFixtureFile {
    path: String,
    bytes: u64,
    sha256: String,
}

#[cfg(feature = "sqlite-store")]
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleasedRealmFixtureExpectations {
    sessions: Vec<ReleasedRealmFixtureSession>,
    runtime_snapshots: Vec<ReleasedRealmFixtureRuntimeSnapshot>,
    consumed_inputs: Vec<ReleasedRealmFixtureConsumedInput>,
}

#[cfg(feature = "sqlite-store")]
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleasedRealmFixtureSession {
    session_id: String,
    strand: String,
    message_count: usize,
    head_revision: String,
    rewrite_count: usize,
    messages: Vec<ReleasedRealmFixtureMessage>,
}

#[cfg(feature = "sqlite-store")]
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleasedRealmFixtureMessage {
    sequence: i64,
    bytes: u64,
    sha256: String,
}

#[cfg(feature = "sqlite-store")]
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleasedRealmFixtureConsumedInput {
    runtime_id: String,
    input_id: String,
    last_run_id: String,
    last_boundary_sequence: u64,
    bytes: u64,
    sha256: String,
}

#[cfg(feature = "sqlite-store")]
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleasedRealmFixtureRuntimeSnapshot {
    runtime_id: String,
    session_id: String,
    bytes: u64,
    sha256: String,
}

#[cfg(feature = "sqlite-store")]
fn released_realm_fixture_relative(raw: &str) -> std::path::PathBuf {
    use std::path::Component;

    let path = std::path::Path::new(raw);
    assert!(!path.as_os_str().is_empty(), "fixture path is empty");
    assert!(!path.is_absolute(), "fixture path must be relative: {raw}");
    assert!(
        path.components()
            .all(|component| matches!(component, Component::Normal(_))),
        "fixture path is not normalized: {raw}"
    );
    path.to_path_buf()
}

#[cfg(feature = "sqlite-store")]
fn released_realm_fixture_sha256(path: &std::path::Path) -> String {
    use std::fmt::Write as _;
    use std::io::Read as _;

    let mut file = std::fs::File::open(path)
        .unwrap_or_else(|error| panic!("cannot hash fixture file {}: {error}", path.display()));
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .unwrap_or_else(|error| panic!("cannot read fixture file {}: {error}", path.display()));
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let mut encoded = String::with_capacity(64);
    for byte in hasher.finalize() {
        write!(&mut encoded, "{byte:02x}").unwrap();
    }
    encoded
}

#[cfg(feature = "sqlite-store")]
fn collect_released_realm_fixture_files(
    corpus: &std::path::Path,
    directory: &std::path::Path,
    files: &mut std::collections::BTreeSet<String>,
) {
    for entry in std::fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("cannot list fixture {}: {error}", directory.display()))
    {
        let entry = entry.unwrap_or_else(|error| panic!("cannot read fixture entry: {error}"));
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path)
            .unwrap_or_else(|error| panic!("cannot stat fixture {}: {error}", path.display()));
        assert!(
            !metadata.file_type().is_symlink(),
            "released fixture contains symlink {}",
            path.display()
        );
        if metadata.is_dir() {
            collect_released_realm_fixture_files(corpus, &path, files);
        } else {
            assert!(
                metadata.is_file(),
                "released fixture contains a non-regular entry {}",
                path.display()
            );
            let relative = path
                .strip_prefix(corpus)
                .expect("fixture traversal stayed under corpus")
                .to_string_lossy()
                .replace('\\', "/");
            if relative != "fixture-manifest.json" {
                assert!(files.insert(relative), "duplicate fixture path");
            }
        }
    }
}

#[cfg(feature = "sqlite-store")]
fn open_released_realm_fixture_read_only(database: &std::path::Path) -> rusqlite::Connection {
    use rusqlite::OpenFlags;

    let uri = format!("file:{}?immutable=1", database.display());
    rusqlite::Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI,
    )
    .unwrap_or_else(|error| {
        panic!(
            "cannot open pre-upgrade fixture database {} read-only: {error}",
            database.display()
        )
    })
}

#[cfg(feature = "sqlite-store")]
fn released_realm_fixture_ledger(database: &std::path::Path) -> Vec<(String, i64)> {
    let connection = open_released_realm_fixture_read_only(database);
    let mut statement = connection
        .prepare("SELECT domain, version FROM meerkat_schema ORDER BY domain")
        .unwrap_or_else(|error| {
            panic!(
                "fixture database {} has no readable meerkat_schema ledger: {error}",
                database.display()
            )
        });
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query pre-upgrade schema ledger")
        .collect::<Result<Vec<_>, _>>()
        .expect("decode pre-upgrade schema ledger")
}

#[cfg(feature = "sqlite-store")]
#[derive(Debug)]
struct ReleasedRealmFixtureRawSession {
    session_id: String,
    strand: String,
    message_count: usize,
    head_revision: String,
    rewrite_count: usize,
    messages: Vec<(i64, Vec<u8>)>,
}

#[cfg(feature = "sqlite-store")]
fn released_realm_fixture_sessions(
    database: &std::path::Path,
) -> Vec<ReleasedRealmFixtureRawSession> {
    let connection = open_released_realm_fixture_read_only(database);
    let mut head_statement = connection
        .prepare(
            "SELECT session_id, strand, message_count, head_revision, rewrite_count \
             FROM session_heads ORDER BY session_id",
        )
        .unwrap();
    let heads = head_statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    heads
        .into_iter()
        .map(
            |(session_id, strand, message_count, head_revision, rewrite_count)| {
                let mut message_statement = connection
                    .prepare(
                        "SELECT seq, message_json FROM session_strand_messages \
                         WHERE session_id = ?1 AND strand = ?2 \
                           AND typeof(message_json) = 'blob' ORDER BY seq",
                    )
                    .unwrap();
                let messages = message_statement
                    .query_map((&session_id, &strand), |row| Ok((row.get(0)?, row.get(1)?)))
                    .unwrap()
                    .collect::<Result<Vec<_>, _>>()
                    .unwrap();
                ReleasedRealmFixtureRawSession {
                    session_id,
                    strand,
                    message_count: usize::try_from(message_count)
                        .expect("released message_count must be non-negative"),
                    head_revision,
                    rewrite_count: usize::try_from(rewrite_count)
                        .expect("released rewrite_count must be non-negative"),
                    messages,
                }
            },
        )
        .collect()
}

#[cfg(feature = "sqlite-store")]
fn released_realm_fixture_runtime_snapshots(database: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let connection = open_released_realm_fixture_read_only(database);
    let columns = connection
        .prepare("PRAGMA table_info(runtime_session_snapshots)")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        columns,
        vec![
            (0, "runtime_id".to_string(), "TEXT".to_string(), 0, None, 1),
            (
                1,
                "session_snapshot".to_string(),
                "BLOB".to_string(),
                1,
                None,
                0,
            ),
        ],
        "runtime_session_snapshots is not the exact released 0.8.10 schema"
    );
    let authority_table: i64 = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master \
             WHERE type = 'table' AND name = 'runtime_session_authority')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        authority_table, 0,
        "pre-upgrade fixture already contains 0.8.11 runtime authority"
    );
    let mut statement = connection
        .prepare(
            "SELECT runtime_id, session_snapshot FROM runtime_session_snapshots \
             WHERE typeof(session_snapshot) = 'blob' ORDER BY runtime_id",
        )
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

#[cfg(feature = "sqlite-store")]
fn released_realm_fixture_consumed_inputs(
    database: &std::path::Path,
) -> Vec<(String, String, Vec<u8>)> {
    let connection = open_released_realm_fixture_read_only(database);
    let mut statement = connection
        .prepare(
            "SELECT runtime_id, input_id, state_json FROM runtime_input_states \
             WHERE typeof(state_json) = 'blob' ORDER BY runtime_id, input_id",
        )
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

#[cfg(feature = "sqlite-store")]
fn released_realm_fixture_bytes_sha256(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut encoded = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(&mut encoded, "{byte:02x}").unwrap();
    }
    encoded
}

#[cfg(feature = "sqlite-store")]
fn released_realm_fixture_post_ledger_version(database: &std::path::Path, domain: &str) -> i64 {
    let connection = rusqlite::Connection::open(database).unwrap();
    let version: i64 = connection
        .query_row(
            "SELECT version FROM meerkat_schema WHERE domain = ?1",
            [domain],
            |row| row.get(0),
        )
        .unwrap_or_else(|error| {
            panic!(
                "post-upgrade database {} has no {domain} ledger: {error}",
                database.display()
            )
        });
    version
}

/// Release-boundary evidence, not a current-source fixture generator.
///
/// The committed corpus is a clean synthetic realm written by the published
/// `rkat` 0.8.10 binary. This test binds its producer and every input byte
/// before opening a temporary copy with the current session/runtime stores,
/// then proves the session head, message sequence, runtime snapshot, and
/// consumed-input facts through public reads. A missing corpus is an explicit
/// release blocker; this never falls back to constructing old bytes with
/// current code.
#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn released_0_8_10_rkat_realm_upgrades_without_losing_durable_state() {
    use meerkat_core::{IncrementalSessionStore as _, SessionStore as _};
    use meerkat_runtime::store::RuntimeStore as _;
    use std::collections::{BTreeMap, BTreeSet};

    let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/v0_8_10_released_realm/corpus");
    let manifest_path = corpus.join("fixture-manifest.json");
    let manifest_bytes = std::fs::read(&manifest_path).unwrap_or_else(|error| {
        panic!(
            "RELEASE BLOCKER: released 0.8.10 realm fixture is absent or unreadable at {}: {error}; \
             use tests/fixtures/v0_8_10_released_realm/import_released_fixture.py with the \
             published rkat 0.8.10 artifact, never current-source generated bytes",
            manifest_path.display()
        )
    });
    let manifest: ReleasedRealmFixtureManifest = serde_json::from_slice(&manifest_bytes)
        .unwrap_or_else(|error| panic!("released fixture manifest is invalid: {error}"));

    assert_eq!(manifest.schema_version, 1);
    assert_eq!(
        manifest.fixture_id,
        "meerkat-0.8.10-rkat-released-synthetic"
    );
    assert_eq!(
        manifest.data_classification, "synthetic_non_production",
        "production-redacted data is forbidden in the release fixture"
    );
    assert_eq!(manifest.producer.artifact_origin, "published_release");
    assert_eq!(manifest.producer.product, "rkat");
    assert_eq!(manifest.producer.meerkat_version, "0.8.10");
    assert_eq!(
        manifest.producer.binary_version_output, "rkat 0.8.10",
        "fixture was not written by the published Meerkat 0.8.10 CLI"
    );
    assert_eq!(manifest.producer.binary_name, "rkat");
    assert_eq!(
        manifest.producer.binary_sha256,
        "7a60f631c78cf6abc5abb523b503b86e752abeb13ae05d100f85164679435815",
        "fixture must remain bound to the reviewed published macOS arm64 binary"
    );
    for (label, digest) in [
        ("producer binary", &manifest.producer.binary_sha256),
        ("capture receipt", &manifest.producer.capture_receipt_sha256),
    ] {
        assert_eq!(digest.len(), 64, "{label} SHA-256 has the wrong length");
        assert!(
            digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
            "{label} SHA-256 is not lowercase hexadecimal"
        );
    }
    let receipt_relative = released_realm_fixture_relative(&manifest.producer.capture_receipt_path);
    assert_eq!(
        receipt_relative,
        std::path::Path::new("provenance/capture-receipt.json")
    );
    let receipt_path = corpus.join(&receipt_relative);
    assert_eq!(
        released_realm_fixture_sha256(&receipt_path),
        manifest.producer.capture_receipt_sha256,
        "committed capture receipt bytes differ from their provenance digest"
    );
    let receipt_value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&receipt_path).expect("read capture receipt"))
            .expect("capture receipt must be JSON");
    let receipt = receipt_value
        .as_object()
        .expect("capture receipt must be an object");
    assert_eq!(
        receipt.get("data_classification").and_then(|v| v.as_str()),
        Some("synthetic_non_production")
    );
    assert_eq!(
        receipt.get("producer").and_then(|v| v.as_str()),
        Some("meerkat-release")
    );
    assert_eq!(
        receipt.get("meerkat_version").and_then(|v| v.as_str()),
        Some("0.8.10")
    );
    assert_eq!(
        receipt
            .get("writer_binary_version_output")
            .and_then(|value| value.as_str()),
        Some(manifest.producer.binary_version_output.as_str())
    );
    assert_eq!(
        receipt
            .get("writer_binary_sha256")
            .and_then(|value| value.as_str()),
        Some(manifest.producer.binary_sha256.as_str())
    );
    assert!(
        !receipt
            .get("writer_binary_path")
            .and_then(|value| value.as_str())
            .expect("capture receipt must bind the immutable writer path")
            .is_empty()
    );
    assert_eq!(
        manifest.producer.source_release, "https://github.com/lukacf/meerkat/releases/tag/v0.8.10",
        "fixture source is not the public Meerkat 0.8.10 release"
    );
    assert_eq!(
        receipt
            .get("source_release")
            .and_then(|value| value.as_str()),
        Some(manifest.producer.source_release.as_str())
    );
    assert_eq!(
        receipt
            .get("current_source_build")
            .and_then(|v| v.as_bool()),
        Some(false),
        "current-source generated fixtures are forbidden"
    );
    assert_eq!(
        receipt.get("sanitization_method").and_then(|v| v.as_str()),
        Some("synthetic_inputs_before_capture"),
        "production redaction is not released-writer evidence"
    );
    assert_eq!(
        receipt.get("clean_shutdown").and_then(|v| v.as_bool()),
        Some(true),
        "the upgrade corpus must be a clean-shutdown image"
    );
    assert_eq!(
        receipt.get("release_asset").and_then(|v| v.as_str()),
        Some("rkat-0.8.10-aarch64-apple-darwin.tar.gz")
    );
    assert_eq!(
        receipt.get("release_asset_sha256").and_then(|v| v.as_str()),
        Some("97501fa6bc078b344315e91981240f4b66a8d2f64c26f4575b04c74df73b5db7")
    );

    let realm_root_relative = released_realm_fixture_relative(&manifest.realm.root);
    let realm_manifest_relative = released_realm_fixture_relative(&manifest.realm.manifest);
    let sqlite_relative = released_realm_fixture_relative(&manifest.realm.sqlite_database);
    assert_eq!(realm_root_relative, std::path::Path::new("realm"));
    assert_eq!(
        realm_manifest_relative,
        realm_root_relative.join("realm_manifest.json")
    );
    assert_eq!(
        sqlite_relative,
        realm_root_relative.join("sessions.sqlite3"),
        "released rkat SQLite profile must remain co-tenant"
    );

    let expected_files = manifest
        .files
        .iter()
        .map(|file| {
            let relative = released_realm_fixture_relative(&file.path);
            assert!(
                relative.starts_with(&realm_root_relative) || relative == receipt_relative,
                "fixture file is outside the declared realm/provenance roots: {}",
                file.path
            );
            assert_eq!(file.sha256.len(), 64, "invalid file SHA-256");
            let path = corpus.join(&relative);
            let metadata = std::fs::symlink_metadata(&path).unwrap_or_else(|error| {
                panic!("fixture file {} is missing: {error}", path.display())
            });
            assert!(metadata.is_file() && !metadata.file_type().is_symlink());
            assert_eq!(metadata.len(), file.bytes, "fixture byte count changed");
            assert_eq!(
                released_realm_fixture_sha256(&path),
                file.sha256,
                "fixture file digest changed: {}",
                file.path
            );
            file.path.clone()
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(
        expected_files.len(),
        manifest.files.len(),
        "fixture manifest contains duplicate file paths"
    );
    let mut actual_files = BTreeSet::new();
    collect_released_realm_fixture_files(&corpus, &corpus, &mut actual_files);
    assert_eq!(
        actual_files, expected_files,
        "fixture corpus contains unbound or missing files"
    );

    let persisted_manifest: meerkat_store::RealmManifest =
        serde_json::from_slice(&std::fs::read(corpus.join(&realm_manifest_relative)).unwrap())
            .expect("released realm manifest must decode under 0.8.11");
    assert_eq!(
        persisted_manifest.realm.to_string(),
        manifest.realm.realm_id
    );
    assert_eq!(
        persisted_manifest.backend,
        meerkat_store::RealmBackend::Sqlite
    );

    let mut expected_ledgers = Vec::new();
    for row in &manifest.realm.pre_upgrade_ledgers {
        assert!(row.version > 0);
        expected_ledgers.push((row.domain.clone(), row.version));
    }
    assert!(
        manifest
            .realm
            .pre_upgrade_ledgers
            .iter()
            .any(|row| row.domain == "session-store" && row.version == 2)
    );
    assert!(
        manifest
            .realm
            .pre_upgrade_ledgers
            .iter()
            .any(|row| row.domain == "runtime-store" && row.version == 1)
    );
    assert!(
        manifest
            .realm
            .pre_upgrade_ledgers
            .iter()
            .any(|row| row.domain == "schedule-store" && row.version == 1)
    );
    expected_ledgers.sort();
    assert_eq!(
        released_realm_fixture_ledger(&corpus.join(&sqlite_relative)),
        expected_ledgers,
        "pre-upgrade ledger differs from released fixture manifest"
    );

    let raw_sessions = released_realm_fixture_sessions(&corpus.join(&sqlite_relative));
    assert_eq!(
        raw_sessions.len(),
        manifest.expected.sessions.len(),
        "session expectations must bind the exact released head set"
    );
    let expected_sessions = manifest
        .expected
        .sessions
        .iter()
        .map(|session| (session.session_id.as_str(), session))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        expected_sessions.len(),
        manifest.expected.sessions.len(),
        "duplicate session expectation"
    );
    for raw in &raw_sessions {
        let expected = expected_sessions
            .get(raw.session_id.as_str())
            .expect("released session head identity is undeclared");
        assert_eq!(raw.strand, expected.strand);
        assert_eq!(raw.message_count, expected.message_count);
        assert_eq!(raw.head_revision, expected.head_revision);
        assert_eq!(raw.rewrite_count, expected.rewrite_count);
        assert_eq!(
            raw.messages.len(),
            expected.messages.len(),
            "message expectations do not bind the exact released sequence"
        );
        for ((sequence, bytes), expected_message) in raw.messages.iter().zip(&expected.messages) {
            assert_eq!(*sequence, expected_message.sequence);
            assert_eq!(bytes.len() as u64, expected_message.bytes);
            assert_eq!(
                released_realm_fixture_bytes_sha256(bytes),
                expected_message.sha256
            );
        }
    }

    let raw_runtime_snapshots =
        released_realm_fixture_runtime_snapshots(&corpus.join(&sqlite_relative));
    assert_eq!(
        raw_runtime_snapshots.len(),
        manifest.expected.runtime_snapshots.len(),
        "runtime snapshot expectations must bind the exact released row set"
    );
    let expected_runtime_snapshots = manifest
        .expected
        .runtime_snapshots
        .iter()
        .map(|snapshot| (snapshot.runtime_id.as_str(), snapshot))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        expected_runtime_snapshots.len(),
        manifest.expected.runtime_snapshots.len(),
        "duplicate runtime snapshot expectation"
    );
    let expected_session_ids = manifest
        .expected
        .sessions
        .iter()
        .map(|session| session.session_id.as_str())
        .collect::<BTreeSet<_>>();
    assert!(
        manifest
            .expected
            .runtime_snapshots
            .iter()
            .all(|snapshot| expected_session_ids.contains(snapshot.session_id.as_str())),
        "runtime snapshot expectations name a session outside the exact head set"
    );
    for (runtime_id, bytes) in &raw_runtime_snapshots {
        let expected = expected_runtime_snapshots
            .get(runtime_id.as_str())
            .expect("released runtime snapshot identity is undeclared");
        assert_eq!(bytes.len() as u64, expected.bytes);
        assert_eq!(released_realm_fixture_bytes_sha256(bytes), expected.sha256);
        let snapshot: serde_json::Value =
            serde_json::from_slice(bytes).expect("released runtime snapshot must be session JSON");
        assert_eq!(
            snapshot.get("version").and_then(|value| value.as_u64()),
            Some(2)
        );
        assert_eq!(
            snapshot.get("id").and_then(|value| value.as_str()),
            Some(expected.session_id.as_str())
        );
    }

    let raw_consumed_inputs =
        released_realm_fixture_consumed_inputs(&corpus.join(&sqlite_relative));
    assert_eq!(
        raw_consumed_inputs.len(),
        manifest.expected.consumed_inputs.len(),
        "consumed-input expectations must bind the exact released row set"
    );
    let expected_consumed_inputs = manifest
        .expected
        .consumed_inputs
        .iter()
        .map(|input| ((input.runtime_id.as_str(), input.input_id.as_str()), input))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        expected_consumed_inputs.len(),
        manifest.expected.consumed_inputs.len(),
        "duplicate consumed-input expectation"
    );
    for (runtime_id, input_id, bytes) in &raw_consumed_inputs {
        let expected = expected_consumed_inputs
            .get(&(runtime_id.as_str(), input_id.as_str()))
            .expect("released input identity is undeclared");
        assert_eq!(bytes.len() as u64, expected.bytes);
        assert_eq!(released_realm_fixture_bytes_sha256(bytes), expected.sha256);
        let state: serde_json::Value =
            serde_json::from_slice(bytes).expect("released input state must be JSON");
        assert_eq!(
            state.get("current_state").and_then(|value| value.as_str()),
            Some("consumed")
        );
        assert_eq!(
            state.get("last_run_id").and_then(|value| value.as_str()),
            Some(expected.last_run_id.as_str())
        );
        assert_eq!(
            state
                .get("last_boundary_sequence")
                .and_then(|value| value.as_u64()),
            Some(expected.last_boundary_sequence)
        );
        assert_eq!(
            state
                .pointer("/terminal_outcome/outcome_type")
                .and_then(|value| value.as_str()),
            Some("consumed")
        );
        assert!(
            !state
                .get("persisted_input")
                .expect("released consumed input must carry its source payload")
                .is_null(),
            "raw corpus verification binds the unchanged 0.8.10 bytes before activation"
        );
    }

    let temporary = TempDir::new().unwrap();
    for file in &manifest.files {
        let relative = released_realm_fixture_relative(&file.path);
        let target = temporary.path().join(&relative);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(corpus.join(relative), target).unwrap();
    }
    let sqlite_database = temporary.path().join(&sqlite_relative);

    let first_session_store = SqliteSessionStore::open(&sqlite_database)
        .expect("0.8.11 must open and migrate the released 0.8.10 session database");
    let first_runtime_store = SqliteRuntimeStore::new_head_canonical(&sqlite_database)
        .expect("0.8.11 must open and migrate the released 0.8.10 runtime database");
    let mut post_upgrade_ledgers = BTreeMap::new();
    for row in manifest
        .realm
        .pre_upgrade_ledgers
        .iter()
        .filter(|row| matches!(row.domain.as_str(), "session-store" | "runtime-store"))
    {
        let version = released_realm_fixture_post_ledger_version(&sqlite_database, &row.domain);
        assert!(
            version >= row.version,
            "post-upgrade {} ledger regressed from released v{} to v{version}",
            row.domain,
            row.version
        );
        assert!(
            post_upgrade_ledgers
                .insert(row.domain.clone(), version)
                .is_none(),
            "duplicate fixture ledger identity"
        );
    }
    drop(first_session_store);
    drop(first_runtime_store);

    let session_store = SqliteSessionStore::open(&sqlite_database)
        .expect("the migrated session database must reopen idempotently");
    let runtime_store = SqliteRuntimeStore::new_head_canonical(&sqlite_database)
        .expect("the migrated runtime database must reopen idempotently");
    for (domain, expected_version) in &post_upgrade_ledgers {
        assert_eq!(
            released_realm_fixture_post_ledger_version(&sqlite_database, domain),
            *expected_version,
            "reopening the upgraded store reran or changed the {domain} migration ledger"
        );
    }
    for expected in &manifest.expected.runtime_snapshots {
        let runtime_id = LogicalRuntimeId::new(expected.runtime_id.clone());
        let authority = runtime_store
            .load_session_boundary_authority(&runtime_id)
            .await
            .unwrap_or_else(|error| panic!("post-upgrade authority load failed: {error}"))
            .expect("0.8.11 did not activate current authority for released runtime snapshot");
        assert_eq!(authority.session_id().to_string(), expected.session_id);
    }

    assert!(!manifest.expected.sessions.is_empty());
    for expected in &manifest.expected.sessions {
        let session_id = SessionId::parse(&expected.session_id).expect("fixture session UUID");
        let session = session_store
            .load(&session_id)
            .await
            .unwrap_or_else(|error| panic!("post-upgrade session load failed: {error}"))
            .expect("fixture session disappeared during upgrade");
        assert_eq!(session.messages().len(), expected.message_count);
        let released = raw_sessions
            .iter()
            .find(|raw| raw.session_id == expected.session_id)
            .expect("pre-upgrade released session bytes");
        for (current, (_, released_bytes)) in session.messages().iter().zip(&released.messages) {
            assert_eq!(
                current,
                &serde_json::from_slice::<meerkat_core::types::Message>(released_bytes)
                    .expect("decode released message through the current domain"),
                "the importer must preserve every released message semantically"
            );
        }
        let current_revision = session.transcript_content_digest().unwrap();
        assert_ne!(
            current_revision, expected.head_revision,
            "the frozen importer must rebind the released transcript digest to the current format"
        );
        let current_head = session_store
            .load_head(&session_id)
            .await
            .unwrap_or_else(|error| panic!("post-upgrade head load failed: {error}"))
            .expect("fixture head disappeared during upgrade");
        assert_eq!(
            current_head.head_revision, current_revision,
            "the migrated head must bind the current materialized transcript"
        );
        let commits = session_store
            .load_rewrite_commits(&session_id)
            .await
            .unwrap_or_else(|error| panic!("post-upgrade rewrite load failed: {error}"));
        assert_eq!(commits.len(), expected.rewrite_count);
    }

    assert!(!manifest.expected.consumed_inputs.is_empty());
    for expected in &manifest.expected.consumed_inputs {
        let runtime_id = LogicalRuntimeId::new(expected.runtime_id.clone());
        let input_id =
            InputId::from_uuid(Uuid::parse_str(&expected.input_id).expect("fixture input UUID"));
        let stored = runtime_store
            .load_input_state(&runtime_id, &input_id)
            .await
            .unwrap_or_else(|error| panic!("post-upgrade input load failed: {error}"))
            .expect("consumed input disappeared during upgrade");
        assert_eq!(stored.seed.phase, InputLifecycleState::Consumed);
        assert_eq!(
            stored.seed.last_run_id.as_ref().map(ToString::to_string),
            Some(expected.last_run_id.clone())
        );
        assert_eq!(
            stored.seed.last_boundary_sequence,
            Some(expected.last_boundary_sequence)
        );
        assert_eq!(
            stored.seed.terminal_outcome,
            Some(InputTerminalOutcome::Consumed)
        );
        assert!(
            stored.state.persisted_input.is_none(),
            "exact 0.8.10 activation must retire closed terminal redelivery bytes"
        );
        assert!(
            runtime_store
                .load_session_boundary_authority(&runtime_id)
                .await
                .unwrap()
                .is_some(),
            "HeadCanonical runtime authority disappeared during upgrade"
        );
    }
}

/// A queued content row in `lane`, admitted first, naming `last_run` as its
/// durable run association when it has one: a prompt queued behind the run
/// and a steer that never joined it name none, a join the cancel requeued
/// keeps the run, and a stale row names another run.
fn queued_state(
    input: &Input,
    last_run: Option<&RunId>,
    lane: meerkat_core::types::HandlingMode,
) -> StoredInputState {
    let mut state = InputState::new_accepted(input.id().clone());
    state.persisted_input = Some(input.clone());
    state.durability = Some(InputDurability::Durable);
    stamp_runtime_metadata(&mut state, input);
    StoredInputState {
        state,
        seed: InputStateSeed {
            phase: InputLifecycleState::Queued,
            last_run_id: last_run.cloned(),
            attempt_count: u32::from(last_run.is_some()),
            admission_sequence: Some(1),
            recovery_lane: Some(lane),
            ..InputStateSeed::new_accepted()
        },
    }
}

/// The round a cancelled run A committed last: its tool call and result
/// after the committed base, its cursor awaiting the model and binding
/// `cursor_inputs`.
fn interrupted_round(
    committed: &meerkat_core::Session,
    run_id: &RunId,
    cursor_inputs: Vec<InputId>,
) -> meerkat_core::Session {
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, ToolResult,
        TranscriptMessageIdentity,
    };
    let mut round = committed.clone();
    round.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::ToolUse {
            id: "round-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }],
        stop_reason: Some(StopReason::ToolUse),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: Some(
            serde_json::from_value(serde_json::Value::String(Uuid::now_v7().to_string())).unwrap(),
        ),
    }));
    round.push(Message::tool_results(vec![ToolResult::new(
        "round-call".to_string(),
        "round result".to_string(),
        false,
    )]));
    round
        .set_run_cursor(&meerkat_core::SessionRunCursor::new(
            run_id.clone(),
            cursor_inputs,
            0,
            meerkat_core::RunResumePoint::AwaitingModel,
        ))
        .unwrap();
    round
}

/// [`interrupted_round`] whose run cursor is stale: it still stages the
/// round's assistant message at `ToolsPending`, though the round's second
/// commit already wrote that message and its result into the transcript. The
/// classifier finds the staged message in the tail, so the cursor disagrees
/// and the tail is ambiguous.
fn stale_tools_pending_round(
    committed: &meerkat_core::Session,
    run_id: &RunId,
    cursor_inputs: Vec<InputId>,
) -> meerkat_core::Session {
    use meerkat_core::types::Message;
    let mut round = interrupted_round(committed, run_id, cursor_inputs.clone());
    let staged = round
        .messages()
        .iter()
        .rev()
        .find_map(|message| match message {
            Message::BlockAssistant(assistant) => Some(assistant.clone()),
            _ => None,
        })
        .expect("the round's assistant message");
    round
        .set_run_cursor(&meerkat_core::SessionRunCursor::new(
            run_id.clone(),
            cursor_inputs,
            0,
            meerkat_core::RunResumePoint::ToolsPending {
                assistant_message: staged,
            },
        ))
        .unwrap();
    round
}

/// The store a restart reads, on either durable profile.
enum TailStore {
    WholeBlob(InMemoryRuntimeStore),
    #[cfg(feature = "sqlite-store")]
    HeadCanonical {
        store: SqliteRuntimeStore,
        sessions: SqliteSessionStore,
        _dir: TempDir,
    },
}

impl TailStore {
    #[cfg(feature = "sqlite-store")]
    fn head_canonical() -> Self {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("interrupted-cursor-tail.sqlite3");
        Self::HeadCanonical {
            store: SqliteRuntimeStore::new_head_canonical(&path).unwrap(),
            sessions: SqliteSessionStore::open(&path).unwrap(),
            _dir: dir,
        }
    }

    fn store(&self) -> &dyn RuntimeStore {
        match self {
            Self::WholeBlob(store) => store,
            #[cfg(feature = "sqlite-store")]
            Self::HeadCanonical { store, .. } => store,
        }
    }

    /// What a cancelled run `run_id` leaves for a restart: its last round
    /// commit over the committed base (see [`interrupted_round`]) and `rows`
    /// beside it. Returns the session.
    async fn interrupted_cursor_tail(
        &self,
        run_id: &RunId,
        cursor_inputs: Vec<InputId>,
        rows: Vec<StoredInputState>,
    ) -> SessionId {
        self.cursor_tail(interrupted_round, run_id, cursor_inputs, rows)
            .await
    }

    /// [`Self::interrupted_cursor_tail`] with the run's last round built by
    /// `round` over the committed base.
    async fn cursor_tail(
        &self,
        round: fn(&meerkat_core::Session, &RunId, Vec<InputId>) -> meerkat_core::Session,
        run_id: &RunId,
        cursor_inputs: Vec<InputId>,
        rows: Vec<StoredInputState>,
    ) -> SessionId {
        use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
        use meerkat_core::types::{Message, UserMessage};

        let mut committed = meerkat_core::Session::new();
        committed.push(Message::User(UserMessage::text("committed before the run")));
        let session_id = committed.id().clone();
        let runtime_id = LogicalRuntimeId::for_session(&session_id);
        match self {
            Self::WholeBlob(store) => {
                let committed_authority = store
                    .commit_prepared_session_boundary(
                        &runtime_id,
                        meerkat_runtime::store::PreparedRuntimeSessionCommit::snapshot_only(
                            BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
                        ),
                    )
                    .await
                    .unwrap()
                    .authority()
                    .and_then(|authority| authority.whole_blob())
                    .cloned()
                    .expect("the committed base has a WholeBlob authority");
                let round = round(&committed, run_id, cursor_inputs);
                store
                    .write_prepared_whole_blob_provisional_tail(
                        &runtime_id,
                        meerkat_runtime::store::PreparedWholeBlobProvisionalTail::prepare(
                            committed_authority,
                            run_id.clone(),
                            1,
                            &BoundSessionCommit::sealed(Arc::new(round)).unwrap(),
                        )
                        .unwrap(),
                    )
                    .await
                    .unwrap();
            }
            #[cfg(feature = "sqlite-store")]
            Self::HeadCanonical {
                store, sessions, ..
            } => {
                use meerkat_core::session_store::PreparedHeadCanonicalMutation;
                let mutation = PreparedHeadCanonicalMutation::prepare(&committed, None).unwrap();
                let document = BoundSessionCommit::sealed(Arc::new(committed.clone()))
                    .unwrap()
                    .with_head_canonical_mutation(mutation)
                    .unwrap();
                let committed_authority = store
                    .commit_prepared_session_boundary(
                        &runtime_id,
                        PreparedRuntimeSessionCommit::snapshot_only(document),
                    )
                    .await
                    .unwrap()
                    .authority()
                    .and_then(|authority| authority.head_canonical())
                    .cloned()
                    .expect("the committed base has a HeadCanonical authority");
                let committed = sessions
                    .load(&session_id)
                    .await
                    .unwrap()
                    .expect("the committed base materializes");
                let round = round(&committed, run_id, cursor_inputs);
                let observed_head = sessions
                    .load_head(&session_id)
                    .await
                    .unwrap()
                    .expect("the committed physical head");
                let physical =
                    PreparedHeadCanonicalMutation::prepare(&round, Some(observed_head)).unwrap();
                store
                    .write_prepared_head_canonical_provisional_tail(
                        &runtime_id,
                        PreparedHeadCanonicalProvisionalTail::prepare(
                            committed_authority,
                            run_id.clone(),
                            physical.successor_head(),
                            physical.successor_head_token(),
                            &round,
                        )
                        .unwrap(),
                    )
                    .await
                    .unwrap();
                sessions
                    .apply_prepared_head_canonical_mutation(&physical)
                    .await
                    .unwrap();
            }
        }
        for row in rows {
            self.store()
                .persist_input_state(&runtime_id, &persistable(row))
                .await
                .unwrap();
        }
        session_id
    }
}

/// [`interrupted_round`] whose assistant row holds its call under an
/// end-of-turn label, as a provider that finishes a tool round like a final
/// answer leaves it.
#[cfg(feature = "sqlite-store")]
fn a_round_labelled_end_of_turn(
    committed: &meerkat_core::Session,
    run_id: &RunId,
    cursor_inputs: Vec<InputId>,
) -> meerkat_core::Session {
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, ToolResult,
        TranscriptMessageIdentity,
    };
    let mut round = committed.clone();
    round.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::ToolUse {
            id: "round-call".to_string(),
            name: "durable_tool".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }],
        stop_reason: Some(StopReason::EndTurn),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: Some(
            serde_json::from_value(serde_json::Value::String(Uuid::now_v7().to_string())).unwrap(),
        ),
    }));
    round.push(Message::tool_results(vec![ToolResult::new(
        "round-call".to_string(),
        "round result".to_string(),
        false,
    )]));
    round
        .set_run_cursor(&meerkat_core::SessionRunCursor::new(
            run_id.clone(),
            cursor_inputs,
            0,
            meerkat_core::RunResumePoint::AwaitingModel,
        ))
        .unwrap();
    round
}

/// The same reading on the HeadCanonical profile: a committed round whose
/// assistant row holds its call under an end-of-turn label, with a run cursor
/// that binds no input, is closed as an interrupted run. The stored row is
/// kept with its label and its result, and one notice follows.
#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn head_canonical_recovery_commits_a_round_labelled_end_of_turn_as_interrupted() {
    use meerkat_core::types::{Message, StopReason};
    use meerkat_runtime::recovery::{DurableTailRecoveryOutcome, recover_durable_tail};

    let tails = TailStore::head_canonical();
    let run_id = RunId::new();
    let session_id = tails
        .cursor_tail(
            a_round_labelled_end_of_turn,
            &run_id,
            Vec::new(),
            Vec::new(),
        )
        .await;

    let outcome = recover_durable_tail(tails.store(), &session_id)
        .await
        .expect("ordinary recovery reads the stored tail");
    let DurableTailRecoveryOutcome::Committed {
        disposition,
        recovered,
        ..
    } = &outcome
    else {
        panic!(
            "a round with calls and their results under an end-of-turn label commits: {outcome:?}"
        );
    };
    assert_eq!(format!("{disposition:?}"), "RepairAndCommitInterrupted");
    let rows = recovered.messages();
    assert_eq!(
        rows.len(),
        4,
        "the committed row, the round's two rows and one notice"
    );
    assert!(
        matches!(
            &rows[1],
            Message::BlockAssistant(row)
                if row.stop_reason == Some(StopReason::EndTurn) && row.has_tool_calls()
        ),
        "the stored row is kept with its label"
    );
    assert!(matches!(rows[2], Message::ToolResults { .. }));
    assert!(matches!(rows[3], Message::SystemNotice(_)));
}

/// An operator's repair of a tail whose run cursor disagrees with it
/// consumes, with the tail, an input that names the tail's run though the
/// cursor does not bind it.
///
/// Run A's last round wrote its assistant message and its result into the
/// transcript, but the tail's cursor still stages that message: the cursor is
/// stale, so the classifier judges it to disagree, and the tail is held as
/// ambiguous. A stale cursor does not show which inputs the tail holds: an
/// input beside it that names run A (a join appended after the cursor was
/// written) may have its content in the tail. So the attribution keeps the
/// run association there, and the operator's repair consumes that input with
/// the tail, once, instead of leaving it to run again. RED before the cursor
/// gate: the stale cursor's bound set attributed only the run's own input,
/// and the repair left the other one queued for redelivery.
async fn an_operator_repair_beside_a_disagreeing_cursor_consumes_the_runs_inputs(tails: TailStore) {
    use meerkat_core::types::HandlingMode;
    use meerkat_runtime::recovery::{
        DurableTailRecoveryOutcome, HeldTailRepairVerdict, HeldTailResolution,
        recover_durable_tail, resolve_held_durable_tail,
    };

    let run_id = RunId::new();
    let own = make_prompt("run A's own input");
    let joined = make_prompt("a join the stale cursor does not list");
    let session_id = tails
        .cursor_tail(
            stale_tools_pending_round,
            &run_id,
            vec![own.id().clone()],
            vec![
                applied_pending_state(&own, &run_id, 1),
                queued_state(&joined, Some(&run_id), HandlingMode::Steer),
            ],
        )
        .await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);

    assert!(
        matches!(
            recover_durable_tail(tails.store(), &session_id)
                .await
                .unwrap(),
            DurableTailRecoveryOutcome::Held
        ),
        "a tail whose cursor disagrees with it is held"
    );
    let HeldTailResolution::Ambiguous(plan) =
        resolve_held_durable_tail(tails.store(), &session_id, None)
            .await
            .expect("the dry run reads the held tail")
    else {
        panic!("a tail whose cursor disagrees with it is held as ambiguous");
    };
    assert_eq!(plan.verdict, HeldTailRepairVerdict::WouldRepair);
    assert_eq!(
        sorted_id_strings(plan.terminalized_inputs.clone()),
        sorted_id_strings([own.id().clone(), joined.id().clone()]),
        "the repair consumes both inputs that name the run"
    );
    let HeldTailResolution::Ambiguous(applied) =
        resolve_held_durable_tail(tails.store(), &session_id, Some(&plan.plan_token))
            .await
            .expect("the repair applies")
    else {
        panic!("the held tail is still ambiguous when applied");
    };
    assert!(
        matches!(applied.verdict, HeldTailRepairVerdict::Repaired { .. }),
        "{:?}",
        applied.verdict
    );
    for input in [&own, &joined] {
        let stored = tails
            .store()
            .load_input_state(&runtime_id, input.id())
            .await
            .unwrap()
            .expect("the row stays inspectable");
        assert_eq!(
            stored.seed.terminal_outcome,
            Some(InputTerminalOutcome::Consumed),
            "{}: consumed with the tail, never redelivered",
            input.id()
        );
    }
}

#[tokio::test]
async fn whole_blob_operator_repair_beside_a_disagreeing_cursor_consumes_the_runs_inputs() {
    an_operator_repair_beside_a_disagreeing_cursor_consumes_the_runs_inputs(TailStore::WholeBlob(
        InMemoryRuntimeStore::new(),
    ))
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn head_canonical_operator_repair_beside_a_disagreeing_cursor_consumes_the_runs_inputs() {
    an_operator_repair_beside_a_disagreeing_cursor_consumes_the_runs_inputs(
        TailStore::head_canonical(),
    )
    .await;
}

/// One content row beside a cancelled run's interrupted tail, and what a
/// restart's recovery must do with it.
#[derive(Debug, Clone, Copy)]
enum BesideTheTail {
    /// A prompt queued behind the run: Queue lane, naming no run.
    QueuedPrompt,
    /// A steer that never joined the run: Steer lane, naming no run.
    UnjoinedSteer,
    /// A steer that joined the run, but that no round commit listed before
    /// the run ended: requeued with the run's association kept.
    RequeuedJoin,
    /// A queued row naming another run.
    OtherRunsRow,
    /// A row the run's cursor lists, still staged for the run.
    CursorListed,
}

/// A restart's recovery of a cancelled run's interrupted tail, with one
/// content row beside it. The tail's cursor lists exactly the inputs whose
/// content the tail holds; A's own input ended with the cancel (no row), so
/// the run is not continuable.
/// - A queued prompt, an unjoined steer and a requeued join are not in the
///   tail: the tail commits as interrupted and the row stays queued for
///   ordinary redelivery. RED before the cursor attribution: the first two
///   held the tail (the follow-up then never ran), and the requeued join was
///   consumed with the tail although its content was not in it.
/// - A row naming another run still holds the tail.
/// - A row the cursor lists is the tail's own: it is consumed with it.
async fn recovery_beside_an_interrupted_cursor_tail(tails: TailStore, case: BesideTheTail) {
    use meerkat_core::types::HandlingMode;
    use meerkat_runtime::recovery::{DurableTailRecoveryOutcome, recover_durable_tail};

    let run_id = RunId::new();
    let beside = match case {
        BesideTheTail::UnjoinedSteer | BesideTheTail::RequeuedJoin => {
            let Input::Prompt(mut prompt) = make_prompt("a steer beside the tail") else {
                unreachable!("make_prompt builds a prompt");
            };
            prompt.turn_metadata = Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    handling_mode: Some(HandlingMode::Steer),
                    ..Default::default()
                },
            );
            Input::Prompt(prompt)
        }
        _ => make_prompt("content beside the tail"),
    };
    let beside_id = beside.id().clone();
    // The run's own input: it ended with the cancel and left no row.
    let mut cursor_inputs = vec![InputId::new()];
    let row = match case {
        BesideTheTail::QueuedPrompt => queued_state(&beside, None, HandlingMode::Queue),
        BesideTheTail::UnjoinedSteer => queued_state(&beside, None, HandlingMode::Steer),
        BesideTheTail::RequeuedJoin => queued_state(&beside, Some(&run_id), HandlingMode::Steer),
        BesideTheTail::OtherRunsRow => {
            queued_state(&beside, Some(&RunId::new()), HandlingMode::Queue)
        }
        BesideTheTail::CursorListed => {
            cursor_inputs.push(beside_id.clone());
            applied_pending_state(&beside, &run_id, 1)
        }
    };
    let session_id = tails
        .interrupted_cursor_tail(&run_id, cursor_inputs, vec![row])
        .await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);

    let outcome = recover_durable_tail(tails.store(), &session_id)
        .await
        .unwrap_or_else(|error| panic!("{case:?}: recovery answers: {error}"));
    let stored = tails
        .store()
        .load_input_state(&runtime_id, &beside_id)
        .await
        .unwrap()
        .unwrap_or_else(|| panic!("{case:?}: the row stays inspectable"));
    match case {
        BesideTheTail::OtherRunsRow => {
            assert!(
                matches!(outcome, DurableTailRecoveryOutcome::Held),
                "{case:?}: a row naming another run holds the tail: {outcome:?}"
            );
            assert_eq!(stored.seed.terminal_outcome, None, "{case:?}");
        }
        BesideTheTail::CursorListed => {
            assert_commits_as_interrupted(case, &outcome);
            assert_eq!(
                stored.seed.terminal_outcome,
                Some(InputTerminalOutcome::Consumed),
                "{case:?}: the tail's own row is consumed with it"
            );
        }
        BesideTheTail::QueuedPrompt
        | BesideTheTail::UnjoinedSteer
        | BesideTheTail::RequeuedJoin => {
            assert_commits_as_interrupted(case, &outcome);
            assert_eq!(
                stored.seed.terminal_outcome, None,
                "{case:?}: the row is not consumed with the tail"
            );
            assert!(
                stored.state.persisted_input.is_some(),
                "{case:?}: the row keeps its content for redelivery"
            );
        }
    }
}

fn assert_commits_as_interrupted(
    case: BesideTheTail,
    outcome: &meerkat_runtime::recovery::DurableTailRecoveryOutcome,
) {
    let meerkat_runtime::recovery::DurableTailRecoveryOutcome::Committed { disposition, .. } =
        outcome
    else {
        panic!("{case:?}: the tail commits: {outcome:?}");
    };
    assert_eq!(
        format!("{disposition:?}"),
        "RepairAndCommitInterrupted",
        "{case:?}: the tail commits as interrupted"
    );
}

#[tokio::test]
async fn whole_blob_recovery_beside_an_interrupted_cursor_tail_with_a_queued_prompt() {
    recovery_beside_an_interrupted_cursor_tail(
        TailStore::WholeBlob(InMemoryRuntimeStore::new()),
        BesideTheTail::QueuedPrompt,
    )
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn head_canonical_recovery_beside_an_interrupted_cursor_tail_with_a_queued_prompt() {
    recovery_beside_an_interrupted_cursor_tail(
        TailStore::head_canonical(),
        BesideTheTail::QueuedPrompt,
    )
    .await;
}

#[tokio::test]
async fn whole_blob_recovery_beside_an_interrupted_cursor_tail_with_an_unjoined_steer() {
    recovery_beside_an_interrupted_cursor_tail(
        TailStore::WholeBlob(InMemoryRuntimeStore::new()),
        BesideTheTail::UnjoinedSteer,
    )
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn head_canonical_recovery_beside_an_interrupted_cursor_tail_with_an_unjoined_steer() {
    recovery_beside_an_interrupted_cursor_tail(
        TailStore::head_canonical(),
        BesideTheTail::UnjoinedSteer,
    )
    .await;
}

#[tokio::test]
async fn whole_blob_recovery_beside_an_interrupted_cursor_tail_with_a_requeued_join() {
    recovery_beside_an_interrupted_cursor_tail(
        TailStore::WholeBlob(InMemoryRuntimeStore::new()),
        BesideTheTail::RequeuedJoin,
    )
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn head_canonical_recovery_beside_an_interrupted_cursor_tail_with_a_requeued_join() {
    recovery_beside_an_interrupted_cursor_tail(
        TailStore::head_canonical(),
        BesideTheTail::RequeuedJoin,
    )
    .await;
}

#[tokio::test]
async fn whole_blob_recovery_beside_an_interrupted_cursor_tail_with_another_runs_row() {
    recovery_beside_an_interrupted_cursor_tail(
        TailStore::WholeBlob(InMemoryRuntimeStore::new()),
        BesideTheTail::OtherRunsRow,
    )
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn head_canonical_recovery_beside_an_interrupted_cursor_tail_with_another_runs_row() {
    recovery_beside_an_interrupted_cursor_tail(
        TailStore::head_canonical(),
        BesideTheTail::OtherRunsRow,
    )
    .await;
}

#[tokio::test]
async fn whole_blob_recovery_beside_an_interrupted_cursor_tail_with_a_cursor_listed_row() {
    recovery_beside_an_interrupted_cursor_tail(
        TailStore::WholeBlob(InMemoryRuntimeStore::new()),
        BesideTheTail::CursorListed,
    )
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn head_canonical_recovery_beside_an_interrupted_cursor_tail_with_a_cursor_listed_row() {
    recovery_beside_an_interrupted_cursor_tail(
        TailStore::head_canonical(),
        BesideTheTail::CursorListed,
    )
    .await;
}

// ---------------------------------------------------------------------------
// A settled kept run publishes its inputs' terminals.
// ---------------------------------------------------------------------------

/// A directed peer message admitted at `admitted_at`, as a
/// host-residency-fenced bridge delivers it: its interaction, input,
/// correlation and idempotency ids agree and it names the sending runtime.
fn make_directed_peer(
    text: &str,
    admitted_at: chrono::DateTime<Utc>,
) -> (Input, meerkat_core::interaction::InteractionId) {
    let id = InputId::new();
    let interaction = meerkat_core::interaction::InteractionId(id.0);
    let input = Input::Peer(meerkat_runtime::input::PeerInput {
        header: InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id,
            timestamp: admitted_at,
            source: InputOrigin::Peer {
                peer_id: "kept-run-peer".into(),
                display_identity: None,
                runtime_id: Some(LogicalRuntimeId("kept-run-peer-runtime".into())),
            },
            durability: InputDurability::Durable,
            visibility: InputVisibility::default(),
            idempotency_key: Some(meerkat_runtime::identifiers::IdempotencyKey::new(
                interaction.to_string(),
            )),
            supersession_key: None,
            correlation_id: Some(meerkat_runtime::identifiers::CorrelationId::from_uuid(
                interaction.0,
            )),
            requester: None,
        },
        directed_interaction_id: Some(interaction),
        convention: Some(meerkat_runtime::input::PeerConvention::Message),
        content: text.into(),
        payload: None,
        handling_mode: Some(meerkat_core::types::HandlingMode::Queue),
        sender_taint: None,
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        in_reply_to: None,
    });
    (input, interaction)
}

/// Records every interaction terminal published through it, and counts
/// them on a watch channel a test waits on. A row can hold a settled
/// run's terminal publication open ([`Self::hold_run_terminals`]).
struct RecordingPublications {
    events: std::sync::Mutex<Vec<meerkat_core::event::AgentEvent>>,
    published: tokio::sync::watch::Sender<usize>,
    /// While `true`, a settled run's terminal publication waits.
    run_terminals_held: tokio::sync::watch::Sender<bool>,
    /// Pause one callback after its RunFailed event has been recorded.
    recorded_run_terminal_hold:
        std::sync::Mutex<Option<(RunId, tokio::sync::oneshot::Receiver<()>)>>,
}

impl RecordingPublications {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            events: std::sync::Mutex::new(Vec::new()),
            published: tokio::sync::watch::channel(0).0,
            run_terminals_held: tokio::sync::watch::channel(false).0,
            recorded_run_terminal_hold: std::sync::Mutex::new(None),
        })
    }

    /// Hold every settled run's terminal publication until
    /// [`Self::release_run_terminals`]: the runtime loop waits in it.
    fn hold_run_terminals(&self) {
        self.run_terminals_held.send_replace(true);
    }

    /// Let the held settled runs' terminal publications go on.
    fn release_run_terminals(&self) {
        self.run_terminals_held.send_replace(false);
    }

    /// Hold this run's next settled-run callback after it records RunFailed
    /// but before it returns, so the loop cannot drain its receipt yet.
    fn hold_next_recorded_run_terminal(&self, run_id: RunId) -> tokio::sync::oneshot::Sender<()> {
        let (release, held) = tokio::sync::oneshot::channel();
        assert!(
            self.recorded_run_terminal_hold
                .lock()
                .unwrap()
                .replace((run_id, held))
                .is_none(),
            "a recorded run terminal is already held"
        );
        release
    }

    fn events(&self) -> Vec<meerkat_core::event::AgentEvent> {
        self.events.lock().unwrap().clone()
    }

    /// Wait, bounded, until at least `count` events were published.
    async fn wait_for(&self, count: usize) {
        let mut published = self.published.subscribe();
        if tokio::time::timeout(
            std::time::Duration::from_secs(10),
            published.wait_for(|published| *published >= count),
        )
        .await
        .is_err()
        {
            panic!(
                "{count} terminals are published, but only these were: {:?}",
                self.events()
            );
        }
    }

    /// The settled runs' terminals published through it, as their
    /// `RunFailed` events.
    fn run_failures(&self, run: &RunId) -> Vec<meerkat_core::event::AgentErrorReport> {
        self.events()
            .into_iter()
            .filter_map(|event| match event {
                meerkat_core::event::AgentEvent::RunFailed {
                    identity,
                    error_report,
                    ..
                } if identity.run_id.as_ref() == Some(run) => Some(error_report),
                _ => None,
            })
            .collect()
    }

    fn interaction_failures(&self, interaction: meerkat_core::interaction::InteractionId) -> usize {
        self.events()
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    meerkat_core::event::AgentEvent::InteractionFailed { interaction_id, .. }
                        if *interaction_id == interaction
                )
            })
            .count()
    }
}

#[async_trait::async_trait]
impl meerkat_core::lifecycle::CoreExecutorPublicationHandle for RecordingPublications {
    async fn publish_interaction_terminals(
        &self,
        events: &[meerkat_core::event::AgentEvent],
    ) -> Result<
        Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
        meerkat_core::lifecycle::core_executor::CoreExecutorError,
    > {
        let count = {
            let mut recorded = self.events.lock().unwrap();
            recorded.extend_from_slice(events);
            recorded.len()
        };
        self.published.send_replace(count);
        events
            .iter()
            .enumerate()
            .map(|(index, event)| {
                meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt::try_new(
                    event,
                    index as u64 + 1,
                )
            })
            .collect()
    }

    async fn publish_settled_run_terminal(
        &self,
        settled: &meerkat_core::lifecycle::SettledRunTerminal,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        let mut held = self.run_terminals_held.subscribe();
        while *held.borrow_and_update() {
            if held.changed().await.is_err() {
                break;
            }
        }
        let count = {
            let mut recorded = self.events.lock().unwrap();
            recorded.push(settled.run_failed_event());
            recorded.len()
        };
        self.published.send_replace(count);
        let held = {
            let mut held = self.recorded_run_terminal_hold.lock().unwrap();
            if held
                .as_ref()
                .is_some_and(|(run_id, _)| run_id == settled.run_id())
            {
                held.take().map(|(_, receiver)| receiver)
            } else {
                None
            }
        };
        if let Some(held) = held {
            let _ = held.await;
        }
        Ok(())
    }
}

/// The report of the `RunFailed` a run settled for `cause` ends with.
fn settled_run_report(
    cause: meerkat_core::lifecycle::SettledRunCause,
) -> meerkat_core::event::AgentErrorReport {
    let meerkat_core::event::AgentEvent::RunFailed { error_report, .. } =
        meerkat_core::lifecycle::SettledRunTerminal::new(
            SessionId::new(),
            RunId::new(),
            Default::default(),
            cause,
        )
        .run_failed_event()
    else {
        panic!("a settled run's terminal is a RunFailed");
    };
    error_report
}

/// [`RecordedRuns`] with a terminal publication capability that records
/// what is published, through its handle and through the executor.
#[derive(Clone)]
struct PublishingRuns {
    runs: RecordedRuns,
    publications: Arc<RecordingPublications>,
    /// The store and session a resumed run continues in, for an executor
    /// that ends a resumed run as the session service does
    /// ([`Self::resuming`]).
    resumes_in: Option<(Arc<InMemoryRuntimeStore>, SessionId)>,
}

impl PublishingRuns {
    fn new() -> Self {
        Self {
            runs: RecordedRuns::default(),
            publications: RecordingPublications::new(),
            resumes_in: None,
        }
    }

    /// [`Self::new`], ending a resumed run as the session service does. A
    /// `ResumeRun` dispatch continues the run's provisional tail, so its
    /// boundary promotes that tail with the receipt the store derives for
    /// it (`observe_open_run_continuation`, the receipt the service seeds
    /// its actor with), and a run the store holds no tail of fails unrun.
    /// Any other run commits as [`RecordedRuns`] does. The receipt-only
    /// boundary that [`RecordedRuns`] answers is never a real executor's
    /// for a resumed run, and the store refuses it beside the tail.
    fn resuming(store: &Arc<InMemoryRuntimeStore>, session_id: &SessionId) -> Self {
        Self {
            resumes_in: Some((Arc::clone(store), session_id.clone())),
            ..Self::new()
        }
    }
}

#[async_trait::async_trait]
impl meerkat_core::lifecycle::core_executor::CoreExecutor for PublishingRuns {
    fn publication_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>> {
        Some(Arc::clone(&self.publications) as Arc<_>)
    }

    async fn publish_interaction_terminals(
        &mut self,
        events: &[meerkat_core::event::AgentEvent],
    ) -> Result<
        Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
        meerkat_core::lifecycle::core_executor::CoreExecutorError,
    > {
        meerkat_core::lifecycle::CoreExecutorPublicationHandle::publish_interaction_terminals(
            self.publications.as_ref(),
            events,
        )
        .await
    }

    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: meerkat_core::lifecycle::run_primitive::RunPrimitive,
    ) -> Result<
        meerkat_core::lifecycle::core_executor::CoreApplyOutput,
        meerkat_core::lifecycle::core_executor::CoreExecutorError,
    > {
        let resumed = primitive
            .turn_metadata()
            .and_then(|metadata| metadata.execution_kind)
            == Some(meerkat_core::lifecycle::RuntimeExecutionKind::ResumeRun);
        if let (true, Some((store, session_id))) = (resumed, self.resumes_in.as_ref()) {
            // As the session service's resumed dispatch: continue the run's
            // provisional tail and promote it at the run's boundary.
            let continuation = meerkat_runtime::recovery::observe_open_run_continuation(
                store.as_ref() as &dyn RuntimeStore,
                session_id,
            )
            .await
            .ok()
            .flatten()
            .filter(|continuation| continuation.run_id == run_id)
            .ok_or_else(|| {
                meerkat_core::lifecycle::core_executor::CoreExecutorError::apply_failed_runtime_turn(
                    format!("resumed run {run_id} has no provisional tail to continue from"),
                )
            })?;
            let contributing = primitive.contributing_input_ids().to_vec();
            self.runs
                .0
                .lock()
                .unwrap()
                .extend(contributing.iter().cloned());
            let receipt = continuation.receipt;
            return Ok(meerkat_core::lifecycle::core_executor::CoreApplyOutput::new(
                meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft {
                    run_id,
                    boundary: primitive.apply_boundary(),
                    contributing_input_ids: contributing,
                    conversation_digest: Some(receipt.conversation_digest().to_string()),
                    message_count: usize::try_from(receipt.message_count()).unwrap(),
                },
                None,
            )
            .with_bound_session(
                meerkat_core::lifecycle::core_executor::BoundSessionCommit::provisional_promotion(
                    receipt,
                ),
            ));
        }
        meerkat_core::lifecycle::core_executor::CoreExecutor::apply(
            &mut self.runs,
            run_id,
            primitive,
        )
        .await
    }

    /// The store-issued authority of a committed boundary, acknowledged as
    /// the session service acknowledges it after its resumed run's promotion
    /// (an executor that answers only receipt-only boundaries keeps the
    /// rejecting default: it never receives store authority).
    async fn acknowledge_committed_session_boundary(
        &mut self,
        authority: &meerkat_core::lifecycle::core_executor::CommittedSessionBoundaryAuthority,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        if self.resumes_in.is_some() {
            return Ok(());
        }
        meerkat_core::lifecycle::core_executor::CoreExecutor::acknowledge_committed_session_boundary(
            &mut self.runs,
            authority,
        )
        .await
    }

    async fn cancel_after_boundary(
        &mut self,
        reason: String,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        meerkat_core::lifecycle::core_executor::CoreExecutor::cancel_after_boundary(
            &mut self.runs,
            reason,
        )
        .await
    }

    async fn stop_runtime_executor(
        &mut self,
        reason: String,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        meerkat_core::lifecycle::core_executor::CoreExecutor::stop_runtime_executor(
            &mut self.runs,
            reason,
        )
        .await
    }
}

/// The phase of the interaction-terminal outbox the stored row of
/// `input_id` carries, from its wire image (the field is runtime-owned).
async fn stored_outbox_phase(
    store: &InMemoryRuntimeStore,
    runtime_id: &LogicalRuntimeId,
    input_id: &InputId,
) -> Option<String> {
    let row = store
        .load_input_states_strict(runtime_id)
        .await
        .unwrap()
        .into_iter()
        .find(|row| &row.state.input_id == input_id)?;
    let image = serde_json::to_value(&row).unwrap();
    image
        .pointer("/interaction_terminal_outbox/phase/phase")
        .and_then(|phase| phase.as_str())
        .map(str::to_string)
}

/// Wait, bounded, until the outbox of `input_id`'s stored row reads
/// published: the receipts are written back after the publisher recorded
/// the event, by the publication's own handoff.
async fn wait_for_published_outbox(
    store: &InMemoryRuntimeStore,
    runtime_id: &LogicalRuntimeId,
    input_id: &InputId,
) -> Option<String> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let phase = stored_outbox_phase(store, runtime_id, input_id).await;
        if phase.as_deref() == Some("published") || tokio::time::Instant::now() >= deadline {
            return phase;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// A start over a kept directed run whose stop's max age has passed settles
/// the run as expired: its input ends `RequeueExpired`, the caller hears it
/// as exactly one `InteractionFailed` for its interaction, through the
/// attachment's publication capability, and the outbox reads published.
/// Nothing runs. A later start over the same store publishes nothing more.
/// RED before: the settlement staged no interaction terminal, so nothing was
/// published.
#[tokio::test]
async fn a_kept_directed_run_past_its_stops_max_age_fails_its_interaction_once() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let an_hour_ago = Utc::now() - chrono::Duration::hours(1);
    let (directed, interaction) = make_directed_peer("the run's request", an_hour_ago);
    let (session_id, run_id, input) = a_kept_run_of(
        &store,
        InputLifecycleState::AppliedPendingConsumption,
        directed,
        Some(meerkat_runtime::input_state::StopRequeueMark {
            stopped_at: an_hour_ago,
            max_age_ms: 1_000,
        }),
    )
    .await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let machine = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    machine
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers");
    assert_eq!(
        machine.resumable_run_id(&session_id).await,
        Some(run_id.clone()),
        "the registration keeps the run resumable"
    );
    // A directed terminal names the runtime placement it is published from.
    machine
        .prepare_bindings(session_id.clone())
        .await
        .expect("bind the runtime placement");
    let executor = PublishingRuns::new();
    machine
        .ensure_session_with_executor(session_id.clone(), Box::new(executor.clone()))
        .await
        .expect("attach the executor");
    // The interaction terminal, then the run's own.
    executor.publications.wait_for(2).await;

    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        Some((
            InputLifecycleState::Abandoned,
            Some(InputTerminalOutcome::Abandoned {
                reason: meerkat_runtime::input_state::InputAbandonReason::RequeueExpired,
            }),
        )),
        "the start settles the kept run as expired"
    );
    assert_eq!(
        executor.publications.run_failures(&run_id),
        vec![settled_run_report(
            meerkat_core::lifecycle::SettledRunCause::RequeueExpired
        )],
        "the run ends once on the session's stream, as expired"
    );
    assert_eq!(
        executor.publications.interaction_failures(interaction),
        1,
        "the caller hears the run's end once: {:?}",
        executor.publications.events()
    );
    assert_eq!(
        wait_for_published_outbox(&store, &runtime_id, input.id())
            .await
            .as_deref(),
        Some("published"),
        "the outbox reads published"
    );
    assert!(
        executor.runs.applied().is_empty(),
        "nothing of the expired run runs: {:?}",
        executor.runs.applied()
    );

    // A later start over the same store, once its loop has served a new
    // input, published nothing.
    machine
        .unregister_session(&session_id)
        .await
        .expect("the first start ends");
    drop(machine);
    let restarted = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    restarted
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers again");
    let later = PublishingRuns::new();
    restarted
        .ensure_session_with_executor(session_id.clone(), Box::new(later.clone()))
        .await
        .expect("attach the executor again");
    let next = make_prompt("the next input");
    let (_, waiter) = restarted
        .accept_input_with_completion(&session_id, next.clone())
        .await
        .expect("the next input is admitted");
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        waiter.expect("the next input's waiter").wait(),
    )
    .await
    .expect("the next input completes")
    .expect("the next input's waiter resolves");
    assert_eq!(later.runs.applied(), vec![next.id().clone()]);
    assert!(
        later.publications.events().is_empty(),
        "a later start publishes nothing more: {:?}",
        later.publications.events()
    );
}

/// A kept run past its stop's max age whose stop was asked once the start
/// registered it (the resumable branch of a stop needs no executor) settles
/// as stopped, as every settlement of a stopped run does: its input ends
/// `Abandoned { Cancelled }` and the run ends once on the session's stream
/// as cancelled, not as expired. Nothing runs. The stop kept the run an hour
/// ago, as the sibling directed row's did, with a one-second max age, so the
/// max age has passed and the attachment takes the expiry branch. RED while
/// the expiry settlement ignored the stop: the input ended `RequeueExpired`.
/// Unrun: written while Cargo is not run.
#[tokio::test]
async fn a_kept_run_past_its_stops_max_age_whose_stop_was_asked_settles_as_stopped() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let an_hour_ago = Utc::now() - chrono::Duration::hours(1);
    let (session_id, run_id, input) = a_kept_run_of(
        &store,
        InputLifecycleState::AppliedPendingConsumption,
        make_prompt_admitted_at("the run's prompt", an_hour_ago),
        Some(meerkat_runtime::input_state::StopRequeueMark {
            stopped_at: an_hour_ago,
            max_age_ms: 1_000,
        }),
    )
    .await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let machine = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    machine
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers");
    assert_eq!(
        machine.resumable_run_id(&session_id).await,
        Some(run_id.clone()),
        "the registration keeps the run resumable"
    );
    machine
        .prepare_bindings(session_id.clone())
        .await
        .expect("bind the runtime placement");
    let stop = machine
        .stop_run(&session_id, &run_id, "the caller stops the kept run")
        .await
        .expect("the stop of the run marked resumable is recorded");
    assert!(
        matches!(
            &stop,
            meerkat_runtime::RunStopReceipt::Stopped { contributors, .. } if contributors.is_empty()
        ),
        "a run marked resumable is stopped at once, with no contributors: {stop:?}"
    );
    let executor = PublishingRuns::new();
    machine
        .ensure_session_with_executor(session_id.clone(), Box::new(executor.clone()))
        .await
        .expect("attach the executor");
    // The run's own terminal: an undirected input has no interaction
    // terminal to publish.
    executor.publications.wait_for(1).await;

    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        Some((
            InputLifecycleState::Abandoned,
            Some(InputTerminalOutcome::Abandoned {
                reason: meerkat_runtime::input_state::InputAbandonReason::Cancelled,
            }),
        )),
        "the start settles the stopped run as stopped, not as expired"
    );
    assert_eq!(
        executor.publications.run_failures(&run_id),
        vec![settled_run_report(
            meerkat_core::lifecycle::SettledRunCause::Cancelled
        )],
        "the run ends once on the session's stream, as cancelled"
    );
    assert!(
        executor.runs.applied().is_empty(),
        "nothing of the stopped run runs: {:?}",
        executor.runs.applied()
    );
}

/// Answers every resume with `Superseded`.
struct SupersededResume;

#[async_trait::async_trait]
impl meerkat_runtime::resumed_run_admission::ResumedRunAdmission for SupersededResume {
    async fn admit_resumed_run(
        &self,
        _request: &meerkat_runtime::resumed_run_admission::ResumedRunAdmissionRequest,
    ) -> meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision {
        meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision::Superseded {
            detail: "the run's work moved on".to_string(),
        }
    }
}

/// The admission refuses the resume of a kept directed run (superseded):
/// the run is settled, its input ends `ResumeRefused`, and the runtime
/// loop's own outbox drain gives the caller exactly one `InteractionFailed`
/// for its interaction; the outbox reads published and nothing runs. RED
/// before: the refused settlement staged no interaction terminal.
#[tokio::test]
async fn a_refused_resume_of_a_kept_directed_run_fails_its_interaction_once() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (directed, interaction) = make_directed_peer("the run's request", Utc::now());
    let (session_id, run_id, input) = a_kept_run_of(
        &store,
        InputLifecycleState::AppliedPendingConsumption,
        directed,
        None,
    )
    .await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let machine = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    machine
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers");
    assert_eq!(
        machine.resumable_run_id(&session_id).await,
        Some(run_id.clone()),
        "the registration keeps the run resumable"
    );
    let registration = machine
        .current_session_registration_witness(&session_id)
        .await
        .expect("the registration");
    machine
        .bind_resumed_run_admission(&registration, Arc::new(SupersededResume) as _)
        .await
        .expect("bind the admission");
    // A directed terminal names the runtime placement it is published from.
    machine
        .prepare_bindings(session_id.clone())
        .await
        .expect("bind the runtime placement");
    let executor = PublishingRuns::new();
    machine
        .ensure_session_with_executor(session_id.clone(), Box::new(executor.clone()))
        .await
        .expect("attach the executor");
    // The run's own terminal and the interaction terminal.
    executor.publications.wait_for(2).await;

    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        Some((
            InputLifecycleState::Abandoned,
            Some(InputTerminalOutcome::Abandoned {
                reason: meerkat_runtime::input_state::InputAbandonReason::ResumeRefused,
            }),
        )),
        "the refused run's input ends refused"
    );
    assert_eq!(
        executor.publications.run_failures(&run_id),
        vec![settled_run_report(
            meerkat_core::lifecycle::SettledRunCause::ResumeRefused
        )],
        "the run ends once on the session's stream, as refused"
    );
    assert_eq!(
        executor.publications.interaction_failures(interaction),
        1,
        "the caller hears the run's end once: {:?}",
        executor.publications.events()
    );
    assert_eq!(
        wait_for_published_outbox(&store, &runtime_id, input.id())
            .await
            .as_deref(),
        Some("published"),
        "the outbox reads published"
    );
    assert!(
        executor.runs.applied().is_empty(),
        "nothing of the refused run runs: {:?}",
        executor.runs.applied()
    );
    assert_eq!(machine.resumable_run_id(&session_id).await, None);
}

/// Answers `Unavailable` to every resume until it is told a decision, then
/// that decision; counts the times it was asked.
struct ScriptedResume {
    asks: std::sync::atomic::AtomicUsize,
    decision: std::sync::Mutex<
        Option<meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision>,
    >,
}

impl ScriptedResume {
    fn unavailable() -> Arc<Self> {
        Arc::new(Self {
            asks: std::sync::atomic::AtomicUsize::new(0),
            decision: std::sync::Mutex::new(None),
        })
    }

    fn deciding(
        decision: meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision,
    ) -> Arc<Self> {
        let scripted = Self::unavailable();
        scripted.decide(decision);
        scripted
    }

    fn decide(
        &self,
        decision: meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision,
    ) {
        *self.decision.lock().unwrap() = Some(decision);
    }

    fn asks(&self) -> usize {
        self.asks.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Wait, bounded, until it was asked `count` times.
    async fn wait_for_asks(&self, count: usize) {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_mins(1);
        while self.asks() < count {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the admission is asked {count} times, but only {} were made",
                self.asks()
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
}

#[async_trait::async_trait]
impl meerkat_runtime::resumed_run_admission::ResumedRunAdmission for ScriptedResume {
    async fn admit_resumed_run(
        &self,
        _request: &meerkat_runtime::resumed_run_admission::ResumedRunAdmissionRequest,
    ) -> meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision {
        self.asks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.decision.lock().unwrap().clone().unwrap_or(
            meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision::Unavailable {
                detail: "the gate cannot reach its store".to_string(),
            },
        )
    }
}

/// A runtime over `store` whose kept run `run_id` met an admission that
/// answered `Unavailable` to each of its attempts: the run stays marked, its
/// input bound to it and not ended, no `RunFailed` is published, nothing
/// runs, and no timer asks the admission again.
async fn a_runtime_whose_resume_admission_could_not_decide(
    store: &Arc<InMemoryRuntimeStore>,
    session_id: &SessionId,
    run_id: &RunId,
    input: &Input,
) -> (Arc<MeerkatMachine>, Arc<ScriptedResume>, PublishingRuns) {
    let runtime_id = LogicalRuntimeId::for_session(session_id);
    let machine = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    machine
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers");
    assert_eq!(
        machine.resumable_run_id(session_id).await,
        Some(run_id.clone()),
        "the registration keeps the run resumable"
    );
    let admission = ScriptedResume::unavailable();
    let registration = machine
        .current_session_registration_witness(session_id)
        .await
        .expect("the registration");
    machine
        .bind_resumed_run_admission(&registration, Arc::clone(&admission) as _)
        .await
        .expect("bind the admission");
    let executor = PublishingRuns::resuming(store, session_id);
    machine
        .ensure_session_with_executor(session_id.clone(), Box::new(executor.clone()))
        .await
        .expect("attach the executor");
    admission
        .wait_for_asks(meerkat_runtime::RESUMED_RUN_ADMISSION_ATTEMPTS as usize)
        .await;
    // The loop decides right after its last attempt; then longer than the
    // pause between two attempts, so a timer would have asked again.
    tokio::time::sleep(std::time::Duration::from_secs(4)).await;

    assert_eq!(
        machine.resumable_run_id(session_id).await,
        Some(run_id.clone()),
        "an admission that could not decide leaves the run marked"
    );
    assert_eq!(
        machine.resumed_run_admission_held(session_id).await,
        Some(run_id.clone()),
        "the machine holds the run for its admission"
    );
    assert_eq!(
        stored_terminal(store, &runtime_id, input.id()).await,
        Some((InputLifecycleState::AppliedPendingConsumption, None)),
        "the run's input stays bound to it and is not ended"
    );
    assert!(
        executor.publications.run_failures(run_id).is_empty(),
        "no RunFailed is published: {:?}",
        executor.publications.events()
    );
    assert!(
        executor.runs.applied().is_empty(),
        "nothing runs: {:?}",
        executor.runs.applied()
    );
    assert_eq!(
        admission.asks(),
        meerkat_runtime::RESUMED_RUN_ADMISSION_ATTEMPTS as usize,
        "no timer asks the admission again"
    );
    (machine, admission, executor)
}

/// Wait, bounded, until `runs` applied `count` inputs.
async fn wait_for_applied(runs: &RecordedRuns, count: usize) -> Vec<InputId> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let applied = runs.applied();
        if applied.len() >= count || tokio::time::Instant::now() >= deadline {
            return applied;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// Wait, bounded, until `input_id`'s stored row reads `row`; the caller
/// asserts the row afterwards.
async fn wait_for_terminal(
    store: &InMemoryRuntimeStore,
    runtime_id: &LogicalRuntimeId,
    input_id: &InputId,
    row: Option<(InputLifecycleState, Option<InputTerminalOutcome>)>,
) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while stored_terminal(store, runtime_id, input_id).await != row
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// A resumed-run admission that answers `Unavailable` to every attempt does
/// not end the kept run: the run stays marked, and the next registration
/// (a restart) asks again; with the admission recovered, the run resumes
/// exactly once, with its input. RED before: the run was settled as a
/// refused resume after the third attempt (its input ended `ResumeRefused`,
/// with a `RunFailed`). The executor ends the resumed run as the session
/// service does ([`PublishingRuns::resuming`]), so the run's boundary
/// promotes its kept tail and its input is consumed.
#[tokio::test]
async fn an_undecided_resume_admission_keeps_the_run_for_the_next_registration() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let (machine, _admission, _executor) =
        a_runtime_whose_resume_admission_could_not_decide(&store, &session_id, &run_id, &input)
            .await;
    // The process stops answering, as a crashed one does: nothing of its
    // teardown runs (dropping the machine would stop its runtime loop and
    // settle what it holds), and the next process starts over the same
    // store.
    let _crashed = machine;

    let restarted = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    restarted
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers again");
    assert_eq!(
        restarted.resumable_run_id(&session_id).await,
        Some(run_id.clone()),
        "the next registration marks the run again"
    );
    assert_eq!(
        restarted.resumed_run_admission_held(&session_id).await,
        None,
        "a registration starts without the hold: it asks again"
    );
    let admission = ScriptedResume::deciding(
        meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision::Continue,
    );
    let registration = restarted
        .current_session_registration_witness(&session_id)
        .await
        .expect("the registration");
    restarted
        .bind_resumed_run_admission(&registration, Arc::clone(&admission) as _)
        .await
        .expect("bind the admission");
    let executor = PublishingRuns::resuming(&store, &session_id);
    restarted
        .ensure_session_with_executor(session_id.clone(), Box::new(executor.clone()))
        .await
        .expect("attach the executor");
    assert_eq!(
        wait_for_applied(&executor.runs, 1).await,
        vec![input.id().clone()],
        "the run resumes once, with its input"
    );
    wait_for_terminal(&store, &runtime_id, input.id(), CONSUMED_ROW).await;
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        CONSUMED_ROW,
        "the resumed run commits, and its input is consumed"
    );
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(
        executor.runs.applied(),
        vec![input.id().clone()],
        "and only once"
    );
    assert_eq!(admission.asks(), 1, "one decided answer resumes the run");
    assert!(
        executor.publications.run_failures(&run_id).is_empty(),
        "the resumed run did not fail: {:?}",
        executor.publications.events()
    );
    assert_eq!(
        restarted.resumed_run_admission_held(&session_id).await,
        None,
        "nothing holds the resumed run"
    );
    assert_eq!(restarted.resumable_run_id(&session_id).await, None);
}

/// Within one registration: after an admission that could not decide, a
/// wake of the runtime loop (a new input) asks it again, and once it
/// answers `Continue` the kept run resumes once and commits, before the new
/// input runs. RED before: the run was settled as a refused resume, and only
/// the new input ran.
#[tokio::test]
async fn a_wake_asks_an_undecided_resume_admission_again_and_the_run_resumes_once() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let (machine, admission, executor) =
        a_runtime_whose_resume_admission_could_not_decide(&store, &session_id, &run_id, &input)
            .await;
    admission.decide(meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision::Continue);
    let later = make_prompt("an input after the admission recovered");
    let (outcome, _waiter) = machine
        .accept_input_with_completion(&session_id, later.clone())
        .await
        .expect("the later input is accepted");
    assert!(outcome.is_accepted());
    assert_eq!(
        wait_for_applied(&executor.runs, 2).await,
        vec![input.id().clone(), later.id().clone()],
        "the kept run resumes once, then the later input runs"
    );
    for (id, what) in [
        (input.id(), "the kept run's input"),
        (later.id(), "the later input"),
    ] {
        wait_for_terminal(&store, &runtime_id, id, CONSUMED_ROW).await;
        assert_eq!(
            stored_terminal(&store, &runtime_id, id).await,
            CONSUMED_ROW,
            "{what} is consumed"
        );
    }
    assert_eq!(
        admission.asks(),
        meerkat_runtime::RESUMED_RUN_ADMISSION_ATTEMPTS as usize + 1,
        "the wake asked the admission once more, and its answer resumed the run"
    );
    assert!(
        executor.publications.run_failures(&run_id).is_empty(),
        "the resumed run did not fail: {:?}",
        executor.publications.events()
    );
    assert_eq!(machine.resumable_run_id(&session_id).await, None);
    assert_eq!(
        machine.resumed_run_admission_held(&session_id).await,
        None,
        "the later answer released the hold"
    );
}

/// After an admission that could not decide, a later registration whose
/// admission answers `Superseded` settles the run as a refused resume, as
/// before: its input ends `ResumeRefused`, the run ends once as refused, and
/// nothing runs. RED before: the first registration already settled it.
#[tokio::test]
async fn a_superseded_answer_after_an_undecided_one_settles_the_run_as_refused() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let (machine, _admission, _executor) =
        a_runtime_whose_resume_admission_could_not_decide(&store, &session_id, &run_id, &input)
            .await;
    // A crash, as in the row above.
    let _crashed = machine;

    let restarted = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    restarted
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers again");
    let registration = restarted
        .current_session_registration_witness(&session_id)
        .await
        .expect("the registration");
    restarted
        .bind_resumed_run_admission(&registration, Arc::new(SupersededResume) as _)
        .await
        .expect("bind the admission");
    let executor = PublishingRuns::new();
    restarted
        .ensure_session_with_executor(session_id.clone(), Box::new(executor.clone()))
        .await
        .expect("attach the executor");
    executor.publications.wait_for(1).await;
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        Some((
            InputLifecycleState::Abandoned,
            Some(InputTerminalOutcome::Abandoned {
                reason: meerkat_runtime::input_state::InputAbandonReason::ResumeRefused,
            }),
        )),
        "the run's input ends refused"
    );
    assert_eq!(
        executor.publications.run_failures(&run_id),
        vec![settled_run_report(
            meerkat_core::lifecycle::SettledRunCause::ResumeRefused
        )],
        "the run ends once, as refused"
    );
    assert!(
        executor.runs.applied().is_empty(),
        "nothing of the refused run runs: {:?}",
        executor.runs.applied()
    );
    assert_eq!(restarted.resumable_run_id(&session_id).await, None);
}

// ---------------------------------------------------------------------------
// A host's poll of a run that waits: `MeerkatMachine::pending_resumed_run`.
// ---------------------------------------------------------------------------

/// What a poll answers for `session_id`'s marked run. A poll that answers
/// "not readable now" is asked again, for at most five seconds: the read
/// waits only its bound (100 ms) for the session's state, and on a loaded
/// host a task can hold that state for longer without a defect. The row
/// that holds the state on purpose asserts that answer by itself.
async fn polled(
    machine: &MeerkatMachine,
    session_id: &SessionId,
) -> Option<meerkat_runtime::PendingResumedRun> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match machine.pending_resumed_run(session_id).await {
            None => return None,
            Some(meerkat_runtime::PendingResumedRunRead::Pending(run)) => return Some(run),
            Some(other) => {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the session stays not readable: {other:?}"
                );
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        }
    }
}

/// What a poll of every session answers, each session readable (asked again
/// as [`polled`] is).
async fn polled_all(machine: &MeerkatMachine) -> Vec<meerkat_runtime::PendingResumedRun> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let reads = machine.pending_resumed_runs().await;
        let mut pending = Vec::new();
        for read in &reads {
            if let meerkat_runtime::PendingResumedRunRead::Pending(run) = read {
                pending.push(run.clone());
            }
        }
        if pending.len() == reads.len() {
            return pending;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "a session stays not readable: {reads:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// How long the registration has marked the polled run: these rows'
/// registrations stamp every mark.
fn marked_for(run: &meerkat_runtime::PendingResumedRun) -> std::time::Duration {
    run.marked_for
        .expect("the registration stamped the mark of its run")
}

/// The undecided rounds a poll answers for `session_id`'s held run: the
/// count, the cause and the reason.
async fn polled_rounds(
    machine: &MeerkatMachine,
    session_id: &SessionId,
) -> Option<(
    u64,
    meerkat_runtime::ResumedRunAdmissionUndecidedCause,
    String,
)> {
    match polled(machine, session_id).await?.admission {
        meerkat_runtime::ResumedRunAdmissionState::Held(held) => held
            .undecided
            .map(|undecided| (undecided.rounds, undecided.cause, undecided.reason)),
        _ => None,
    }
}

/// Wait, bounded, until a poll answers nothing for `session_id`.
async fn wait_until_no_run_is_polled(machine: &MeerkatMachine, session_id: &SessionId) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while polled(machine, session_id).await.is_some() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// Answers `Unavailable` with one fixed detail to every resume.
struct UnavailableWith(String);

#[async_trait::async_trait]
impl meerkat_runtime::resumed_run_admission::ResumedRunAdmission for UnavailableWith {
    async fn admit_resumed_run(
        &self,
        _request: &meerkat_runtime::resumed_run_admission::ResumedRunAdmissionRequest,
    ) -> meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision {
        meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision::Unavailable {
            detail: self.0.clone(),
        }
    }
}

/// A run a restart left open is answered by a poll from the moment its
/// session registers: with no executor attached and no pass of the runtime
/// loop, the poll names the session and the run, says that no round of its
/// admission has ended, and keeps answering so while the time since the mark
/// grows. Nothing of the run is touched.
#[tokio::test]
async fn a_poll_answers_a_marked_run_from_its_registration_before_any_executor_is_attached() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let machine = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    assert_eq!(
        polled(&machine, &session_id).await,
        None,
        "a session with no registration in this process is not answered"
    );
    machine
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers");

    let first = polled(&machine, &session_id)
        .await
        .expect("the marked run is answered from the registration");
    assert_eq!((&first.session_id, &first.run_id), (&session_id, &run_id));
    assert_eq!(
        first.admission,
        meerkat_runtime::ResumedRunAdmissionState::MarkedNotHeld,
        "no round of the admission has ended"
    );
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let later = polled(&machine, &session_id)
        .await
        .expect("the marked run is still answered with no pass of the loop");
    assert_eq!((&later.session_id, &later.run_id), (&session_id, &run_id));
    assert_eq!(
        later.admission,
        meerkat_runtime::ResumedRunAdmissionState::MarkedNotHeld
    );
    assert!(
        marked_for(&later) >= marked_for(&first) + std::time::Duration::from_secs(1),
        "the time since the mark grows: {:?} then {:?}",
        first.marked_for,
        later.marked_for
    );
    let all = polled_all(&machine).await;
    assert!(
        matches!(
            all.as_slice(),
            [run] if run.session_id == session_id && run.run_id == run_id
        ),
        "the poll of every session names this one run: {all:?}"
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        Some((InputLifecycleState::AppliedPendingConsumption, None)),
        "the run's input stays bound to it and is not ended"
    );
}

/// While the first ask of a kept run's admission is in flight, a poll
/// answers the run with no round ended.
#[tokio::test]
async fn a_poll_answers_a_run_whose_first_ask_is_in_flight() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, _input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let (machine, admission, runs) =
        a_runtime_held_at_the_kept_runs_resume(&store, &session_id, &run_id).await;
    let asking = polled(&machine, &session_id)
        .await
        .expect("the run is answered while its admission is asked");
    assert_eq!(asking.run_id, run_id);
    assert_eq!(
        asking.admission,
        meerkat_runtime::ResumedRunAdmissionState::MarkedNotHeld,
        "no round has ended while the first ask is in flight"
    );
    assert!(
        runs.applied().is_empty(),
        "nothing runs while it is asked: {:?}",
        runs.applied()
    );
    admission.release();
}

/// A run held because its admission could not decide is answered by a poll
/// with its undecided rounds: one round, how it ended and the admission's
/// own reason. Polls change nothing: over many polls the rounds, the
/// machine's mark and hold, the stored input and the admission's ask count
/// stay as they were, so a poll asks nothing and wakes nothing. Rounds count
/// rounds, not polls: a wake of the loop (a new input) asks once more and
/// the poll then answers two. Once the admission answers `Continue` at a
/// later wake the run resumes and the poll answers nothing. RED before:
/// nothing but the runtime's log said a run was held, since when or why.
#[tokio::test]
async fn a_poll_answers_the_held_run_with_its_rounds_cause_and_reason_and_changes_nothing() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let (machine, admission, executor) =
        a_runtime_whose_resume_admission_could_not_decide(&store, &session_id, &run_id, &input)
            .await;
    let attempts = meerkat_runtime::RESUMED_RUN_ADMISSION_ATTEMPTS as usize;

    let held = polled(&machine, &session_id)
        .await
        .expect("the held run is answered");
    assert_eq!((&held.session_id, &held.run_id), (&session_id, &run_id));
    assert_eq!(
        polled_rounds(&machine, &session_id).await,
        Some((
            1,
            meerkat_runtime::ResumedRunAdmissionUndecidedCause::AnsweredUnavailable,
            "the gate cannot reach its store".to_string(),
        )),
        "one undecided round, its cause and the admission's own reason"
    );
    assert!(
        marked_for(&held) >= std::time::Duration::from_secs(4)
            && marked_for(&held) < std::time::Duration::from_mins(2),
        "the time since the registration's mark covers the round: {:?}",
        held.marked_for
    );

    assert!(!held.stop_requested, "no stop of the held run was asked");

    // 200 polls over about two seconds of real time.
    let first_rounds = polled_rounds(&machine, &session_id).await;
    let mut previous = marked_for(&held);
    for _ in 0..200 {
        let again = polled(&machine, &session_id)
            .await
            .expect("the held run is answered at every poll");
        assert_eq!(again.run_id, run_id);
        assert!(!again.stop_requested);
        assert!(
            marked_for(&again) >= previous,
            "the time since the mark never goes back"
        );
        previous = marked_for(&again);
        assert_eq!(
            polled_rounds(&machine, &session_id).await,
            first_rounds,
            "a poll moves no round, no cause and no reason"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        admission.asks(),
        attempts,
        "a poll asks nothing of the admission and wakes nothing: no new round"
    );
    assert_eq!(
        machine.resumable_run_id(&session_id).await,
        Some(run_id.clone())
    );
    assert_eq!(
        machine.resumed_run_admission_held(&session_id).await,
        Some(run_id.clone())
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        Some((InputLifecycleState::AppliedPendingConsumption, None)),
        "the run's input stays bound to it and is not ended"
    );
    assert!(executor.runs.applied().is_empty());

    // A wake asks once more: the rounds count rounds.
    let later = make_prompt("an input accepted while the run is held");
    let (outcome, _waiter) = machine
        .accept_input_with_completion(&session_id, later.clone())
        .await
        .expect("the later input is accepted");
    assert!(outcome.is_accepted());
    admission.wait_for_asks(2 * attempts).await;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while polled_rounds(&machine, &session_id)
        .await
        .is_none_or(|(rounds, _, _)| rounds < 2)
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        polled_rounds(&machine, &session_id)
            .await
            .map(|(rounds, _, _)| rounds),
        Some(2),
        "the wake's round is the second undecided round"
    );

    // The admission answers at the next wake: the run resumes, and the poll
    // answers nothing.
    admission.decide(meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision::Continue);
    let after = make_prompt("an input after the admission recovered");
    let (outcome, _waiter) = machine
        .accept_input_with_completion(&session_id, after.clone())
        .await
        .expect("the input after the recovery is accepted");
    assert!(outcome.is_accepted());
    assert_eq!(
        wait_for_applied(&executor.runs, 1).await.first(),
        Some(input.id()),
        "the held run resumes first"
    );
    wait_until_no_run_is_polled(&machine, &session_id).await;
    assert_eq!(
        polled(&machine, &session_id).await,
        None,
        "a run that resumed is answered no more"
    );
    assert!(polled_all(&machine).await.is_empty());
}

/// The existing stop of a marked run ends a run held for its admission: the
/// stop names the run a poll answered, the runtime loop settles it before it
/// asks the admission again, its input ends cancelled, nothing runs, and the
/// poll answers nothing once the settlement has committed.
#[tokio::test]
async fn a_stop_of_the_run_a_poll_names_settles_the_held_run_and_the_poll_answers_nothing() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let (machine, admission, executor) =
        a_runtime_whose_resume_admission_could_not_decide(&store, &session_id, &run_id, &input)
            .await;
    let named = polled(&machine, &session_id)
        .await
        .expect("the held run is answered")
        .run_id;
    assert_eq!(named, run_id);

    machine
        .stop_run(&session_id, &named, "the operator stops the held run")
        .await
        .expect("the stop of the held run is accepted");
    wait_until_no_run_is_polled(&machine, &session_id).await;
    assert_eq!(
        polled(&machine, &session_id).await,
        None,
        "the settled run is answered no more"
    );
    wait_for_terminal(
        &store,
        &runtime_id,
        input.id(),
        Some((
            InputLifecycleState::Abandoned,
            Some(InputTerminalOutcome::Abandoned {
                reason: meerkat_runtime::input_state::InputAbandonReason::Cancelled,
            }),
        )),
    )
    .await;
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        Some((
            InputLifecycleState::Abandoned,
            Some(InputTerminalOutcome::Abandoned {
                reason: meerkat_runtime::input_state::InputAbandonReason::Cancelled,
            }),
        )),
        "the stopped run's input ends cancelled"
    );
    assert!(
        executor.runs.applied().is_empty(),
        "nothing of the stopped run runs: {:?}",
        executor.runs.applied()
    );
    assert_eq!(
        admission.asks(),
        meerkat_runtime::RESUMED_RUN_ADMISSION_ATTEMPTS as usize,
        "the loop settles the stopped run before it asks the admission again"
    );
    assert_eq!(machine.resumed_run_admission_held(&session_id).await, None);
    assert_eq!(machine.resumable_run_id(&session_id).await, None);
}

/// The existing retained-run settle ends a run held for its admission: it
/// answers `Settled` for the run a poll named, the run's input ends
/// cancelled, nothing runs, and the poll answers nothing.
#[tokio::test]
async fn the_retained_run_settle_ends_the_held_run_and_the_poll_answers_nothing() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let (machine, _admission, executor) =
        a_runtime_whose_resume_admission_could_not_decide(&store, &session_id, &run_id, &input)
            .await;
    assert!(polled(&machine, &session_id).await.is_some());

    let settlement = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        machine.settle_retained_run(&session_id),
    )
    .await
    .expect("the settle answers")
    .expect("the settle is accepted");
    assert!(
        matches!(
            &settlement,
            meerkat_runtime::RetainedRunSettlement::Settled { run_id: settled, .. }
                if settled == &run_id
        ),
        "the settle answers settled for the held run: {settlement:?}"
    );
    assert_eq!(
        polled(&machine, &session_id).await,
        None,
        "the settled run is answered no more"
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        Some((
            InputLifecycleState::Abandoned,
            Some(InputTerminalOutcome::Abandoned {
                reason: meerkat_runtime::input_state::InputAbandonReason::Cancelled,
            }),
        )),
        "the settled run's input ends cancelled"
    );
    assert!(
        executor.runs.applied().is_empty(),
        "nothing of the settled run runs: {:?}",
        executor.runs.applied()
    );
    assert_eq!(machine.resumed_run_admission_held(&session_id).await, None);
}

/// A new registration starts the poll over: the next process marks the run
/// again, answers it with no round ended and a time since its own mark, and
/// counts its own rounds from one. The reason is the admission's own text,
/// cut at the bound a caller is promised.
#[tokio::test]
async fn a_new_registration_starts_the_poll_over_and_its_reason_is_bounded() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let (machine, _admission, _executor) =
        a_runtime_whose_resume_admission_could_not_decide(&store, &session_id, &run_id, &input)
            .await;
    let first = polled(&machine, &session_id)
        .await
        .expect("the held run is answered");
    // A crash, as in the rows above.
    let _crashed = machine;

    let restarted = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    restarted
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers again");
    let marked_again = polled(&restarted, &session_id)
        .await
        .expect("the next registration answers the run it marks");
    assert_eq!(marked_again.run_id, run_id);
    assert_eq!(
        marked_again.admission,
        meerkat_runtime::ResumedRunAdmissionState::MarkedNotHeld,
        "the next registration starts with no round"
    );
    assert!(
        marked_for(&marked_again) < marked_for(&first),
        "its time starts at its own mark: {:?} against {:?}",
        marked_again.marked_for,
        first.marked_for
    );

    let long = "the store did not answer: ".to_string() + &"x".repeat(2000);
    let registration = restarted
        .current_session_registration_witness(&session_id)
        .await
        .expect("the registration");
    restarted
        .bind_resumed_run_admission(&registration, Arc::new(UnavailableWith(long.clone())) as _)
        .await
        .expect("bind the admission");
    let executor = PublishingRuns::resuming(&store, &session_id);
    restarted
        .ensure_session_with_executor(session_id.clone(), Box::new(executor.clone()))
        .await
        .expect("attach the executor");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_mins(1);
    while polled_rounds(&restarted, &session_id).await.is_none()
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let (rounds, cause, reason) = polled_rounds(&restarted, &session_id)
        .await
        .expect("the next registration holds the run after its own round");
    assert_eq!(rounds, 1, "its rounds count from one");
    assert_eq!(
        cause,
        meerkat_runtime::ResumedRunAdmissionUndecidedCause::AnsweredUnavailable
    );
    assert_eq!(
        reason.len(),
        meerkat_runtime::RESUMED_RUN_ADMISSION_REASON_MAX_BYTES,
        "the reason is cut at the bound"
    );
    assert!(long.starts_with(&reason), "and is the admission's own text");
    assert!(executor.runs.applied().is_empty());
}

/// A resumed-run admission a row can hold: every attempt takes its answer
/// (`Unavailable` with the admission's reason until told another) and, while
/// the admission is blocked, waits for the release first. The runtime cuts a
/// blocked attempt at its attempt timeout. Counts the attempts.
struct GatedResume {
    asks: std::sync::atomic::AtomicUsize,
    entered: tokio::sync::Notify,
    blocked: tokio::sync::watch::Sender<bool>,
    answer: std::sync::Mutex<meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision>,
}

impl GatedResume {
    fn unavailable(reason: &str, blocked: bool) -> Arc<Self> {
        Arc::new(Self {
            asks: std::sync::atomic::AtomicUsize::new(0),
            entered: tokio::sync::Notify::new(),
            blocked: tokio::sync::watch::channel(blocked).0,
            answer: std::sync::Mutex::new(
                meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision::Unavailable {
                    detail: reason.to_string(),
                },
            ),
        })
    }

    fn block(&self) {
        self.blocked.send_replace(true);
    }

    fn release(&self) {
        self.blocked.send_replace(false);
    }

    fn answers(&self, answer: meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision) {
        *self.answer.lock().unwrap() = answer;
    }

    fn asks(&self) -> usize {
        self.asks.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl meerkat_runtime::resumed_run_admission::ResumedRunAdmission for GatedResume {
    async fn admit_resumed_run(
        &self,
        _request: &meerkat_runtime::resumed_run_admission::ResumedRunAdmissionRequest,
    ) -> meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision {
        self.asks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut blocked = self.blocked.subscribe();
        if *blocked.borrow() {
            self.entered.notify_one();
            let _ = blocked.wait_for(|blocked| !*blocked).await;
        }
        self.answer.lock().unwrap().clone()
    }
}

/// A new process over `store` whose registration marks the kept run
/// `run_id`, with `admission` bound and an executor attached, once a poll
/// answers the run held with a round noted: its first round ended undecided.
/// The wait is real time: up to the three attempts and two pauses of one
/// round (about 6 s for an admission that answers at once, about 30 s for
/// one that never answers).
async fn a_runtime_holding_the_kept_run_behind(
    store: &Arc<InMemoryRuntimeStore>,
    session_id: &SessionId,
    run_id: &RunId,
    admission: Arc<dyn meerkat_runtime::resumed_run_admission::ResumedRunAdmission>,
) -> (Arc<MeerkatMachine>, PublishingRuns) {
    let machine = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let executor =
        a_registration_holding_the_kept_run_behind(&machine, store, session_id, run_id, admission)
            .await;
    (machine, executor)
}

/// A registration of `session_id` in `machine` that marks the kept run
/// `run_id`, with `admission` bound and an executor attached, once a poll
/// answers the run held with a round noted (see
/// [`a_runtime_holding_the_kept_run_behind`]).
async fn a_registration_holding_the_kept_run_behind(
    machine: &Arc<MeerkatMachine>,
    store: &Arc<InMemoryRuntimeStore>,
    session_id: &SessionId,
    run_id: &RunId,
    admission: Arc<dyn meerkat_runtime::resumed_run_admission::ResumedRunAdmission>,
) -> PublishingRuns {
    machine
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers");
    assert_eq!(
        machine.resumable_run_id(session_id).await,
        Some(run_id.clone()),
        "the registration keeps the run resumable"
    );
    let registration = machine
        .current_session_registration_witness(session_id)
        .await
        .expect("the registration");
    machine
        .bind_resumed_run_admission(&registration, admission)
        .await
        .expect("bind the admission");
    let executor = PublishingRuns::resuming(store, session_id);
    machine
        .ensure_session_with_executor(session_id.clone(), Box::new(executor.clone()))
        .await
        .expect("attach the executor");
    // Three minutes: six times the longest round (about 30 s), for a slow
    // host.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_mins(3);
    while polled_rounds(machine, session_id).await.is_none()
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        polled_rounds(machine, session_id).await.is_some(),
        "the machine holds the run after its first undecided round"
    );
    executor
}

/// Wait, bounded, until a poll answers `rounds` undecided rounds.
async fn wait_for_polled_rounds(machine: &MeerkatMachine, session_id: &SessionId, rounds: u64) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while polled_rounds(machine, session_id)
        .await
        .is_none_or(|(polled, _, _)| polled < rounds)
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// The timeout branch: an admission that never answers in time. After its
/// round (three attempts of 8 s and two pauses of 3 s, about 30 s of real
/// time) the run is neither settled nor resumed: it stays marked and held,
/// its input bound and not ended, nothing runs and no `RunFailed` is
/// published, and a poll answers it with the typed cause `TimedOut`. A later
/// answer resolves it: once the admission answers `Continue`, the next wake
/// resumes the run and the poll answers nothing.
#[tokio::test]
async fn an_admission_that_times_out_leaves_the_run_held_and_polled_as_timed_out_until_it_answers()
{
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let admission = GatedResume::unavailable("never given: the admission is blocked", true);
    let (machine, executor) = a_runtime_holding_the_kept_run_behind(
        &store,
        &session_id,
        &run_id,
        Arc::clone(&admission) as _,
    )
    .await;

    let (rounds, cause, reason) = polled_rounds(&machine, &session_id)
        .await
        .expect("the held run is answered with its round");
    assert_eq!(rounds, 1);
    assert_eq!(
        cause,
        meerkat_runtime::ResumedRunAdmissionUndecidedCause::TimedOut,
        "the round ended because the admission did not answer in time"
    );
    assert!(
        reason.contains("did not answer"),
        "the reason is the runtime's own timeout sentence: {reason}"
    );
    assert_eq!(
        admission.asks(),
        meerkat_runtime::RESUMED_RUN_ADMISSION_ATTEMPTS as usize,
        "one round of attempts"
    );
    let held = polled(&machine, &session_id)
        .await
        .expect("the held run is answered");
    assert!(!held.stop_requested);
    assert_eq!(
        machine.resumable_run_id(&session_id).await,
        Some(run_id.clone()),
        "a timeout does not settle the run: it stays marked"
    );
    assert_eq!(
        machine.resumed_run_admission_held(&session_id).await,
        Some(run_id.clone()),
        "and held"
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        Some((InputLifecycleState::AppliedPendingConsumption, None)),
        "the run's input stays bound to it and is not ended"
    );
    assert!(
        executor.runs.applied().is_empty(),
        "a timeout does not resume the run: {:?}",
        executor.runs.applied()
    );
    assert!(
        executor.publications.run_failures(&run_id).is_empty(),
        "no RunFailed is published: {:?}",
        executor.publications.events()
    );

    // The admission answers now; a wake asks it again.
    admission
        .answers(meerkat_runtime::resumed_run_admission::ResumedRunAdmissionDecision::Continue);
    admission.release();
    let later = make_prompt("an input after the admission recovered");
    let (outcome, _waiter) = machine
        .accept_input_with_completion(&session_id, later.clone())
        .await
        .expect("the later input is accepted");
    assert!(outcome.is_accepted());
    assert_eq!(
        wait_for_applied(&executor.runs, 2).await,
        vec![input.id().clone(), later.id().clone()],
        "the held run resumes once, then the later input runs"
    );
    wait_until_no_run_is_polled(&machine, &session_id).await;
    assert_eq!(polled(&machine, &session_id).await, None);
}

/// A recorded stop that is not yet settled is still answered, and says so.
/// The run is held; a wake starts another ask, which the row blocks; the
/// stop of the run is recorded while that ask is in flight. Until the
/// settlement commits the poll answers the run with `stop_requested`, still
/// held, with the rounds noted before the stop, and its input is not ended.
/// When the ask ends undecided the machine refuses to hold the stopped run
/// again, the loop settles it, the poll answers nothing, the run's input
/// ends cancelled, nothing of it ran, and the input queued behind it runs.
/// Real time: about 6 s for each of the two rounds.
#[tokio::test]
async fn a_recorded_stop_is_polled_as_requested_until_its_settlement_commits() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let admission = GatedResume::unavailable("the gate cannot reach its store", false);
    let (machine, executor) = a_runtime_holding_the_kept_run_behind(
        &store,
        &session_id,
        &run_id,
        Arc::clone(&admission) as _,
    )
    .await;

    // A wake starts the second round; its first attempt is held.
    admission.block();
    let entered = admission.entered.notified();
    tokio::pin!(entered);
    entered.as_mut().enable();
    let later = make_prompt("an input accepted while the run is held");
    let (outcome, _waiter) = machine
        .accept_input_with_completion(&session_id, later.clone())
        .await
        .expect("the later input is accepted");
    assert!(outcome.is_accepted());
    tokio::time::timeout(std::time::Duration::from_secs(10), &mut entered)
        .await
        .expect("the wake asks the admission again");

    machine
        .stop_run(&session_id, &run_id, "the operator stops the held run")
        .await
        .expect("the stop of the held run is recorded");
    let pending = polled(&machine, &session_id)
        .await
        .expect("a recorded stop that is not settled is still answered");
    assert_eq!(pending.run_id, run_id);
    assert!(pending.stop_requested, "the answer says the stop was taken");
    assert_eq!(
        polled_rounds(&machine, &session_id)
            .await
            .map(|(rounds, _, _)| rounds),
        Some(1),
        "the machine still holds the run, with the round noted before the stop"
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        Some((InputLifecycleState::AppliedPendingConsumption, None)),
        "the stopped run's input is not ended before the settlement"
    );

    // The ask ends undecided: the machine refuses the hold of a stopped run
    // and the loop settles it.
    admission.release();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    while let Some(still) = polled(&machine, &session_id).await {
        assert!(still.stop_requested);
        let meerkat_runtime::ResumedRunAdmissionState::Held(held) = &still.admission else {
            panic!("the stopped run reads held until its settlement commits: {still:?}");
        };
        assert_eq!(
            held.undecided.as_ref().map(|undecided| undecided.rounds),
            Some(1),
            "the refused hold of the stopped run notes no round and forgets none"
        );
        assert!(
            tokio::time::Instant::now() < deadline,
            "the stopped run is settled"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    wait_for_terminal(
        &store,
        &runtime_id,
        input.id(),
        Some((
            InputLifecycleState::Abandoned,
            Some(InputTerminalOutcome::Abandoned {
                reason: meerkat_runtime::input_state::InputAbandonReason::Cancelled,
            }),
        )),
    )
    .await;
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        Some((
            InputLifecycleState::Abandoned,
            Some(InputTerminalOutcome::Abandoned {
                reason: meerkat_runtime::input_state::InputAbandonReason::Cancelled,
            }),
        )),
        "the settled run's input ends cancelled"
    );
    assert_eq!(
        wait_for_applied(&executor.runs, 1).await,
        vec![later.id().clone()],
        "nothing of the stopped run runs, and the input queued behind it runs"
    );
    assert_eq!(polled(&machine, &session_id).await, None);
}

/// No drift between registrations. One registration holds the run for two
/// rounds with its own reason, and a third ask of it is held in flight.
/// Then the session is registered again over the same store (a second
/// machine in this process), whose admission answers unavailable with
/// another reason. The first registration's ask is released and ends
/// undecided: its own note counts three rounds. The second registration
/// answers its own: one round, its own reason, and times that do not reach
/// back before it stood. Real time: about 6 s for each round.
///
/// The later registration is a second machine over the same store, as a
/// restart is staged in this file: an unregister waits for the session's
/// runtime loop to end, so the row cannot hold an earlier loop's ask in
/// flight under a later registration inside one machine. What keeps a
/// registration's note its own inside one machine is that the loop writes
/// it through its own driver; the driver rows pin that
/// (`a_second_run_held_in_one_registration_starts_its_rounds_over`,
/// `a_recycle_keeps_the_held_runs_note_and_the_time_since_its_mark`), and
/// `two_held_sessions_of_one_machine_are_each_polled_with_their_own_rounds`
/// pins that one machine keeps no note across sessions.
#[tokio::test]
async fn an_earlier_registrations_rounds_never_show_under_a_later_registration() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, _input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let first_reason = "the first registration's store is unreachable";
    let first_admission = GatedResume::unavailable(first_reason, false);
    let (first, _first_executor) = a_runtime_holding_the_kept_run_behind(
        &store,
        &session_id,
        &run_id,
        Arc::clone(&first_admission) as _,
    )
    .await;
    let (outcome, _waiter) = first
        .accept_input_with_completion(&session_id, make_prompt("a wake for the second round"))
        .await
        .expect("the input is accepted");
    assert!(outcome.is_accepted());
    wait_for_polled_rounds(&first, &session_id, 2).await;
    assert_eq!(
        polled_rounds(&first, &session_id)
            .await
            .map(|(rounds, _, reason)| (rounds, reason)),
        Some((2, first_reason.to_string())),
        "the first registration holds the run for two rounds"
    );

    // The first registration's third ask is held in flight.
    first_admission.block();
    let entered = first_admission.entered.notified();
    tokio::pin!(entered);
    entered.as_mut().enable();
    let (outcome, _waiter) = first
        .accept_input_with_completion(&session_id, make_prompt("a wake for the third round"))
        .await
        .expect("the input is accepted");
    assert!(outcome.is_accepted());
    tokio::time::timeout(std::time::Duration::from_secs(10), &mut entered)
        .await
        .expect("the wake asks the first registration's admission again");

    // The session is registered again while that ask is blocked.
    let replaced_at = std::time::Instant::now();
    let second_reason = "the second registration's store is unreachable";
    let (second, _second_executor) = a_runtime_holding_the_kept_run_behind(
        &store,
        &session_id,
        &run_id,
        Arc::new(UnavailableWith(second_reason.to_string())) as _,
    )
    .await;

    // The first registration's ask ends undecided and it notes its round.
    first_admission.release();
    wait_for_polled_rounds(&first, &session_id, 3).await;
    assert_eq!(
        polled_rounds(&first, &session_id)
            .await
            .map(|(rounds, _, reason)| (rounds, reason)),
        Some((3, first_reason.to_string())),
        "the first registration counts its own third round"
    );

    let since_replaced = replaced_at.elapsed();
    let answered = polled(&second, &session_id)
        .await
        .expect("the second registration answers the run it holds");
    assert_eq!(answered.run_id, run_id);
    assert!(
        marked_for(&answered) <= since_replaced,
        "its time since the mark does not reach back before it stood: {:?} against {:?}",
        answered.marked_for,
        since_replaced
    );
    let meerkat_runtime::ResumedRunAdmissionState::Held(held) = answered.admission else {
        panic!("the second registration holds the run");
    };
    let undecided = held.undecided.expect("its own round is noted");
    assert_eq!(
        (undecided.rounds, undecided.reason.as_str()),
        (1, second_reason),
        "its rounds and its reason are its own, not the first registration's"
    );
    assert!(
        undecided.undecided_for <= since_replaced,
        "its undecided time does not reach back before it stood"
    );
}

/// A settlement whose write fails is never polled as nothing, and the
/// registration that replaces it starts the poll over inside one machine.
///
/// The run is held for two rounds, and an input is accepted behind it. The
/// retained-run settle is asked while the store fails its next lifecycle
/// write: the settlement does not commit, the call answers the
/// registration's reload refusal, and the registration needs a durability
/// reload. Until the reload a poll of the session, and the poll of every
/// session, answer `NotReadableNow` naming the session (asserted here on
/// purpose: a registration that needs a reload is not read, and it is not
/// answered as no run either); the run's input keeps no terminal and nothing
/// runs. The reload discards the registration and the session registers
/// again in the same machine, with another admission: the poll answers the
/// same run, its stop not asked (the stop the failed settlement recorded
/// went with its registration), held with one round and the second
/// admission's reason, its times not reaching back before the reload. A
/// settle then commits: the poll answers nothing, the run's input holds one
/// finalized terminal, cancelled, and the input accepted behind the run runs
/// once. Real time: about 6 s for each round.
#[tokio::test]
async fn a_held_runs_settlement_whose_write_fails_is_polled_as_not_readable_until_the_reload_starts_over()
 {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let first_reason = "the first registration's gate cannot reach its store";
    let (machine, first_executor) = a_runtime_holding_the_kept_run_behind(
        &store,
        &session_id,
        &run_id,
        GatedResume::unavailable(first_reason, false) as _,
    )
    .await;
    let later = make_prompt("an input accepted while the run is held");
    let (outcome, _waiter) = machine
        .accept_input_with_completion(&session_id, later.clone())
        .await
        .expect("the later input is accepted");
    assert!(outcome.is_accepted());
    wait_for_polled_rounds(&machine, &session_id, 2).await;
    assert_eq!(
        polled_rounds(&machine, &session_id)
            .await
            .map(|(rounds, _, reason)| (rounds, reason)),
        Some((2, first_reason.to_string())),
        "the first registration holds the run for two rounds"
    );

    // The runtime loop's write of the settlement fails.
    store.fail_next_machine_lifecycle_commit();
    let refused = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        machine.settle_retained_run(&session_id),
    )
    .await
    .expect("the settle answers once its settlement ended");
    assert!(
        matches!(
            refused,
            Err(meerkat_runtime::RuntimeDriverError::RecoveryRepairBlocked { .. })
        ),
        "a settlement that did not commit answers the reload refusal, not {refused:?}"
    );
    assert!(
        machine
            .durability_reload_required(&session_id)
            .await
            .is_some(),
        "the registration needs a durability reload"
    );
    let read = machine.pending_resumed_run(&session_id).await;
    assert!(
        matches!(
            &read,
            Some(meerkat_runtime::PendingResumedRunRead::NotReadableNow { session_id: named, .. })
                if named == &session_id
        ),
        "a registration that needs a reload is polled as not readable now, never as no run: \
         {read:?}"
    );
    let all = machine.pending_resumed_runs().await;
    assert!(
        matches!(
            all.as_slice(),
            [meerkat_runtime::PendingResumedRunRead::NotReadableNow { session_id: named, .. }]
                if named == &session_id
        ),
        "the poll of every session lists it the same way: {all:?}"
    );
    assert!(
        matches!(
            stored_terminal(&store, &runtime_id, input.id()).await,
            Some((_, None))
        ),
        "the run's input keeps no terminal"
    );
    assert!(first_executor.runs.applied().is_empty(), "nothing runs");

    // The reload: the degraded registration is discarded, and the session
    // registers again in the same machine, with another admission.
    let replaced = std::time::Instant::now();
    let witness = machine
        .current_session_registration_witness(&session_id)
        .await
        .expect("the degraded registration");
    machine
        .recover_or_discard_reload_required_registration_if_current(&witness)
        .await
        .expect("the reload discards the degraded registration");
    let second_reason = "the second registration's gate cannot reach its store";
    let executor = a_registration_holding_the_kept_run_behind(
        &machine,
        &store,
        &session_id,
        &run_id,
        GatedResume::unavailable(second_reason, false) as _,
    )
    .await;
    let again = polled(&machine, &session_id)
        .await
        .expect("the registration after the reload answers the run");
    let since_replaced = replaced.elapsed();
    assert_eq!(again.run_id, run_id, "the same run, under its original id");
    assert!(
        !again.stop_requested,
        "the stop the failed settlement recorded went with its registration"
    );
    let meerkat_runtime::ResumedRunAdmissionState::Held(held) = &again.admission else {
        panic!("the registration after the reload holds the run: {again:?}");
    };
    let undecided = held
        .undecided
        .as_ref()
        .expect("the registration after the reload noted its own round");
    assert_eq!(
        (undecided.rounds, undecided.reason.as_str()),
        (1, second_reason),
        "its rounds and its reason start over: they are not the discarded registration's"
    );
    assert!(
        marked_for(&again) <= since_replaced && undecided.undecided_for <= since_replaced,
        "its times do not reach back before the reload: {again:?}"
    );

    let settled = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        machine.settle_retained_run(&session_id),
    )
    .await
    .expect("the settle after the reload answers")
    .expect("the settle after the reload is accepted");
    assert!(
        matches!(
            &settled,
            meerkat_runtime::RetainedRunSettlement::Settled { run_id: settled_run, .. }
                if settled_run == &run_id
        ),
        "after the reload the held run is settled: {settled:?}"
    );
    wait_until_no_run_is_polled(&machine, &session_id).await;
    assert_eq!(
        polled(&machine, &session_id).await,
        None,
        "the settled run is answered no more"
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        SETTLED_ROW,
        "the run's input ends cancelled"
    );
    // The terminal is committed; its receipt is finalized a moment later.
    let receipt_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let receipt = loop {
        let read = machine
            .input_terminal_receipt(
                &session_id,
                meerkat_runtime::terminal_status::InteractionSelector::InputId(input.id().clone()),
            )
            .await
            .expect("the input's receipt reads")
            .expect("the input has a receipt");
        if read.report.is_resolved() || tokio::time::Instant::now() >= receipt_deadline {
            break read;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    let meerkat_runtime::terminal_status::InputTerminalReceiptRead::Finalized(receipt) =
        receipt.report
    else {
        panic!(
            "the run's input holds one finalized terminal, not {:?}",
            receipt.report
        );
    };
    assert_eq!(
        receipt.terminal(),
        &InputTerminalOutcome::Abandoned {
            reason: meerkat_runtime::input_state::InputAbandonReason::Cancelled,
        }
    );
    assert_eq!(
        wait_for_applied(&executor.runs, 1).await,
        vec![later.id().clone()],
        "the input accepted behind the run runs once, under the registration after the reload"
    );
    assert!(
        first_executor.runs.applied().is_empty(),
        "nothing ran under the discarded registration"
    );
}

/// One machine, two sessions, each with a run a restart left open and its
/// own admission: each session's poll answers its own run with its own
/// rounds and reason, a round asked of one session moves only that
/// session's count, and the poll of every session lists both, in session id
/// order. Real time: about 6 s for each round.
#[tokio::test]
async fn two_held_sessions_of_one_machine_are_each_polled_with_their_own_rounds() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (first_session, first_run, _first_input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let (second_session, second_run, _second_input) =
        a_kept_run(&store, InputLifecycleState::AppliedPendingConsumption).await;
    let first_reason = "the first session's store is unreachable";
    let second_reason = "the second session's store is unreachable";
    let machine = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    for (session_id, run_id, reason) in [
        (&first_session, &first_run, first_reason),
        (&second_session, &second_run, second_reason),
    ] {
        machine
            .register_session(session_id.clone())
            .await
            .expect("the session's runtime registers");
        assert_eq!(
            machine.resumable_run_id(session_id).await,
            Some(run_id.clone()),
            "the registration keeps the run resumable"
        );
        let registration = machine
            .current_session_registration_witness(session_id)
            .await
            .expect("the registration");
        machine
            .bind_resumed_run_admission(
                &registration,
                Arc::new(UnavailableWith(reason.to_string())) as _,
            )
            .await
            .expect("bind the admission");
        machine
            .ensure_session_with_executor(
                session_id.clone(),
                Box::new(PublishingRuns::resuming(&store, session_id)),
            )
            .await
            .expect("attach the executor");
    }
    wait_for_polled_rounds(&machine, &first_session, 1).await;
    wait_for_polled_rounds(&machine, &second_session, 1).await;

    // One more round of the first session only.
    let (outcome, _waiter) = machine
        .accept_input_with_completion(&first_session, make_prompt("a wake of the first session"))
        .await
        .expect("the input is accepted");
    assert!(outcome.is_accepted());
    wait_for_polled_rounds(&machine, &first_session, 2).await;

    let cause = meerkat_runtime::ResumedRunAdmissionUndecidedCause::AnsweredUnavailable;
    assert_eq!(
        polled_rounds(&machine, &first_session).await,
        Some((2, cause, first_reason.to_string())),
        "the first session's own rounds and reason"
    );
    assert_eq!(
        polled_rounds(&machine, &second_session).await,
        Some((1, cause, second_reason.to_string())),
        "the second session's own rounds and reason, unmoved by the first session's round"
    );

    let mut expected = vec![
        (first_session.clone(), first_run.clone(), 2, first_reason),
        (second_session.clone(), second_run.clone(), 1, second_reason),
    ];
    expected.sort_by_key(|(session_id, _, _, _)| session_id.to_string());
    let listed: Vec<_> = polled_all(&machine)
        .await
        .into_iter()
        .map(|run| {
            let meerkat_runtime::ResumedRunAdmissionState::Held(held) = run.admission else {
                panic!("each session's run reads held");
            };
            let undecided = held.undecided.expect("each session's rounds are noted");
            (
                run.session_id,
                run.run_id,
                undecided.rounds,
                undecided.reason,
            )
        })
        .collect();
    assert_eq!(
        listed,
        expected
            .into_iter()
            .map(|(session_id, run_id, rounds, reason)| {
                (session_id, run_id, rounds, reason.to_string())
            })
            .collect::<Vec<_>>(),
        "the poll of every session lists both, in session id order, each with its own"
    );
}

// ---------------------------------------------------------------------------
// A kept input's requeue age counts from the stop that kept it.
// ---------------------------------------------------------------------------

/// What a host's graceful stop, `stopped_ago` before now, leaves of a prompt
/// queued behind the running turn that the runtime admitted
/// `admitted_before_the_stop` before that stop: the prompt's row queued in the
/// queue lane with its payload, marked with the stop's time and the max age a
/// graceful shutdown requeues with when its host names none
/// (`UnregisterQueuedInputs::DEFAULT_MAX_AGE`, 15 minutes). Returns the
/// session and the prompt.
async fn a_prompt_a_graceful_stop_kept(
    store: &InMemoryRuntimeStore,
    admitted_before_the_stop: chrono::Duration,
    stopped_ago: chrono::Duration,
) -> (SessionId, Input) {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_runtime::store::PreparedRuntimeSessionCommit;

    let committed = meerkat_core::Session::new();
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed)).unwrap(),
            ),
        )
        .await
        .unwrap();
    let stopped_at = Utc::now() - stopped_ago;
    let admitted_at = stopped_at - admitted_before_the_stop;
    let prompt = make_prompt_admitted_at("the prompt the stop kept", admitted_at);
    let mut row = queued_state(&prompt, None, meerkat_core::types::HandlingMode::Queue);
    row.state.created_at = admitted_at;
    row.state.stop_requeue = Some(meerkat_runtime::input_state::StopRequeueMark {
        stopped_at,
        max_age_ms: u64::try_from(
            meerkat_runtime::UnregisterQueuedInputs::DEFAULT_MAX_AGE.as_millis(),
        )
        .unwrap(),
    });
    store
        .persist_input_state(&runtime_id, &persistable(row))
        .await
        .unwrap();
    (session_id, prompt)
}

/// The next start over `store`: the session's runtime registers and an
/// executor that completes every run attaches.
async fn the_start_after_the_stop(
    store: &Arc<InMemoryRuntimeStore>,
    session_id: &SessionId,
) -> (Arc<MeerkatMachine>, RecordedRuns) {
    let machine = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    machine
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers");
    let runs = RecordedRuns::default();
    machine
        .ensure_session_with_executor(session_id.clone(), Box::new(runs.clone()))
        .await
        .expect("attach the executor");
    (machine, runs)
}

/// [`stored_terminal`] once the row is terminal, or as it stands after ten
/// seconds.
async fn settled_terminal(
    store: &InMemoryRuntimeStore,
    runtime_id: &LogicalRuntimeId,
    input_id: &InputId,
) -> Option<(InputLifecycleState, Option<InputTerminalOutcome>)> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let terminal = stored_terminal(store, runtime_id, input_id).await;
        if terminal
            .as_ref()
            .is_some_and(|(_, outcome)| outcome.is_some())
            || tokio::time::Instant::now() >= deadline
        {
            return terminal;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// A prompt the runtime admitted 20 minutes before a host's graceful stop,
/// which kept it queued with the default 15-minute max age, runs at the start
/// 3 minutes after that stop: its requeue age counts from the stop that kept
/// it, not from its admission. The executor runs it once and its row is
/// consumed. RED before: the start measured the age from the prompt's
/// admission, 23 minutes back, ended it `RequeueExpired` before serving, and
/// nothing ran it.
#[tokio::test]
async fn a_prompt_admitted_long_before_its_stop_runs_at_a_start_inside_the_stops_max_age() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, prompt) = a_prompt_a_graceful_stop_kept(
        &store,
        chrono::Duration::minutes(20),
        chrono::Duration::minutes(3),
    )
    .await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);

    let (_machine, runs) = the_start_after_the_stop(&store, &session_id).await;

    assert_eq!(
        settled_terminal(&store, &runtime_id, prompt.id()).await,
        CONSUMED_ROW,
        "the start runs the prompt a stop kept 3 minutes ago, though it was admitted 23 \
         minutes ago"
    );
    assert_eq!(
        runs.applied(),
        vec![prompt.id().clone()],
        "the prompt runs once"
    );
}

/// The guard beside
/// [`a_prompt_admitted_long_before_its_stop_runs_at_a_start_inside_the_stops_max_age`]:
/// a prompt a graceful stop kept 16 minutes before the start, longer than the
/// stop's 15-minute max age, still ends `RequeueExpired` before the runtime
/// serves, and nothing runs it. It was admitted a minute before that stop.
/// Passes with the age counted from the input's admission and from the stop.
#[tokio::test]
async fn a_prompt_kept_longer_than_its_stops_max_age_ends_requeue_expired_at_the_start() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, prompt) = a_prompt_a_graceful_stop_kept(
        &store,
        chrono::Duration::minutes(1),
        chrono::Duration::minutes(16),
    )
    .await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);

    let (_machine, runs) = the_start_after_the_stop(&store, &session_id).await;

    assert_eq!(
        settled_terminal(&store, &runtime_id, prompt.id()).await,
        Some((
            InputLifecycleState::Abandoned,
            Some(InputTerminalOutcome::Abandoned {
                reason: meerkat_runtime::input_state::InputAbandonReason::RequeueExpired,
            }),
        )),
        "the start ends the prompt a stop kept 16 minutes ago as expired"
    );
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(
        runs.applied().is_empty(),
        "nothing runs the expired prompt: {:?}",
        runs.applied()
    );
}

// ---------------------------------------------------------------------------
// A host's settle of the run a session retained
// ---------------------------------------------------------------------------

/// The committed terminal of an input a host's settle ended.
const SETTLED_ROW: Option<(InputLifecycleState, Option<InputTerminalOutcome>)> = Some((
    InputLifecycleState::Abandoned,
    Some(InputTerminalOutcome::Abandoned {
        reason: meerkat_runtime::input_state::InputAbandonReason::Cancelled,
    }),
));

/// A runtime registered from `store` with `run_id` kept resumable, its run
/// starts held by the host's recovery hold (staged before the registration,
/// as a host's Recover flow stages it before its boot), and an executor
/// attached whose runtime loop has parked on the hold.
async fn a_runtime_held_for_recovery(
    store: &Arc<InMemoryRuntimeStore>,
    session_id: &SessionId,
    run_id: &RunId,
) -> (Arc<MeerkatMachine>, PublishingRuns) {
    let machine = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    machine.stage_registration_run_start_hold_only(
        session_id,
        meerkat_runtime::RunStartHoldReason::HostRecovery,
    );
    let executor = a_registration_held_for_recovery(&machine, session_id, run_id).await;
    (machine, executor)
}

/// Register `session_id` on `machine`, whose host staged its recovery hold,
/// with `run_id` kept resumable, and attach an executor whose runtime loop
/// parks on the hold.
async fn a_registration_held_for_recovery(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    run_id: &RunId,
) -> PublishingRuns {
    machine
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers");
    assert_eq!(
        machine.resumable_run_id(session_id).await,
        Some(run_id.clone()),
        "the registration keeps the run resumable"
    );
    machine
        .prepare_bindings(session_id.clone())
        .await
        .expect("bind the runtime placement");
    let mut parks = machine.run_start_held_parks();
    let parked_before = *parks.borrow();
    let executor = PublishingRuns::new();
    machine
        .ensure_session_with_executor(session_id.clone(), Box::new(executor.clone()))
        .await
        .expect("attach the executor");
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        parks.wait_for(|parks| *parks > parked_before),
    )
    .await
    .expect("the runtime loop parks on the host's hold")
    .expect("the park counter stays open");
    executor
}

/// A host that holds a session's run starts for its recovery settles the
/// run a restart left open without resuming it: the machine accepts the
/// settle of the run the registration kept, the runtime loop settles it, and
/// the call answers once the run's input has ended. The input ends
/// `Abandoned { Cancelled }`, the run ends once on the session's stream as
/// cancelled, its provisional tail is closed, nothing runs, and releasing
/// the hold afterwards runs nothing either. RED before: no host verb
/// settled a kept run, so the host stopped it with the run-level verbs and
/// a hold another owner could release.
#[tokio::test]
async fn a_host_settle_ends_a_held_kept_run_without_running_it() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) = a_kept_run(&store, InputLifecycleState::Staged).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let (machine, executor) = a_runtime_held_for_recovery(&store, &session_id, &run_id).await;

    let settled = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        machine.settle_retained_run(&session_id),
    )
    .await
    .expect("the settle answers once the run's input has ended")
    .expect("the settle is accepted");
    let meerkat_runtime::RetainedRunSettlement::Settled {
        run_id: settled_run,
        inputs,
    } = settled
    else {
        panic!("the kept run is settled, not {settled:?}");
    };
    assert_eq!(settled_run, run_id, "the settle names the kept run");
    assert_eq!(inputs.len(), 1, "the kept run's one input: {inputs:?}");
    assert_eq!(&inputs[0].input_id, input.id());
    assert_eq!(
        inputs[0].terminal,
        InputTerminalOutcome::Abandoned {
            reason: meerkat_runtime::input_state::InputAbandonReason::Cancelled,
        },
        "the receipt carries the input's committed terminal"
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        SETTLED_ROW,
        "the run's input ends cancelled"
    );
    assert_eq!(machine.resumable_run_id(&session_id).await, None);
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .expect("read the provisional tail")
            .is_none(),
        "the kept run's provisional tail is closed"
    );
    executor.publications.wait_for(1).await;
    assert_eq!(
        executor.publications.run_failures(&run_id),
        vec![settled_run_report(
            meerkat_core::lifecycle::SettledRunCause::Cancelled
        )],
        "the run ends once on the session's stream, as cancelled"
    );

    machine
        .release_run_starts(
            &session_id,
            meerkat_runtime::RunStartHoldReason::HostRecovery,
        )
        .await
        .expect("the host releases its hold");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(
        executor.runs.applied().is_empty(),
        "nothing of the settled run runs, before or after the release: {:?}",
        executor.runs.applied()
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        SETTLED_ROW,
        "nothing ends the input a second time"
    );
}

/// What is read of a recycle asked for beside a kept run, and again once the
/// run was settled.
#[derive(Debug, PartialEq, Eq)]
struct RecycleAroundTheSettle {
    /// Whether the recycle beside the kept run was refused with a text that
    /// names the cause and the run.
    refused_naming_the_run: bool,
    /// Whether the settle answered that it settled the kept run.
    settled_the_kept_run: bool,
    /// The run the registration keeps resumable after the settle.
    marked_run: Option<RunId>,
    /// The inputs the recycle asked for after the settle carried over, when
    /// it was taken.
    carried_over: Option<usize>,
    /// How the kept run's input ended.
    input: Option<(InputLifecycleState, Option<InputTerminalOutcome>)>,
    /// Whether the executor was asked to run nothing.
    nothing_ran: bool,
}

/// A recycle asked for beside a kept run is refused, and its text names the
/// run and three ways on; this row takes the settle. Once the host's settle
/// has ended the kept run, the recycle asked for again is taken. The run's
/// input ended with the settle (`Abandoned { Cancelled }`), so the recycle
/// carries nothing over and nothing of the run runs.
#[tokio::test]
async fn a_recycle_refused_beside_a_kept_run_is_taken_once_the_run_is_settled() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) = a_kept_run(&store, InputLifecycleState::Staged).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let (machine, executor) = a_runtime_held_for_recovery(&store, &session_id, &run_id).await;

    let beside_the_kept_run =
        meerkat_runtime::RuntimeControlPlane::recycle(machine.as_ref(), &runtime_id).await;
    let refused_naming_the_run = match &beside_the_kept_run {
        Err(meerkat_runtime::RuntimeControlPlaneError::Internal(text)) => {
            text.contains("is marked resumable") && text.contains(&run_id.to_string())
        }
        _ => false,
    };
    let settled = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        machine.settle_retained_run(&session_id),
    )
    .await
    .expect("the settle answers once the run's input has ended")
    .expect("the settle is accepted");
    let settled_the_kept_run = matches!(
        &settled,
        meerkat_runtime::RetainedRunSettlement::Settled { run_id: settled_run, .. }
            if *settled_run == run_id
    );
    let marked_run = machine.resumable_run_id(&session_id).await;
    let after_the_settle =
        meerkat_runtime::RuntimeControlPlane::recycle(machine.as_ref(), &runtime_id).await;
    assert_eq!(
        RecycleAroundTheSettle {
            refused_naming_the_run,
            settled_the_kept_run,
            marked_run,
            carried_over: after_the_settle
                .as_ref()
                .ok()
                .map(|report| report.inputs_transferred),
            input: stored_terminal(&store, &runtime_id, input.id()).await,
            nothing_ran: executor.runs.applied().is_empty(),
        },
        RecycleAroundTheSettle {
            refused_naming_the_run: true,
            settled_the_kept_run: true,
            marked_run: None,
            carried_over: Some(0),
            input: SETTLED_ROW,
            nothing_ran: true,
        },
        "the recycle is refused beside the kept run and taken once the run is settled (beside \
         the run it answered {beside_the_kept_run:?}, after the settle {after_the_settle:?}, and \
         the settle answered {settled:?})"
    );
}

/// A host's settle while a run is current (the kept run resumed: nothing
/// held the session) is refused as busy, names the current run and stops
/// nothing: the run goes on to its end, and its input does not end as a
/// settled one. RED before: no such verb.
#[tokio::test]
async fn a_host_settle_while_a_run_is_current_is_busy_and_stops_nothing() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) = a_kept_run(&store, InputLifecycleState::Staged).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let machine = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    machine
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers");
    let executor = HeldRuns::new();
    machine
        .ensure_session_with_executor(session_id.clone(), Box::new(executor.clone()))
        .await
        .expect("attach the executor");
    executor.wait_entered().await;

    let busy = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        machine.settle_retained_run(&session_id),
    )
    .await
    .expect("the settle answers at once")
    .expect("the settle is decided");
    assert_eq!(
        busy,
        meerkat_runtime::RetainedRunSettlement::Busy {
            current_run_id: Some(run_id.clone()),
        },
        "a resumed run is current: the settle is refused as busy"
    );

    executor.release();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while executor.applied().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the released run is applied"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(executor.applied(), vec![input.id().clone()]);
    assert_ne!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        SETTLED_ROW,
        "the refused settle stopped nothing: the run's input is not settled"
    );
}

/// A host's settle of a session that kept no run, and whose loop runs
/// nothing, answers that nothing is retained and changes nothing. RED
/// before: no such verb.
#[tokio::test]
async fn a_host_settle_with_no_kept_run_answers_not_retained() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let session_id = SessionId::new();
    let machine = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    machine
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers");
    let runs = RecordedRuns::default();
    machine
        .ensure_session_with_executor(session_id.clone(), Box::new(runs.clone()))
        .await
        .expect("attach the executor");

    let answer = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        machine.settle_retained_run(&session_id),
    )
    .await
    .expect("the settle answers at once")
    .expect("the settle is decided");
    assert_eq!(
        answer,
        meerkat_runtime::RetainedRunSettlement::NotRetained,
        "nothing is retained"
    );
    assert!(runs.applied().is_empty());
}

/// A host's settle is idempotent per run. Two settles of the same kept run
/// that arrive while its settlement is pending (no executor is attached
/// yet, so the runtime loop has not settled it) both join that settlement
/// and both answer it settled once the loop has run; the input ends once,
/// cancelled. A third settle, a retry after a lost reply, answers that
/// nothing is retained. Settled proves committed cancellation, while the
/// receipt stays pending until the loop drains its terminal completion.
/// Even observing RunFailed does not prove that later finalization: hold
/// its publisher after recording the event, then wait for the receipt only
/// after letting the loop continue. Nothing runs at either boundary.
#[tokio::test]
async fn a_repeated_host_settle_joins_the_pending_settlement() {
    use meerkat_runtime::terminal_status::{
        InputTerminalReceiptRead, InputTerminalReceiptWait, InteractionSelector,
    };

    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) = a_kept_run(&store, InputLifecycleState::Staged).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let machine = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    machine.stage_registration_run_start_hold_only(
        &session_id,
        meerkat_runtime::RunStartHoldReason::HostRecovery,
    );
    machine
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers");
    machine
        .prepare_bindings(session_id.clone())
        .await
        .expect("bind the runtime placement");

    // Poll each request before attaching the loop. Neither is polled again
    // until RunFailed proves the retained mark is gone, so both Settled
    // answers below prove these polls accepted and joined the settlement.
    // Ignore cooperative budget only for the controlled polls: Pending must
    // mean the semantic wait, not a forced yield before accepting the request.
    let mut first = Box::pin(machine.settle_retained_run(&session_id));
    let mut second = Box::pin(machine.settle_retained_run(&session_id));
    assert!(
        futures::poll!(tokio::task::unconstrained(first.as_mut())).is_pending()
            && futures::poll!(tokio::task::unconstrained(second.as_mut())).is_pending(),
        "with no runtime loop yet, both settles wait for the run's settlement"
    );

    let executor = PublishingRuns::new();
    let release_publication = executor
        .publications
        .hold_next_recorded_run_terminal(run_id.clone());
    machine
        .ensure_session_with_executor(session_id.clone(), Box::new(executor.clone()))
        .await
        .expect("attach the executor");
    executor.publications.wait_for(1).await;
    assert_eq!(
        executor.publications.run_failures(&run_id).len(),
        1,
        "the run is settled once"
    );
    for (label, settle) in [("first", first), ("second", second)] {
        let settled = tokio::time::timeout(std::time::Duration::from_secs(10), settle)
            .await
            .unwrap_or_else(|_| panic!("the {label} settle answers once the loop settled the run"))
            .expect("the settle is accepted");
        assert!(
            matches!(
                &settled,
                meerkat_runtime::RetainedRunSettlement::Settled { run_id: settled_run, inputs }
                    if settled_run == &run_id
                        && inputs.len() == 1
                        && inputs[0].input_id == *input.id()
                        && inputs[0].terminal == InputTerminalOutcome::Abandoned {
                            reason: meerkat_runtime::input_state::InputAbandonReason::Cancelled,
                        }
            ),
            "the {label} settle answers the kept run settled: {settled:?}"
        );
    }

    let retry = machine
        .settle_retained_run(&session_id)
        .await
        .expect("the retry is decided");
    assert_eq!(
        retry,
        meerkat_runtime::RetainedRunSettlement::NotRetained,
        "a retry after the settle finds nothing retained"
    );
    let read = machine
        .input_terminal_receipt(
            &session_id,
            InteractionSelector::InputId(input.id().clone()),
        )
        .await
        .expect("the input's receipt reads")
        .expect("the input has a receipt");
    assert!(
        matches!(
            &read.report,
            InputTerminalReceiptRead::Pending {
                input_id,
                phase: InputLifecycleState::Abandoned,
                terminal: Some(InputTerminalOutcome::Abandoned {
                    reason: meerkat_runtime::input_state::InputAbandonReason::Cancelled,
                }),
                last_run_id: Some(receipt_run),
                attempt_count: 1,
            } if input_id == input.id() && receipt_run == &run_id
        ),
        "settlement committed, but RunFailed publication precedes receipt finalization: {read:?}"
    );
    let mut receipt_wait = Box::pin(machine.wait_input_terminal_receipt(&session_id, input.id()));
    assert!(
        futures::poll!(tokio::task::unconstrained(receipt_wait.as_mut())).is_pending(),
        "the receipt wait must not mistake committed cancellation for finalization"
    );
    release_publication
        .send(())
        .expect("the loop is waiting in the recorded RunFailed callback");
    let read = tokio::time::timeout(std::time::Duration::from_secs(10), receipt_wait)
        .await
        .expect("the input's receipt finalizes once the loop can drain it")
        .expect("the receipt wait succeeds")
        .expect("the input has a receipt");
    let InputTerminalReceiptWait::Resolved(read) = read else {
        panic!("the registered input's receipt resolves, not {read:?}");
    };
    let InputTerminalReceiptRead::Finalized(receipt) = read.report else {
        panic!(
            "the settled input's receipt is finalized, not {:?}",
            read.report
        );
    };
    assert_eq!(
        receipt.terminal(),
        &InputTerminalOutcome::Abandoned {
            reason: meerkat_runtime::input_state::InputAbandonReason::Cancelled,
        },
        "the retry's proof: the run's input ended cancelled"
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        SETTLED_ROW
    );
    assert!(
        executor.runs.applied().is_empty(),
        "nothing ran: {:?}",
        executor.runs.applied()
    );
}

/// The host's recovery hold is the host's alone: releasing every other
/// reason (a mob Resume's `MobStop`, a host's `ToolsNotPublished`, the mob's
/// own `HostPreparation`) leaves the session held and its kept run parked,
/// and only the host's own release lets the run resume. RED before: no
/// reason was the host's alone, so a tools release by the mob or by Meta
/// released a host that held a member for its recovery.
#[tokio::test]
async fn a_host_recovery_hold_is_released_only_by_its_own_reason() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) = a_kept_run(&store, InputLifecycleState::Staged).await;
    let (machine, executor) = a_runtime_held_for_recovery(&store, &session_id, &run_id).await;

    for other in [
        meerkat_runtime::RunStartHoldReason::ToolsNotPublished,
        meerkat_runtime::RunStartHoldReason::MobStop,
        meerkat_runtime::RunStartHoldReason::HostPreparation,
    ] {
        machine
            .release_run_starts(&session_id, other)
            .await
            .unwrap_or_else(|error| panic!("releasing {other:?} answers: {error}"));
        assert_eq!(
            machine.run_starts_held_for_test(&session_id).await,
            Some(true),
            "releasing {other:?} leaves the host's recovery hold standing"
        );
        assert!(
            machine.registration_run_start_hold_staged(
                &session_id,
                meerkat_runtime::RunStartHoldReason::HostRecovery
            ),
            "releasing {other:?} leaves the host's recovery hold staged"
        );
    }
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(
        executor.runs.applied().is_empty(),
        "the kept run stays parked while the host holds it: {:?}",
        executor.runs.applied()
    );

    machine
        .release_run_starts(
            &session_id,
            meerkat_runtime::RunStartHoldReason::HostRecovery,
        )
        .await
        .expect("the host releases its hold");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while executor.runs.applied().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the host's release lets the kept run resume"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(executor.runs.applied(), vec![input.id().clone()]);
}

/// A host's settle whose settlement never commits is not answered
/// `Settled`. The runtime loop's write of the settlement fails, so the
/// registration needs a durability reload, which loses the stop the machine
/// recorded: the call answers the registration's reload refusal, the run's
/// input keeps no terminal and its tail stands, and nothing runs, since the
/// host's hold keeps the run from resuming. After the reload, which applies
/// the staged hold again, a settle settles the run. RED before: the call
/// answered `Settled` from the waiters' wake-up, with no terminal.
#[tokio::test]
async fn a_host_settle_whose_settlement_write_fails_is_refused_until_the_reload() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) = a_kept_run(&store, InputLifecycleState::Staged).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let (machine, executor) = a_runtime_held_for_recovery(&store, &session_id, &run_id).await;

    // The runtime loop's write of the settlement fails.
    store.fail_next_machine_lifecycle_commit();
    let refused = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        machine.settle_retained_run(&session_id),
    )
    .await
    .expect("the settle answers once its settlement ended");
    assert!(
        matches!(
            refused,
            Err(meerkat_runtime::RuntimeDriverError::RecoveryRepairBlocked { .. })
        ),
        "a settlement that did not commit answers the registration's reload refusal, not \
         {refused:?}"
    );
    assert!(
        machine
            .durability_reload_required(&session_id)
            .await
            .is_some(),
        "the registration needs a durability reload"
    );
    assert!(
        matches!(
            stored_terminal(&store, &runtime_id, input.id()).await,
            Some((_, None))
        ),
        "the run's input keeps no terminal"
    );
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .expect("read the provisional tail")
            .is_some(),
        "the kept run's tail stands"
    );
    assert!(executor.runs.applied().is_empty(), "nothing runs");

    // The reload: the degraded registration is discarded, and the session
    // registers again from the store, under the host's staged hold.
    let witness = machine
        .current_session_registration_witness(&session_id)
        .await
        .expect("the degraded registration");
    machine
        .recover_or_discard_reload_required_registration_if_current(&witness)
        .await
        .expect("the reload discards the degraded registration");
    let executor = a_registration_held_for_recovery(&machine, &session_id, &run_id).await;
    let settled = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        machine.settle_retained_run(&session_id),
    )
    .await
    .expect("the settle after the reload answers")
    .expect("the settle after the reload is accepted");
    let meerkat_runtime::RetainedRunSettlement::Settled {
        run_id: settled_run,
        inputs,
    } = settled
    else {
        panic!("after the reload the kept run is settled, not {settled:?}");
    };
    assert_eq!(settled_run, run_id, "the settle names the kept run");
    assert_eq!(
        inputs
            .iter()
            .map(|input| input.terminal.clone())
            .collect::<Vec<_>>(),
        vec![InputTerminalOutcome::Abandoned {
            reason: meerkat_runtime::input_state::InputAbandonReason::Cancelled,
        }],
        "the receipt carries the input's committed terminal"
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        SETTLED_ROW,
        "the run's input ends cancelled"
    );
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .expect("read the provisional tail")
            .is_none(),
        "the kept run's provisional tail is closed"
    );
    assert!(executor.runs.applied().is_empty(), "nothing runs");
}

/// A host's settle whose settled run's tail repair fails is not answered
/// `Settled`. The runtime loop commits the settlement, but its repair of the
/// run's provisional tail fails (the store cannot read the session's
/// lifecycle row), so the tail still stands and the registration needs a
/// durability reload: the call answers the reload refusal, and the run's
/// input holds its committed terminal. The run's input ended, so the
/// reloaded registration keeps no run (the tail is the session's next
/// durable-tail recovery's to close): a settle then answers `NotRetained`,
/// and nothing ends the input again. Nothing runs. The loop's
/// publication of the run's end is held open, so the call takes the
/// session's gate before anything that follows that publication. RED
/// before: the loop released the gate before it asked for the reload, so the
/// call answered `Settled` while the tail stood.
#[tokio::test]
async fn a_host_settle_whose_tail_repair_fails_is_refused_until_the_reload() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) = a_kept_run(&store, InputLifecycleState::Staged).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let (machine, executor) = a_runtime_held_for_recovery(&store, &session_id, &run_id).await;

    // The runtime loop's repair of the settled run's tail fails: the store
    // cannot read the lifecycle row the repair checks.
    store.fail_next_machine_lifecycle_observation();
    executor.publications.hold_run_terminals();
    let refused = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        machine.settle_retained_run(&session_id),
    )
    .await
    .expect("the settle answers once its settlement ended");
    executor.publications.release_run_terminals();
    assert!(
        matches!(
            refused,
            Err(meerkat_runtime::RuntimeDriverError::RecoveryRepairBlocked { .. })
        ),
        "a settled run whose tail still stands answers the registration's reload refusal, \
         not {refused:?}"
    );
    assert!(
        machine
            .durability_reload_required(&session_id)
            .await
            .is_some(),
        "the registration needs a durability reload"
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        SETTLED_ROW,
        "the settlement committed: the run's input ends cancelled"
    );
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .expect("read the provisional tail")
            .is_some(),
        "the settled run's tail stands until the reload"
    );
    assert!(executor.runs.applied().is_empty(), "nothing runs");

    // The reload: the degraded registration is discarded, and the session
    // registers again from the store, under the host's staged hold. The
    // run's input ended, so the registration keeps no run.
    let witness = machine
        .current_session_registration_witness(&session_id)
        .await
        .expect("the degraded registration");
    machine
        .recover_or_discard_reload_required_registration_if_current(&witness)
        .await
        .expect("the reload discards the degraded registration");
    machine
        .register_session(session_id.clone())
        .await
        .expect("the session's runtime registers again");
    assert_eq!(
        machine.resumable_run_id(&session_id).await,
        None,
        "the reloaded registration keeps no run"
    );
    let answer = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        machine.settle_retained_run(&session_id),
    )
    .await
    .expect("the settle after the reload answers")
    .expect("the settle after the reload is decided");
    assert_eq!(
        answer,
        meerkat_runtime::RetainedRunSettlement::NotRetained,
        "after the reload nothing is retained"
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        SETTLED_ROW,
        "nothing ends the input a second time"
    );
    assert!(executor.runs.applied().is_empty(), "nothing runs");
}

/// A host's settle whose settlement never committed settles the run again,
/// within the same call, on the registration a reload put in place. The
/// runtime loop's write of the settlement fails, so the registration needs a
/// durability reload, which loses the stop; while the call waits to take the
/// session's gate again, the host reloads the registration, and the
/// registration that replaces it keeps the run again under the host's staged
/// hold. The call finds the run kept again, settles it on the new
/// registration and answers `Settled`: the run's input ends cancelled, its
/// tail is closed, and nothing runs on either registration, before or after
/// the host's release. RED before: no row reached the call's settle of a
/// replacing registration.
#[tokio::test]
async fn a_host_settle_settles_again_on_the_registration_a_reload_put_in_place() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, input) = a_kept_run(&store, InputLifecycleState::Staged).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let (machine, executor) = a_runtime_held_for_recovery(&store, &session_id, &run_id).await;

    // The runtime loop's write of the settlement fails, and the call waits
    // before it takes the session's gate again.
    store.fail_next_machine_lifecycle_commit();
    let (paused, resume) =
        machine.arm_retained_run_settle_before_gate_test_hook(session_id.clone());
    let settle = tokio::spawn({
        let machine = Arc::clone(&machine);
        let session_id = session_id.clone();
        async move { machine.settle_retained_run(&session_id).await }
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), paused)
        .await
        .expect("the call's waiters are answered once the settlement ended")
        .expect("the settle reaches its pause");
    assert!(
        machine
            .durability_reload_required(&session_id)
            .await
            .is_some(),
        "the settlement did not commit: the registration needs a durability reload"
    );

    // The reload, while the call waits: the degraded registration is
    // discarded, and the session registers again from the store under the
    // host's staged hold, which keeps the run from resuming.
    let witness = machine
        .current_session_registration_witness(&session_id)
        .await
        .expect("the degraded registration");
    machine
        .recover_or_discard_reload_required_registration_if_current(&witness)
        .await
        .expect("the reload discards the degraded registration");
    let replacing = a_registration_held_for_recovery(&machine, &session_id, &run_id).await;
    let _ = resume.send(());

    let settled = tokio::time::timeout(std::time::Duration::from_secs(10), settle)
        .await
        .expect("the call answers once the run's input has ended")
        .expect("the settle task joins")
        .expect("the settle is accepted on the replacing registration");
    let meerkat_runtime::RetainedRunSettlement::Settled {
        run_id: settled_run,
        inputs,
    } = settled
    else {
        panic!("the call settles the run on the replacing registration, not {settled:?}");
    };
    assert_eq!(settled_run, run_id, "the settle names the kept run");
    assert_eq!(
        inputs
            .iter()
            .map(|settled| (settled.input_id.clone(), settled.terminal.clone()))
            .collect::<Vec<_>>(),
        vec![(
            input.id().clone(),
            InputTerminalOutcome::Abandoned {
                reason: meerkat_runtime::input_state::InputAbandonReason::Cancelled,
            }
        )],
        "the receipt carries the input's committed terminal"
    );
    assert_eq!(
        stored_terminal(&store, &runtime_id, input.id()).await,
        SETTLED_ROW,
        "the run's input ends cancelled"
    );
    assert!(
        store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .expect("read the provisional tail")
            .is_none(),
        "the kept run's provisional tail is closed"
    );
    assert_eq!(
        machine.resumable_run_id(&session_id).await,
        None,
        "the replacing registration keeps no run"
    );

    machine
        .release_run_starts(
            &session_id,
            meerkat_runtime::RunStartHoldReason::HostRecovery,
        )
        .await
        .expect("the host releases its hold");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(
        executor.runs.applied().is_empty() && replacing.runs.applied().is_empty(),
        "nothing of the settled run runs on either registration, before or after the \
         release: {:?}, {:?}",
        executor.runs.applied(),
        replacing.runs.applied()
    );
}

/// A store fence another writer took: its window still reads open, and it
/// is lost for good.
struct LostFence;

#[async_trait::async_trait]
impl meerkat_core::host_store::SelfFence for LostFence {
    fn window(&self) -> meerkat_core::host_store::SelfFenceWindow {
        meerkat_core::host_store::SelfFenceWindow {
            elapsed: std::time::Duration::from_secs(1),
            window: std::time::Duration::from_secs(2),
            renew_failed: false,
        }
    }

    fn lost(&self) -> bool {
        true
    }
}

/// A host's settle on a writer whose store fence another writer took is not
/// answered `Settled`: the runtime loop meets the lost fence before it
/// settles anything, tells the run's waiters that their inputs stay queued
/// for the new owner, and tears the session down. The call answers the
/// refusal of a session that leaves this process, and nothing runs here.
/// RED before: the call answered `Settled` from the waiters' wake-up, with no
/// terminal.
#[tokio::test]
async fn a_host_settle_on_a_writer_that_lost_its_store_fence_is_refused() {
    let store = Arc::new(InMemoryRuntimeStore::new());
    let (session_id, run_id, _input) = a_kept_run(&store, InputLifecycleState::Staged).await;
    let (machine, executor) = a_runtime_held_for_recovery(&store, &session_id, &run_id).await;

    // Another writer takes the session store's fence.
    store.set_self_fence_for_test(Some(Arc::new(LostFence)));
    let refused = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        machine.settle_retained_run(&session_id),
    )
    .await
    .expect("the settle answers once the session's waiters were told");
    assert!(
        matches!(
            refused,
            Err(meerkat_runtime::RuntimeDriverError::NotReady { .. }
                | meerkat_runtime::RuntimeDriverError::UnregisterInProgress { .. }
                | meerkat_runtime::RuntimeDriverError::UnregisterFinalizationOutcomeUnknown { .. })
        ),
        "a settle on a writer that lost its store fence answers the refusal of a session that \
         leaves this process, not {refused:?}"
    );
    // What the teardown's unregister writes is the store's to refuse: a
    // store whose fence another writer holds refuses this writer's writes,
    // while this in-memory store does not consult the row's fence, so its
    // rows are not asserted here.
    assert!(
        executor.runs.applied().is_empty(),
        "nothing runs in this process"
    );
}

/// Completes every run it is asked to apply, as [`RecordedRuns`] does, but
/// only once released: until then the run is current and its turn waits.
#[derive(Clone)]
struct HeldRuns {
    runs: RecordedRuns,
    entered: Arc<tokio::sync::Notify>,
    released: Arc<tokio::sync::watch::Sender<bool>>,
}

impl HeldRuns {
    fn new() -> Self {
        Self {
            runs: RecordedRuns::default(),
            entered: Arc::new(tokio::sync::Notify::new()),
            released: Arc::new(tokio::sync::watch::channel(false).0),
        }
    }

    async fn wait_entered(&self) {
        tokio::time::timeout(std::time::Duration::from_secs(10), self.entered.notified())
            .await
            .expect("a run enters the executor");
    }

    fn release(&self) {
        self.released.send_replace(true);
    }

    fn applied(&self) -> Vec<InputId> {
        self.runs.applied()
    }
}

#[async_trait::async_trait]
impl meerkat_core::lifecycle::core_executor::CoreExecutor for HeldRuns {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: meerkat_core::lifecycle::run_primitive::RunPrimitive,
    ) -> Result<
        meerkat_core::lifecycle::core_executor::CoreApplyOutput,
        meerkat_core::lifecycle::core_executor::CoreExecutorError,
    > {
        self.entered.notify_one();
        let mut released = self.released.subscribe();
        let _ = released.wait_for(|released| *released).await;
        meerkat_core::lifecycle::core_executor::CoreExecutor::apply(
            &mut self.runs,
            run_id,
            primitive,
        )
        .await
    }

    async fn cancel_after_boundary(
        &mut self,
        _reason: String,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(
        &mut self,
        _reason: String,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        Ok(())
    }
}
