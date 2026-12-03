#![allow(clippy::expect_used)]

//! A job that a release without the end facts claimed, ended by this one.
//!
//! 0.9.19 wrote the job machine's state without `end_host_event` and
//! `end_taken_by_completed_run`. A job it claimed and left running is ended
//! by the release that reads the record next. That end cannot have been
//! emitted before, so its one host event is claimed like any other.

use std::path::Path;
use std::sync::Arc;

use meerkat_core::SessionId;
use meerkat_jobs::{
    AttemptClaim, AttemptWriteAuthority, CanonicalArgumentsHash, DetachedJobService,
    ExecutionIntentId, InteractionLineageId, JobEndHostEventClaim, JobId, JobSpec,
    JobSubmissionKey, RestartClass, RunnerHandleRef, RunnerIdentity, SqliteDetachedJobStore,
    ToolIdentity, WorkerId,
};

/// The members of the job machine's stored state as 0.9.19 wrote them: a
/// copy of the member names of its store's `PersistedMachineState`
/// (crates/meerkat-jobs/src/sqlite_store.rs at the tag v0.9.19, lines 124 to
/// 157), sorted.
const RELEASED_MACHINE_STATE_MEMBERS: &[&str] = &[
    "attempt_count",
    "cancel_requested",
    "checkpoint_ref",
    "current_attempt_id",
    "current_fence",
    "current_worker_id",
    "delivery_sequence",
    "heartbeat_at_ms",
    "job_id",
    "lease_expired",
    "lease_expires_at_ms",
    "lifecycle_phase",
    "notification_applied",
    "notification_delivery_ids",
    "notification_id_by_key",
    "notification_idempotency_keys",
    "notification_ids",
    "notification_sequences",
    "progress_cursor",
    "restart_class",
    "retry_due_at_ms",
    "runner_handle",
    "terminal_delivery_applied",
    "terminal_delivery_sequence",
    "terminal_kind",
];

/// Rewrites the stored document of `job` into the form 0.9.19 wrote: the
/// machine state loses the two end facts and holds exactly the released
/// members. Returns the phase the document holds.
fn rewrite_in_the_released_form(database: &Path, job: &JobId) -> String {
    let connection = rusqlite::Connection::open(database).expect("open the jobs database");
    let stored: Vec<u8> = connection
        .query_row(
            "SELECT job_json FROM detached_jobs WHERE job_id = ?1",
            [job.to_string()],
            |row| row.get(0),
        )
        .expect("the job's stored document");
    let mut document: serde_json::Value =
        serde_json::from_slice(&stored).expect("the stored document is JSON");
    let state = document["job"]["machine_state"]
        .as_object_mut()
        .expect("the document holds the machine state");
    assert!(
        state.remove("end_host_event").is_some(),
        "this release writes the host event fact"
    );
    assert!(
        state.remove("end_taken_by_completed_run").is_some(),
        "this release writes the take fact"
    );
    let mut members: Vec<&str> = state.keys().map(String::as_str).collect();
    members.sort_unstable();
    assert_eq!(
        members, RELEASED_MACHINE_STATE_MEMBERS,
        "without the two end facts the machine state is not the released form"
    );
    let phase = state["lifecycle_phase"]
        .as_str()
        .expect("the phase is a string")
        .to_string();
    let rewritten = serde_json::to_vec(&document).expect("encode the document");
    let changed = connection
        .execute(
            "UPDATE detached_jobs SET job_json = ?1 WHERE job_id = ?2",
            rusqlite::params![rewritten, job.to_string()],
        )
        .expect("write the released form");
    assert_eq!(changed, 1, "one job row is rewritten");
    phase
}

fn spec(key: &str) -> JobSpec {
    JobSpec::new(
        "realm-a",
        SessionId::new(),
        ExecutionIntentId::new(),
        InteractionLineageId::new(),
        ToolIdentity::new("scan", "v1").expect("tool"),
        RunnerIdentity::new("runner.scan", "v1").expect("runner"),
        RestartClass::NonResumable,
        CanonicalArgumentsHash::new("sha256:args").expect("hash"),
        JobSubmissionKey::new(key).expect("key"),
    )
}

/// The job is claimed, its record is put into the released form while it
/// runs, and this release then completes it. The end's host event is claimed
/// once: the first claim records it, the second finds it recorded.
#[tokio::test]
async fn a_job_claimed_in_the_released_form_and_ended_now_has_its_end_event_claimed_once() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = temp.path().join("jobs.sqlite3");
    let store = Arc::new(SqliteDetachedJobStore::open(&database).expect("open"));
    let service = DetachedJobService::new(store);
    let job = service
        .submit(spec("claimed-by-the-release-before"))
        .await
        .expect("submit")
        .job_id;
    let claim = service
        .claim_attempt(
            &job,
            AttemptClaim::new(
                WorkerId::new("worker-a").expect("worker"),
                100,
                1_000,
                RunnerHandleRef::new("runner:live").expect("handle"),
            ),
        )
        .await
        .expect("claim");

    let phase = rewrite_in_the_released_form(&database, &job);
    assert_eq!(phase, "running", "the released record is of a running job");

    service
        .complete_attempt(&job, AttemptWriteAuthority::from(&claim), 900, None)
        .await
        .expect("this release completes the job");

    assert_eq!(
        service
            .claim_end_host_event(&job)
            .await
            .expect("the first claim is answered"),
        JobEndHostEventClaim::RecordedNow,
        "an end committed by this release got no host event"
    );
    assert_eq!(
        service
            .claim_end_host_event(&job)
            .await
            .expect("the second claim is answered"),
        JobEndHostEventClaim::RecordedBefore,
        "the end's host event was claimed twice"
    );
}

/// A job that the earlier release also ENDED stays untracked: nothing is
/// known of its event, and none is claimed on a guess.
#[tokio::test]
async fn a_job_ended_in_the_released_form_stays_untracked() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = temp.path().join("jobs.sqlite3");
    let store = Arc::new(SqliteDetachedJobStore::open(&database).expect("open"));
    let service = DetachedJobService::new(store);
    let job = service
        .submit(spec("ended-by-the-release-before"))
        .await
        .expect("submit")
        .job_id;
    let claim = service
        .claim_attempt(
            &job,
            AttemptClaim::new(
                WorkerId::new("worker-a").expect("worker"),
                100,
                1_000,
                RunnerHandleRef::new("runner:live").expect("handle"),
            ),
        )
        .await
        .expect("claim");
    service
        .complete_attempt(&job, AttemptWriteAuthority::from(&claim), 900, None)
        .await
        .expect("complete");

    let phase = rewrite_in_the_released_form(&database, &job);
    assert_eq!(phase, "succeeded", "the released record is of an ended job");

    for _ in 0..2 {
        assert_eq!(
            service
                .claim_end_host_event(&job)
                .await
                .expect("the claim is answered"),
            JobEndHostEventClaim::Untracked,
            "an end the earlier release committed was claimed on a guess"
        );
    }
}
