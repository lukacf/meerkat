#![allow(clippy::expect_used)]

use std::sync::Arc;

use meerkat_core::{SessionId, ToolCredentialContextRef};
use meerkat_jobs::{
    AttemptClaim, AttemptWriteAuthority, CanonicalArgumentsHash, DetachedJobService,
    DetachedJobStore, ExecutionIntentId, InteractionLineageId, JobProgress, JobSpec,
    JobSubmissionKey, JobTerminalResult, MemoryDetachedJobStore, PredicateComparison,
    PredicateDeliveryIdempotencyKey, PredicateDeliveryIdentity, PredicateObservation,
    PredicatePollingPolicy, PredicateSource, PredicateWatch, PredicateWatchId, RestartClass,
    RunnerHandleRef, RunnerIdentity, RunnerSpecificationRef, ScheduleIdRef, SqliteDetachedJobStore,
    ToolIdentity, WorkerId,
};

fn spec(key: &str, restart_class: RestartClass) -> JobSpec {
    JobSpec::new(
        "realm-a",
        SessionId::new(),
        ExecutionIntentId::new(),
        InteractionLineageId::new(),
        ToolIdentity::new("security_scan", "v1").expect("valid tool identity"),
        RunnerIdentity::new("example.security_scan", "v1").expect("valid runner identity"),
        restart_class,
        CanonicalArgumentsHash::new("sha256:scan-a").expect("valid arguments hash"),
        JobSubmissionKey::new(key).expect("valid submission key"),
    )
    .with_runner_specification_ref(
        RunnerSpecificationRef::new("sha256:shell-runner-spec").expect("runner specification ref"),
    )
}

#[tokio::test]
async fn sqlite_reopen_preserves_committed_writer_authority_without_advancing_it() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("jobs.sqlite3");
    let store = Arc::new(SqliteDetachedJobStore::open(&path).expect("open"));
    let service = DetachedJobService::new(store.clone());
    let receipt = service
        .submit(spec("sqlite-reopen", RestartClass::Adoptable))
        .await
        .expect("submit");
    let claim = service
        .claim_attempt(
            &receipt.job_id,
            AttemptClaim::new(
                WorkerId::new("worker-a").expect("worker"),
                100,
                10_000,
                RunnerHandleRef::new("external:scan-42").expect("handle"),
            ),
        )
        .await
        .expect("claim");
    service
        .report_progress(
            &receipt.job_id,
            AttemptWriteAuthority::from(&claim),
            JobProgress::new(1, "before restart").expect("progress"),
            9_000,
        )
        .await
        .expect("progress");
    let before = service
        .get(&receipt.job_id)
        .await
        .expect("get")
        .expect("job");
    drop(service);
    drop(store);

    let reopened_store = Arc::new(SqliteDetachedJobStore::open(&path).expect("reopen"));
    let reopened = DetachedJobService::new(reopened_store.clone());
    let recovered = reopened
        .get(&receipt.job_id)
        .await
        .expect("get")
        .expect("job");

    assert_eq!(recovered.revision, before.revision);
    assert_eq!(recovered.attempt_count, claim.attempt_count);
    assert_eq!(
        recovered.current_attempt_id.as_ref(),
        Some(&claim.attempt_id)
    );
    assert_eq!(recovered.current_fence, claim.fence);
    assert_eq!(recovered.lease_expires_at_ms, Some(10_000));
    assert_eq!(
        recovered
            .runner_handle
            .as_ref()
            .map(RunnerHandleRef::as_str),
        Some("external:scan-42")
    );
    assert_eq!(
        reopened_store
            .get(&receipt.job_id)
            .await
            .expect("stored job")
            .expect("job")
            .spec
            .runner_specification_ref
            .as_ref()
            .map(RunnerSpecificationRef::as_str),
        Some("sha256:shell-runner-spec")
    );

    reopened
        .report_progress(
            &receipt.job_id,
            AttemptWriteAuthority::from(&claim),
            JobProgress::new(2, "after restart").expect("progress"),
            9_100,
        )
        .await
        .expect("reopen alone must not fence the latest committed writer");
}

#[tokio::test]
async fn sqlite_predicate_delivery_rolls_back_job_and_receipt_when_receipt_insert_fails() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("jobs.sqlite3");
    let store = Arc::new(SqliteDetachedJobStore::open(&path).expect("open"));
    let service = DetachedJobService::new(store);
    let job_id = service
        .submit(spec(
            "sqlite-predicate-atomicity",
            RestartClass::CheckpointResumable,
        ))
        .await
        .expect("submit")
        .job_id;
    let claim = service
        .claim_attempt(
            &job_id,
            AttemptClaim::new(
                WorkerId::new("predicate-worker").expect("worker"),
                100,
                10_000,
                RunnerHandleRef::new("predicate-runner").expect("runner handle"),
            ),
        )
        .await
        .expect("claim");
    let write = AttemptWriteAuthority::from(&claim);
    let watch = PredicateWatch::scheduled(
        PredicateWatchId::new("sqlite-atomic-watch").expect("watch id"),
        ScheduleIdRef::new("sqlite-atomic-schedule").expect("schedule id"),
        PredicateSource::StableHttp {
            url: "https://example.invalid/sqlite-atomic".into(),
            conditional_requests: true,
        },
        PredicateComparison::Changed,
        PredicatePollingPolicy::new(60, 1, 0, 1, 300).expect("policy"),
    )
    .expect("watch");
    let identity = PredicateDeliveryIdentity::new(
        PredicateDeliveryIdempotencyKey::new("schedule:sqlite-atomic-schedule:occurrence:first")
            .expect("delivery key"),
        "occurrence:first",
        "meerkat.predicate.evaluate.v1",
    )
    .expect("delivery identity");
    let before = service
        .get(&job_id)
        .await
        .expect("get before")
        .expect("job before");

    let conn = rusqlite::Connection::open(&path).expect("raw open");
    conn.execute_batch(
        "CREATE TRIGGER fail_predicate_receipt_insert
         BEFORE INSERT ON detached_job_predicate_deliveries
         BEGIN
             SELECT RAISE(ABORT, 'forced predicate receipt failure');
         END;",
    )
    .expect("failure trigger");
    drop(conn);

    service
        .evaluate_predicate_idempotent(
            &job_id,
            write.clone(),
            identity.clone(),
            &watch,
            PredicateObservation::available("v1", "Version v1").expect("observation"),
            200,
        )
        .await
        .expect_err("receipt insertion failure must abort the whole transaction");
    let after_failure = service
        .get(&job_id)
        .await
        .expect("get after failure")
        .expect("job after failure");
    assert_eq!(after_failure.revision, before.revision);
    assert_eq!(after_failure.checkpoint_ref, before.checkpoint_ref);
    assert_eq!(after_failure.progress, before.progress);
    assert_eq!(after_failure.outbox, before.outbox);
    assert!(
        !service
            .predicate_delivery_applied(&job_id, &identity)
            .await
            .expect("no receipt after rollback")
    );

    let conn = rusqlite::Connection::open(&path).expect("raw reopen");
    conn.execute_batch("DROP TRIGGER fail_predicate_receipt_insert;")
        .expect("drop failure trigger");
    drop(conn);
    service
        .evaluate_predicate_idempotent(
            &job_id,
            write,
            identity,
            &watch,
            PredicateObservation::available("v1", "Version v1").expect("observation"),
            300,
        )
        .await
        .expect("retry after rollback");
}

