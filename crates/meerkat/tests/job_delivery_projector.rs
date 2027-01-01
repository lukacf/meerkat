#![allow(clippy::expect_used)]

#[path = "job_delivery_projector/concurrent_projection.rs"]
mod concurrent_projection;
#[path = "job_delivery_projector/local_settlement.rs"]
mod local_settlement;
#[path = "job_delivery_projector/recipient_routing.rs"]
mod recipient_routing;

use std::sync::Arc;

use meerkat::{
    AttemptClaim, CanonicalArgumentsHash, DetachedJobService, DetachedJobStore,
    InteractionLineageId, JobDeliveryApplication, JobDeliveryApplyError, JobDeliveryKind,
    JobDeliverySink, JobDeliveryTargets, JobId, JobNotification, JobNotificationDeliveryPayload,
    JobOutboxProjector, JobResultRef, JobRuntimeDeliveryApplier, JobSpec, JobSubmissionKey,
    JobSubscription, JobSubscriptionId, JobTerminalDeliveryPayload, JobTerminalResult,
    MemoryDetachedJobStore, RestartClass, RunnerHandleRef, RunnerIdentity, SessionId, ToolIdentity,
    WorkerId,
};
use meerkat_core::HandlingMode;
use meerkat_runtime::{
    InMemoryRuntimeStore, LogicalRuntimeId, RuntimeDeliveryId, RuntimeDeliveryInbox,
    RuntimeDeliveryKind, RuntimeDeliverySubmission,
};
use meerkat_tools::builtin::shell::ShellJobDeliveryProjector;
use tokio::sync::Mutex;

#[derive(Default)]
struct RecordingDeliverySink {
    applications: Mutex<Vec<JobDeliveryApplication>>,
}

#[async_trait::async_trait]
impl JobDeliverySink for RecordingDeliverySink {
    async fn apply(
        &self,
        application: JobDeliveryApplication,
    ) -> Result<(), JobDeliveryApplyError> {
        self.applications.lock().await.push(application);
        Ok(())
    }
}

/// Rejects every delivery for one designated job until healed; records the
/// job ids of accepted deliveries in application order.
#[derive(Default)]
struct SelectivePoisonSink {
    poisoned: std::sync::Mutex<Option<JobId>>,
    applications: Mutex<Vec<JobId>>,
}

impl SelectivePoisonSink {
    fn poison(&self, job_id: JobId) {
        *self.poisoned.lock().expect("poison lock") = Some(job_id);
    }

    fn heal(&self) {
        *self.poisoned.lock().expect("poison lock") = None;
    }
}

#[async_trait::async_trait]
impl JobDeliverySink for SelectivePoisonSink {
    async fn apply(
        &self,
        application: JobDeliveryApplication,
    ) -> Result<(), JobDeliveryApplyError> {
        let job_id = match &application {
            JobDeliveryApplication::Record { job_id, .. }
            | JobDeliveryApplication::Notification { job_id, .. }
            | JobDeliveryApplication::Event { job_id, .. } => job_id.clone(),
        };
        if self.poisoned.lock().expect("poison lock").as_ref() == Some(&job_id) {
            return Err(JobDeliveryApplyError::Infrastructure(format!(
                "sink rejects deliveries for job {job_id}"
            )));
        }
        self.applications.lock().await.push(job_id);
        Ok(())
    }
}

fn spec(key: &str, session_id: SessionId) -> JobSpec {
    spec_for_realm("default", key, session_id)
}

fn spec_for_realm(realm_id: &str, key: &str, session_id: SessionId) -> JobSpec {
    JobSpec::new(
        realm_id,
        session_id,
        meerkat::ExecutionIntentId::new(),
        InteractionLineageId::new(),
        ToolIdentity::new("shell", "1").expect("tool"),
        RunnerIdentity::new("durable-shell", "1").expect("runner"),
        RestartClass::Adoptable,
        CanonicalArgumentsHash::new(format!("hash-{key}")).expect("hash"),
        JobSubmissionKey::new(key).expect("submission key"),
    )
}

#[tokio::test]
async fn realm_scoped_projection_leaves_other_realm_outbox_pending() {
    let job_store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(job_store.clone());
    let session_id = SessionId::new();
    let local = completed_job(&jobs, session_id.clone(), "local").await;

    let foreign_receipt = jobs
        .submit(spec_for_realm("other", "foreign", session_id.clone()))
        .await
        .expect("submit foreign job");
    let foreign_claim = jobs
        .claim_attempt(
            &foreign_receipt.job_id,
            AttemptClaim::new(
                WorkerId::new("worker-other").expect("worker"),
                1,
                100,
                RunnerHandleRef::new("runner-other").expect("handle"),
            ),
        )
        .await
        .expect("claim foreign job");
    jobs.complete_attempt(
        &foreign_receipt.job_id,
        (&foreign_claim).into(),
        2,
        Some(JobResultRef::new("foreign-result").expect("result")),
    )
    .await
    .expect("complete foreign job");

    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
    let projector = JobOutboxProjector::new_for_realm(job_store.clone(), inbox.clone(), "default");
    let pass = projector
        .project_pending(10)
        .await
        .expect("project local realm");

    assert!(pass.is_fully_projected());
    assert_eq!(pass.projected.len(), 1);
    assert_eq!(pass.projected[0].job_id, local);
    assert!(
        jobs.get(&foreign_receipt.job_id)
            .await
            .expect("load foreign")
            .expect("foreign job")
            .outbox
            .iter()
            .any(|entry| !entry.applied)
    );
}

