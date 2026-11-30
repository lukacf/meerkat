#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args,
    clippy::collapsible_if,
    clippy::redundant_clone,
    clippy::needless_raw_string_hashes,
    clippy::single_match,
    clippy::redundant_closure_for_method_calls,
    clippy::redundant_pattern_matching,
    clippy::ignored_unit_patterns,
    clippy::clone_on_copy,
    clippy::manual_assert,
    clippy::unwrap_in_result,
    clippy::useless_vec
)]
use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use meerkat_meta::{
    BigQuerySessionStoreAdapter, JsonFileSessionStore, JsonFileSessionStoreError,
    JsonStoreLockRecord, SessionPersistenceRow,
};
use serde_json::json;
use tempfile::tempdir;

#[path = "support/bigquery_http_mock.rs"]
mod bigquery_http_mock;

use bigquery_http_mock::{MockHttpResponse, MockHttpServer};

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// What the kernel answers a signal-0 probe of process `pid`: the question
/// the store asks of an aged lock's owner on these systems, asked here by the
/// rows themselves, so that a red row says whether its own premise or the
/// store's answer failed. `Ok` is a process this one may signal,
/// `Err(Errno::PERM)` a process it may not, `Err(Errno::SRCH)` no process.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn signal_0(pid: u32) -> Result<(), rustix::io::Errno> {
    let pid = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .expect("a process id");
    rustix::process::test_kill_process(pid)
}

/// The id of a process that is not alive: a child of this test that has
/// exited and been waited for.
///
/// A fixed number (the row once wrote 999999) is not such an owner: where
/// process ids pass it, a live process can hold it, and the store then
/// answers `LockHeld`, correctly. The id of a waited-for child names no
/// process until the kernel hands it out again, which takes a whole turn of
/// its id counter.
///
/// The child is this test binary printing its help, so the row starts no
/// program of the host.
fn exited_child_pid() -> u32 {
    let mut child = Command::new(std::env::current_exe().expect("this test binary's path"))
        .arg("--help")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start a child process (this test binary, --help)");
    let pid = child.id();
    child.wait().expect("wait for the child's exit");
    pid
}

#[test]
fn phase5_json_store_recovers_stale_lock_and_persists_rows() {
    let temp = tempdir().expect("tempdir");
    let sessions_path = temp.path().join("sessions.json");
    let store = JsonFileSessionStore::new(&sessions_path)
        .with_stale_lock_threshold(Duration::from_millis(10));

    // The store calls an aged lock stale only when its owner is not alive.
    let dead_owner = exited_child_pid();
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    assert_eq!(
        signal_0(dead_owner),
        Err(rustix::io::Errno::SRCH),
        "premise of the row: the kernel knows no process {dead_owner}, an exited child of this test"
    );
    let stale_record = JsonStoreLockRecord {
        owner_pid: dead_owner,
        created_at_ms: now_ms().saturating_sub(10_000),
    };
    fs::write(
        store.lock_path(),
        serde_json::to_vec(&stale_record).expect("serialize stale lock record"),
    )
    .expect("write stale lock file");

    let writes = vec![SessionPersistenceRow {
        session_id: "s1".to_string(),
        updated_at_ms: 100,
        deleted: false,
        payload: json!({"step":"create"}),
        ..Default::default()
    }];
    store
        .append_rows(&writes)
        .expect("stale lock should be recovered");

    let persisted = store.read_rows().expect("rows should be persisted");
    assert_eq!(persisted, writes);
    assert!(
        !store.lock_path().exists(),
        "lock file should be cleaned up after successful write"
    );
}

#[test]
fn phase5_json_store_blocks_on_fresh_lock() {
    let temp = tempdir().expect("tempdir");
    let sessions_path = temp.path().join("sessions.json");
    let store =
        JsonFileSessionStore::new(&sessions_path).with_stale_lock_threshold(Duration::from_mins(1));

    let fresh_record = JsonStoreLockRecord {
        owner_pid: std::process::id(),
        created_at_ms: now_ms(),
    };
    fs::write(
        store.lock_path(),
        serde_json::to_vec(&fresh_record).expect("serialize lock record"),
    )
    .expect("write fresh lock file");

    let err = store
        .append_rows(&[SessionPersistenceRow {
            session_id: "s2".to_string(),
            updated_at_ms: 200,
            deleted: false,
            payload: json!({"step":"create"}),
            ..Default::default()
        }])
        .expect_err("fresh lock should block writer");

    assert_eq!(
        err,
        JsonFileSessionStoreError::LockHeld {
            lock_path: store.lock_path().display().to_string(),
        }
    );
}