#[tokio::test]
async fn sqlite_origin_listing_survives_reopen_and_reports_persistent_storage() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("jobs.sqlite3");
    let session_id = SessionId::new();
    let store = Arc::new(SqliteDetachedJobStore::open(&path).expect("open"));
    let service = DetachedJobService::new(store.clone());
    let mut submitted = spec("sqlite-list", RestartClass::NonResumable);
    submitted.origin_session_id = session_id.clone();
    let expected = service.submit(submitted).await.expect("submit").job_id;
    drop(service);
    drop(store);

    let reopened = SqliteDetachedJobStore::open(&path).expect("reopen");
    assert!(reopened.is_persistent());
    let listed = reopened
        .list_for_origin("realm-a", &session_id, 10)
        .await
        .expect("list");

    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].job_id, expected);
}

#[tokio::test]
async fn sqlite_deduplicates_submission_and_cas_allows_one_revision_writer() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(
        SqliteDetachedJobStore::open(temp.path().join("jobs.sqlite3")).expect("open store"),
    );
    let service = DetachedJobService::new(store.clone());
    let submitted = spec("sqlite-dedup-cas", RestartClass::NonResumable)
        .with_credential_context_refs(vec![ToolCredentialContextRef::OwningProfile {
            required_scopes: ["network".to_string()].into_iter().collect(),
        }]);
    let first = service.submit(submitted.clone()).await.expect("submit");
    let second = service
        .submit(submitted.clone())
        .await
        .expect("deduplicate");
    assert_eq!(second.job_id, first.job_id);
    assert!(second.deduplicated);
    assert_eq!(
        store
            .get(&first.job_id)
            .await
            .expect("read")
            .expect("job")
            .spec
            .credential_context_refs,
        submitted.credential_context_refs
    );

    let left = store.get(&first.job_id).await.expect("read").expect("job");
    let right = left.clone();
    let revision = left.revision;
    let (left_result, right_result) = tokio::join!(
        DetachedJobStore::compare_and_swap(&*store, revision, left),
        DetachedJobStore::compare_and_swap(&*store, revision, right),
    );
    assert_ne!(left_result.is_ok(), right_result.is_ok());
    let revision_type: String = rusqlite::Connection::open(store.path())
        .expect("raw open")
        .query_row(
            "SELECT typeof(revision) FROM detached_jobs WHERE job_id = ?1",
            [first.job_id.as_str()],
            |row| row.get(0),
        )
        .expect("revision storage type");
    assert_eq!(
        revision_type, "blob",
        "the full u64 revision domain must not be truncated to SQLite's signed integer range"
    );
}

#[tokio::test]
async fn sqlite_terminal_state_and_pending_outbox_commit_and_reopen_together() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("jobs.sqlite3");
    let store = Arc::new(SqliteDetachedJobStore::open(&path).expect("open"));
    let service = DetachedJobService::new(store.clone());
    let receipt = service
        .submit(spec("sqlite-outbox", RestartClass::Replayable))
        .await
        .expect("submit");
    let claim = service
        .claim_attempt(
            &receipt.job_id,
            AttemptClaim::new(
                WorkerId::new("worker-a").expect("worker"),
                100,
                1_000,
                RunnerHandleRef::new("process:42").expect("handle"),
            ),
        )
        .await
        .expect("claim");
    service
        .complete_attempt(
            &receipt.job_id,
            AttemptWriteAuthority::from(&claim),
            900,
            None,
        )
        .await
        .expect("complete");
    drop(service);
    drop(store);

    let reopened = SqliteDetachedJobStore::open(&path).expect("reopen");
    let stored = reopened
        .get(&receipt.job_id)
        .await
        .expect("get")
        .expect("job");
    assert_eq!(
        stored.terminal_result,
        Some(JobTerminalResult::Succeeded { result_ref: None })
    );
    assert_eq!(stored.outbox.len(), 1);
    assert!(!stored.outbox[0].applied);

    let pending = reopened
        .list_pending_outbox(10)
        .await
        .expect("pending outbox");
    assert_eq!(pending, stored.outbox);
}