/// A runtime holding committed-but-undrained deliveries is counted even when
/// no job row points at it.
///
/// This is the miss, not a lag. The old backlog probe built its candidate
/// session set from `job_store.list_all(10_000)` and then asked each of those
/// sessions for its pending inbox. Every delivery verb on `RuntimeStore` is
/// per-runtime, so that derived set was the only thing standing between the
/// probe and the rows - and a session whose jobs aged out of that bounded,
/// `ORDER BY job_id` window contributed nothing while still holding undrained
/// deliveries. Accepted-and-undrained is the field symptom, so the probe was
/// blind to exactly the state it existed to report.
///
/// The fixture is the endpoint of that aging: inbox rows with no job rows at
/// all. The old algorithm is reproduced inline as a control so the two answers
/// sit next to each other - `0` from the derived set, `2` from the delivery
/// authority.
#[tokio::test]
async fn undrained_deliveries_are_counted_for_runtimes_no_job_row_names() {
    let job_store = Arc::new(MemoryDetachedJobStore::new());
    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));

    let orphaned_session = SessionId::new();
    let orphaned_runtime = LogicalRuntimeId::for_session(&orphaned_session);
    for sequence in 1..=2_u64 {
        inbox
            .submit(
                &orphaned_runtime,
                RuntimeDeliverySubmission::new(
                    RuntimeDeliveryId::new(format!("delivery-{sequence}")).expect("delivery id"),
                    RuntimeDeliveryKind::JobTerminal,
                    "job-source",
                    sequence,
                    "lineage",
                    b"payload".to_vec(),
                )
                .expect("submission"),
            )
            .await
            .expect("submit delivery");
    }

    // Control: the pre-fix discovery path. The candidate set comes from job
    // rows, and there are none, so the loop never asks the inbox anything.
    let jobs = job_store.list_all(10_000).await.expect("list jobs");
    assert!(
        jobs.is_empty(),
        "fixture precondition: the jobs whose deliveries these are have aged out"
    );
    let mut derived_from_jobs = 0_u64;
    for job in &jobs {
        let pending = inbox
            .list_pending(
                &LogicalRuntimeId::for_session(&job.spec.origin_session_id),
                10_000,
            )
            .await
            .expect("pending");
        derived_from_jobs += u64::try_from(pending.len()).expect("count");
    }
    assert_eq!(
        derived_from_jobs, 0,
        "a session set derived from job rows cannot see these rows at all"
    );

    assert_eq!(
        inbox
            .pending_delivery_total()
            .await
            .expect("cross-runtime pending total"),
        2,
        "the delivery authority knows about runtimes no job row names"
    );

    // Draining is what clears it - the count tracks the generated cursor, not
    // the presence of rows (inbox rows are retained after application).
    let pending = inbox
        .list_pending(&orphaned_runtime, 10)
        .await
        .expect("pending");
    inbox
        .mark_applied(
            &orphaned_runtime,
            pending[0].submission.delivery_id(),
            pending[0].sequence,
        )
        .await
        .expect("mark applied");
    assert_eq!(
        inbox
            .pending_delivery_total()
            .await
            .expect("cross-runtime pending total after drain"),
        1
    );
}

/// A store where durable delivery was never used answers a readable zero.
///
/// The known negative for the probe: no delivery domain on disk is not an
/// unreadable dimension and must not publish a fault.
#[tokio::test]
async fn a_store_with_no_delivery_state_reports_zero_rather_than_failing() {
    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
    assert_eq!(
        inbox
            .pending_delivery_total()
            .await
            .expect("empty store is readable"),
        0
    );
}

async fn completed_job(jobs: &DetachedJobService, session_id: SessionId, key: &str) -> JobId {
    completed_job_in_realm(jobs, "default", session_id, key).await
}

async fn completed_job_in_realm(
    jobs: &DetachedJobService,
    realm_id: &str,
    session_id: SessionId,
    key: &str,
) -> JobId {
    let receipt = jobs
        .submit(spec_for_realm(realm_id, key, session_id))
        .await
        .expect("submit");
    let claim = jobs
        .claim_attempt(
            &receipt.job_id,
            AttemptClaim::new(
                WorkerId::new("worker").expect("worker"),
                1,
                100,
                RunnerHandleRef::new("runner-handle").expect("handle"),
            ),
        )
        .await
        .expect("claim");
    jobs.complete_attempt(
        &receipt.job_id,
        (&claim).into(),
        2,
        Some(JobResultRef::new("result").expect("result")),
    )
    .await
    .expect("complete");
    receipt.job_id
}

/// Per-session builds bind the shared default projector to the session's
/// build realm via `bound_to_realm` (mob members build under `mob.<mob_id>`).
/// The bound projector must deliver terminal shell projections for its own
/// realm and keep failing closed on jobs stamped with a foreign realm.
#[tokio::test]
async fn build_realm_bound_shell_projection_delivers_own_realm_and_fails_closed_on_foreign() {
    let job_store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(job_store.clone());
    let session_id = SessionId::new();

    let mob_job =
        completed_job_in_realm(&jobs, "mob.test-mob", session_id.clone(), "mob-local").await;
    let foreign_job =
        completed_job_in_realm(&jobs, "other.realm", session_id.clone(), "foreign").await;

    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
    let projector =
        JobOutboxProjector::new(job_store.clone(), inbox.clone()).bound_to_realm("mob.test-mob");

    ShellJobDeliveryProjector::project_job(&projector, mob_job.as_str())
        .await
        .expect("project own-realm terminal delivery");
    let delivered = job_store
        .get(&mob_job)
        .await
        .expect("load mob job")
        .expect("mob job");
    assert!(
        !delivered.outbox.is_empty() && delivered.outbox.iter().all(|entry| entry.applied),
        "own-realm terminal outbox must be fully applied"
    );
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let pending = inbox
        .list_pending(&runtime_id, usize::MAX)
        .await
        .expect("list pending deliveries");
    assert!(
        pending
            .iter()
            .any(|record| record.submission.delivery_id().as_str() == mob_job.as_str()),
        "own-realm JobTerminal delivery must reach the origin session inbox"
    );

    let error = ShellJobDeliveryProjector::project_job(&projector, foreign_job.as_str())
        .await
        .expect_err("foreign-realm projection must fail closed");
    assert!(
        error.contains("outside projector realm"),
        "unexpected projection error: {error}"
    );
    let ack_error =
        ShellJobDeliveryProjector::acknowledge_applied(&projector, foreign_job.as_str())
            .await
            .expect_err("foreign-realm acknowledgement must fail closed");
    assert!(
        ack_error.contains("outside projector realm"),
        "unexpected acknowledgement error: {ack_error}"
    );
    let foreign = job_store
        .get(&foreign_job)
        .await
        .expect("load foreign job")
        .expect("foreign job");
    assert!(
        foreign.outbox.iter().any(|entry| !entry.applied),
        "foreign-realm outbox must stay pending"
    );
}