#[tokio::test]
async fn phase5_json_store_does_not_evict_aged_lock_with_live_owner() {
    let temp = tempdir().expect("tempdir");
    let sessions_path = temp.path().join("sessions.json");
    let store = JsonFileSessionStore::new(&sessions_path)
        .with_stale_lock_threshold(Duration::from_millis(10));

    let aged_live_record = JsonStoreLockRecord {
        owner_pid: std::process::id(),
        created_at_ms: now_ms().saturating_sub(10_000),
    };
    fs::write(
        store.lock_path(),
        serde_json::to_vec(&aged_live_record).expect("serialize aged live lock record"),
    )
    .expect("write aged lock file");

    let err = store
        .append_rows(&[SessionPersistenceRow {
            session_id: "s2-live".to_string(),
            updated_at_ms: 250,
            deleted: false,
            payload: json!({"step":"create"}),
            ..Default::default()
        }])
        .expect_err("aged lock with live owner should block writer");

    assert_eq!(
        err,
        JsonFileSessionStoreError::LockHeld {
            lock_path: store.lock_path().display().to_string(),
        }
    );
    assert!(
        store.lock_path().exists(),
        "live-owner lock file should not be evicted"
    );
}

/// An aged lock whose owner is alive stays held when the store may not
/// signal that owner.
///
/// Process 1 is alive wherever these rows run, and a row that does not run as
/// its user may not signal it: the kernel answers a signal-0 probe of it
/// "operation not permitted", which is not "no such process". Where the row
/// does run as that user (a container that runs its tests as root) the probe
/// succeeds and the row still holds, without exercising that answer: there it
/// is green with and without the store reading the answer. It prints which of
/// the two it ran. The store reads the answer on Linux and macOS only.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn phase5_json_store_does_not_evict_aged_lock_whose_live_owner_it_may_not_signal() {
    let temp = tempdir().expect("tempdir");
    let sessions_path = temp.path().join("sessions.json");
    let store = JsonFileSessionStore::new(&sessions_path)
        .with_stale_lock_threshold(Duration::from_millis(10));

    let owner = 1;
    match signal_0(owner) {
        Ok(()) => eprintln!(
            "the kernel lets this row signal process 1: the refusal is not exercised here"
        ),
        Err(errno) if errno == rustix::io::Errno::PERM => {
            eprintln!("the kernel refuses this row's probe of process 1: operation not permitted");
        }
        Err(errno) => {
            panic!("premise of the row: process 1 is alive, but its probe answered {errno:?}")
        }
    }
    let aged_record = JsonStoreLockRecord {
        owner_pid: owner,
        created_at_ms: now_ms().saturating_sub(10_000),
    };
    fs::write(
        store.lock_path(),
        serde_json::to_vec(&aged_record).expect("serialize aged lock record"),
    )
    .expect("write aged lock file");

    let err = store
        .append_rows(&[SessionPersistenceRow {
            session_id: "s2-other-user".to_string(),
            updated_at_ms: 260,
            deleted: false,
            payload: json!({"step":"create"}),
            ..Default::default()
        }])
        .expect_err("an aged lock whose live owner may not be signalled must block the writer");

    assert_eq!(
        err,
        JsonFileSessionStoreError::LockHeld {
            lock_path: store.lock_path().display().to_string(),
        }
    );
    assert!(
        store.lock_path().exists(),
        "the lock of a live owner must not be evicted"
    );
}