#[test]
fn sqlite_open_stamps_the_jobs_schema_domain() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("jobs.sqlite3");
    SqliteDetachedJobStore::open(&path).expect("open");

    let versions = meerkat_sqlite::domain_version(
        &meerkat_sqlite::open(&path, meerkat_sqlite::ConnectionProfile::ReadOnly)
            .expect("read-only open"),
        meerkat_jobs::JOBS_DOMAIN.name,
    )
    .expect("domain version");
    assert_eq!(
        versions,
        Some(meerkat_jobs::JOBS_DOMAIN.supported_version())
    );
}

#[test]
fn sqlite_open_refuses_a_jobs_schema_below_the_0_8_10_floor() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("jobs.sqlite3");
    let conn = rusqlite::Connection::open(&path).expect("raw open");
    conn.execute_batch(
        "CREATE TABLE meerkat_schema (
             domain TEXT PRIMARY KEY,
             version INTEGER NOT NULL
         );
         INSERT INTO meerkat_schema (domain, version) VALUES ('jobs', 1);
         CREATE TABLE detached_jobs (
             job_id TEXT PRIMARY KEY,
             realm_id TEXT NOT NULL,
             submission_key TEXT NOT NULL,
             revision BLOB NOT NULL CHECK (length(revision) = 8),
             has_pending_outbox INTEGER NOT NULL CHECK (has_pending_outbox IN (0, 1)),
             job_json BLOB NOT NULL,
             UNIQUE (realm_id, submission_key)
         );
         CREATE INDEX idx_detached_jobs_pending_outbox
             ON detached_jobs (has_pending_outbox, job_id);",
    )
    .expect("legacy schema");
    drop(conn);

    let error = SqliteDetachedJobStore::open(&path)
        .expect_err("jobs schema v1 predates the 0.8.10 compatibility floor");
    assert!(matches!(
        error,
        meerkat_jobs::DetachedJobError::Sqlite(
            meerkat_sqlite::SqliteStoreError::UnsupportedSchemaPredecessor {
                ref domain,
                found: 1,
                supported: 4,
                ref allowed,
            }
        ) if domain == "jobs" && allowed == &[2, 3, 4]
    ));
    let version = meerkat_sqlite::domain_version(
        &meerkat_sqlite::open(&path, meerkat_sqlite::ConnectionProfile::ReadOnly)
            .expect("read-only open"),
        meerkat_jobs::JOBS_DOMAIN.name,
    )
    .expect("domain version");
    assert_eq!(version, Some(1), "refusal must not mutate the ledger");
}

#[test]
fn sqlite_open_migrates_the_released_v2_jobs_schema_to_the_predicate_ledger() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("jobs.sqlite3");
    let conn = rusqlite::Connection::open(&path).expect("raw open");
    conn.execute_batch(
        "CREATE TABLE meerkat_schema (
             domain TEXT PRIMARY KEY,
             version INTEGER NOT NULL
         );
         INSERT INTO meerkat_schema (domain, version) VALUES ('jobs', 2);
         CREATE TABLE detached_jobs (
             job_id TEXT PRIMARY KEY,
             realm_id TEXT NOT NULL,
             submission_key TEXT NOT NULL,
             revision BLOB NOT NULL CHECK (length(revision) = 8),
             has_pending_outbox INTEGER NOT NULL CHECK (has_pending_outbox IN (0, 1)),
             job_json BLOB NOT NULL,
             UNIQUE (realm_id, submission_key)
         );
         CREATE INDEX idx_detached_jobs_pending_outbox
             ON detached_jobs (has_pending_outbox, job_id);",
    )
    .expect("released v2 schema");
    drop(conn);

    SqliteDetachedJobStore::open(&path).expect("v2 migration");
    let conn = rusqlite::Connection::open(&path).expect("raw reopen");
    let ledger_table: String = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?1",
            ["detached_job_predicate_deliveries"],
            |row| row.get(0),
        )
        .expect("predicate ledger table");
    assert_eq!(ledger_table, "detached_job_predicate_deliveries");
    let version = meerkat_sqlite::domain_version(&conn, meerkat_jobs::JOBS_DOMAIN.name)
        .expect("domain version");
    assert_eq!(version, Some(4));
}

#[test]
fn sqlite_open_refuses_a_future_jobs_schema() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("jobs.sqlite3");
    let conn = rusqlite::Connection::open(&path).expect("raw open");
    conn.execute_batch(
        "CREATE TABLE meerkat_schema (
             domain TEXT PRIMARY KEY,
             version INTEGER NOT NULL
         );
         INSERT INTO meerkat_schema (domain, version) VALUES ('jobs', 999);",
    )
    .expect("future ledger");
    drop(conn);

    let error = SqliteDetachedJobStore::open(&path)
        .expect_err("an older jobs store must refuse a future domain");
    assert!(matches!(
        error,
        meerkat_jobs::DetachedJobError::Sqlite(
            meerkat_sqlite::SqliteStoreError::SchemaFromTheFuture {
                ref domain,
                found: 999,
                supported: 4
            }
        ) if domain == "jobs"
    ));
}

#[tokio::test]
async fn sqlite_rejects_an_unknown_stored_job_envelope_version() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("jobs.sqlite3");
    let store = SqliteDetachedJobStore::open(&path).expect("open");
    let service = DetachedJobService::new(Arc::new(store.clone()));
    let receipt = service
        .submit(spec("future-envelope", RestartClass::NonResumable))
        .await
        .expect("submit");

    let conn = rusqlite::Connection::open(&path).expect("raw open");
    let encoded: Vec<u8> = conn
        .query_row(
            "SELECT job_json FROM detached_jobs WHERE job_id = ?1",
            [receipt.job_id.as_str()],
            |row| row.get(0),
        )
        .expect("stored envelope");
    let mut envelope: serde_json::Value = serde_json::from_slice(&encoded).expect("json");
    envelope["format_version"] = serde_json::json!(2);
    conn.execute(
        "UPDATE detached_jobs SET job_json = ?2 WHERE job_id = ?1",
        rusqlite::params![
            receipt.job_id.as_str(),
            serde_json::to_vec(&envelope).expect("encode")
        ],
    )
    .expect("corrupt version");
    drop(conn);

    let error = store
        .get(&receipt.job_id)
        .await
        .expect_err("unknown persisted envelopes must fail closed");
    assert!(
        error
            .to_string()
            .contains("format version 2 is unsupported")
    );
}