async fn notified_job(jobs: &DetachedJobService, session_id: SessionId, key: &str) -> JobId {
    let receipt = jobs.submit(spec(key, session_id)).await.expect("submit");
    let claim = jobs
        .claim_attempt(
            &receipt.job_id,
            AttemptClaim::new(
                WorkerId::new("monitor-worker").expect("worker"),
                1,
                100,
                RunnerHandleRef::new("monitor-handle").expect("handle"),
            ),
        )
        .await
        .expect("claim");
    jobs.emit_notification(
        &receipt.job_id,
        (&claim).into(),
        2,
        JobNotification::new(
            "notification-1",
            "monitor:release:v1",
            "Release observed",
            "Meerkat v1 is available.",
        )
        .expect("notification"),
    )
    .await
    .expect("emit notification");
    receipt.job_id
}

#[tokio::test]
async fn nonterminal_notification_is_durable_and_replays_after_runtime_insert_crash() {
    let job_store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(job_store.clone());
    let session_id = SessionId::new();
    let job_id = notified_job(&jobs, session_id.clone(), "notification-replay").await;
    let pending = job_store
        .list_pending_outbox(10)
        .await
        .expect("job outbox")
        .pop()
        .expect("notification delivery");

    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
    let projector = JobOutboxProjector::new(job_store.clone(), inbox.clone());
    let prepared = projector
        .prepare(&pending)
        .await
        .expect("prepare notification");
    assert_eq!(
        prepared.submission.kind(),
        meerkat_runtime::RuntimeDeliveryKind::JobNotification
    );
    assert_eq!(
        prepared.submission.delivery_id(),
        &RuntimeDeliveryId::new(format!("{job_id}:notification:notification-1"))
            .expect("delivery id")
    );
    let first = inbox
        .submit(&prepared.runtime_id, prepared.submission.clone())
        .await
        .expect("runtime commit");

    let pass = projector.project_pending(10).await.expect("retry project");
    assert!(pass.is_fully_projected());
    assert_eq!(pass.projected.len(), 1);
    assert_eq!(pass.projected[0].runtime_sequence, first.sequence);
    assert!(pass.projected[0].runtime_deduplicated);

    let job = jobs.get(&job_id).await.expect("load").expect("job");
    assert!(job.terminal_result.is_none());
    assert!(job.outbox[0].applied);
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let runtime_entries = inbox
        .list_pending(&runtime_id, 10)
        .await
        .expect("runtime inbox");
    assert_eq!(runtime_entries.len(), 1);
    let payload: JobNotificationDeliveryPayload =
        serde_json::from_slice(runtime_entries[0].submission.payload()).expect("typed payload");
    assert_eq!(payload.job_id, job_id);
    assert_eq!(payload.delivery_sequence, 1);
    assert_eq!(payload.notification.title(), "Release observed");
    assert_eq!(payload.notification.body(), "Meerkat v1 is available.");
}

#[tokio::test]
async fn subscription_application_keeps_notifications_turn_free_and_events_canonical() {
    let job_store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(job_store.clone());
    let origin = SessionId::new();
    let event_session = SessionId::new();
    let receipt = jobs
        .submit(spec("subscription-application", origin.clone()))
        .await
        .expect("submit");
    jobs.subscribe(
        &receipt.job_id,
        JobSubscription::new(
            JobSubscriptionId::new("notify-origin").expect("id"),
            origin.clone(),
            JobDeliveryKind::Notification,
        ),
    )
    .await
    .expect("subscribe notification");
    jobs.subscribe(
        &receipt.job_id,
        JobSubscription::new(
            JobSubscriptionId::new("event-peer").expect("id"),
            event_session.clone(),
            JobDeliveryKind::Event {
                handling_mode: HandlingMode::Queue,
            },
        ),
    )
    .await
    .expect("subscribe event");
    let claim = jobs
        .claim_attempt(
            &receipt.job_id,
            AttemptClaim::new(
                WorkerId::new("monitor-worker").expect("worker"),
                1,
                100,
                RunnerHandleRef::new("monitor-handle").expect("handle"),
            ),
        )
        .await
        .expect("claim");
    jobs.emit_notification(
        &receipt.job_id,
        (&claim).into(),
        2,
        JobNotification::new("n1", "condition:1", "Condition met", "Review me")
            .expect("notification"),
    )
    .await
    .expect("emit");

    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
    let projector = JobOutboxProjector::new(job_store, inbox.clone());
    projector.project_pending(10).await.expect("project");
    let sink = Arc::new(RecordingDeliverySink::default());
    let applier = JobRuntimeDeliveryApplier::new(inbox.clone(), sink.clone());
    let runtime_id = LogicalRuntimeId::for_session(&origin);
    let drain = applier.apply_pending(&runtime_id, 10).await.expect("apply");
    assert!(drain.is_fully_drained());
    assert_eq!(drain.applied.len(), 1);
    assert_eq!(drain.applied[0].applications, 2);
    let retry = applier
        .apply_pending(&runtime_id, 10)
        .await
        .expect("idempotent retry");
    assert!(retry.is_fully_drained());
    assert!(retry.applied.is_empty());

    let applications = sink.applications.lock().await.clone();
    assert!(matches!(
        &applications[0],
        JobDeliveryApplication::Notification { subscription, .. }
            if subscription.session_id() == &origin
    ));
    assert!(matches!(
        &applications[1],
        JobDeliveryApplication::Event {
            subscription,
            handling_mode: HandlingMode::Queue,
            ..
        } if subscription.session_id() == &event_session
    ));
}