#[tokio::test]
async fn phase5_bigquery_adapter_process_path_and_dedup_tombstone_semantics() {
    let writes = vec![
        SessionPersistenceRow {
            session_id: "s1".to_string(),
            updated_at_ms: 1_000,
            deleted: false,
            payload: json!({"step":"create"}),
            ..Default::default()
        },
        SessionPersistenceRow {
            session_id: "s1".to_string(),
            updated_at_ms: 2_000,
            deleted: true,
            payload: json!({}),
            ..Default::default()
        },
        SessionPersistenceRow {
            session_id: "s2".to_string(),
            updated_at_ms: 1_500,
            deleted: false,
            payload: json!({"step":"create"}),
            ..Default::default()
        },
        SessionPersistenceRow {
            session_id: "s2".to_string(),
            updated_at_ms: 3_000,
            deleted: false,
            payload: json!({"step":"update","version":2}),
            ..Default::default()
        },
    ];
    // read_latest_rows now uses server-side QUALIFY dedup; mock returns already-deduped rows
    let latest_query_rows = serde_json::json!({
        "jobComplete": true,
        "rows": [
            {"f":[{"v":"s1"},{"v":"2000"},{"v":"true"},{"v":"{}"}]},
            {"f":[{"v":"s2"},{"v":"3000"},{"v":"false"},{"v":"{\"step\":\"update\",\"version\":2}"}]}
        ]
    });
    // read_live_rows uses server-side QUALIFY dedup + deleted=false filter
    let live_query_rows = serde_json::json!({
        "jobComplete": true,
        "rows": [
            {"f":[{"v":"s2"},{"v":"3000"},{"v":"false"},{"v":"{\"step\":\"update\",\"version\":2}"}]}
        ]
    });
    let mock_server = MockHttpServer::start(vec![
        MockHttpResponse::json(serde_json::json!({})),
        MockHttpResponse::json(latest_query_rows),
        MockHttpResponse::json(live_query_rows),
    ]);

    let store = BigQuerySessionStoreAdapter::new_native("phase5_dataset", "phase5_table")
        .with_project_id("phase5-project")
        .with_access_token("phase5-test-token")
        .with_api_base_url(format!("{}/bigquery/v2", mock_server.base_url()));

    store
        .stream_insert_rows(&writes)
        .await
        .expect("insertAll should succeed");
    let latest = store.read_latest_rows().await.expect("query latest rows");
    let live = store.read_live_rows().await.expect("query live rows");
    let requests = mock_server.captured_requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(
        requests[0].path,
        "/bigquery/v2/projects/phase5-project/datasets/phase5_dataset/tables/phase5_table/insertAll"
    );
    let first_body: serde_json::Value =
        serde_json::from_str(&requests[0].body).expect("parse insert request");
    let insert_rows = first_body["rows"]
        .as_array()
        .expect("insert request rows array");
    assert_eq!(insert_rows.len(), writes.len());
    // MK-008: insertId must not be present in streaming insert rows
    for row in insert_rows {
        assert!(
            row.get("insertId").is_none(),
            "insertId must be removed from BQ streaming inserts"
        );
    }
    assert_eq!(requests[1].method, "POST");
    assert_eq!(
        requests[1].path,
        "/bigquery/v2/projects/phase5-project/queries"
    );
    // MK-009: read_latest_rows must use server-side QUALIFY dedup
    let query_body: serde_json::Value =
        serde_json::from_str(&requests[1].body).expect("parse query request");
    let query_text = query_body["query"].as_str().expect("query text");
    assert!(query_text.contains("SELECT session_id, updated_at_ms, deleted, payload"));
    assert!(
        query_text.contains("QUALIFY ROW_NUMBER()"),
        "read_latest_rows query must use QUALIFY for server-side dedup"
    );
    // MK-009: read_live_rows must use QUALIFY + deleted=false filter
    let live_query_body: serde_json::Value =
        serde_json::from_str(&requests[2].body).expect("parse live query request");
    let live_query_text = live_query_body["query"].as_str().expect("live query text");
    assert!(
        live_query_text.contains("QUALIFY ROW_NUMBER()"),
        "read_live_rows query must use QUALIFY for server-side dedup"
    );
    assert!(
        live_query_text.contains("deleted = false"),
        "read_live_rows query must filter deleted rows server-side"
    );

    assert_eq!(
        latest,
        vec![
            SessionPersistenceRow {
                session_id: "s1".to_string(),
                updated_at_ms: 2_000,
                deleted: true,
                payload: json!({}),
                ..Default::default()
            },
            SessionPersistenceRow {
                session_id: "s2".to_string(),
                updated_at_ms: 3_000,
                deleted: false,
                payload: json!({"step":"update","version":2}),
                ..Default::default()
            },
        ]
    );
    assert_eq!(
        live,
        vec![SessionPersistenceRow {
            session_id: "s2".to_string(),
            updated_at_ms: 3_000,
            deleted: false,
            payload: json!({"step":"update","version":2}),
            ..Default::default()
        }]
    );
}