#[tokio::test]
async fn sqlite_reads_the_versioned_envelope_from_text_or_blob_json_columns() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("jobs.sqlite3");
    let store = SqliteDetachedJobStore::open(&path).expect("open");
    let service = DetachedJobService::new(Arc::new(store.clone()));
    let receipt = service
        .submit(spec("text-envelope", RestartClass::NonResumable))
        .await
        .expect("submit");
    let conn = rusqlite::Connection::open(&path).expect("raw open");
    conn.execute(
        "UPDATE detached_jobs SET job_json = CAST(job_json AS TEXT) WHERE job_id = ?1",
        [receipt.job_id.as_str()],
    )
    .expect("convert JSON storage class");
    drop(conn);

    store
        .get(&receipt.job_id)
        .await
        .expect("TEXT JSON is accepted")
        .expect("job");
}

async fn pending_outbox_ack_conformance(store: Arc<dyn DetachedJobStore>, key: &str) {
    let service = DetachedJobService::new(store.clone());
    let receipt = service
        .submit(spec(key, RestartClass::Replayable))
        .await
        .expect("submit");
    let claim = service
        .claim_attempt(
            &receipt.job_id,
            AttemptClaim::new(
                WorkerId::new("worker-a").expect("worker"),
                100,
                1_000,
                RunnerHandleRef::new("process:42").expect("handle"),
            ),
        )
        .await
        .expect("claim");
    service
        .complete_attempt(
            &receipt.job_id,
            AttemptWriteAuthority::from(&claim),
            900,
            None,
        )
        .await
        .expect("complete");
    let pending = store.list_pending_outbox(10).await.expect("pending");
    assert_eq!(pending.len(), 1);
    service
        .mark_delivery_applied(&receipt.job_id, pending[0].delivery_sequence)
        .await
        .expect("acknowledge");
    assert!(
        store
            .list_pending_outbox(10)
            .await
            .expect("pending after ack")
            .is_empty()
    );
}

#[tokio::test]
async fn memory_and_sqlite_share_pending_outbox_ack_conformance() {
    pending_outbox_ack_conformance(
        Arc::new(MemoryDetachedJobStore::new()),
        "memory-pending-conformance",
    )
    .await;
    let temp = tempfile::tempdir().expect("tempdir");
    pending_outbox_ack_conformance(
        Arc::new(
            SqliteDetachedJobStore::open(temp.path().join("jobs.sqlite3")).expect("sqlite open"),
        ),
        "sqlite-pending-conformance",
    )
    .await;
}

async fn submission_key_read_conformance(store: Arc<dyn DetachedJobStore>, key: &str) {
    let service = DetachedJobService::new(store.clone());
    let admitted = service
        .submit(spec(key, RestartClass::NonResumable))
        .await
        .expect("admit");
    let mut other_realm = spec(key, RestartClass::NonResumable);
    other_realm.realm_id = "realm-b".to_string();
    let other = service
        .submit(other_realm)
        .await
        .expect("admit the same key in another realm");
    let submission_key = JobSubmissionKey::new(key).expect("key");

    let read = store
        .get_by_submission_key("realm-a", &submission_key)
        .await
        .expect("read")
        .expect("the admitted job");
    assert_eq!(read.job_id, admitted.job_id);
    assert_eq!(read.spec.submission_key, submission_key);
    let read_other = store
        .get_by_submission_key("realm-b", &submission_key)
        .await
        .expect("read")
        .expect("the other realm's job");
    assert_eq!(read_other.job_id, other.job_id);
    assert!(
        store
            .get_by_submission_key("realm-c", &submission_key)
            .await
            .expect("read an unknown realm")
            .is_none()
    );
    assert!(
        store
            .get_by_submission_key(
                "realm-a",
                &JobSubmissionKey::new(format!("{key}-absent")).expect("key"),
            )
            .await
            .expect("read an unknown key")
            .is_none()
    );
}

#[tokio::test]
async fn memory_and_sqlite_read_the_admitted_job_by_exact_submission_key() {
    submission_key_read_conformance(
        Arc::new(MemoryDetachedJobStore::new()),
        "memory-submission-key-read",
    )
    .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("jobs.sqlite3");
    submission_key_read_conformance(
        Arc::new(SqliteDetachedJobStore::open(&path).expect("sqlite open")),
        "sqlite-submission-key-read",
    )
    .await;
    // The read is the durable submission index, so it survives a reopen.
    let reopened = SqliteDetachedJobStore::open(&path).expect("sqlite reopen");
    assert!(
        reopened
            .get_by_submission_key(
                "realm-a",
                &JobSubmissionKey::new("sqlite-submission-key-read").expect("key"),
            )
            .await
            .expect("read after reopen")
            .is_some()
    );
}