#[tokio::test]
async fn crash_before_runtime_insert_leaves_job_delivery_retryable() {
    let job_store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(job_store.clone());
    let session_id = SessionId::new();
    let job_id = completed_job(&jobs, session_id.clone(), "before-insert").await;
    let before = jobs.get(&job_id).await.expect("load").expect("job exists");

    assert_eq!(
        job_store
            .list_pending_outbox(10)
            .await
            .expect("job outbox")
            .len(),
        1
    );

    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
    let projector = JobOutboxProjector::new(job_store.clone(), inbox.clone());
    let pass = projector.project_pending(10).await.expect("project");
    assert!(pass.is_fully_projected());
    assert_eq!(pass.projected.len(), 1);

    let job = jobs.get(&job_id).await.expect("load").expect("job exists");
    assert!(job.outbox[0].applied);
    assert_eq!(job.attempt_count, before.attempt_count);
    assert_eq!(job.current_fence, before.current_fence);
    assert_eq!(job.current_attempt_id, before.current_attempt_id);
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let deliveries = inbox
        .list_pending(&runtime_id, 10)
        .await
        .expect("runtime inbox");
    assert_eq!(deliveries.len(), 1);
    let payload: JobTerminalDeliveryPayload =
        serde_json::from_slice(deliveries[0].submission.payload()).expect("typed payload");
    assert_eq!(payload.job_id, job_id);
    assert_eq!(payload.delivery_sequence, 1);
    assert_eq!(
        payload.terminal_result,
        JobTerminalResult::Succeeded {
            result_ref: Some(JobResultRef::new("result").expect("result"))
        }
    );
}

#[tokio::test]
async fn crash_after_runtime_insert_before_job_ack_reuses_the_same_delivery_and_feed_sequence() {
    let job_store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(job_store.clone());
    let session_id = SessionId::new();
    let job_id = completed_job(&jobs, session_id.clone(), "after-insert").await;
    let pending = job_store
        .list_pending_outbox(10)
        .await
        .expect("job outbox")
        .pop()
        .expect("pending delivery");

    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
    let projector = JobOutboxProjector::new(job_store.clone(), inbox.clone());
    let prepared = projector.prepare(&pending).await.expect("prepare delivery");
    let first = inbox
        .submit(&prepared.runtime_id, prepared.submission.clone())
        .await
        .expect("runtime commit");

    // Simulated crash: no job-outbox acknowledgement happened.
    assert_eq!(
        job_store
            .list_pending_outbox(10)
            .await
            .expect("still pending")
            .len(),
        1
    );

    let pass = projector.project_pending(10).await.expect("retry project");
    assert!(pass.is_fully_projected());
    assert_eq!(pass.projected.len(), 1);
    assert_eq!(pass.projected[0].runtime_sequence, first.sequence);
    assert!(pass.projected[0].runtime_deduplicated);
    assert!(
        job_store
            .list_pending_outbox(10)
            .await
            .expect("acknowledged")
            .is_empty()
    );

    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let runtime_entries = inbox
        .list_pending(&runtime_id, 10)
        .await
        .expect("runtime inbox");
    assert_eq!(runtime_entries.len(), 1);
    assert_eq!(runtime_entries[0].sequence, first.sequence);
    assert_eq!(
        runtime_entries[0].submission.delivery_id(),
        &RuntimeDeliveryId::new(job_id.as_str()).expect("delivery id")
    );
}

#[tokio::test]
async fn runtime_cursor_advances_only_after_completion_feed_projection_acknowledgement() {
    let job_store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(job_store.clone());
    let session_id = SessionId::new();
    let job_id = completed_job(&jobs, session_id.clone(), "agent-applied").await;
    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
    let projector = JobOutboxProjector::new(job_store, inbox.clone());

    projector.project_pending(10).await.expect("runtime commit");
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    assert_eq!(
        inbox
            .list_pending(&runtime_id, 10)
            .await
            .expect("pending")
            .len(),
        1
    );

    projector
        .acknowledge_applied(job_id.as_str())
        .await
        .expect("completion-feed projection acknowledgement");
    projector
        .acknowledge_applied(job_id.as_str())
        .await
        .expect("idempotent repeated acknowledgement");
    assert!(
        inbox
            .list_pending(&runtime_id, 10)
            .await
            .expect("pending")
            .is_empty()
    );
}