/// A `census_live` column that disagrees with the document fails the read.
///
/// The column is a projection of the phase, and a projection with no staleness
/// policy is a second source of truth. The failure mode it would otherwise
/// produce is invisible by construction - a live row marked settled simply
/// stops appearing in the health window - so the guard has to fire on any read
/// that touches the row rather than waiting for the census to notice an
/// absence.
#[tokio::test]
async fn a_stale_census_live_column_fails_closed_on_read() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("jobs.sqlite3");
    let store = SqliteDetachedJobStore::open(&path).expect("open");
    let service = DetachedJobService::new(Arc::new(store.clone()));
    let receipt = service
        .submit(spec("census-drift", RestartClass::NonResumable))
        .await
        .expect("submit");
    assert!(
        DetachedJobStore::get(&store, &receipt.job_id)
            .await
            .expect("read before tampering")
            .is_some()
    );

    let conn = rusqlite::Connection::open(&path).expect("raw open");
    let changed = conn
        .execute(
            "UPDATE detached_jobs SET census_live = 0 WHERE job_id = ?1",
            [receipt.job_id.as_str()],
        )
        .expect("tamper with the projection");
    assert_eq!(changed, 1);
    drop(conn);

    let error = DetachedJobStore::get(&store, &receipt.job_id)
        .await
        .expect_err("a queued job marked settled is a projection that lies");
    assert!(
        format!("{error}").contains("disagree"),
        "the refusal must name the disagreement: {error}"
    );
}

/// Who applies a job's terminal survives reopen. It is admission data, not
/// replay identity: a replay under the same submission key with another value
/// (a newer producer replaying a job committed before the field existed)
/// returns the original job, which keeps the value it was admitted with.
#[tokio::test]
async fn sqlite_reopen_preserves_terminal_application() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("jobs.sqlite3");
    let admitted = spec("terminal-application", RestartClass::Adoptable);
    let job_id = {
        let store = Arc::new(SqliteDetachedJobStore::open(&path).expect("open"));
        DetachedJobService::new(store)
            .submit(admitted.clone())
            .await
            .expect("submit")
            .job_id
    };
    let store = Arc::new(SqliteDetachedJobStore::open(&path).expect("reopen"));
    assert_eq!(
        store
            .get(&job_id)
            .await
            .expect("read")
            .expect("job survives reopen")
            .spec
            .terminal_application,
        meerkat_jobs::JobTerminalApplication::Subscribers
    );

    let replay = DetachedJobService::new(store.clone())
        .submit(admitted.with_terminal_application(meerkat_jobs::JobTerminalApplication::Producer))
        .await
        .expect("a replay with another terminal application is still a replay");
    assert!(replay.deduplicated);
    assert_eq!(replay.job_id, job_id);
    assert_eq!(
        store
            .get(&job_id)
            .await
            .expect("reread")
            .expect("job")
            .spec
            .terminal_application,
        meerkat_jobs::JobTerminalApplication::Subscribers,
        "the original admission stands"
    );
}

/// `terminal_application` is admission data: no compare-and-swap, in either
/// store, may rewrite it after submit.
#[tokio::test]
async fn compare_and_swap_cannot_rewrite_terminal_application() {
    let temp = tempfile::tempdir().expect("tempdir");
    let stores: Vec<Arc<dyn DetachedJobStore>> = vec![
        Arc::new(MemoryDetachedJobStore::new()),
        Arc::new(SqliteDetachedJobStore::open(temp.path().join("jobs.sqlite3")).expect("open")),
    ];
    for store in stores {
        let job_id = DetachedJobService::new(store.clone())
            .submit(
                spec("immutable-terminal-application", RestartClass::Adoptable)
                    .with_terminal_application(meerkat_jobs::JobTerminalApplication::Producer),
            )
            .await
            .expect("submit")
            .job_id;
        let mut rewritten = store.get(&job_id).await.expect("read").expect("job");
        rewritten.spec.terminal_application = meerkat_jobs::JobTerminalApplication::Subscribers;
        let expected_revision = rewritten.revision;
        assert!(
            store
                .compare_and_swap(expected_revision, rewritten)
                .await
                .is_err(),
            "a compare-and-swap cannot change who applies the terminal"
        );
        assert_eq!(
            store
                .get(&job_id)
                .await
                .expect("reread")
                .expect("job")
                .spec
                .terminal_application,
            meerkat_jobs::JobTerminalApplication::Producer
        );
    }
}

/// A person in an OIDC issuer's trust domain, as a host names a requester it
/// authenticated.
fn person(subject: &str) -> meerkat_core::PrincipalRef {
    meerkat_core::PrincipalRef::in_domain(
        meerkat_core::PrincipalKind::Human,
        subject,
        meerkat_core::TrustDomainId::new("oidc-issuer:https://issuer.example")
            .expect("trust domain"),
    )
    .expect("qualified requester")
}

/// A job keeps the requester of the run that submitted it: the sqlite store
/// keeps it across a reopen, both stores read it back, and no
/// compare-and-swap may rewrite it after submit.
#[tokio::test]
async fn a_job_keeps_its_requester_through_the_store() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("jobs.sqlite3");
    let requester = meerkat_core::TurnRequester::carried(person("alice"));
    let admitted =
        spec("requester-reopen", RestartClass::Adoptable).with_requester(Some(requester.clone()));
    let job_id = {
        let store = Arc::new(SqliteDetachedJobStore::open(&path).expect("open"));
        DetachedJobService::new(store)
            .submit(admitted.clone())
            .await
            .expect("submit")
            .job_id
    };
    let reopened = Arc::new(SqliteDetachedJobStore::open(&path).expect("reopen"));
    assert_eq!(
        reopened
            .get(&job_id)
            .await
            .expect("read")
            .expect("job survives reopen")
            .spec
            .requester,
        Some(requester.clone()),
        "the reopened store names the submitting run's requester"
    );

    let stores: Vec<Arc<dyn DetachedJobStore>> =
        vec![Arc::new(MemoryDetachedJobStore::new()), reopened];
    for (index, store) in stores.into_iter().enumerate() {
        let job_id = DetachedJobService::new(store.clone())
            .submit(
                spec(&format!("requester-cas-{index}"), RestartClass::Adoptable)
                    .with_requester(Some(requester.clone())),
            )
            .await
            .expect("submit")
            .job_id;
        let read = store.get(&job_id).await.expect("read").expect("job");
        assert_eq!(
            read.spec.requester,
            Some(requester.clone()),
            "store {index}"
        );
        let mut rewritten = read;
        rewritten.spec.requester = Some(meerkat_core::TurnRequester::direct(person("mallory")));
        let expected_revision = rewritten.revision;
        assert!(
            store
                .compare_and_swap(expected_revision, rewritten)
                .await
                .is_err(),
            "store {index}: a compare-and-swap cannot change whom the job serves"
        );
        assert_eq!(
            store
                .get(&job_id)
                .await
                .expect("reread")
                .expect("job")
                .spec
                .requester,
            Some(requester.clone()),
            "store {index}"
        );
    }
}

/// The requester is part of a submission's replay identity: under one
/// submission key, a replay for another requester, a carried one or none is
/// a submission conflict in either store, and only the same requester
/// replays the admitted job.
#[tokio::test]
async fn a_replay_for_another_requester_conflicts() {
    let temp = tempfile::tempdir().expect("tempdir");
    let stores: Vec<Arc<dyn DetachedJobStore>> = vec![
        Arc::new(MemoryDetachedJobStore::new()),
        Arc::new(SqliteDetachedJobStore::open(temp.path().join("jobs.sqlite3")).expect("open")),
    ];
    for (index, store) in stores.into_iter().enumerate() {
        let service = DetachedJobService::new(store);
        let admitted = spec("requester-replay", RestartClass::Adoptable)
            .with_requester(Some(meerkat_core::TurnRequester::direct(person("alice"))));
        let first = service.submit(admitted.clone()).await.expect("submit");
        for other in [
            Some(meerkat_core::TurnRequester::direct(person("mallory"))),
            Some(meerkat_core::TurnRequester::carried(person("alice"))),
            None,
        ] {
            let error = service
                .submit(admitted.clone().with_requester(other.clone()))
                .await
                .expect_err("a replay for another requester is another submission");
            assert!(
                matches!(error, meerkat_jobs::DetachedJobError::SubmissionConflict),
                "store {index}, requester {other:?}: {error:?}"
            );
        }
        let replay = service
            .submit(admitted)
            .await
            .expect("the same requester replays");
        assert!(replay.deduplicated, "store {index}");
        assert_eq!(replay.job_id, first.job_id, "store {index}");
    }
}

// ---------------------------------------------------------------------------
// Capacity-judged claims
// ---------------------------------------------------------------------------

use meerkat_jobs::{
    CapacityAttemptClaim, JobCapacityLimit, JobCapacityRequest, JobCapacityScope, JobCapacityWait,
    JobPhase, OriginMemberId,
};

const SHELL_RUNNER: &str = "example.shell";

/// The wall clock in Unix milliseconds: the time base of attempt leases, and
/// the one a store judges them by.
fn wall_clock_ms() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after the epoch")
            .as_millis(),
    )
    .expect("milliseconds fit")
}

/// A queued job of `runner` in `realm`, submitted by `member` if one is given.
async fn queued_job(
    service: &DetachedJobService,
    realm: &str,
    key: &str,
    runner: &str,
    member: Option<&str>,
) -> meerkat_jobs::JobId {
    let mut spec = JobSpec::new(
        realm,
        SessionId::new(),
        ExecutionIntentId::new(),
        InteractionLineageId::new(),
        ToolIdentity::new("shell", "v1").expect("tool"),
        RunnerIdentity::new(runner, "v1").expect("runner"),
        RestartClass::NonResumable,
        CanonicalArgumentsHash::new("sha256:capacity").expect("hash"),
        JobSubmissionKey::new(key).expect("key"),
    );
    if let Some(member) = member {
        spec = spec.with_origin_member_id(OriginMemberId::new(member).expect("member"));
    }
    service.submit(spec).await.expect("submit").job_id
}

fn claim_until(claimed_at_ms: u64, lease_expires_at_ms: u64) -> AttemptClaim {
    AttemptClaim::new(
        WorkerId::new("worker-a").expect("worker"),
        claimed_at_ms,
        lease_expires_at_ms,
        RunnerHandleRef::new("handle-a").expect("handle"),
    )
}

fn capacity(limits: Vec<(JobCapacityScope, u64)>) -> JobCapacityRequest {
    JobCapacityRequest::new(
        vec![SHELL_RUNNER.to_string()],
        limits
            .into_iter()
            .map(|(scope, limit)| JobCapacityLimit::new(scope, limit))
            .collect(),
    )
}

/// Both stores, each behind the trait.
fn both_stores(temp: &tempfile::TempDir) -> Vec<(&'static str, Arc<dyn DetachedJobStore>)> {
    vec![
        ("memory", Arc::new(MemoryDetachedJobStore::new())),
        (
            "sqlite",
            Arc::new(
                SqliteDetachedJobStore::open(temp.path().join("capacity.sqlite3"))
                    .expect("sqlite open"),
            ),
        ),
    ]
}