#[tokio::test]
async fn shell_projection_targets_requested_job_beyond_a_global_batch_boundary() {
    let job_store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(job_store.clone());
    let session_id = SessionId::new();
    let mut job_ids = Vec::new();
    for index in 0..300 {
        job_ids.push(completed_job(&jobs, session_id.clone(), &format!("batch-{index:03}")).await);
    }
    let target = job_ids.last().expect("target").clone();
    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
    let projector = JobOutboxProjector::new(job_store.clone(), inbox.clone());

    ShellJobDeliveryProjector::project_job(&projector, target.as_str())
        .await
        .expect("project exact job");

    let target_job = jobs.get(&target).await.expect("load").expect("target job");
    assert!(target_job.outbox[0].applied);
    let first_job = jobs
        .get(job_ids.first().expect("first"))
        .await
        .expect("load")
        .expect("first job");
    assert!(
        !first_job.outbox[0].applied,
        "exact projection must not claim success after projecting unrelated jobs"
    );
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let runtime_entries = inbox
        .list_pending(&runtime_id, 10)
        .await
        .expect("runtime inbox");
    assert_eq!(runtime_entries.len(), 1);
    assert_eq!(
        runtime_entries[0].submission.delivery_id(),
        &RuntimeDeliveryId::new(target.as_str()).expect("delivery id")
    );
}

/// Regression: a delivery the sink rejects must fail SAFE — rows ahead of it
/// apply and acknowledge, the failure is reported as a blocked row instead
/// of aborting the drain, the row itself is never discarded, and it applies
/// once the cause heals. Before this contract, the first poisoned row turned
/// every drain pass into an error and head-of-line blocked the delivery
/// queue forever.
#[tokio::test]
async fn poisoned_delivery_blocks_only_its_row_and_applies_after_heal() {
    let job_store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(job_store.clone());
    let session_id = SessionId::new();
    completed_job(&jobs, session_id.clone(), "drain-a").await;
    completed_job(&jobs, session_id.clone(), "drain-b").await;

    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
    let projector = JobOutboxProjector::new(job_store, inbox.clone());
    let pass = projector.project_pending(10).await.expect("project");
    assert_eq!(pass.projected.len(), 2);

    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let pending = inbox.list_pending(&runtime_id, 10).await.expect("pending");
    assert_eq!(pending.len(), 2);
    let first = JobId::new(pending[0].submission.delivery_id().as_str()).expect("first job id");
    let second = JobId::new(pending[1].submission.delivery_id().as_str()).expect("second job id");

    let sink = Arc::new(SelectivePoisonSink::default());
    sink.poison(second.clone());
    let applier = JobRuntimeDeliveryApplier::new(inbox.clone(), sink.clone());

    let drain = applier
        .apply_pending(&runtime_id, 10)
        .await
        .expect("a poisoned row is a blocked drain, not a drain error");
    assert_eq!(
        drain.applied.len(),
        1,
        "rows ahead of the poison must apply"
    );
    assert_eq!(drain.applied[0].delivery_id.as_str(), first.as_str());
    let blocked = drain.blocked.expect("the poisoned row must be reported");
    assert_eq!(blocked.delivery_id.as_str(), second.as_str());
    assert!(blocked.error.contains("sink rejects deliveries"));

    // The blocked row is retained, not discarded: still pending, still
    // reported on the next pass.
    let retry = applier.apply_pending(&runtime_id, 10).await.expect("retry");
    assert!(retry.applied.is_empty());
    assert!(retry.blocked.is_some());
    assert_eq!(
        inbox
            .list_pending(&runtime_id, 10)
            .await
            .expect("still pending")
            .len(),
        1
    );

    // Once the cause heals, the same delivery applies with nothing lost.
    sink.heal();
    let healed = applier
        .apply_pending(&runtime_id, 10)
        .await
        .expect("healed drain");
    assert!(healed.is_fully_drained());
    assert_eq!(healed.applied.len(), 1);
    assert_eq!(healed.applied[0].delivery_id.as_str(), second.as_str());
    assert_eq!(*sink.applications.lock().await, vec![first, second]);
    assert!(
        inbox
            .list_pending(&runtime_id, 10)
            .await
            .expect("drained")
            .is_empty()
    );
}

/// Delegates to the inner store but hides one job from `get`, simulating an
/// outbox row whose job can no longer be resolved (the unmappable-row class).
#[derive(Debug)]
struct HidingJobStore {
    inner: Arc<MemoryDetachedJobStore>,
    hidden: std::sync::Mutex<Option<JobId>>,
}

#[async_trait::async_trait]
impl DetachedJobStore for HidingJobStore {
    async fn insert_deduplicated(
        &self,
        job: meerkat_jobs::StoredJob,
    ) -> Result<meerkat_jobs::InsertJobOutcome, meerkat::DetachedJobError> {
        self.inner.insert_deduplicated(job).await
    }

    async fn get(
        &self,
        job_id: &JobId,
    ) -> Result<Option<meerkat_jobs::StoredJob>, meerkat::DetachedJobError> {
        if self.hidden.lock().expect("hidden lock").as_ref() == Some(job_id) {
            return Ok(None);
        }
        self.inner.get(job_id).await
    }

    async fn compare_and_swap(
        &self,
        expected_revision: u64,
        replacement: meerkat_jobs::StoredJob,
    ) -> Result<meerkat_jobs::StoredJob, meerkat::DetachedJobError> {
        self.inner
            .compare_and_swap(expected_revision, replacement)
            .await
    }

    async fn list_pending_outbox(
        &self,
        limit: usize,
    ) -> Result<Vec<meerkat::JobOutboxEntry>, meerkat::DetachedJobError> {
        self.inner.list_pending_outbox(limit).await
    }

    async fn list_for_origin(
        &self,
        realm_id: &str,
        origin_session_id: &SessionId,
        limit: usize,
    ) -> Result<Vec<meerkat_jobs::StoredJob>, meerkat::DetachedJobError> {
        self.inner
            .list_for_origin(realm_id, origin_session_id, limit)
            .await
    }

    async fn list_all(
        &self,
        limit: usize,
    ) -> Result<Vec<meerkat_jobs::StoredJob>, meerkat::DetachedJobError> {
        self.inner.list_all(limit).await
    }