/// Two claims judged against a limit with one place left cannot both take
/// it: the count and the write are one step. The claim that is held leaves
/// its job exactly as it was and names the limit, what was counted and when
/// the counted job's lease runs out.
#[tokio::test]
async fn two_capacity_judged_claims_cannot_both_take_the_last_place() {
    let temp = tempfile::tempdir().expect("tempdir");
    for (name, store) in both_stores(&temp) {
        assert!(store.judges_capacity(), "{name}");
        let service = DetachedJobService::new(store.clone());
        let left = queued_job(&service, "realm-a", "left", SHELL_RUNNER, None).await;
        let right = queued_job(&service, "realm-a", "right", SHELL_RUNNER, None).await;
        let limit = capacity(vec![(JobCapacityScope::Store, 1)]);
        let submitted_revision = store.get(&left).await.expect("read").expect("job").revision;
        let now = wall_clock_ms();
        let lease = now + 60_000;

        let (left_claim, right_claim) = tokio::join!(
            service.claim_attempt_within_capacity(&left, claim_until(now, lease), &limit),
            service.claim_attempt_within_capacity(&right, claim_until(now, lease), &limit),
        );
        let left_claim = left_claim.expect("left answered");
        let right_claim = right_claim.expect("right answered");
        let left_claimed = matches!(left_claim, CapacityAttemptClaim::Claimed(_));
        let right_claimed = matches!(right_claim, CapacityAttemptClaim::Claimed(_));
        assert!(
            left_claimed != right_claimed,
            "{name}: exactly one claim takes the place: {left_claim:?} and {right_claim:?}"
        );
        let (claimed, held, held_job) = if left_claimed {
            (&left, &right_claim, &right)
        } else {
            (&right, &left_claim, &left)
        };
        assert_eq!(
            held,
            &CapacityAttemptClaim::Held {
                scope: JobCapacityScope::Store,
                limit: 1,
                running: 1,
                next_lease_expiry_ms: Some(lease),
            },
            "{name}"
        );
        let claimed = store.get(claimed).await.expect("read").expect("job");
        // A claim takes a queued job straight to running.
        assert_eq!(
            claimed.machine_state.lifecycle_phase,
            JobPhase::Running,
            "{name}"
        );
        let unchanged = store.get(held_job).await.expect("read").expect("job");
        assert_eq!(
            unchanged.machine_state.lifecycle_phase,
            JobPhase::Queued,
            "{name}"
        );
        assert_eq!(unchanged.machine_state.attempt_count, 0, "{name}");
        assert_eq!(
            unchanged.revision, submitted_revision,
            "{name}: nothing was written"
        );
    }
}

/// A limit counts the jobs of its scope only: of the counted runners, held by
/// an attempt whose lease has not run out by the store's own clock, and for a
/// member scope those whose origin member begins with its text. The store
/// scope counts across realm ids: a mob's members submit under a realm id of
/// their own in the host realm's store, and count with the host's own
/// sessions.
#[tokio::test]
async fn a_capacity_limit_counts_its_scope_only() {
    let temp = tempfile::tempdir().expect("tempdir");
    for (name, store) in both_stores(&temp) {
        let service = DetachedJobService::new(store.clone());
        let now = wall_clock_ms();
        let running = |realm: &'static str,
                       key: &'static str,
                       runner: &'static str,
                       member: Option<&'static str>,
                       claimed_at_ms: u64,
                       lease_expires_at_ms: u64| {
            let service = service.clone();
            async move {
                let job = queued_job(&service, realm, key, runner, member).await;
                service
                    .claim_attempt(&job, claim_until(claimed_at_ms, lease_expires_at_ms))
                    .await
                    .expect("claim");
            }
        };
        // Held by an attempt, submitted by a member of mob `ops` under the
        // mob's own realm id.
        running(
            "mob.ops",
            "ops-anna",
            SHELL_RUNNER,
            Some("rt:member:ops:anna:1"),
            now,
            now + 60_000,
        )
        .await;
        // Held by an attempt, submitted by a session of the host realm.
        running(
            "realm-a",
            "host-session",
            SHELL_RUNNER,
            None,
            now,
            now + 50_000,
        )
        .await;
        // Not counted: another runner, and a job whose worker stopped
        // renewing its lease, which ran out five seconds ago.
        running(
            "realm-a",
            "other-runner",
            "example.scan",
            None,
            now,
            now + 60_000,
        )
        .await;
        running(
            "realm-a",
            "lease-over",
            SHELL_RUNNER,
            None,
            now - 10_000,
            now - 5_000,
        )
        .await;

        let ops = || JobCapacityScope::OriginMemberPrefix("rt:member:ops:".to_string());
        let try_claim = |key: &'static str,
                         member: Option<&'static str>,
                         limits: Vec<(JobCapacityScope, u64)>| {
            let service = service.clone();
            async move {
                let job = queued_job(&service, "realm-a", key, SHELL_RUNNER, member).await;
                service
                    .claim_attempt_within_capacity(
                        &job,
                        claim_until(now, now + 70_000),
                        &capacity(limits),
                    )
                    .await
                    .expect("answered")
            }
        };

        // The store counts two jobs, one under each realm id: the lease that
        // ran out and the other runner are not counted. The earlier of the
        // two live leases is named.
        assert_eq!(
            try_claim("store-full", None, vec![(JobCapacityScope::Store, 2)]).await,
            CapacityAttemptClaim::Held {
                scope: JobCapacityScope::Store,
                limit: 2,
                running: 2,
                next_lease_expiry_ms: Some(now + 50_000),
            },
            "{name}"
        );
        // A second member of mob `ops` is held by the mob's limit, judged
        // before the store's, which has room.
        assert_eq!(
            try_claim(
                "ops-ben",
                Some("rt:member:ops:ben:1"),
                vec![(ops(), 1), (JobCapacityScope::Store, 5)]
            )
            .await,
            CapacityAttemptClaim::Held {
                scope: ops(),
                limit: 1,
                running: 1,
                next_lease_expiry_ms: Some(now + 60_000),
            },
            "{name}"
        );
        // A member of a mob whose id only begins with `ops` is another
        // scope and takes a place.
        assert!(
            matches!(
                try_claim(
                    "ops-two-cara",
                    Some("rt:member:ops-two:cara:1"),
                    vec![(
                        JobCapacityScope::OriginMemberPrefix("rt:member:ops-two:".to_string()),
                        1
                    )]
                )
                .await,
                CapacityAttemptClaim::Claimed(_)
            ),
            "{name}"
        );
    }
}