    async fn count_pending_outbox_jobs(
        &self,
        realm_id: Option<&str>,
    ) -> Result<u64, meerkat::DetachedJobError> {
        self.inner.count_pending_outbox_jobs(realm_id).await
    }

    async fn list_census_candidates(
        &self,
        realm_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<meerkat_jobs::StoredJob>, meerkat::DetachedJobError> {
        self.inner.list_census_candidates(realm_id, limit).await
    }

    fn is_persistent(&self) -> bool {
        self.inner.is_persistent()
    }

    fn outbox_commit_signal(&self) -> meerkat::JobOutboxCommitSignal {
        self.inner.outbox_commit_signal()
    }
}

/// Regression: an outbox row that cannot be mapped to its job must not abort
/// the projection pass. Other jobs keep projecting, the poisoned row is
/// reported and stays pending (never acknowledged), and it projects once the
/// store heals.
#[tokio::test]
async fn unmappable_outbox_row_is_skipped_and_other_jobs_keep_projecting() {
    let memory = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(memory.clone());
    let session_id = SessionId::new();
    let vanished = completed_job(&jobs, session_id.clone(), "vanished").await;
    let healthy = completed_job(&jobs, session_id.clone(), "healthy").await;

    let store = Arc::new(HidingJobStore {
        inner: memory,
        hidden: std::sync::Mutex::new(Some(vanished.clone())),
    });
    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
    let projector = JobOutboxProjector::new_for_realm(store.clone(), inbox, "default");

    let pass = projector
        .project_pending(10)
        .await
        .expect("a poisoned row must not abort the projection pass");
    assert_eq!(pass.projected.len(), 1, "other jobs must keep projecting");
    assert_eq!(pass.projected[0].job_id, healthy);
    assert_eq!(pass.skipped.len(), 1);
    assert_eq!(pass.skipped[0].job_id, vanished);
    assert!(pass.skipped[0].error.contains("missing job"));

    // The skipped row was never acknowledged; it projects once the store
    // resolves the job again.
    *store.hidden.lock().expect("hidden lock") = None;
    let healed = projector.project_pending(10).await.expect("healed pass");
    assert!(healed.is_fully_projected());
    assert_eq!(healed.projected.len(), 1);
    assert_eq!(healed.projected[0].job_id, vanished);
}

async fn monitor_job_with_notification_then_terminal(
    jobs: &DetachedJobService,
    session_id: SessionId,
    key: &str,
) -> JobId {
    monitor_job_for_spec(jobs, spec(key, session_id), None).await
}

async fn monitor_job_for_spec(
    jobs: &DetachedJobService,
    job_spec: JobSpec,
    subscription: Option<JobSubscription>,
) -> JobId {
    let receipt = jobs.submit(job_spec).await.expect("submit");
    if let Some(subscription) = subscription {
        jobs.subscribe(&receipt.job_id, subscription)
            .await
            .expect("subscribe");
    }
    let claim = jobs
        .claim_attempt(
            &receipt.job_id,
            AttemptClaim::new(
                WorkerId::new("monitor-worker").expect("worker"),
                1,
                100,
                RunnerHandleRef::new("monitor-handle").expect("handle"),
            ),
        )
        .await
        .expect("claim");
    jobs.emit_notification(
        &receipt.job_id,
        (&claim).into(),
        2,
        JobNotification::new("n1", "monitor:release", "Release observed", "v1 is out")
            .expect("notification"),
    )
    .await
    .expect("emit notification");
    jobs.complete_attempt(
        &receipt.job_id,
        (&claim).into(),
        3,
        Some(JobResultRef::new("result").expect("result")),
    )
    .await
    .expect("complete");
    receipt.job_id
}

// Released projectors emit these fields in this order. Inbox identity
// includes the complete bytes even when a retry comes from a different host.
#[derive(serde::Serialize, serde::Deserialize)]
struct ReleasedNotification {
    job_id: JobId,
    delivery_sequence: u64,
    origin_session_id: SessionId,
    interaction_lineage_id: InteractionLineageId,
    targets: Vec<JobSubscription>,
    notification: JobNotification,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ReleasedTerminal {
    job_id: JobId,
    delivery_sequence: u64,
    origin_session_id: SessionId,
    interaction_lineage_id: InteractionLineageId,
    targets: Vec<JobSubscription>,
    terminal_result: JobTerminalResult,
}

#[tokio::test]
async fn resolved_targets_and_producer_terminals_retry_with_released_projector_bytes() {
    for subscription in [
        None,
        Some(JobSubscription::new(
            JobSubscriptionId::new("subscriber").expect("id"),
            SessionId::new(),
            JobDeliveryKind::Notification,
        )),
    ] {
        let store = Arc::new(MemoryDetachedJobStore::new());
        let jobs = DetachedJobService::new(store.clone());
        let session = SessionId::new();
        let job_id = monitor_job_for_spec(
            &jobs,
            spec("v4-producer", session.clone())
                .with_terminal_application(meerkat::JobTerminalApplication::Producer),
            subscription.clone(),
        )
        .await;
        let job = store.get(&job_id).await.expect("read").expect("job");
        let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
        let projector = JobOutboxProjector::new(store, inbox.clone());
        let notification = projector
            .prepare(&job.outbox[0])
            .await
            .expect("notification");
        let terminal = projector.prepare(&job.outbox[1]).await.expect("terminal");
        assert!(!notification.producer_applied);
        assert!(terminal.producer_applied);

        let bytes = notification.submission.payload();
        let old: ReleasedNotification =
            serde_json::from_slice(bytes).expect("released notification");
        assert_eq!(
            old.targets,
            vec![subscription.clone().unwrap_or_else(|| JobSubscription::new(
                JobSubscriptionId::new("origin").expect("id"),
                session.clone(),
                JobDeliveryKind::Notification,
            ))]
        );
        assert_eq!(serde_json::to_vec(&old).expect("v4 notification"), bytes);
        let bytes = terminal.submission.payload();
        let old: ReleasedTerminal = serde_json::from_slice(bytes).expect("released terminal");
        assert_eq!(old.targets, subscription.into_iter().collect::<Vec<_>>());
        assert_eq!(serde_json::to_vec(&old).expect("v4 terminal"), bytes);

        // Lose both job acknowledgements after the inbox has committed.
        notification
            .submit(&inbox)
            .await
            .expect("deliver notification");
        terminal
            .submit(&inbox)
            .await
            .expect("preacknowledge terminal");
        let pass = projector.project_pending(10).await.expect("redrive");
        assert!(pass.is_fully_projected());
        assert_eq!(pass.projected.len(), 2);
        assert!(pass.projected.iter().all(|row| row.runtime_deduplicated));
        let sink = Arc::new(RecordingDeliverySink::default());
        let drain = JobRuntimeDeliveryApplier::new(inbox, sink.clone())
            .apply_pending(&LogicalRuntimeId::for_session(&session), 10)
            .await
            .expect("drain");
        assert!(drain.is_fully_drained());
        assert!(matches!(
            sink.applications.lock().await.as_slice(),
            [JobDeliveryApplication::Notification {
                delivery_sequence: 1,
                ..
            }]
        ));
    }
}

/// Reopen a committed outbox with an explicitly empty notification followed
/// by a released terminal whose empty subscription list implied the origin.
/// Lose the projection response before the job acknowledged either entry.
#[tokio::test]
async fn an_empty_manifest_advances_and_a_legacy_empty_list_still_notifies_the_origin() {
    let source = Arc::new(MemoryDetachedJobStore::new());
    let session = SessionId::new();
    let job_id = monitor_job_with_notification_then_terminal(
        &DetachedJobService::new(source.clone()),
        session.clone(),
        "manifest-upgrade",
    )
    .await;
    let mut job = source.get(&job_id).await.expect("read").expect("job");
    let origin = JobSubscription::new(
        JobSubscriptionId::new("origin").expect("origin id"),
        session.clone(),
        JobDeliveryKind::Notification,
    );
    for entry in &job.outbox {
        assert_eq!(
            entry.targets,
            JobDeliveryTargets::Subscriptions(vec![origin.clone()])
        );
    }
    job.outbox[0].targets = JobDeliveryTargets::EmptyManifestV1([]);
    job.outbox[1].targets = JobDeliveryTargets::Subscriptions(Vec::new());

    let store = Arc::new(MemoryDetachedJobStore::new());
    store
        .insert_deduplicated(job.clone())
        .await
        .expect("restore");
    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
    let projector = JobOutboxProjector::new(store, inbox.clone());
    let runtime_id = LogicalRuntimeId::for_session(&session);
    for entry in &job.outbox {
        let prepared = projector.prepare(entry).await.expect("prepare");
        let bytes = prepared.submission.payload();
        let value: serde_json::Value = serde_json::from_slice(bytes).expect("payload");
        if matches!(entry.targets, JobDeliveryTargets::EmptyManifestV1([])) {
            assert_eq!(value["targets"], serde_json::json!({"manifest_v1":[]}));
            assert!(serde_json::from_slice::<ReleasedNotification>(bytes).is_err());
            let mut malformed = value;
            malformed["targets"] = serde_json::Value::Null;
            assert!(serde_json::from_value::<JobNotificationDeliveryPayload>(malformed).is_err());
        } else {
            assert_eq!(value["targets"], serde_json::json!([]));
            let old: ReleasedTerminal = serde_json::from_slice(bytes).expect("released terminal");
            assert_eq!(serde_json::to_vec(&old).expect("v4 terminal"), bytes);
        }
        inbox
            .submit(&runtime_id, prepared.submission)
            .await
            .expect("land");
    }
    let projection = projector.project_pending(10).await.expect("redrive");
    assert!(projection.is_fully_projected());
    assert_eq!(projection.projected.len(), 2);
    assert!(
        projection
            .projected
            .iter()
            .all(|row| row.runtime_deduplicated)
    );

    let sink = Arc::new(RecordingDeliverySink::default());
    let applier = JobRuntimeDeliveryApplier::new(inbox.clone(), sink.clone());
    let drain = applier.apply_pending(&runtime_id, 10).await.expect("drain");
    assert!(drain.is_fully_drained());
    assert_eq!(drain.applied.len(), 2);
    assert_eq!(drain.applied[0].applications, 0);
    assert_eq!(drain.applied[1].applications, 1);
    assert!(matches!(
        sink.applications.lock().await.as_slice(),
        [JobDeliveryApplication::Notification { subscription, delivery_sequence: 2, .. }]
            if subscription == &origin
    ));
    assert!(
        inbox
            .list_pending(&runtime_id, 10)
            .await
            .expect("pending")
            .is_empty()
    );
}

/// Wedge mode 1: a monitor job's notification row precedes its terminal row.
/// The shell acknowledges the terminal (its completion projection already
/// reached the session) while the notification is still unapplied. That
/// acknowledgement must not fail out of order, an unrelated later job must
/// not be blocked, and once the notification is applied the cursor moves over
/// every acknowledged row without re-running their sinks.
#[tokio::test]
async fn shell_acknowledgement_behind_an_unapplied_notification_never_wedges_the_session() {
    let job_store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(job_store.clone());
    let session_id = SessionId::new();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
    let projector = JobOutboxProjector::new(job_store.clone(), inbox.clone());

    let monitor =
        monitor_job_with_notification_then_terminal(&jobs, session_id.clone(), "wedge-monitor")
            .await;
    projector
        .project_job(monitor.as_str())
        .await
        .expect("project monitor");
    projector
        .acknowledge_applied(monitor.as_str())
        .await
        .expect("acknowledging the terminal behind the notification must not fail");

    let later = completed_job(&jobs, session_id.clone(), "wedge-later").await;
    projector
        .project_job(later.as_str())
        .await
        .expect("project later job");
    projector
        .acknowledge_applied(later.as_str())
        .await
        .expect("an unrelated later job is never blocked");
    assert_eq!(
        inbox
            .acknowledged_pending_sequences(&runtime_id)
            .await
            .expect("acknowledged"),
        [2_u64, 3].into_iter().collect(),
        "both terminals are recorded behind the unapplied notification"
    );

    let sink = Arc::new(RecordingDeliverySink::default());
    let applier = JobRuntimeDeliveryApplier::new(inbox.clone(), sink.clone());
    let drain = applier.apply_pending(&runtime_id, 10).await.expect("drain");
    assert!(drain.is_fully_drained());
    assert_eq!(
        drain
            .applied
            .iter()
            .map(|applied| (applied.runtime_sequence, applied.applications))
            .collect::<Vec<_>>(),
        vec![(1, 1), (2, 0), (3, 0)],
        "only the notification runs its sink; acknowledged terminals are consumed"
    );
    assert_eq!(sink.applications.lock().await.len(), 1);
    assert!(
        inbox
            .list_pending(&runtime_id, 10)
            .await
            .expect("pending")
            .is_empty()
    );
    assert_eq!(inbox.applied_cursor(&runtime_id).await.expect("cursor"), 3);
}

/// Wedge mode 2: two concurrent shell jobs of one session complete out of
/// order. B (later sequence) is acknowledged before A. B must be recorded, not
/// refused; acknowledging A then advances the cursor over both; and a third
/// job is never blocked.
#[tokio::test]
async fn out_of_order_shell_acknowledgements_advance_through_the_acknowledged_prefix() {
    let job_store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(job_store.clone());
    let session_id = SessionId::new();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
    let projector = JobOutboxProjector::new(job_store.clone(), inbox.clone());

    let first = completed_job(&jobs, session_id.clone(), "order-a").await;
    let second = completed_job(&jobs, session_id.clone(), "order-b").await;
    projector
        .project_job(first.as_str())
        .await
        .expect("project a");
    projector
        .project_job(second.as_str())
        .await
        .expect("project b");

    projector
        .acknowledge_applied(second.as_str())
        .await
        .expect("an acknowledgement ahead of the cursor is recorded, not refused");
    assert_eq!(inbox.applied_cursor(&runtime_id).await.expect("cursor"), 0);
    projector
        .acknowledge_applied(first.as_str())
        .await
        .expect("acknowledge a");
    assert_eq!(
        inbox.applied_cursor(&runtime_id).await.expect("cursor"),
        2,
        "the cursor advances over the contiguous acknowledged prefix"
    );
    assert!(
        inbox
            .acknowledged_pending_sequences(&runtime_id)
            .await
            .expect("acknowledged")
            .is_empty()
    );

    let third = completed_job(&jobs, session_id.clone(), "order-c").await;
    projector
        .project_job(third.as_str())
        .await
        .expect("project c");
    projector
        .acknowledge_applied(third.as_str())
        .await
        .expect("an unrelated later job is never blocked");
    assert_eq!(inbox.applied_cursor(&runtime_id).await.expect("cursor"), 3);
    projector
        .acknowledge_applied(second.as_str())
        .await
        .expect("a repeated acknowledgement is idempotent");
}

/// The drain population comes from the runtime delivery authority, not from a
/// bounded window of job rows: every origin session with undrained rows for
/// this realm's jobs is reported, foreign-realm runtimes are left alone, and a
/// session drops out once its rows are applied.
#[tokio::test]
async fn pending_delivery_sessions_come_from_delivery_authority_scoped_to_realm() {
    let job_store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(job_store.clone());
    let inbox = RuntimeDeliveryInbox::new(Arc::new(InMemoryRuntimeStore::new()));
    let first_session = SessionId::new();
    let second_session = SessionId::new();
    let foreign_session = SessionId::new();
    let first_job = completed_job(&jobs, first_session.clone(), "authority-a").await;
    let _second_job = completed_job(&jobs, second_session.clone(), "authority-b").await;
    let _foreign_job =
        completed_job_in_realm(&jobs, "mob.other", foreign_session.clone(), "authority-c").await;
    // An unbound projector commits every realm's rows into the shared inbox.
    let pass = JobOutboxProjector::new(job_store.clone(), inbox.clone())
        .project_pending(10)
        .await
        .expect("project");
    assert_eq!(pass.projected.len(), 3);

    let realm_projector = JobOutboxProjector::new_for_realm(job_store, inbox, "default");
    let mut sessions = realm_projector
        .sessions_with_pending_deliveries()
        .await
        .expect("pending sessions");
    sessions.sort_by_key(ToString::to_string);
    let mut expected = vec![first_session.clone(), second_session.clone()];
    expected.sort_by_key(ToString::to_string);
    assert_eq!(
        sessions, expected,
        "own-realm sessions only, from authority"
    );

    realm_projector
        .acknowledge_applied(first_job.as_str())
        .await
        .expect("acknowledge first");
    assert_eq!(
        realm_projector
            .sessions_with_pending_deliveries()
            .await
            .expect("pending sessions"),
        vec![second_session],
        "an applied session leaves the drain population"
    );
}