/// The scope that holds a job back is the machine's own state: it is
/// recorded on a queued job only, survives a reopen, and is cleared by the
/// claim.
#[tokio::test]
async fn a_held_job_records_its_scope_until_it_is_claimed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("held.sqlite3");
    let store = Arc::new(SqliteDetachedJobStore::open(&path).expect("open"));
    let service = DetachedJobService::new(store.clone());
    let job = queued_job(&service, "realm-a", "held", SHELL_RUNNER, None).await;

    let refused = service
        .hold_for_capacity(&job, JobCapacityWait::NotWaiting)
        .await
        .expect_err("a hold names the scope that holds");
    assert!(
        matches!(
            refused,
            meerkat_jobs::DetachedJobError::InvalidTransition { .. }
        ),
        "{refused:?}"
    );
    let held = service
        .hold_for_capacity(&job, JobCapacityWait::Realm)
        .await
        .expect("hold");
    assert_eq!(held.phase, JobPhase::Queued);
    drop(service);
    drop(store);

    let store = Arc::new(SqliteDetachedJobStore::open(&path).expect("reopen"));
    let service = DetachedJobService::new(store.clone());
    let stored = store.get(&job).await.expect("read").expect("job");
    assert_eq!(stored.machine_state.capacity_wait, JobCapacityWait::Realm);
    assert_eq!(stored.machine_state.lifecycle_phase, JobPhase::Queued);

    service
        .claim_attempt(&job, claim_until(1_000, 9_000))
        .await
        .expect("claim");
    let claimed = store.get(&job).await.expect("read").expect("job");
    assert_eq!(
        claimed.machine_state.capacity_wait,
        JobCapacityWait::NotWaiting,
        "the claim clears the record"
    );
    let refused = service
        .hold_for_capacity(&job, JobCapacityWait::Session)
        .await
        .expect_err("only a queued job is held for capacity");
    assert!(
        matches!(
            refused,
            meerkat_jobs::DetachedJobError::InvalidTransition { .. }
        ),
        "{refused:?}"
    );
}

/// A store written before capacity-judged claims existed implements only
/// the required methods. It still compiles, says that it judges no capacity,
/// and refuses a capacity-judged claim without writing.
struct StoreWithoutCapacity(MemoryDetachedJobStore);

#[async_trait::async_trait]
impl DetachedJobStore for StoreWithoutCapacity {
    async fn insert_deduplicated(
        &self,
        job: meerkat_jobs::StoredJob,
    ) -> Result<meerkat_jobs::InsertJobOutcome, meerkat_jobs::DetachedJobError> {
        DetachedJobStore::insert_deduplicated(&self.0, job).await
    }

    async fn get(
        &self,
        job_id: &meerkat_jobs::JobId,
    ) -> Result<Option<meerkat_jobs::StoredJob>, meerkat_jobs::DetachedJobError> {
        DetachedJobStore::get(&self.0, job_id).await
    }

    async fn compare_and_swap(
        &self,
        expected_revision: u64,
        replacement: meerkat_jobs::StoredJob,
    ) -> Result<meerkat_jobs::StoredJob, meerkat_jobs::DetachedJobError> {
        DetachedJobStore::compare_and_swap(&self.0, expected_revision, replacement).await
    }

    async fn list_pending_outbox(
        &self,
        limit: usize,
    ) -> Result<Vec<meerkat_jobs::JobOutboxEntry>, meerkat_jobs::DetachedJobError> {
        DetachedJobStore::list_pending_outbox(&self.0, limit).await
    }

    async fn list_for_origin(
        &self,
        realm_id: &str,
        origin_session_id: &SessionId,
        limit: usize,
    ) -> Result<Vec<meerkat_jobs::StoredJob>, meerkat_jobs::DetachedJobError> {
        DetachedJobStore::list_for_origin(&self.0, realm_id, origin_session_id, limit).await
    }

    async fn list_all(
        &self,
        limit: usize,
    ) -> Result<Vec<meerkat_jobs::StoredJob>, meerkat_jobs::DetachedJobError> {
        DetachedJobStore::list_all(&self.0, limit).await
    }

    async fn count_pending_outbox_jobs(
        &self,
        realm_id: Option<&str>,
    ) -> Result<u64, meerkat_jobs::DetachedJobError> {
        DetachedJobStore::count_pending_outbox_jobs(&self.0, realm_id).await
    }

    async fn list_census_candidates(
        &self,
        realm_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<meerkat_jobs::StoredJob>, meerkat_jobs::DetachedJobError> {
        DetachedJobStore::list_census_candidates(&self.0, realm_id, limit).await
    }

    fn is_persistent(&self) -> bool {
        false
    }

    fn outbox_commit_signal(&self) -> meerkat_jobs::JobOutboxCommitSignal {
        self.0.outbox_commit_signal()
    }
}

#[tokio::test]
async fn a_store_without_capacity_judgement_says_so_and_writes_nothing() {
    let store: Arc<dyn DetachedJobStore> =
        Arc::new(StoreWithoutCapacity(MemoryDetachedJobStore::new()));
    assert!(!store.judges_capacity());
    let service = DetachedJobService::new(store.clone());
    let job = queued_job(&service, "realm-a", "plain", SHELL_RUNNER, None).await;
    let submitted_revision = store.get(&job).await.expect("read").expect("job").revision;

    let refused = service
        .claim_attempt_within_capacity(
            &job,
            claim_until(1_000, 9_000),
            &capacity(vec![(JobCapacityScope::Store, 1)]),
        )
        .await
        .expect_err("a store that judges no capacity refuses the claim");
    assert!(
        matches!(refused, meerkat_jobs::DetachedJobError::Store(_)),
        "{refused:?}"
    );
    let stored = store.get(&job).await.expect("read").expect("job");
    assert_eq!(stored.machine_state.lifecycle_phase, JobPhase::Queued);
    assert_eq!(stored.revision, submitted_revision);
}
