#![allow(clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use chrono::Utc;
use meerkat::{
    AttemptClaim, AttemptWriteAuthority, CanonicalArgumentsHash, CreateWorkItemRequest,
    DetachedJobError, DetachedJobService, DetachedJobStore, ExecutionIntentId, HostRunnable,
    HostRunnableInvocation, HostRunnableName, InteractionLineageId, JobAwaitCoordinator,
    JobAwaitDeliverySink, JobDeliveryApplication, JobDeliveryApplyError, JobDeliveryContent,
    JobDeliveryKind, JobDeliverySink, JobFailureCode, JobId, JobOutboxEntry, JobReference,
    JobSubmissionKey, JobSubscription, JobSubscriptionId, JobTerminalEvidenceKind,
    JobTerminalEvidenceProjection, JobTerminalEvidenceProjector, JobTerminalResult,
    JobWorkGraphLink, MemoryDetachedJobStore, MemoryWorkGraphStore, RestartClass, RunnerHandleRef,
    RunnerIdentity, ScheduledDurableJobRunnable, ScheduledJobTemplate, SessionId,
    SessionOperationsSource, ToolIdentity, WorkGraphService, WorkItemRef, WorkNamespace, WorkerId,
};
use meerkat_core::ops_lifecycle::{
    OperationKind, OperationSource, OperationSpec, OperationStatus, OpsLifecycleRegistry,
    OpsOwnerAdmission,
};
use meerkat_jobs::{InsertJobOutcome, StoredJob};
use meerkat_runtime::{MeerkatMachine, RuntimeOpsLifecycleRegistry};
use meerkat_schedule::{OccurrenceId, ScheduleId};
use tokio::sync::{Mutex, Notify};

fn job_spec(key: &str, session_id: SessionId) -> meerkat::JobSpec {
    meerkat::JobSpec::new(
        "realm-a",
        session_id,
        ExecutionIntentId::new(),
        InteractionLineageId::new(),
        ToolIdentity::new("scan", "v1").expect("tool"),
        RunnerIdentity::new("runner.scan", "v1").expect("runner"),
        RestartClass::Adoptable,
        CanonicalArgumentsHash::new("sha256:scan").expect("hash"),
        JobSubmissionKey::new(key).expect("submission key"),
    )
}

async fn terminal_job(
    service: &DetachedJobService,
    key: &str,
    session_id: SessionId,
    result: JobTerminalResult,
) -> JobReference {
    let reference = submitted_job(service, key, session_id, &result).await;
    ends_as(service, key, &reference, result).await;
    reference
}

/// A job submitted for `session_id` that can end as `result`: nothing has
/// claimed it yet.
async fn submitted_job(
    service: &DetachedJobService,
    key: &str,
    session_id: SessionId,
    result: &JobTerminalResult,
) -> JobReference {
    let mut spec = job_spec(key, session_id);
    if matches!(result, JobTerminalResult::WorkerLost) {
        spec.restart_class = RestartClass::NonResumable;
    }
    let receipt = service.submit(spec).await.expect("submit");
    JobReference::new("realm-a", receipt.job_id).expect("reference")
}

/// The job [`submitted_job`] answered ends as `result`.
async fn ends_as(
    service: &DetachedJobService,
    key: &str,
    reference: &JobReference,
    result: JobTerminalResult,
) {
    let job_id = reference.job_id();
    if let JobTerminalResult::NeedsAttention { reason } = &result {
        service
            .mark_needs_attention(job_id, 2, reason.clone())
            .await
            .expect("mark attention");
        return;
    }
    let claim = service
        .claim_attempt(
            job_id,
            AttemptClaim::new(
                WorkerId::new(format!("worker-{key}")).expect("worker"),
                1,
                1_000,
                RunnerHandleRef::new(format!("runner:{key}")).expect("handle"),
            ),
        )
        .await
        .expect("claim");
    let write = AttemptWriteAuthority::from(&claim);
    match result {
        JobTerminalResult::Succeeded { result_ref } => {
            service
                .complete_attempt(job_id, write, 2, result_ref)
                .await
                .expect("complete");
        }
        JobTerminalResult::Failed { code, detail_ref } => {
            service
                .fail_attempt(job_id, write, 2, code, detail_ref)
                .await
                .expect("fail");
        }
        JobTerminalResult::Cancelled => {
            service
                .request_cancel(job_id)
                .await
                .expect("request cancel");
            service
                .acknowledge_cancel(job_id, write, 2)
                .await
                .expect("acknowledge cancel");
        }
        JobTerminalResult::WorkerLost => {
            service
                .observe_lease_expired(job_id, write, 2_000)
                .await
                .expect("observe lease loss");
            service
                .classify_worker_loss(job_id, 2_001)
                .await
                .expect("classify loss");
        }
        JobTerminalResult::NeedsAttention { .. } => unreachable!("handled before claim"),
    }
}

#[tokio::test]
async fn schedule_redelivery_ensures_one_job_per_occurrence_and_returns_after_acceptance() {
    let store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(store.clone());
    let session_id = SessionId::new();
    let template = ScheduledJobTemplate::new(
        "realm-a",
        session_id,
        ToolIdentity::new("scan", "v1").expect("tool"),
        RunnerIdentity::new("runner.scan", "v1").expect("runner"),
        RestartClass::Adoptable,
        CanonicalArgumentsHash::new("sha256:scheduled-scan").expect("hash"),
    )
    .expect("template");
    let runnable = ScheduledDurableJobRunnable::new(jobs, template.clone());
    let invocation = HostRunnableInvocation {
        occurrence_id: OccurrenceId::new(),
        schedule_id: ScheduleId::new(),
        delivery_idempotency_key: "scheduled-job-test:one-occurrence".to_string(),
        runnable: HostRunnableName::parse("long-scan").expect("runnable name"),
        trigger_time: Utc::now(),
        params: None,
    };

    runnable
        .run(invocation.clone())
        .await
        .expect("first delivery");
    let reopened_store = Arc::new(
        MemoryDetachedJobStore::from_snapshot(store.snapshot().await).expect("reopen after crash"),
    );
    let reopened =
        ScheduledDurableJobRunnable::new(DetachedJobService::new(reopened_store.clone()), template);
    reopened
        .run(invocation)
        .await
        .expect("redelivery after commit-before-ack crash");

    let stored = reopened_store.list_all(10).await.expect("list jobs");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].machine_state.attempt_count, 0);
    assert_eq!(stored[0].machine_state.current_fence, 0);
}

#[tokio::test]
async fn terminal_evidence_is_exactly_once_and_maps_every_terminal_class() {
    let jobs = DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new()));
    let graph = WorkGraphService::with_scope(
        Arc::new(MemoryWorkGraphStore::new()),
        "realm-a",
        WorkNamespace::default(),
    );
    let item = graph
        .create(CreateWorkItemRequest {
            title: "Durable scan".into(),
            ..CreateWorkItemRequest::default()
        })
        .await
        .expect("create work item");
    let work_ref = WorkItemRef {
        realm_id: item.realm_id.clone(),
        namespace: item.namespace.clone(),
        item_id: item.id.clone(),
    };
    let projector = JobTerminalEvidenceProjector::new(jobs.clone(), graph.clone());
    let cases = [
        (
            JobTerminalResult::Succeeded { result_ref: None },
            JobTerminalEvidenceKind::Succeeded,
        ),
        (
            JobTerminalResult::Failed {
                code: JobFailureCode::new("scan_failed").expect("code"),
                detail_ref: None,
            },
            JobTerminalEvidenceKind::Failed,
        ),
        (
            JobTerminalResult::Cancelled,
            JobTerminalEvidenceKind::Cancelled,
        ),
        (
            JobTerminalResult::WorkerLost,
            JobTerminalEvidenceKind::WorkerLost,
        ),
        (
            JobTerminalResult::NeedsAttention {
                reason: JobFailureCode::new("credentials_blocked").expect("reason"),
            },
            JobTerminalEvidenceKind::NeedsAttention,
        ),
    ];

    for (index, (terminal, expected_kind)) in cases.into_iter().enumerate() {
        let job = terminal_job(
            &jobs,
            &format!("evidence-{index}"),
            SessionId::new(),
            terminal.clone(),
        )
        .await;
        let link = JobWorkGraphLink::new(job, work_ref.clone()).expect("link");
        let (left, right) = tokio::join!(
            projector.project_terminal(&link, &terminal),
            projector.project_terminal(&link, &terminal)
        );
        let left = left.expect("left projection");
        let right = right.expect("right projection");
        assert!(
            matches!(
                (left, right),
                (
                    JobTerminalEvidenceProjection::Added(left_kind),
                    JobTerminalEvidenceProjection::AlreadyPresent(right_kind)
                ) | (
                    JobTerminalEvidenceProjection::AlreadyPresent(left_kind),
                    JobTerminalEvidenceProjection::Added(right_kind)
                ) if left_kind == expected_kind && right_kind == expected_kind
            ),
            "one racing projection must add and the other must observe the exact evidence"
        );
    }

    let refreshed = graph
        .get(None, None, item.id)
        .await
        .expect("read work item");
    assert_eq!(refreshed.evidence_refs.len(), 5);
}

#[tokio::test]
async fn workgraph_is_optional_for_detached_execution() {
    let jobs = DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new()));
    let terminal = JobTerminalResult::Succeeded { result_ref: None };
    let job = terminal_job(
        &jobs,
        "without-workgraph",
        SessionId::new(),
        terminal.clone(),
    )
    .await;
    let projector = JobTerminalEvidenceProjector::disabled(jobs);
    let link = JobWorkGraphLink::new(
        job,
        WorkItemRef {
            realm_id: "realm-a".into(),
            namespace: WorkNamespace::default(),
            item_id: meerkat::WorkItemId::new("work-disabled").expect("work id"),
        },
    )
    .expect("link");
    assert_eq!(
        projector
            .project_terminal(&link, &terminal)
            .await
            .expect("disabled projection"),
        JobTerminalEvidenceProjection::WorkGraphDisabled
    );
}

#[tokio::test]
async fn await_job_is_durable_authorized_and_reopen_does_not_advance_job_fencing() {
    let job_store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(job_store.clone());
    let session_id = SessionId::new();
    let receipt = jobs
        .submit(job_spec("await-recovery", session_id.clone()))
        .await
        .expect("submit");
    let reference = JobReference::new("realm-a", receipt.job_id.clone()).expect("reference");
    let ops = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let coordinator = JobAwaitCoordinator::new("realm-a", jobs.clone(), ops.clone());

    let waiting = coordinator
        .await_job(&session_id, &reference)
        .await
        .expect("bind wait");
    assert!(!waiting.already_terminal);
    assert_eq!(
        ops.snapshot(&waiting.operation_id)
            .expect("snapshot")
            .expect("wait")
            .status,
        OperationStatus::Running
    );

    let before = jobs.get(&receipt.job_id).await.expect("read").expect("job");
    let job_snapshot = job_store.snapshot().await;
    let ops_snapshot = ops
        .capture_persistence_snapshot(
            meerkat_core::RuntimeEpochId::new(),
            &meerkat_core::EpochCursorState::new(),
        )
        .expect("ops persistence snapshot");
    let reopened_job_store =
        Arc::new(MemoryDetachedJobStore::from_snapshot(job_snapshot).expect("reopen jobs"));
    let reopened_jobs = DetachedJobService::new(reopened_job_store);
    let reopened_ops =
        Arc::new(RuntimeOpsLifecycleRegistry::from_recovered(ops_snapshot).expect("reopen ops"));
    let reopened = JobAwaitCoordinator::new("realm-a", reopened_jobs.clone(), reopened_ops.clone());
    let rebound = reopened
        .await_job(&session_id, &reference)
        .await
        .expect("rebind wait");

    assert_eq!(rebound.operation_id, waiting.operation_id);
    assert_eq!(
        reopened_ops
            .snapshot(&rebound.operation_id)
            .expect("snapshot")
            .expect("wait")
            .status,
        OperationStatus::Running
    );
    let after = reopened_jobs
        .get(&receipt.job_id)
        .await
        .expect("read")
        .expect("job");
    assert_eq!(after.attempt_count, before.attempt_count);
    assert_eq!(after.current_fence, before.current_fence);

    let foreign = JobReference::new("realm-b", receipt.job_id.clone()).expect("foreign ref");
    assert!(
        reopened.await_job(&session_id, &foreign).await.is_err(),
        "cross-realm references fail closed"
    );
    assert!(
        reopened
            .await_job(&SessionId::new(), &reference)
            .await
            .is_err(),
        "cross-session references fail closed"
    );
}

#[tokio::test]
async fn already_terminal_and_all_terminal_mappings_close_the_wait_binding() {
    let cases = [
        JobTerminalResult::Succeeded { result_ref: None },
        JobTerminalResult::Failed {
            code: JobFailureCode::new("failed").expect("code"),
            detail_ref: None,
        },
        JobTerminalResult::Cancelled,
        JobTerminalResult::WorkerLost,
        JobTerminalResult::NeedsAttention {
            reason: JobFailureCode::new("attention").expect("reason"),
        },
    ];

    for (index, terminal) in cases.into_iter().enumerate() {
        let store = Arc::new(MemoryDetachedJobStore::new());
        let jobs = DetachedJobService::new(store);
        let session_id = SessionId::new();
        let reference = terminal_job(
            &jobs,
            &format!("await-terminal-{index}"),
            session_id.clone(),
            terminal,
        )
        .await;
        let ops = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let coordinator = JobAwaitCoordinator::new("realm-a", jobs, ops.clone());
        let receipt = coordinator
            .await_job(&session_id, &reference)
            .await
            .expect("await terminal job");
        let operation = ops
            .snapshot(&receipt.operation_id)
            .expect("snapshot")
            .expect("operation");

        assert!(receipt.already_terminal);
        assert!(operation.terminal);
        assert_ne!(operation.status, OperationStatus::Running);
    }
}

#[derive(Debug)]
struct PausingFirstReadStore {
    inner: Arc<MemoryDetachedJobStore>,
    first_read_captured: Notify,
    release_first_read: Notify,
    pause_once: AtomicBool,
}

impl PausingFirstReadStore {
    fn new(inner: Arc<MemoryDetachedJobStore>) -> Self {
        Self {
            inner,
            first_read_captured: Notify::new(),
            release_first_read: Notify::new(),
            pause_once: AtomicBool::new(true),
        }
    }
}

#[async_trait]
impl DetachedJobStore for PausingFirstReadStore {
    async fn insert_deduplicated(
        &self,
        job: StoredJob,
    ) -> Result<InsertJobOutcome, DetachedJobError> {
        self.inner.insert_deduplicated(job).await
    }

    async fn get(&self, job_id: &JobId) -> Result<Option<StoredJob>, DetachedJobError> {
        let snapshot = self.inner.get(job_id).await?;
        if self.pause_once.swap(false, Ordering::AcqRel) {
            self.first_read_captured.notify_one();
            self.release_first_read.notified().await;
        }
        Ok(snapshot)
    }

    async fn compare_and_swap(
        &self,
        expected_revision: u64,
        replacement: StoredJob,
    ) -> Result<StoredJob, DetachedJobError> {
        self.inner
            .compare_and_swap(expected_revision, replacement)
            .await
    }

    async fn list_pending_outbox(
        &self,
        limit: usize,
    ) -> Result<Vec<JobOutboxEntry>, DetachedJobError> {
        self.inner.list_pending_outbox(limit).await
    }

    async fn list_for_origin(
        &self,
        realm_id: &str,
        origin_session_id: &SessionId,
        limit: usize,
    ) -> Result<Vec<StoredJob>, DetachedJobError> {
        self.inner
            .list_for_origin(realm_id, origin_session_id, limit)
            .await
    }

    async fn list_all(&self, limit: usize) -> Result<Vec<StoredJob>, DetachedJobError> {
        self.inner.list_all(limit).await
    }

    async fn count_pending_outbox_jobs(
        &self,
        realm_id: Option<&str>,
    ) -> Result<u64, DetachedJobError> {
        self.inner.count_pending_outbox_jobs(realm_id).await
    }

    async fn list_census_candidates(
        &self,
        realm_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<StoredJob>, DetachedJobError> {
        self.inner.list_census_candidates(realm_id, limit).await
    }

    fn is_persistent(&self) -> bool {
        self.inner.is_persistent()
    }

    fn outbox_commit_signal(&self) -> meerkat::JobOutboxCommitSignal {
        self.inner.outbox_commit_signal()
    }
}

#[tokio::test]
async fn completion_racing_await_registration_resolves_from_latest_committed_truth() {
    let memory = Arc::new(MemoryDetachedJobStore::new());
    let base_jobs = DetachedJobService::new(memory.clone());
    let session_id = SessionId::new();
    let receipt = base_jobs
        .submit(job_spec("await-registration-race", session_id.clone()))
        .await
        .expect("submit");
    let claim = base_jobs
        .claim_attempt(
            &receipt.job_id,
            AttemptClaim::new(
                WorkerId::new("worker-await-race").expect("worker"),
                1,
                1_000,
                RunnerHandleRef::new("runner:await-race").expect("handle"),
            ),
        )
        .await
        .expect("claim");
    let reference = JobReference::new("realm-a", receipt.job_id.clone()).expect("reference");
    let racing_store = Arc::new(PausingFirstReadStore::new(memory));
    let operations = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let coordinator = JobAwaitCoordinator::new(
        "realm-a",
        DetachedJobService::new(racing_store.clone()),
        operations.clone(),
    );

    let waiting_coordinator = coordinator.clone();
    let waiting_session = session_id.clone();
    let waiting_reference = reference.clone();
    let waiting = tokio::spawn(async move {
        waiting_coordinator
            .await_job(&waiting_session, &waiting_reference)
            .await
    });
    racing_store.first_read_captured.notified().await;
    base_jobs
        .complete_attempt(
            &receipt.job_id,
            AttemptWriteAuthority::from(&claim),
            2,
            None,
        )
        .await
        .expect("terminal commits while await holds a stale read");
    racing_store.release_first_read.notify_one();

    let await_receipt = waiting
        .await
        .expect("join")
        .expect("await registration closes the race");
    assert!(await_receipt.already_terminal);
    assert!(
        operations
            .snapshot(&await_receipt.operation_id)
            .expect("snapshot")
            .expect("wait operation")
            .terminal
    );
}

#[derive(Default)]
struct CountingDeliverySink {
    applications: Mutex<usize>,
}

struct RefusingDeliverySink(JobDeliveryApplyError);

#[async_trait]
impl JobDeliverySink for RefusingDeliverySink {
    async fn apply(
        &self,
        _application: JobDeliveryApplication,
    ) -> Result<(), JobDeliveryApplyError> {
        Err(self.0.clone())
    }
}

#[tokio::test]
async fn terminal_delivery_preserves_local_authorization_failures_and_completed_job_truth() {
    use meerkat_core::authorization::{
        OperationAuthorizationError, OperationObservationError, OperationRefusalKind,
        OperationRefused,
    };

    for expected in [
        JobDeliveryApplyError::Authorization(OperationAuthorizationError::Refused(
            OperationRefused::new(OperationRefusalKind::Denied),
        )),
        JobDeliveryApplyError::Authorization(OperationAuthorizationError::Unavailable),
        JobDeliveryApplyError::Authorization(OperationAuthorizationError::ObservationUnavailable(
            OperationObservationError,
        )),
        JobDeliveryApplyError::Infrastructure("session store unavailable".into()),
    ] {
        let jobs = DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new()));
        let session_id = SessionId::new();
        let receipt = jobs
            .submit(job_spec("typed-delivery-failure", session_id.clone()))
            .await
            .expect("submit");
        let claim = jobs
            .claim_attempt(
                &receipt.job_id,
                AttemptClaim::new(
                    WorkerId::new("typed-delivery-worker").expect("worker"),
                    1,
                    1_000,
                    RunnerHandleRef::new("runner:typed-delivery").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        let reference = JobReference::new("realm-a", receipt.job_id.clone()).expect("reference");
        let operations = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let coordinator = JobAwaitCoordinator::new("realm-a", jobs.clone(), operations.clone());
        let waiting = coordinator
            .await_job(&session_id, &reference)
            .await
            .expect("await live job");
        let terminal = jobs
            .complete_attempt(
                &receipt.job_id,
                AttemptWriteAuthority::from(&claim),
                2,
                None,
            )
            .await
            .expect("complete job")
            .terminal_result
            .expect("terminal result");
        let application = JobDeliveryApplication::Notification {
            job_id: receipt.job_id,
            delivery_sequence: 1,
            subscription: JobSubscription::new(
                JobSubscriptionId::new("typed-delivery-subscriber").expect("subscription"),
                session_id,
                JobDeliveryKind::Notification,
            ),
            content: JobDeliveryContent::Terminal(terminal),
        };
        let sink = JobAwaitDeliverySink::new(
            coordinator,
            Arc::new(RefusingDeliverySink(expected.clone())),
        );

        assert_eq!(
            sink.apply(application.clone()).await,
            Err(expected.clone()),
            "the recipient disposition must retain its native error, not become text or success"
        );
        assert!(
            operations
                .snapshot(&waiting.operation_id)
                .expect("snapshot")
                .expect("wait operation")
                .terminal,
            "a refused recipient append cannot undo the already completed job"
        );
        assert_eq!(
            sink.apply(application).await,
            Err(expected),
            "replaying the completed wait must not hide a refused recipient append"
        );
    }
}

#[async_trait]
impl JobDeliverySink for CountingDeliverySink {
    async fn apply(
        &self,
        _application: JobDeliveryApplication,
    ) -> Result<(), JobDeliveryApplyError> {
        *self.applications.lock().await += 1;
        Ok(())
    }
}

#[tokio::test]
async fn terminal_delivery_closes_wait_once_and_still_reaches_the_normal_sink() {
    let store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(store);
    let session_id = SessionId::new();
    let receipt = jobs
        .submit(job_spec("await-delivery", session_id.clone()))
        .await
        .expect("submit");
    let claim = jobs
        .claim_attempt(
            &receipt.job_id,
            AttemptClaim::new(
                WorkerId::new("worker-await-delivery").expect("worker"),
                1,
                1_000,
                RunnerHandleRef::new("runner:await-delivery").expect("handle"),
            ),
        )
        .await
        .expect("claim");
    let reference = JobReference::new("realm-a", receipt.job_id.clone()).expect("reference");
    let operations = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let coordinator = JobAwaitCoordinator::new("realm-a", jobs.clone(), operations.clone());
    let waiting = coordinator
        .await_job(&session_id, &reference)
        .await
        .expect("await");
    let terminal = jobs
        .complete_attempt(
            &receipt.job_id,
            AttemptWriteAuthority::from(&claim),
            2,
            None,
        )
        .await
        .expect("complete")
        .terminal_result
        .expect("terminal result");
    let subscription = JobSubscription::new(
        JobSubscriptionId::new("origin-await-delivery").expect("subscription"),
        session_id,
        JobDeliveryKind::Notification,
    );
    let application = JobDeliveryApplication::Notification {
        job_id: receipt.job_id,
        delivery_sequence: 1,
        subscription,
        content: JobDeliveryContent::Terminal(terminal),
    };
    let downstream = Arc::new(CountingDeliverySink::default());
    let sink = JobAwaitDeliverySink::new(coordinator, downstream.clone());

    sink.apply(application.clone())
        .await
        .expect("first delivery");
    sink.apply(application).await.expect("duplicate delivery");

    assert!(
        operations
            .snapshot(&waiting.operation_id)
            .expect("snapshot")
            .expect("wait")
            .terminal
    );
    assert_eq!(*downstream.applications.lock().await, 2);
}

#[tokio::test]
async fn terminal_delivery_without_an_await_binding_never_blocks_the_normal_sink() {
    let store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(store);
    let origin_session_id = SessionId::new();
    let subscriber_session_id = SessionId::new();
    let terminal = JobTerminalResult::Succeeded { result_ref: None };
    let reference = terminal_job(
        &jobs,
        "delivery-without-await",
        origin_session_id,
        terminal.clone(),
    )
    .await;
    let operations = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let coordinator = JobAwaitCoordinator::new("realm-a", jobs, operations.clone());
    let downstream = Arc::new(CountingDeliverySink::default());
    let sink = JobAwaitDeliverySink::new(coordinator, downstream.clone());
    let application = JobDeliveryApplication::Notification {
        job_id: reference.job_id().clone(),
        delivery_sequence: 1,
        subscription: JobSubscription::new(
            JobSubscriptionId::new("non-origin-subscriber").expect("subscription"),
            subscriber_session_id,
            JobDeliveryKind::Notification,
        ),
        content: JobDeliveryContent::Terminal(terminal),
    };

    sink.apply(application)
        .await
        .expect("ordinary delivery must not require await authorization");

    assert_eq!(*downstream.applications.lock().await, 1);
    assert!(
        operations
            .list_operations()
            .expect("list operations")
            .is_empty(),
        "delivery must not synthesize an await binding"
    );
}

#[tokio::test]
async fn terminal_delivery_rejects_a_conflicting_operation_at_the_wait_identity() {
    let store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(store);
    let session_id = SessionId::new();
    let terminal = JobTerminalResult::Succeeded { result_ref: None };
    let reference = terminal_job(
        &jobs,
        "conflicting-wait-identity",
        session_id.clone(),
        terminal.clone(),
    )
    .await;
    let operations = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let operation_id = meerkat_core::OperationId::for_detached_job_wait(
        &session_id,
        reference.realm_id(),
        reference.job_id().as_str(),
    );
    operations
        .register_operation(OperationSpec {
            id: operation_id.clone(),
            kind: OperationKind::BackgroundToolOp,
            owner_session_id: session_id.clone(),
            display_name: "conflicting operation".into(),
            source_label: "test".into(),
            operation_source: Some(OperationSource::detached_job(
                reference.realm_id(),
                reference.job_id().as_str(),
            )),
            child_session_id: None,
            expect_peer_channel: false,
        })
        .expect("register conflict");
    operations
        .provisioning_succeeded(&operation_id)
        .expect("start conflict");
    let coordinator = JobAwaitCoordinator::new("realm-a", jobs, operations.clone());

    assert!(
        coordinator
            .apply_terminal(&session_id, &reference, &terminal)
            .await
            .is_err(),
        "a delivery must not terminalize a different operation kind"
    );
    assert_eq!(
        operations
            .snapshot(&operation_id)
            .expect("snapshot")
            .expect("conflict")
            .status,
        OperationStatus::Running
    );
}

#[tokio::test]
async fn await_activity_is_projected_only_while_the_binding_is_running() {
    let store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(store);
    let session_id = SessionId::new();
    let receipt = jobs
        .submit(job_spec("await-activity", session_id.clone()))
        .await
        .expect("submit");
    let reference = JobReference::new("realm-a", receipt.job_id.clone()).expect("reference");
    let operations = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let coordinator = JobAwaitCoordinator::new("realm-a", jobs.clone(), operations);

    coordinator
        .await_job(&session_id, &reference)
        .await
        .expect("await");
    let activity = coordinator
        .activity_for_session(&session_id)
        .expect("activity")
        .expect("running wait");
    assert_eq!(activity.job_ids, vec![receipt.job_id.clone()]);
    assert!(activity.since_ms > 0);

    let claim = jobs
        .claim_attempt(
            &receipt.job_id,
            AttemptClaim::new(
                WorkerId::new("worker-await-activity").expect("worker"),
                1,
                1_000,
                RunnerHandleRef::new("runner:await-activity").expect("handle"),
            ),
        )
        .await
        .expect("claim");
    let terminal = jobs
        .complete_attempt(
            &receipt.job_id,
            AttemptWriteAuthority::from(&claim),
            2,
            None,
        )
        .await
        .expect("complete")
        .terminal_result
        .expect("terminal");
    coordinator
        .apply_terminal(&session_id, &reference, &terminal)
        .await
        .expect("apply terminal");

    assert!(
        coordinator
            .activity_for_session(&session_id)
            .expect("activity")
            .is_none(),
        "terminal waits are not current execution activity"
    );
}

/// Regression: an owner session that unregisters (runtime shutdown/retire)
/// terminalizes its wait bindings as `Terminated` — a legitimate lifecycle
/// closure, not corruption. A later terminal delivery for the awaited job
/// must apply cleanly and reach the downstream sink; treating it as corrupt
/// re-errors on every ~1s delivery retry and head-of-line blocks the entire
/// durable delivery queue.
#[tokio::test]
async fn terminal_delivery_after_wait_owner_termination_applies_cleanly() {
    let store = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(store);
    let session_id = SessionId::new();
    let receipt = jobs
        .submit(job_spec("await-unregistered", session_id.clone()))
        .await
        .expect("submit");
    let claim = jobs
        .claim_attempt(
            &receipt.job_id,
            AttemptClaim::new(
                WorkerId::new("worker-await-unregistered").expect("worker"),
                1,
                1_000,
                RunnerHandleRef::new("runner:await-unregistered").expect("handle"),
            ),
        )
        .await
        .expect("claim");
    let reference = JobReference::new("realm-a", receipt.job_id.clone()).expect("reference");
    let operations = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let coordinator = JobAwaitCoordinator::new("realm-a", jobs.clone(), operations.clone());
    let waiting = coordinator
        .await_job(&session_id, &reference)
        .await
        .expect("await");

    // The owner session goes away before the job finishes: unregister
    // persists the running wait as Terminated (the same transition
    // `retire_owner_for_unregister` applies).
    operations
        .terminate_owner("runtime session unregistered".into())
        .expect("terminate owner");
    let terminated = operations
        .snapshot(&waiting.operation_id)
        .expect("snapshot")
        .expect("wait");
    assert!(terminated.terminal);
    assert_eq!(terminated.status, OperationStatus::Terminated);

    let terminal = jobs
        .complete_attempt(
            &receipt.job_id,
            AttemptWriteAuthority::from(&claim),
            2,
            None,
        )
        .await
        .expect("complete")
        .terminal_result
        .expect("terminal result");
    let downstream = Arc::new(CountingDeliverySink::default());
    let sink = JobAwaitDeliverySink::new(coordinator, downstream.clone());
    let application = JobDeliveryApplication::Notification {
        job_id: receipt.job_id,
        delivery_sequence: 1,
        subscription: JobSubscription::new(
            JobSubscriptionId::new("origin-await-unregistered").expect("subscription"),
            session_id,
            JobDeliveryKind::Notification,
        ),
        content: JobDeliveryContent::Terminal(terminal),
    };

    sink.apply(application).await.expect(
        "a wait closed by runtime lifecycle must not corrupt the terminal delivery; \
         Terminated-from-unregister is a legitimate terminal state",
    );
    assert_eq!(*downstream.applications.lock().await, 1);
}

/// A job that a session awaits, claimed and still running: its reference,
/// its claim, and the wait the session holds in `operations`.
async fn awaited_running_job(
    jobs: &DetachedJobService,
    key: &str,
    session_id: &SessionId,
    operations: &Arc<RuntimeOpsLifecycleRegistry>,
) -> (
    JobReference,
    meerkat::AttemptClaimReceipt,
    meerkat::JobAwaitReceipt,
) {
    let receipt = jobs
        .submit(job_spec(key, session_id.clone()))
        .await
        .expect("submit");
    let claim = jobs
        .claim_attempt(
            &receipt.job_id,
            AttemptClaim::new(
                WorkerId::new(format!("worker-{key}")).expect("worker"),
                1,
                1_000,
                RunnerHandleRef::new(format!("runner:{key}")).expect("handle"),
            ),
        )
        .await
        .expect("claim");
    let reference = JobReference::new("realm-a", receipt.job_id).expect("reference");
    let waiting = JobAwaitCoordinator::new("realm-a", jobs.clone(), operations.clone())
        .await_job(session_id, &reference)
        .await
        .expect("await");
    (reference, claim, waiting)
}

/// The job succeeds, and its end as the delivery a subscribed session gets.
async fn succeeded_delivery(
    jobs: &DetachedJobService,
    reference: &JobReference,
    claim: &meerkat::AttemptClaimReceipt,
    session_id: &SessionId,
) -> JobDeliveryApplication {
    let terminal = jobs
        .complete_attempt(
            reference.job_id(),
            AttemptWriteAuthority::from(claim),
            2,
            None,
        )
        .await
        .expect("complete")
        .terminal_result
        .expect("terminal result");
    JobDeliveryApplication::Notification {
        job_id: reference.job_id().clone(),
        delivery_sequence: 1,
        subscription: JobSubscription::new(
            JobSubscriptionId::new("origin-of-the-awaited-job").expect("subscription"),
            session_id.clone(),
            JobDeliveryKind::Notification,
        ),
        content: JobDeliveryContent::Terminal(terminal),
    }
}

/// A delivery is handed the operations registry of the registration the
/// session has when the delivery is routed. That registration can leave the
/// session before the delivery tells the job's end: its registry is then
/// sealed, nothing in it is ended, and the session's next registration holds
/// the wait. A delivery that still holds the sealed registry is not
/// acknowledged: the end was applied to nothing the session reads, so it
/// stays owed.
#[tokio::test]
async fn terminal_delivery_to_a_sealed_registry_is_not_acknowledged() {
    let jobs = DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new()));
    let session_id = SessionId::new();
    let operations = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let (reference, claim, waiting) =
        awaited_running_job(&jobs, "await-sealed", &session_id, &operations).await;
    let application = succeeded_delivery(&jobs, &reference, &claim, &session_id).await;

    // The registration that owned the registry left the session.
    operations
        .seal_owner_for_reload_required_discard_for_test()
        .expect("seal the registry");

    let downstream = Arc::new(CountingDeliverySink::default());
    let sink = JobAwaitDeliverySink::new(
        JobAwaitCoordinator::new("realm-a", jobs.clone(), operations.clone()),
        downstream.clone(),
    );
    let answered = sink.apply(application).await;

    let held = operations
        .snapshot(&waiting.operation_id)
        .expect("snapshot")
        .expect("wait");
    assert!(
        matches!(answered, Err(JobDeliveryApplyError::Infrastructure(_))),
        "a delivery that told the job's end to a sealed registry was answered {answered:?}; the \
         sealed registry holds the wait as {:?}",
        held.status
    );
    assert_eq!(
        held.status,
        OperationStatus::Running,
        "a sealed registry is not changed: its successor owns the wait"
    );
    assert_eq!(
        *downstream.applications.lock().await,
        0,
        "a delivery that is not acknowledged reaches no later sink"
    );
}

/// The same when the sealed registry holds no such wait: a registry that is
/// no longer the session's cannot say that the session does not await the
/// job, so the delivery is not acknowledged on its word.
#[tokio::test]
async fn terminal_delivery_is_not_acknowledged_on_a_sealed_registrys_missing_wait() {
    let jobs = DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new()));
    let session_id = SessionId::new();
    // The wait is held by the registry of the session's next registration.
    let successor = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let (reference, claim, waiting) =
        awaited_running_job(&jobs, "await-in-the-successor", &session_id, &successor).await;
    let application = succeeded_delivery(&jobs, &reference, &claim, &session_id).await;

    // The registry the delivery was handed: sealed, and without the wait.
    let routed = Arc::new(RuntimeOpsLifecycleRegistry::new());
    routed
        .seal_owner_for_reload_required_discard_for_test()
        .expect("seal the registry");

    let downstream = Arc::new(CountingDeliverySink::default());
    let sink = JobAwaitDeliverySink::new(
        JobAwaitCoordinator::new("realm-a", jobs.clone(), routed),
        downstream.clone(),
    );
    let answered = sink.apply(application).await;

    assert!(
        matches!(answered, Err(JobDeliveryApplyError::Infrastructure(_))),
        "a delivery whose sealed registry holds no wait was answered {answered:?}, while the \
         registry of the session's next registration holds the wait as {:?}",
        successor
            .snapshot(&waiting.operation_id)
            .expect("snapshot")
            .map(|wait| wait.status)
    );
    assert_eq!(*downstream.applications.lock().await, 0);
}

/// What a delivery host answers for the registry of a session's registration
/// now: the row's answer to each ask, by the number of asks before it.
struct RegistrationNow<F> {
    answer: F,
    asks: AtomicUsize,
}

impl<F> RegistrationNow<F>
where
    F: Fn(usize) -> Option<Arc<dyn OpsLifecycleRegistry>> + Send + Sync + 'static,
{
    fn answering(answer: F) -> Arc<Self> {
        Arc::new(Self {
            answer,
            asks: AtomicUsize::new(0),
        })
    }

    fn asks(&self) -> usize {
        self.asks.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl<F> SessionOperationsSource for RegistrationNow<F>
where
    F: Fn(usize) -> Option<Arc<dyn OpsLifecycleRegistry>> + Send + Sync + 'static,
{
    async fn operations_now(
        &self,
        _session_id: &SessionId,
    ) -> Option<Arc<dyn OpsLifecycleRegistry>> {
        (self.answer)(self.asks.fetch_add(1, Ordering::SeqCst))
    }
}

/// A registry whose registration left its session without an unregister.
fn sealed(registry: Arc<RuntimeOpsLifecycleRegistry>) -> Arc<RuntimeOpsLifecycleRegistry> {
    registry
        .seal_owner_for_reload_required_discard_for_test()
        .expect("seal the registry");
    registry
}

/// What `registry` holds for `operation`.
fn held_as(
    registry: &RuntimeOpsLifecycleRegistry,
    operation: &meerkat_core::OperationId,
) -> Option<OperationStatus> {
    registry
        .snapshot(operation)
        .expect("snapshot")
        .map(|held| held.status)
}

/// A delivery host can answer the registry of the session's registration
/// now. A delivery that meets the sealed registry it was routed with asks
/// for that one and tells the job's end there: the wait the session's
/// registration holds ends, the sealed registry stays as it was, and the
/// delivery is acknowledged and goes on.
#[tokio::test]
async fn a_delivery_routed_with_a_sealed_registry_tells_the_end_to_the_sessions_registry_now() {
    let jobs = DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new()));
    let session_id = SessionId::new();
    // The registration the delivery was routed with holds the wait, and so
    // does the session's next registration, which recovered it.
    let routed = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let (reference, claim, waiting) =
        awaited_running_job(&jobs, "await-told-again", &session_id, &routed).await;
    let successor = Arc::new(RuntimeOpsLifecycleRegistry::new());
    JobAwaitCoordinator::new("realm-a", jobs.clone(), successor.clone())
        .await_job(&session_id, &reference)
        .await
        .expect("the successor holds the wait");
    let application = succeeded_delivery(&jobs, &reference, &claim, &session_id).await;
    let routed = sealed(routed);

    let now = RegistrationNow::answering({
        let successor = successor.clone();
        move |_| Some(successor.clone() as Arc<dyn OpsLifecycleRegistry>)
    });
    let downstream = Arc::new(CountingDeliverySink::default());
    let sink = JobAwaitDeliverySink::with_registration_now(
        JobAwaitCoordinator::new("realm-a", jobs.clone(), routed.clone()),
        now.clone(),
        downstream.clone(),
    );
    let answered = sink.apply(application).await;

    assert_eq!(answered, Ok(()));
    assert_eq!(
        held_as(&successor, &waiting.operation_id),
        Some(OperationStatus::Completed),
        "the job's end is told to the wait the session's registration holds"
    );
    assert_eq!(
        held_as(&routed, &waiting.operation_id),
        Some(OperationStatus::Running),
        "the sealed registry is left as its registration left it"
    );
    assert_eq!(now.asks(), 1);
    assert_eq!(*downstream.applications.lock().await, 1);
}

/// The same when the sealed registry holds no such wait and the session's
/// registration now does: the end is told there, not acknowledged on the
/// sealed registry's word.
#[tokio::test]
async fn a_delivery_routed_with_a_sealed_registry_finds_a_wait_only_the_sessions_registry_now_holds()
 {
    let jobs = DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new()));
    let session_id = SessionId::new();
    let successor = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let (reference, claim, waiting) =
        awaited_running_job(&jobs, "await-held-by-the-next", &session_id, &successor).await;
    let application = succeeded_delivery(&jobs, &reference, &claim, &session_id).await;

    let now = RegistrationNow::answering({
        let successor = successor.clone();
        move |_| Some(successor.clone() as Arc<dyn OpsLifecycleRegistry>)
    });
    let downstream = Arc::new(CountingDeliverySink::default());
    let sink = JobAwaitDeliverySink::with_registration_now(
        JobAwaitCoordinator::new(
            "realm-a",
            jobs.clone(),
            sealed(Arc::new(RuntimeOpsLifecycleRegistry::new())),
        ),
        now.clone(),
        downstream.clone(),
    );
    let answered = sink.apply(application).await;

    assert_eq!(answered, Ok(()));
    assert_eq!(
        held_as(&successor, &waiting.operation_id),
        Some(OperationStatus::Completed)
    );
    assert_eq!(now.asks(), 1);
    assert_eq!(*downstream.applications.lock().await, 1);
}

/// A sealed registry's registration left a stored operations row, and the
/// registration the session has next recovers the wait from it. While the
/// session shows no other registry (it has no registration now, or the
/// sealed one is still what it shows) this sink does not acknowledge the
/// delivery: it asks once and no more, and the delivery reaches no later
/// sink. That is one application through one sink. The delivery's owner
/// keeps no sink: at its next wake it applies the delivery through a route
/// built then, and the delivery surface's rows say what that route is for a
/// session that has not registered by then.
#[tokio::test]
async fn a_delivery_routed_with_a_sealed_registry_is_left_pending_while_the_session_shows_no_other()
{
    for shows_the_sealed_registry in [false, true] {
        let jobs = DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new()));
        let session_id = SessionId::new();
        let routed = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let (reference, claim, waiting) =
            awaited_running_job(&jobs, "await-owed-to-the-next", &session_id, &routed).await;
        let application = succeeded_delivery(&jobs, &reference, &claim, &session_id).await;
        let routed = sealed(routed);

        let now = RegistrationNow::answering({
            let routed = routed.clone();
            move |_| {
                shows_the_sealed_registry.then(|| routed.clone() as Arc<dyn OpsLifecycleRegistry>)
            }
        });
        let downstream = Arc::new(CountingDeliverySink::default());
        let sink = JobAwaitDeliverySink::with_registration_now(
            JobAwaitCoordinator::new("realm-a", jobs.clone(), routed.clone()),
            now.clone(),
            downstream.clone(),
        );
        let answered = sink.apply(application).await;

        assert!(
            matches!(answered, Err(JobDeliveryApplyError::Infrastructure(_))),
            "with the session showing the sealed registry: {shows_the_sealed_registry}, the \
             delivery was answered {answered:?}"
        );
        assert_eq!(
            held_as(&routed, &waiting.operation_id),
            Some(OperationStatus::Running)
        );
        assert_eq!(now.asks(), 1, "asking again at once is answered the same");
        assert_eq!(*downstream.applications.lock().await, 0);
    }
}

/// A delivery follows the session's registration at most three times. A
/// session whose registration is another sealed one at every ask is changing
/// faster than the delivery can follow: the delivery is not acknowledged and
/// reaches no later sink.
#[tokio::test]
async fn a_delivery_asks_for_the_sessions_registry_now_at_most_three_times() {
    let jobs = DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new()));
    let session_id = SessionId::new();
    let routed = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let (reference, claim, _waiting) =
        awaited_running_job(&jobs, "await-never-caught-up", &session_id, &routed).await;
    let application = succeeded_delivery(&jobs, &reference, &claim, &session_id).await;

    let now = RegistrationNow::answering(|_| {
        Some(sealed(Arc::new(RuntimeOpsLifecycleRegistry::new())) as Arc<dyn OpsLifecycleRegistry>)
    });
    let downstream = Arc::new(CountingDeliverySink::default());
    let sink = JobAwaitDeliverySink::with_registration_now(
        JobAwaitCoordinator::new("realm-a", jobs.clone(), sealed(routed)),
        now.clone(),
        downstream.clone(),
    );
    let answered = sink.apply(application).await;

    assert!(
        matches!(answered, Err(JobDeliveryApplyError::Infrastructure(_))),
        "a delivery that never met a live registry was answered {answered:?}"
    );
    assert_eq!(now.asks(), 3);
    assert_eq!(*downstream.applications.lock().await, 0);
}

/// A registry that is its session's own can refuse a job's end too: here its
/// store does not take the write. That is not a registry whose registration
/// left the session, so the delivery asks for no other one. It is not
/// acknowledged, the wait still runs, and it reaches no later sink.
#[tokio::test]
async fn a_delivery_whose_own_registry_refuses_the_end_asks_for_no_other_registry() {
    let jobs = DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new()));
    let session_id = SessionId::new();
    let operations = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let (reference, claim, waiting) =
        awaited_running_job(&jobs, "await-its-store-refuses", &session_id, &operations).await;
    let application = succeeded_delivery(&jobs, &reference, &claim, &session_id).await;

    // The registry's persistence worker refuses every write handed to it.
    let (persist_tx, mut persist_rx) =
        tokio::sync::mpsc::unbounded_channel::<meerkat_runtime::OpsLifecyclePersistenceRequest>();
    operations.set_persistence_channel(
        persist_tx,
        meerkat_core::RuntimeEpochId::new(),
        Arc::new(meerkat_core::EpochCursorState::new()),
    );
    let _refusing_worker = std::thread::spawn(move || {
        while let Some(request) = persist_rx.blocking_recv() {
            request.complete(Err(
                meerkat_core::ops_lifecycle::OpsLifecycleError::Internal(
                    "the store did not take the write".into(),
                ),
            ));
        }
    });

    let now = RegistrationNow::answering(|_| None);
    let downstream = Arc::new(CountingDeliverySink::default());
    let sink = JobAwaitDeliverySink::with_registration_now(
        JobAwaitCoordinator::new("realm-a", jobs.clone(), operations.clone()),
        now.clone(),
        downstream.clone(),
    );
    let answered = sink.apply(application).await;

    assert!(
        matches!(answered, Err(JobDeliveryApplyError::Infrastructure(_))),
        "a delivery whose registry's store refused the end was answered {answered:?}"
    );
    assert_eq!(operations.owner_admission(), Ok(OpsOwnerAdmission::Open));
    assert_eq!(
        held_as(&operations, &waiting.operation_id),
        Some(OperationStatus::Running)
    );
    assert_eq!(now.asks(), 0, "the registry is still the session's own");
    assert_eq!(*downstream.applications.lock().await, 0);
}

/// A runtime is a delivery host's source for the registry of a session's
/// registration now. A delivery is routed with the registry of the session's
/// registration; the session is unregistered and registers again, and its
/// new registration awaits the job. The delivery then meets the registry of
/// the unregistered registration, which holds no such wait, asks the runtime
/// and tells the job's end to the wait the new registration holds.
#[tokio::test]
async fn a_delivery_routed_before_an_unregister_tells_the_wait_of_the_sessions_next_registration() {
    let jobs = DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new()));
    let session_id = SessionId::new();
    let runtime = Arc::new(MeerkatMachine::ephemeral());
    runtime
        .register_session(session_id.clone())
        .await
        .expect("the session registers");
    let routed = runtime
        .ops_lifecycle_registry(&session_id)
        .await
        .expect("the registration has an operations registry");
    let downstream = Arc::new(CountingDeliverySink::default());
    let sink = JobAwaitDeliverySink::with_registration_now(
        JobAwaitCoordinator::new("realm-a", jobs.clone(), routed.clone()),
        runtime.clone(),
        downstream.clone(),
    );

    runtime
        .unregister_session(&session_id)
        .await
        .expect("the session is unregistered");
    assert_eq!(routed.owner_admission(), Ok(OpsOwnerAdmission::Retired));
    runtime
        .register_session(session_id.clone())
        .await
        .expect("the session registers again");
    let successor = runtime
        .ops_lifecycle_registry(&session_id)
        .await
        .expect("the new registration has an operations registry");
    assert!(!Arc::ptr_eq(&routed, &successor));
    let (reference, claim, waiting) =
        awaited_running_job(&jobs, "await-after-the-unregister", &session_id, &successor).await;
    let application = succeeded_delivery(&jobs, &reference, &claim, &session_id).await;

    let answered = sink.apply(application).await;

    assert_eq!(answered, Ok(()));
    assert_eq!(
        held_as(&successor, &waiting.operation_id),
        Some(OperationStatus::Completed),
        "the job's end is told to the wait the session's registration holds now"
    );
    assert_eq!(*downstream.applications.lock().await, 1);
}

/// An unregister ends every wait its registration held, and no later
/// registration recovers one of them. A delivery that meets the registry of
/// an unregistered registration, for a session that shows no other registry,
/// has no wait to tell: it is acknowledged and goes on, as it always was.
#[tokio::test]
async fn a_delivery_routed_before_an_unregister_goes_on_when_the_session_has_no_other_registry() {
    for shows_the_retired_registry in [false, true] {
        let jobs = DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new()));
        let session_id = SessionId::new();
        let runtime = MeerkatMachine::ephemeral();
        runtime
            .register_session(session_id.clone())
            .await
            .expect("the session registers");
        let routed = runtime
            .ops_lifecycle_registry(&session_id)
            .await
            .expect("the registration has an operations registry");
        runtime
            .unregister_session(&session_id)
            .await
            .expect("the session is unregistered");
        let reference = terminal_job(
            &jobs,
            "ended-after-the-unregister",
            session_id.clone(),
            JobTerminalResult::Succeeded { result_ref: None },
        )
        .await;

        let now = RegistrationNow::answering({
            let routed = routed.clone();
            move |_| {
                shows_the_retired_registry.then(|| routed.clone() as Arc<dyn OpsLifecycleRegistry>)
            }
        });
        let downstream = Arc::new(CountingDeliverySink::default());
        let sink = JobAwaitDeliverySink::with_registration_now(
            JobAwaitCoordinator::new("realm-a", jobs.clone(), routed),
            now.clone(),
            downstream.clone(),
        );
        let answered = sink
            .apply(JobDeliveryApplication::Notification {
                job_id: reference.job_id().clone(),
                delivery_sequence: 1,
                subscription: JobSubscription::new(
                    JobSubscriptionId::new("origin-of-the-ended-job").expect("subscription"),
                    session_id,
                    JobDeliveryKind::Notification,
                ),
                content: JobDeliveryContent::Terminal(JobTerminalResult::Succeeded {
                    result_ref: None,
                }),
            })
            .await;

        assert_eq!(
            answered,
            Ok(()),
            "with the session showing the retired registry: {shows_the_retired_registry}"
        );
        assert_eq!(now.asks(), 1);
        assert_eq!(*downstream.applications.lock().await, 1);
    }
}

/// The operations row `left` stores, as the session's next registration
/// recovers it: a wait on a detached job that was running there is running
/// in the registry this answers.
fn recovered_from(left: &RuntimeOpsLifecycleRegistry) -> Arc<RuntimeOpsLifecycleRegistry> {
    let stored = left
        .capture_persistence_snapshot(
            meerkat_core::RuntimeEpochId::new(),
            &meerkat_core::EpochCursorState::new(),
        )
        .expect("the operations row is captured");
    Arc::new(
        RuntimeOpsLifecycleRegistry::from_recovered(stored).expect("the operations row recovers"),
    )
}

/// The job succeeds and no operations registry is told. Answers its end.
async fn succeeds_untold(
    jobs: &DetachedJobService,
    reference: &JobReference,
    claim: &meerkat::AttemptClaimReceipt,
) -> JobTerminalResult {
    jobs.complete_attempt(
        reference.job_id(),
        AttemptWriteAuthority::from(claim),
        2,
        None,
    )
    .await
    .expect("the job succeeds")
    .terminal_result
    .expect("terminal result")
}

/// Whether `registry` holds `operation` ended with `terminal`, as a delivery
/// of that end leaves a wait.
fn holds_the_end(
    registry: &dyn OpsLifecycleRegistry,
    operation: &meerkat_core::OperationId,
    terminal: &JobTerminalResult,
) -> bool {
    let encoded = serde_json::to_string(terminal).expect("the job's end encodes");
    registry
        .snapshot(operation)
        .expect("snapshot")
        .is_some_and(|held| match held.terminal_outcome {
            Some(meerkat_core::ops_lifecycle::OperationTerminalOutcome::Completed(result)) => {
                held.status == OperationStatus::Completed
                    && !result.is_error
                    && result.content == encoded
            }
            _ => false,
        })
}

/// A job can end while the session that awaits it has no registration. Its
/// end is then told to no operations registry, and the operations row the
/// session's last registration stored keeps the wait as running. The
/// registration the session has next recovers the wait as running, and
/// nothing delivers the job's end a second time.
///
/// An await of another job on that registration binds the wait it was asked
/// for and asks no other wait of the session for its job: the recovered wait
/// stays running and its job is not read. The pass over the session's
/// running waits is what ends it.
#[tokio::test]
async fn an_await_of_another_job_asks_no_other_wait_of_its_session() {
    let memory = Arc::new(MemoryDetachedJobStore::new());
    let session_id = SessionId::new();
    let left = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let (ended, claim, waiting) = awaited_running_job(
        &DetachedJobService::new(memory.clone()),
        "ended-without-a-registration",
        &session_id,
        &left,
    )
    .await;
    let terminal = succeeds_untold(&DetachedJobService::new(memory.clone()), &ended, &claim).await;
    let recovered = recovered_from(&left);
    assert_eq!(
        held_as(&recovered, &waiting.operation_id),
        Some(OperationStatus::Running),
        "the row's premise: the session's next registration recovers the wait as running"
    );
    let store = Arc::new(UnreadableJobStore::over(memory));
    let jobs = DetachedJobService::new(store.clone());

    let (_other, _other_claim, other_wait) =
        awaited_running_job(&jobs, "awaited-next", &session_id, &recovered).await;

    assert_eq!(
        (
            held_as(&recovered, &waiting.operation_id),
            held_as(&recovered, &other_wait.operation_id),
            store.reads_of(ended.job_id())
        ),
        (
            Some(OperationStatus::Running),
            Some(OperationStatus::Running),
            0
        ),
        "the await bound its own wait and read the job of no other"
    );

    let found = JobAwaitCoordinator::new("realm-a", jobs.clone(), recovered.clone())
        .reconcile_waits(&session_id)
        .await
        .expect("the registry lists its operations");

    assert_eq!(found.ended, vec![ended.job_id().clone()], "{found:?}");
    assert!(holds_the_end(
        recovered.as_ref(),
        &waiting.operation_id,
        &terminal
    ));
}

/// The pass over a session's running waits decides each by its own job and
/// touches nothing else: a wait whose job ended holds that end, a wait whose
/// job runs is left running, and a wait another session holds in the same
/// registry is not asked.
#[tokio::test]
async fn the_pass_decides_each_running_wait_of_its_session_and_no_other() {
    let jobs = DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new()));
    let session_id = SessionId::new();
    let another_session = SessionId::new();
    let left = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let (ended, ended_claim, ended_wait) =
        awaited_running_job(&jobs, "pass-ended", &session_id, &left).await;
    let (running, _running_claim, running_wait) =
        awaited_running_job(&jobs, "pass-running", &session_id, &left).await;
    let (anothers, anothers_claim, anothers_wait) =
        awaited_running_job(&jobs, "pass-another-session", &another_session, &left).await;
    let terminal = succeeds_untold(&jobs, &ended, &ended_claim).await;
    succeeds_untold(&jobs, &anothers, &anothers_claim).await;
    let recovered = recovered_from(&left);

    let found = JobAwaitCoordinator::new("realm-a", jobs.clone(), recovered.clone())
        .reconcile_waits(&session_id)
        .await
        .expect("the registry lists its operations");

    assert_eq!(
        (&found.ended, &found.running, found.undecided.len()),
        (
            &vec![ended.job_id().clone()],
            &vec![running.job_id().clone()],
            0
        ),
        "{found:?}"
    );
    assert!(holds_the_end(
        recovered.as_ref(),
        &ended_wait.operation_id,
        &terminal
    ));
    assert_eq!(
        held_as(&recovered, &running_wait.operation_id),
        Some(OperationStatus::Running)
    );
    assert_eq!(
        held_as(&recovered, &anothers_wait.operation_id),
        Some(OperationStatus::Running),
        "a wait of another session is not this pass's to ask"
    );
}

/// The pass asks the running waits of its session and nothing else the
/// registry holds. A wait that already holds its job's end is not asked a
/// second time: a second pass reads no job and names none. A running
/// operation of the session that is no wait on a detached job is not the
/// pass's to decide, whether it has no job source or is held under the id
/// and the source a wait on an ended job of the session would have.
#[tokio::test]
async fn the_pass_asks_no_wait_that_ended_and_no_operation_that_is_no_wait() {
    let memory = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(memory.clone());
    let store = Arc::new(UnreadableJobStore::over(memory));
    let session_id = SessionId::new();
    let left = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let (ended, claim, ended_wait) =
        awaited_running_job(&jobs, "asked-once", &session_id, &left).await;
    let terminal = succeeds_untold(&jobs, &ended, &claim).await;
    let recovered = recovered_from(&left);

    let unawaited = terminal_job(
        &jobs,
        "ended-and-not-awaited",
        session_id.clone(),
        JobTerminalResult::Succeeded { result_ref: None },
    )
    .await;
    let plain = meerkat_core::OperationId::new();
    let under_a_waits_id = meerkat_core::OperationId::for_detached_job_wait(
        &session_id,
        "realm-a",
        unawaited.job_id().as_str(),
    );
    for (id, source) in [
        (&plain, None),
        (
            &under_a_waits_id,
            Some(OperationSource::detached_job(
                "realm-a",
                unawaited.job_id().as_str(),
            )),
        ),
    ] {
        recovered
            .register_operation(OperationSpec {
                id: id.clone(),
                kind: OperationKind::BackgroundToolOp,
                owner_session_id: session_id.clone(),
                display_name: "a background tool".into(),
                source_label: "test".into(),
                operation_source: source,
                child_session_id: None,
                expect_peer_channel: false,
            })
            .expect("the operation is registered");
        recovered
            .provisioning_succeeded(id)
            .expect("the operation runs");
    }

    let pass = JobAwaitCoordinator::new(
        "realm-a",
        DetachedJobService::new(store.clone()),
        recovered.clone(),
    );
    let first = pass
        .reconcile_waits(&session_id)
        .await
        .expect("the registry lists its operations");
    assert_eq!(
        (&first.ended, first.running.len(), first.undecided.len()),
        (&vec![ended.job_id().clone()], 0, 0),
        "{first:?}"
    );
    assert!(holds_the_end(
        recovered.as_ref(),
        &ended_wait.operation_id,
        &terminal
    ));

    let second = pass
        .reconcile_waits(&session_id)
        .await
        .expect("the registry lists its operations");
    assert!(
        second.ended.is_empty() && second.running.is_empty() && second.undecided.is_empty(),
        "a wait that holds its job's end is not asked again: {second:?}"
    );
    assert_eq!(
        store.reads_of(ended.job_id()),
        1,
        "the ended wait's job was read once, by the first pass"
    );
    assert_eq!(
        store.reads_of(unawaited.job_id()),
        0,
        "a job no wait names was not read"
    );
    for id in [&plain, &under_a_waits_id] {
        assert_eq!(
            held_as(&recovered, id),
            Some(OperationStatus::Running),
            "an operation that is no wait is left as it runs"
        );
    }
}

/// The pass tells a job's end to its wait through the door a delivery uses:
/// for every way a job ends, the wait the pass ended is the wait a delivery
/// of that end leaves.
#[tokio::test]
async fn the_pass_ends_a_wait_as_a_delivery_of_the_jobs_end_does() {
    let cases = [
        JobTerminalResult::Succeeded { result_ref: None },
        JobTerminalResult::Failed {
            code: JobFailureCode::new("failed").expect("code"),
            detail_ref: None,
        },
        JobTerminalResult::Cancelled,
        JobTerminalResult::WorkerLost,
        JobTerminalResult::NeedsAttention {
            reason: JobFailureCode::new("attention").expect("reason"),
        },
    ];

    for (index, case) in cases.into_iter().enumerate() {
        let jobs = DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new()));
        let session_id = SessionId::new();
        let key = format!("pass-ends-{index}");
        let reference = submitted_job(&jobs, &key, session_id.clone(), &case).await;
        // The registration a delivery tells, and the one that recovered the
        // wait as it was while the job ran.
        let told = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let waiting = JobAwaitCoordinator::new("realm-a", jobs.clone(), told.clone())
            .await_job(&session_id, &reference)
            .await
            .expect("await");
        let recovered = recovered_from(&told);
        ends_as(&jobs, &key, &reference, case).await;
        let terminal = jobs
            .get_authorized_for_session(&reference, &session_id)
            .await
            .expect("the job is read")
            .terminal_result
            .expect("the job ended");

        JobAwaitDeliverySink::new(
            JobAwaitCoordinator::new("realm-a", jobs.clone(), told.clone()),
            Arc::new(CountingDeliverySink::default()),
        )
        .apply(JobDeliveryApplication::Notification {
            job_id: reference.job_id().clone(),
            delivery_sequence: 1,
            subscription: JobSubscription::new(
                JobSubscriptionId::new("origin").expect("subscription"),
                session_id.clone(),
                JobDeliveryKind::Notification,
            ),
            content: JobDeliveryContent::Terminal(terminal.clone()),
        })
        .await
        .expect("the delivery is applied");
        let found = JobAwaitCoordinator::new("realm-a", jobs.clone(), recovered.clone())
            .reconcile_waits(&session_id)
            .await
            .expect("the registry lists its operations");

        assert_eq!(
            (&found.ended, found.running.len(), found.undecided.len()),
            (&vec![reference.job_id().clone()], 0, 0),
            "{terminal:?}: {found:?}"
        );
        let by_delivery = told
            .snapshot(&waiting.operation_id)
            .expect("snapshot")
            .expect("the wait a delivery ended");
        let by_the_pass = recovered
            .snapshot(&waiting.operation_id)
            .expect("snapshot")
            .expect("the wait the pass ended");
        assert!(by_the_pass.terminal, "{terminal:?}: {by_the_pass:?}");
        assert_eq!(
            (by_the_pass.status, by_the_pass.terminal_outcome),
            (by_delivery.status, by_delivery.terminal_outcome),
            "{terminal:?}"
        );
    }
}

/// A job store that can be made unable to read a job: while it refuses,
/// every read of a job fails. It keeps each read with the task that made
/// it. Every other call is the wrapped store's.
#[derive(Debug)]
struct UnreadableJobStore {
    inner: Arc<MemoryDetachedJobStore>,
    refuses: AtomicBool,
    reads: std::sync::Mutex<Vec<(JobId, Option<tokio::task::Id>)>>,
}

impl UnreadableJobStore {
    /// What a refused read answers.
    const REFUSAL: &'static str = "the job store cannot be read now";

    fn over(inner: Arc<MemoryDetachedJobStore>) -> Self {
        Self {
            inner,
            refuses: AtomicBool::new(false),
            reads: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// Refuse every read, or none.
    fn refuse_reads(&self, refuses: bool) {
        self.refuses.store(refuses, Ordering::SeqCst);
    }

    /// How many times `job_id` was read, refused reads included.
    fn reads_of(&self, job_id: &JobId) -> usize {
        self.tasks_of_reads_of(job_id).len()
    }

    /// The task each read of `job_id` ran on, in the order of the reads:
    /// `None` for a read polled by a future that is no task.
    fn tasks_of_reads_of(&self, job_id: &JobId) -> Vec<Option<tokio::task::Id>> {
        self.reads
            .lock()
            .expect("the reads")
            .iter()
            .filter(|(read, _)| read == job_id)
            .map(|(_, task)| *task)
            .collect()
    }
}

#[async_trait]
impl DetachedJobStore for UnreadableJobStore {
    async fn insert_deduplicated(
        &self,
        job: StoredJob,
    ) -> Result<InsertJobOutcome, DetachedJobError> {
        self.inner.insert_deduplicated(job).await
    }

    async fn get(&self, job_id: &JobId) -> Result<Option<StoredJob>, DetachedJobError> {
        self.reads
            .lock()
            .expect("the reads")
            .push((job_id.clone(), tokio::task::try_id()));
        if self.refuses.load(Ordering::SeqCst) {
            return Err(DetachedJobError::Store(Self::REFUSAL.into()));
        }
        self.inner.get(job_id).await
    }

    async fn compare_and_swap(
        &self,
        expected_revision: u64,
        replacement: StoredJob,
    ) -> Result<StoredJob, DetachedJobError> {
        self.inner
            .compare_and_swap(expected_revision, replacement)
            .await
    }

    async fn list_pending_outbox(
        &self,
        limit: usize,
    ) -> Result<Vec<JobOutboxEntry>, DetachedJobError> {
        self.inner.list_pending_outbox(limit).await
    }

    async fn list_for_origin(
        &self,
        realm_id: &str,
        origin_session_id: &SessionId,
        limit: usize,
    ) -> Result<Vec<StoredJob>, DetachedJobError> {
        self.inner
            .list_for_origin(realm_id, origin_session_id, limit)
            .await
    }

    async fn list_all(&self, limit: usize) -> Result<Vec<StoredJob>, DetachedJobError> {
        self.inner.list_all(limit).await
    }

    async fn count_pending_outbox_jobs(
        &self,
        realm_id: Option<&str>,
    ) -> Result<u64, DetachedJobError> {
        self.inner.count_pending_outbox_jobs(realm_id).await
    }

    async fn list_census_candidates(
        &self,
        realm_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<StoredJob>, DetachedJobError> {
        self.inner.list_census_candidates(realm_id, limit).await
    }

    fn is_persistent(&self) -> bool {
        self.inner.is_persistent()
    }

    fn outbox_commit_signal(&self) -> meerkat::JobOutboxCommitSignal {
        self.inner.outbox_commit_signal()
    }
}

/// A wait whose job cannot be read is not decided: it is left running, and
/// the pass names it with the typed cause, for its caller to say so. Nothing
/// is remembered about it: the next pass reads the job again, and the wait
/// holds the job's end once the job can be read.
#[tokio::test]
async fn a_wait_whose_job_cannot_be_read_is_left_running_and_asked_again() {
    let memory = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(memory.clone());
    let session_id = SessionId::new();
    let left = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let (reference, claim, waiting) =
        awaited_running_job(&jobs, "pass-unreadable", &session_id, &left).await;
    let terminal = succeeds_untold(&jobs, &reference, &claim).await;
    let recovered = recovered_from(&left);
    let store = Arc::new(UnreadableJobStore::over(memory));
    let coordinator = JobAwaitCoordinator::new(
        "realm-a",
        DetachedJobService::new(store.clone()),
        recovered.clone(),
    );

    store.refuse_reads(true);
    let found = coordinator
        .reconcile_waits(&session_id)
        .await
        .expect("the registry lists its operations");

    assert!(
        found.ended.is_empty()
            && found.running.is_empty()
            && matches!(
                found.undecided.as_slice(),
                [undecided]
                    if undecided.operation_id == waiting.operation_id
                        && matches!(
                            undecided.error,
                            meerkat::JobCompositionError::Job(DetachedJobError::Store(_))
                        )
            ),
        "a wait whose job cannot be read is named with the store's error: {found:?}"
    );
    assert_eq!(
        held_as(&recovered, &waiting.operation_id),
        Some(OperationStatus::Running)
    );
    assert_eq!(store.reads_of(reference.job_id()), 1);

    store.refuse_reads(false);
    let found = coordinator
        .reconcile_waits(&session_id)
        .await
        .expect("the registry lists its operations");

    assert_eq!(
        (&found.ended, found.running.len(), found.undecided.len()),
        (&vec![reference.job_id().clone()], 0, 0),
        "{found:?}"
    );
    assert_eq!(
        store.reads_of(reference.job_id()),
        2,
        "the next pass read the job again"
    );
    assert!(holds_the_end(
        recovered.as_ref(),
        &waiting.operation_id,
        &terminal
    ));
}

/// A registry that is no longer its session's is not changed by the pass. It
/// refuses the end of an ended job, so the wait stays as its registration
/// left it, and the pass names the wait with the registry's admission: the
/// wait the session has now is in the registry of its registration now.
#[tokio::test]
async fn the_pass_changes_nothing_in_a_registry_that_is_no_longer_its_sessions() {
    let jobs = DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new()));
    let session_id = SessionId::new();
    let left = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let (reference, claim, waiting) =
        awaited_running_job(&jobs, "pass-sealed", &session_id, &left).await;
    succeeds_untold(&jobs, &reference, &claim).await;
    let left = sealed(left);

    let found = JobAwaitCoordinator::new("realm-a", jobs.clone(), left.clone())
        .reconcile_waits(&session_id)
        .await
        .expect("a sealed registry lists its operations");

    assert!(
        found.ended.is_empty()
            && found.running.is_empty()
            && matches!(
                found.undecided.as_slice(),
                [undecided]
                    if undecided.operation_id == waiting.operation_id
                        && matches!(
                            undecided.error,
                            meerkat::JobCompositionError::RegistryNotLive {
                                admission: OpsOwnerAdmission::Sealed
                            }
                        )
            ),
        "{found:?}"
    );
    assert_eq!(
        held_as(&left, &waiting.operation_id),
        Some(OperationStatus::Running),
        "a sealed registry is left as its registration left it"
    );
}

/// A running wait on a detached job, registered as an await binds one, but
/// under the session, source and id the row names. An await binds no wait on
/// a job its session may not read, so a row that needs one puts it here.
fn running_wait(
    operations: &RuntimeOpsLifecycleRegistry,
    id: &meerkat_core::OperationId,
    session_id: &SessionId,
    source: OperationSource,
) {
    operations
        .register_operation(OperationSpec {
            id: id.clone(),
            kind: OperationKind::DetachedJobWait,
            owner_session_id: session_id.clone(),
            display_name: "await detached job".into(),
            source_label: "await_job".into(),
            operation_source: Some(source),
            child_session_id: None,
            expect_peer_channel: false,
        })
        .expect("the wait is registered");
    operations
        .provisioning_succeeded(id)
        .expect("the wait runs");
}

/// The pass ends a wait only by a job the wait's session may read under the
/// realm the wait names, and only a wait held under the identity its
/// session, realm and job give. A wait on another session's job, a wait that
/// names its job under another realm than the job's, and a wait held under
/// another id are each left running and named with the cause. The job of the
/// last one is not read at all.
#[tokio::test]
async fn the_pass_ends_no_wait_by_a_job_its_session_may_not_read() {
    let memory = Arc::new(MemoryDetachedJobStore::new());
    let jobs = DetachedJobService::new(memory.clone());
    let store = Arc::new(UnreadableJobStore::over(memory));
    let session_id = SessionId::new();
    let ended = JobTerminalResult::Succeeded { result_ref: None };
    let anothers = terminal_job(
        &jobs,
        "fence-another-session",
        SessionId::new(),
        ended.clone(),
    )
    .await;
    let elsewhere = terminal_job(
        &jobs,
        "fence-another-realm",
        session_id.clone(),
        ended.clone(),
    )
    .await;
    let misfiled = terminal_job(&jobs, "fence-another-id", session_id.clone(), ended).await;

    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let wait_on_anothers = meerkat_core::OperationId::for_detached_job_wait(
        &session_id,
        "realm-a",
        anothers.job_id().as_str(),
    );
    running_wait(
        &registry,
        &wait_on_anothers,
        &session_id,
        OperationSource::detached_job("realm-a", anothers.job_id().as_str()),
    );
    let wait_under_another_realm = meerkat_core::OperationId::for_detached_job_wait(
        &session_id,
        "realm-b",
        elsewhere.job_id().as_str(),
    );
    running_wait(
        &registry,
        &wait_under_another_realm,
        &session_id,
        OperationSource::detached_job("realm-b", elsewhere.job_id().as_str()),
    );
    let wait_under_another_id = meerkat_core::OperationId::new();
    running_wait(
        &registry,
        &wait_under_another_id,
        &session_id,
        OperationSource::detached_job("realm-a", misfiled.job_id().as_str()),
    );

    let found = JobAwaitCoordinator::new(
        "realm-a",
        DetachedJobService::new(store.clone()),
        registry.clone(),
    )
    .reconcile_waits(&session_id)
    .await
    .expect("the registry lists its operations");

    let cause_of = |wait: &meerkat_core::OperationId| {
        found
            .undecided
            .iter()
            .find(|undecided| &undecided.operation_id == wait)
            .map(|undecided| &undecided.error)
    };
    assert!(
        found.ended.is_empty() && found.running.is_empty() && found.undecided.len() == 3,
        "{found:?}"
    );
    assert!(
        matches!(
            cause_of(&wait_on_anothers),
            Some(meerkat::JobCompositionError::Job(
                DetachedJobError::NotFound(_)
            ))
        ),
        "a wait on another session's job: {found:?}"
    );
    assert!(
        matches!(
            cause_of(&wait_under_another_realm),
            Some(meerkat::JobCompositionError::Job(
                DetachedJobError::NotFound(_)
            ))
        ),
        "a wait that names its job under another realm than the job's: {found:?}"
    );
    assert!(
        matches!(
            cause_of(&wait_under_another_id),
            Some(meerkat::JobCompositionError::Corrupt(_))
        ),
        "a wait held under another id: {found:?}"
    );
    for wait in [
        &wait_on_anothers,
        &wait_under_another_realm,
        &wait_under_another_id,
    ] {
        assert_eq!(
            held_as(&registry, wait),
            Some(OperationStatus::Running),
            "{wait}"
        );
    }
    assert_eq!(
        store.reads_of(misfiled.job_id()),
        0,
        "a wait held under another id is not asked for a job"
    );
}

/// The rows of a session-owned build: the build every stock surface makes of
/// a session its runtime has registered, through [`FactoryAgentBuilder`].
mod waits_at_a_session_owned_build {
    use super::*;
    use meerkat::{
        AgentFactory, Config, CreateSessionRequest, FactoryAgentBuilder, Session,
        SessionAgentBuilder,
    };
    use meerkat_core::SessionBuildOptions;
    use meerkat_runtime::{InMemoryRuntimeStore, LogicalRuntimeId, RuntimeStore};

    const REALM: &str = "realm-a";

    /// A session that awaited a detached job under an earlier registration
    /// and has none now: the job, claimed and still running, in `job_store`;
    /// and the session's stored operations row, which holds the wait as
    /// running, in the store of `runtime`.
    pub(super) struct AwaitedBeforeTheBuild {
        session: Session,
        pub(super) job_store: Arc<MemoryDetachedJobStore>,
        pub(super) jobs: DetachedJobService,
        pub(super) reference: JobReference,
        pub(super) claim: meerkat::AttemptClaimReceipt,
        pub(super) wait: meerkat_core::OperationId,
        runtime: MeerkatMachine,
        _sessions: tempfile::TempDir,
        sessions_root: std::path::PathBuf,
    }

    impl AwaitedBeforeTheBuild {
        pub(super) async fn new(key: &str) -> Self {
            let session = Session::new();
            let job_store = Arc::new(MemoryDetachedJobStore::new());
            let jobs = DetachedJobService::new(job_store.clone());
            let left = Arc::new(RuntimeOpsLifecycleRegistry::new());
            let (reference, claim, waiting) =
                awaited_running_job(&jobs, key, session.id(), &left).await;
            let stored = left
                .capture_persistence_snapshot(
                    meerkat_core::RuntimeEpochId::new(),
                    &meerkat_core::EpochCursorState::new(),
                )
                .expect("the operations row is captured");
            let store = Arc::new(InMemoryRuntimeStore::new());
            store
                .persist_ops_lifecycle(&LogicalRuntimeId::for_session(session.id()), &stored)
                .await
                .expect("the operations row is stored");
            let runtime =
                MeerkatMachine::persistent_without_blobs(store).expect("a machine over the store");
            let sessions = tempfile::tempdir().expect("tempdir");
            let sessions_root = sessions.path().join("sessions");
            Self {
                session,
                job_store,
                jobs,
                reference,
                claim,
                wait: waiting.operation_id,
                runtime,
                _sessions: sessions,
                sessions_root,
            }
        }

        /// A builder as a stock surface composes one: it reads the jobs of
        /// its sessions in `job_store`, under the realm of the row.
        pub(super) fn builder(&self, job_store: Arc<dyn DetachedJobStore>) -> FactoryAgentBuilder {
            let mut builder = FactoryAgentBuilder::new(
                AgentFactory::new(self.sessions_root.clone()),
                Config::default(),
            );
            builder.default_llm_client = Some(Arc::new(meerkat_client::TestClient::for_provider(
                meerkat_core::Provider::OpenAI,
            )));
            builder.default_realm_id =
                Some(meerkat_core::RealmId::parse(REALM).expect("the realm of the row"));
            builder.default_detached_job_store = Some(job_store);
            builder
        }

        /// The session's registration on the row's runtime, and its
        /// operations registry. The first ask registers the session, which
        /// recovers its stored operations row.
        pub(super) async fn registration(
            &self,
        ) -> (
            meerkat_core::SessionRuntimeBindings,
            Arc<dyn OpsLifecycleRegistry>,
        ) {
            let bindings = self
                .runtime
                .prepare_bindings(self.session.id().clone())
                .await
                .expect("the session registers");
            let registry = Arc::clone(bindings.ops_lifecycle());
            (bindings, registry)
        }

        /// `builder` builds the session on its registration, session-owned.
        /// Answers the operations registry of that registration.
        pub(super) async fn built_by(
            &self,
            builder: &FactoryAgentBuilder,
        ) -> Arc<dyn OpsLifecycleRegistry> {
            let (bindings, registry) = self.registration().await;
            let request = CreateSessionRequest {
                injected_context: Vec::new(),
                model: "gpt-5.4".to_string(),
                prompt: meerkat_core::ContentInput::Text(String::new()),
                system_prompt: meerkat::SystemPromptOverride::Set("job waits".to_string()),
                max_tokens: None,
                event_tx: None,
                initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
                deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    resume_session: Some(self.session.clone()),
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    ..SessionBuildOptions::default()
                }),
                labels: None,
            };
            let (event_tx, _events) = tokio::sync::mpsc::channel(8);
            builder
                .build_agent(&request, event_tx)
                .await
                .map(drop)
                .expect("the session is built");
            registry
        }
    }

    /// The wait a session's registration recovered as running, for a job
    /// that ended while the session had no registration, holds the job's end
    /// once the session is built: the build asks every running wait of the
    /// session for its job.
    #[tokio::test]
    async fn a_session_owned_build_ends_a_recovered_wait_whose_job_ended_meanwhile() {
        let awaited = AwaitedBeforeTheBuild::new("ended-before-the-build").await;
        let terminal = succeeds_untold(&awaited.jobs, &awaited.reference, &awaited.claim).await;
        let (_bindings, recovered) = awaited.registration().await;
        assert_eq!(
            recovered
                .snapshot(&awaited.wait)
                .expect("snapshot")
                .map(|held| held.status),
            Some(OperationStatus::Running),
            "the row's premise: the session's registration recovers the wait as running"
        );

        let builder = awaited.builder(awaited.job_store.clone());
        let registry = awaited.built_by(&builder).await;

        assert!(
            Arc::ptr_eq(&registry, &recovered),
            "the build is of the registration that recovered the wait"
        );
        assert!(
            holds_the_end(registry.as_ref(), &awaited.wait, &terminal),
            "a session-owned build left the recovered wait as {:?}, while its job ended as \
             {terminal:?}",
            registry
                .snapshot(&awaited.wait)
                .expect("snapshot")
                .map(|held| (held.status, held.terminal_outcome))
        );
    }

    /// What the builds of a row log, at warning level and above.
    #[derive(Clone, Default)]
    struct BuildLog(Arc<std::sync::Mutex<Vec<u8>>>);

    impl BuildLog {
        fn subscriber(&self) -> impl tracing::Subscriber + Send + Sync + 'static {
            tracing_subscriber::fmt()
                .with_writer(self.clone())
                .with_ansi(false)
                .with_max_level(tracing::Level::WARN)
                .finish()
        }

        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().expect("the build log")).into_owned()
        }
    }

    impl std::io::Write for BuildLog {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("the build log").extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for BuildLog {
        type Writer = BuildLog;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    /// A build whose job store cannot read the job of a running wait leaves
    /// that wait running and says so: one warning that names the wait and
    /// the store's error. The build itself succeeds. Nothing is remembered
    /// about the wait, so the session's next build reads the job again, and
    /// the wait holds the job's end once the store can be read.
    #[tokio::test]
    async fn a_build_that_cannot_read_a_job_leaves_its_wait_running_and_the_next_build_asks_again()
    {
        let log = BuildLog::default();
        // Both dispatchers come from one subscriber factory, as the facade's
        // other log rows register theirs: the capture then also sees a
        // callsite that another thread of this binary reached first.
        let _anchor = tracing::Dispatch::new(BuildLog::default().subscriber());
        let _guard = tracing::subscriber::set_default(log.subscriber());

        let awaited = AwaitedBeforeTheBuild::new("unreadable-at-the-build").await;
        let terminal = succeeds_untold(&awaited.jobs, &awaited.reference, &awaited.claim).await;
        let store = Arc::new(UnreadableJobStore::over(awaited.job_store.clone()));
        let builder = awaited.builder(store.clone());

        store.refuse_reads(true);
        let registry = awaited.built_by(&builder).await;

        let asked = store.reads_of(awaited.reference.job_id());
        assert_eq!(asked, 1, "the build read the job of the running wait once");
        assert_eq!(
            registry
                .snapshot(&awaited.wait)
                .expect("snapshot")
                .map(|held| held.status),
            Some(OperationStatus::Running),
            "a wait whose job the build could not read is left running"
        );
        let warned = log.text();
        assert!(
            warned.contains("could not be decided and is left running")
                && warned.contains(&awaited.wait.to_string())
                && warned.contains(UnreadableJobStore::REFUSAL),
            "the build's warning names the wait and the store's error: {warned}"
        );

        store.refuse_reads(false);
        let registry = awaited.built_by(&builder).await;

        assert_eq!(
            store.reads_of(awaited.reference.job_id()),
            asked + 1,
            "the session's next build read the job again"
        );
        assert!(
            holds_the_end(registry.as_ref(), &awaited.wait, &terminal),
            "the next build left the wait as {:?}",
            registry
                .snapshot(&awaited.wait)
                .expect("snapshot")
                .map(|held| (held.status, held.terminal_outcome))
        );
    }

    /// The build asks its waits on a task of its own, so that a job store's
    /// read is not polled on the stack that reached the build. The row
    /// builds on its own future, which is no task, and the job store's read
    /// of the recovered wait's job ran on one.
    #[tokio::test]
    async fn a_session_owned_build_reads_the_job_of_a_wait_on_a_task_of_its_own() {
        let awaited = AwaitedBeforeTheBuild::new("read-on-a-task-of-its-own").await;
        let terminal = succeeds_untold(&awaited.jobs, &awaited.reference, &awaited.claim).await;
        let store = Arc::new(UnreadableJobStore::over(awaited.job_store.clone()));
        let builder = awaited.builder(store.clone());
        assert_eq!(
            tokio::task::try_id(),
            None,
            "the row's premise: the row builds on a future that is no task"
        );

        let registry = awaited.built_by(&builder).await;

        let read_on = store.tasks_of_reads_of(awaited.reference.job_id());
        assert!(
            matches!(read_on.as_slice(), [Some(_)]),
            "the build read the job of the running wait once, on a task: {read_on:?}"
        );
        assert!(
            holds_the_end(registry.as_ref(), &awaited.wait, &terminal),
            "the build left the recovered wait as {:?}",
            registry
                .snapshot(&awaited.wait)
                .expect("snapshot")
                .map(|held| (held.status, held.terminal_outcome))
        );
    }

    /// A wait is asked under the realm its own source names, whatever realm
    /// the session is built under. A mob member is built under its mob's
    /// realm, and a host awaits under its own: the member's recovered wait
    /// holds its job's end after the build all the same.
    #[tokio::test]
    async fn a_build_under_another_realm_asks_a_wait_under_the_realm_the_wait_names() {
        let awaited = AwaitedBeforeTheBuild::new("built-under-a-mob-realm").await;
        let terminal = succeeds_untold(&awaited.jobs, &awaited.reference, &awaited.claim).await;
        let mut builder = awaited.builder(awaited.job_store.clone());
        builder.default_realm_id = Some(meerkat_core::mob_realm_id("team").expect("a mob's realm"));

        let registry = awaited.built_by(&builder).await;

        assert!(
            holds_the_end(registry.as_ref(), &awaited.wait, &terminal),
            "a build under another realm left the recovered wait as {:?}",
            registry
                .snapshot(&awaited.wait)
                .expect("snapshot")
                .map(|held| (held.status, held.terminal_outcome))
        );
    }

    /// A build without a job store, or without a realm, asks no wait: it has
    /// no store in which to read a job. The recovered wait runs on.
    #[tokio::test]
    async fn a_build_without_a_job_store_or_a_realm_asks_no_wait() {
        for (has_job_store, has_realm) in [(false, true), (true, false)] {
            let awaited = AwaitedBeforeTheBuild::new("not-asked").await;
            succeeds_untold(&awaited.jobs, &awaited.reference, &awaited.claim).await;
            let store = Arc::new(UnreadableJobStore::over(awaited.job_store.clone()));
            let mut builder = awaited.builder(store.clone());
            if !has_job_store {
                builder.default_detached_job_store = None;
            }
            if !has_realm {
                builder.default_realm_id = None;
            }

            let registry = awaited.built_by(&builder).await;

            assert_eq!(
                (
                    registry
                        .snapshot(&awaited.wait)
                        .expect("snapshot")
                        .map(|held| held.status),
                    store.reads_of(awaited.reference.job_id())
                ),
                (Some(OperationStatus::Running), 0),
                "with a job store: {has_job_store}, with a realm: {has_realm}"
            );
        }
    }
}

/// End-to-end regression for the mob-realm terminal-delivery strand: a
/// runtime-backed service whose persistence manifest realm is `default`
/// builds a session under `mob.<mob_id>` (exactly what meerkat-mob's member
/// build produces). A background shell job submitted from that session must
/// terminalize with its outbox applied, deliver the JobTerminal submission to
/// the origin session's runtime inbox, and stay readable through shell job
/// recovery - not wedge on a service-lifetime projector bound to the manifest
/// realm ("belongs to realm mob.<id>, outside projector realm default").
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
mod mob_realm_shell_delivery {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use meerkat::surface::{
        build_runtime_backed_service, default_persistent_executor, materialize_session,
    };
    use meerkat::{
        AgentFactory, Config, CreateSessionRequest, FactoryAgentBuilder, PersistentSessionService,
        Session,
    };
    use meerkat_client::types::LlmStream;
    use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
    use meerkat_core::{Message, SessionBuildOptions};
    use meerkat_runtime::completion::CompletionOutcome;
    use meerkat_runtime::{Input, LogicalRuntimeId, MeerkatMachine, PromptInput};
    use meerkat_tools::builtin::shell::{
        DurableShellJobRuntime, JobId as ShellJobId, JobManager, JobStatus, ShellConfig,
        ShellJobDeliveryProjector,
    };
    use tokio::time::Duration;

    /// Scripted LLM: the first call spawns a background shell job; every
    /// later call ends its turn with plain text.
    struct BackgroundShellScript {
        llm_calls: AtomicUsize,
    }

    impl BackgroundShellScript {
        fn new() -> Self {
            Self {
                llm_calls: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait::async_trait]
    impl LlmClient for BackgroundShellScript {
        fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            let usage = LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    meerkat_core::Provider::OpenAI,
                    &request.model,
                    meerkat_core::Usage::default(),
                ),
            };
            let events = if self.llm_calls.fetch_add(1, Ordering::SeqCst) == 0 {
                vec![
                    LlmEvent::ToolCallComplete {
                        id: "toolu_bg_shell".to_string(),
                        name: "shell".to_string(),
                        args: serde_json::json!({
                            "command": "printf mob-realm-delivery",
                            "background": true,
                        }),
                        meta: None,
                    },
                    usage,
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
                    },
                ]
            } else {
                vec![
                    LlmEvent::TextDelta {
                        delta: "ok".to_string(),
                        meta: None,
                    },
                    usage,
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                    },
                ]
            };
            Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    async fn run_prompt(
        adapter: &Arc<MeerkatMachine>,
        session_id: &meerkat::SessionId,
        prompt: &str,
    ) {
        let (_outcome, handle) = adapter
            .accept_input_with_completion(session_id, Input::Prompt(PromptInput::new(prompt, None)))
            .await
            .expect("accept prompt input");
        let handle = handle.expect("completion handle");
        let outcome = tokio::time::timeout(Duration::from_secs(30), handle.wait())
            .await
            .expect("prompt should complete in time")
            .expect("completion waiter should resolve");
        assert!(
            matches!(outcome, CompletionOutcome::Completed(_)),
            "unexpected completion outcome: {outcome:?}"
        );
    }

    #[tokio::test]
    async fn mob_realm_session_background_shell_terminal_delivery_is_not_stranded() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (_manifest, persistence) = meerkat::open_realm_persistence_in(
            temp.path(),
            "default",
            Some(meerkat_store::RealmBackend::Sqlite),
            Some(meerkat_store::RealmOrigin::Explicit),
        )
        .await
        .expect("open realm persistence");
        let job_store = persistence.job_store();
        let blob_store = persistence.blob_store();
        let runtime_inbox = meerkat_runtime::RuntimeDeliveryInbox::new(persistence.runtime_store());

        let factory = AgentFactory::new(temp.path().join("sessions")).shell(true);
        let mut builder = FactoryAgentBuilder::new(factory, Config::default());
        builder.default_llm_client = Some(Arc::new(BackgroundShellScript::new()));
        let (service, adapter) = build_runtime_backed_service(builder, 4, persistence)
            .expect("compose the runtime-backed service");
        let service: Arc<PersistentSessionService<FactoryAgentBuilder>> = Arc::new(service);

        let mob_realm = meerkat_core::mob_realm_id("test-mob").expect("mob realm id");
        let session = Session::new();
        let session_id = session.id().clone();
        let build = SessionBuildOptions {
            realm_id: Some(mob_realm.clone()),
            ..SessionBuildOptions::default()
        };
        let request = CreateSessionRequest {
            injected_context: Vec::new(),
            model: "gpt-5.4".to_string(),
            prompt: meerkat_core::ContentInput::Text(String::new()),
            system_prompt: meerkat::SystemPromptOverride::Set(
                "mob realm shell delivery".to_string(),
            ),
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(build),
            labels: None,
        };
        let service_for_executor = Arc::clone(&service);
        let adapter_for_executor = Arc::clone(&adapter);
        materialize_session(&service, &adapter, session, request, move |session_id| {
            default_persistent_executor(service_for_executor, adapter_for_executor, session_id)
        })
        .await
        .expect("materialize session");

        run_prompt(&adapter, &session_id, "run the background job").await;

        // (a) The job terminalizes under the mob realm and its terminal outbox
        // entry is applied. Pre-fix this never converges: the projector is
        // bound to the manifest realm and refuses the mob-realm job, so the
        // entry stays pending forever.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let stored = loop {
            let jobs = job_store.list_all(16).await.expect("list jobs");
            let candidate = jobs
                .iter()
                .find(|job| job.spec.realm_id == mob_realm.as_str())
                .cloned();
            if let Some(job) = candidate
                && job.terminal_result.is_some()
                && !job.outbox.is_empty()
                && job.outbox.iter().all(|entry| entry.applied)
            {
                break job;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "background shell job never terminalized with applied outbox: {jobs:?}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        assert_eq!(stored.spec.origin_session_id, session_id);

        // (b) The JobTerminal delivery reached the origin session's runtime
        // inbox: still pending, or already acknowledged past the cursor.
        let runtime_id = LogicalRuntimeId::for_session(&session_id);
        let pending = runtime_inbox
            .list_pending(&runtime_id, usize::MAX)
            .await
            .expect("list pending deliveries");
        let delivered_pending = pending
            .iter()
            .any(|record| record.submission.delivery_id().as_str() == stored.job_id.as_str());
        let applied_cursor = runtime_inbox
            .applied_cursor(&runtime_id)
            .await
            .expect("applied cursor");
        assert!(
            delivered_pending || applied_cursor >= 1,
            "JobTerminal delivery never reached the origin session runtime inbox"
        );

        // (c) A restarted shell JobManager over the same durable stores - the
        // recovery path that previously hard-errored with "job delivery
        // recovery failed ... outside projector realm" - returns the terminal
        // status.
        let recovery_projector: Arc<dyn ShellJobDeliveryProjector> = Arc::new(
            meerkat::JobOutboxProjector::new(job_store.clone(), runtime_inbox.clone())
                .bound_to_realm(mob_realm.to_string()),
        );
        let recovery_runtime = DurableShellJobRuntime::new(
            mob_realm.as_str(),
            session_id.clone(),
            job_store.clone(),
            blob_store,
            recovery_projector,
        )
        .expect("recovery durable shell runtime");
        let recovery_manager =
            JobManager::new(ShellConfig::with_project_root(temp.path().to_path_buf()))
                .with_durable_job_runtime(recovery_runtime);
        let restored = recovery_manager
            .get_status(&ShellJobId::from_string(stored.job_id.as_str()))
            .await
            .expect("recovered shell job status must not realm-mismatch")
            .expect("recovered shell job present");
        assert!(
            matches!(
                restored.status,
                JobStatus::Completed { ref stdout, .. } if stdout == "mob-realm-delivery"
            ),
            "unexpected recovered status: {:?}",
            restored.status
        );
    }
}

/// The shell family as one session meets it: `shell` turns on the whole
/// family, `monitor_start` included. Each row is a runtime-backed service on
/// a persistent realm with a scripted model that reads the tool list it is
/// sent and makes one tool call.
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
mod shell_family_monitor {
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::Mutex;

    use meerkat::surface::{
        build_runtime_backed_service, default_persistent_executor, materialize_session,
    };
    use meerkat::{
        AgentFactory, Config, CreateSessionRequest, DetachedJobService, DetachedJobStore,
        FactoryAgentBuilder, JobTerminalResult, PersistentSessionService, Session, SessionId,
    };
    use meerkat_client::types::LlmStream;
    use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
    use meerkat_core::{BlobStore, Message, SessionBuildOptions};
    use meerkat_runtime::completion::CompletionOutcome;
    use meerkat_runtime::{Input, MeerkatMachine, PromptInput, RuntimeDeliveryInbox};
    use meerkat_tools::builtin::shell::{
        DurableShellJobRuntime, JobId as ShellJobId, JobManager, MonitorOutputProtocol,
        MonitorProtocolLimits, MonitorStartOptions, ShellConfig, ShellJobDeliveryProjector,
    };
    use tokio::time::Duration;

    const SHELL_FAMILY: [&str; 5] = [
        "shell",
        "shell_job_status",
        "shell_jobs",
        "shell_job_cancel",
        "monitor_start",
    ];
    const MONITOR: &str = "monitor_start";
    const CALL_ID: &str = "toolu_scripted_call";
    const NOT_PERMITTED: &str = "monitor_start_not_permitted";
    /// A monitor script that completes at once.
    const COMPLETES_AT_ONCE: &str = "printf '%s\\n' '{\"type\":\"complete\"}'";
    /// How long a row waits for a monitor to run again or for its job to end.
    const SETTLE: std::time::Duration = std::time::Duration::from_secs(20);
    /// How long a row whose session has no shell job call watches for a
    /// run that must not come.
    const QUIET: std::time::Duration = std::time::Duration::from_secs(3);

    /// What the scripted model was sent, request by request.
    #[derive(Default)]
    struct Seen {
        /// The tool names of each request.
        tools: Vec<Vec<String>>,
        /// The messages of each request, as JSON.
        messages: Vec<serde_json::Value>,
    }

    /// Scripted model: the first request makes one tool call; every later
    /// request ends the turn with text.
    struct OneCallScript {
        seen: Arc<Mutex<Seen>>,
        name: &'static str,
        args: serde_json::Value,
    }

    impl OneCallScript {
        fn new(name: &'static str, args: serde_json::Value) -> (Arc<Self>, Arc<Mutex<Seen>>) {
            let seen = Arc::new(Mutex::new(Seen::default()));
            let script = Arc::new(Self {
                seen: Arc::clone(&seen),
                name,
                args,
            });
            (script, seen)
        }
    }

    #[async_trait::async_trait]
    impl LlmClient for OneCallScript {
        fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            let first = {
                let mut seen = self.seen.lock().expect("seen");
                seen.tools.push(
                    request
                        .tools
                        .iter()
                        .map(|tool| tool.name.as_str().to_string())
                        .collect(),
                );
                seen.messages
                    .push(serde_json::to_value(&request.messages).expect("messages as json"));
                seen.tools.len() == 1
            };
            let usage = LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    meerkat_core::Provider::OpenAI,
                    &request.model,
                    meerkat_core::Usage::default(),
                ),
            };
            let events = if first {
                vec![
                    LlmEvent::ToolCallComplete {
                        id: CALL_ID.to_string(),
                        name: self.name.to_string(),
                        args: self.args.clone(),
                        meta: None,
                    },
                    usage,
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
                    },
                ]
            } else {
                vec![
                    LlmEvent::TextDelta {
                        delta: "ok".to_string(),
                        meta: None,
                    },
                    usage,
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                    },
                ]
            };
            Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// What the session's profile declares for one build.
    #[derive(Default)]
    struct Profile {
        restriction: Option<meerkat_core::ops::DeclaredToolRestriction>,
        grant_gated: Option<meerkat_core::tool_grant::GrantGatedTools>,
        /// The launch's own tool access policy, as a spawn or a fork gives one.
        launch: Option<meerkat_core::ops::ToolAccessPolicy>,
        /// The block list of the session's turn.
        blocked: Vec<&'static str>,
        /// The session's own tool filter, as `session/create` takes one.
        session_filter: Option<meerkat_core::ToolFilter>,
    }

    impl Profile {
        /// A profile that narrows nothing.
        fn open() -> Self {
            Self::default()
        }

        /// A profile with `read_only` and the `deny` names.
        fn restricted(read_only: bool, deny: &[&str]) -> Self {
            Self {
                restriction: Some(restriction(read_only, deny)),
                ..Self::default()
            }
        }

        /// A profile whose grant gate closes the `names` until a grant.
        fn gating(names: &[&str]) -> Self {
            let mut tools = meerkat_core::ToolNameSet::default();
            for name in names {
                tools.0.insert(meerkat_core::ToolName::new(*name));
            }
            Self {
                grant_gated: Some(meerkat_core::tool_grant::GrantGatedTools {
                    tools,
                    ..Default::default()
                }),
                ..Self::default()
            }
        }

        /// A launch whose tool access policy is a deny list of the `names`,
        /// as a spawn's or a fork's `tool_access_policy` gives one.
        fn launch_denying(names: &[&str]) -> Self {
            let mut deny = meerkat_core::ToolNameSet::default();
            for name in names {
                deny.0.insert(meerkat_core::ToolName::new(*name));
            }
            Self {
                launch: Some(meerkat_core::ops::ToolAccessPolicy::DenyList(deny)),
                ..Self::default()
            }
        }

        /// A launch whose tool access policy is an allow list of the `names`.
        fn launch_allowing(names: &[&str]) -> Self {
            let mut allow = meerkat_core::ToolNameSet::default();
            for name in names {
                allow.0.insert(meerkat_core::ToolName::new(*name));
            }
            Self {
                launch: Some(meerkat_core::ops::ToolAccessPolicy::AllowList(allow)),
                ..Self::default()
            }
        }

        /// A session created with a tool filter that denies the `names`.
        fn filtering_out(names: &[&str]) -> Self {
            let mut deny = meerkat_core::ToolNameSet::default();
            for name in names {
                deny.0.insert(meerkat_core::ToolName::new(*name));
            }
            Self {
                session_filter: Some(meerkat_core::ToolFilter::Deny(deny)),
                ..Self::default()
            }
        }

        /// A session whose turn carries a block list of the `names`.
        fn blocking(names: &[&'static str]) -> Self {
            Self {
                blocked: names.to_vec(),
                ..Self::default()
            }
        }
    }

    /// The restriction a mob profile's `read_only` and `deny` lower to.
    fn restriction(read_only: bool, deny: &[&str]) -> meerkat_core::ops::DeclaredToolRestriction {
        let mut names = meerkat_core::ToolNameSet::default();
        for name in deny {
            names.0.insert(meerkat_core::ToolName::new(*name));
        }
        meerkat_core::ops::DeclaredToolRestriction {
            declared_by: "profile 'worker'".to_string(),
            enabled_families: vec!["shell".to_string()],
            read_only,
            deny: names,
            vocabulary: std::collections::BTreeMap::new(),
            deferred_mcp_servers: std::collections::BTreeSet::new(),
        }
    }

    /// Whether the answer to the scripted call in `messages` is an error;
    /// `None` when the messages carry no answer to it.
    fn call_answer_is_error(messages: &serde_json::Value) -> Option<bool> {
        match messages {
            serde_json::Value::Array(items) => items.iter().find_map(call_answer_is_error),
            serde_json::Value::Object(map) => {
                if map.get("tool_use_id").and_then(serde_json::Value::as_str) == Some(CALL_ID) {
                    return Some(
                        map.get("is_error")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false),
                    );
                }
                map.values().find_map(call_answer_is_error)
            }
            _ => None,
        }
    }

    fn mob_realm() -> meerkat_core::RealmId {
        meerkat_core::mob_realm_id("shell-family-mob").expect("mob realm id")
    }

    /// One host lifetime over the realm under `root`.
    struct Lifetime {
        service: Arc<PersistentSessionService<FactoryAgentBuilder>>,
        adapter: Arc<MeerkatMachine>,
        job_store: Arc<dyn DetachedJobStore>,
        blob_store: Arc<dyn BlobStore>,
        runtime_inbox: RuntimeDeliveryInbox,
    }

    impl Lifetime {
        /// Open the realm under `root` with `shell` switched as given and
        /// `script` as every session's model.
        async fn open(root: &Path, shell: bool, script: Arc<OneCallScript>) -> Self {
            Self::open_waiting(root, shell, script, false).await
        }

        /// As [`Self::open`]; with `wait_for_mcp` every agent the lifetime
        /// builds waits in its build for its MCP servers, as a host that
        /// asks for that wait does.
        async fn open_waiting(
            root: &Path,
            shell: bool,
            script: Arc<OneCallScript>,
            wait_for_mcp: bool,
        ) -> Self {
            let (_manifest, persistence) = meerkat::open_realm_persistence_in(
                root,
                "default",
                Some(meerkat_store::RealmBackend::Sqlite),
                Some(meerkat_store::RealmOrigin::Explicit),
            )
            .await
            .expect("open realm persistence");
            let job_store = persistence.job_store();
            let blob_store = persistence.blob_store();
            let runtime_inbox = RuntimeDeliveryInbox::new(persistence.runtime_store());
            let factory = AgentFactory::new(root.join("sessions")).shell(shell);
            let mut builder = FactoryAgentBuilder::new(factory, Config::default());
            builder.default_llm_client = Some(script);
            builder.wait_for_mcp = wait_for_mcp;
            let (service, adapter) = build_runtime_backed_service(builder, 4, persistence)
                .expect("compose the runtime-backed service");
            Self {
                service: Arc::new(service),
                adapter,
                job_store,
                blob_store,
                runtime_inbox,
            }
        }

        /// Build `session` (a new one, or one a former lifetime stored) under
        /// `profile` and run one prompt on it.
        async fn run_session(&self, session: Session, profile: Profile) {
            let session_id = session.id().clone();
            let blocked = self.build_session(session, profile).await;
            self.run_prompt(&session_id, &blocked).await;
        }

        /// Build `session` under `profile` without running it. Answers the
        /// block list its turns carry.
        async fn build_session(&self, session: Session, profile: Profile) -> Vec<&'static str> {
            let build = SessionBuildOptions {
                realm_id: Some(mob_realm()),
                declared_tool_restriction: profile.restriction,
                grant_gated_tools: profile.grant_gated,
                tool_access_policy: profile.launch,
                initial_tool_filter: profile.session_filter,
                ..SessionBuildOptions::default()
            };
            let request = CreateSessionRequest {
                injected_context: Vec::new(),
                model: "gpt-5.4".to_string(),
                prompt: meerkat_core::ContentInput::Text(String::new()),
                system_prompt: meerkat::SystemPromptOverride::Set("shell family".to_string()),
                max_tokens: None,
                event_tx: None,
                initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
                deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
                build: Some(build),
                labels: None,
            };
            let service_for_executor = Arc::clone(&self.service);
            let adapter_for_executor = Arc::clone(&self.adapter);
            Box::pin(materialize_session(
                &self.service,
                &self.adapter,
                session,
                request,
                move |session_id| {
                    default_persistent_executor(
                        service_for_executor,
                        adapter_for_executor,
                        session_id,
                    )
                },
            ))
            .await
            .expect("materialize session");
            profile.blocked
        }

        /// Run one prompt on the built session `session_id`, its turn
        /// carrying the block list `blocked`.
        async fn run_prompt(&self, session_id: &SessionId, blocked: &[&'static str]) {
            let turn_metadata = (!blocked.is_empty()).then(|| {
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    turn_tool_overlay: Some(meerkat_core::TurnToolOverlay {
                        blocked_tools: Some(
                            blocked
                                .iter()
                                .map(|name| meerkat_core::ToolName::new(*name))
                                .collect(),
                        ),
                        ..Default::default()
                    }),
                    ..Default::default()
                }
            });
            let (_outcome, handle) = self
                .adapter
                .accept_input_with_completion(
                    session_id,
                    Input::Prompt(PromptInput::new("go on", turn_metadata)),
                )
                .await
                .expect("accept prompt input");
            let outcome = tokio::time::timeout(
                Duration::from_mins(1),
                handle.expect("completion handle").wait(),
            )
            .await
            .expect("the prompt completes in time")
            .expect("the completion waiter resolves");
            assert!(
                matches!(outcome, CompletionOutcome::Completed(_)),
                "unexpected completion outcome: {outcome:?}"
            );
        }

        /// The monitor jobs of `session_id`.
        async fn monitor_jobs(&self, session_id: &SessionId) -> Vec<meerkat_jobs::StoredJob> {
            self.job_store
                .list_all(16)
                .await
                .expect("list jobs")
                .into_iter()
                .filter(|job| {
                    &job.spec.origin_session_id == session_id && job.spec.tool.name() == MONITOR
                })
                .collect()
        }

        /// A job manager for `session_id` built exactly as the host's
        /// monitor route builds its own: the realm's stores, the session as
        /// origin, and no say of the session on a monitor's re-run.
        fn operator_route_manager(&self, root: &Path, session_id: &SessionId) -> JobManager {
            let projector: Arc<dyn ShellJobDeliveryProjector> = Arc::new(
                meerkat::JobOutboxProjector::new(
                    self.job_store.clone(),
                    self.runtime_inbox.clone(),
                )
                .bound_to_realm(mob_realm().to_string()),
            );
            let durable = DurableShellJobRuntime::new(
                mob_realm().as_str(),
                session_id.clone(),
                self.job_store.clone(),
                self.blob_store.clone(),
                projector,
            )
            .expect("the operator route's durable runtime");
            JobManager::new(ShellConfig::with_project_root(root.to_path_buf()))
                .bind_canonical_async_ops(
                    session_id.clone(),
                    Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new()),
                )
                .with_durable_job_runtime(durable)
        }

        /// End this lifetime as a host stop does, so a successor can serve
        /// its sessions.
        async fn stand_down(self) {
            for registration in self.adapter.current_session_registration_witnesses().await {
                assert!(
                    self.adapter
                        .unregister_session_registration_until_terminal_if_current(&registration)
                        .await
                        .expect("unregister the lifetime's runtime registration"),
                    "the lifetime's current registration is torn down"
                );
            }
            self.service
                .try_shutdown()
                .await
                .expect("shut the lifetime's session service down");
        }
    }

    /// What one session met.
    struct Met {
        /// The tool names of the first request.
        offered: Vec<String>,
        /// Whether the answer to the `monitor_start` call was an error.
        call_refused: bool,
        /// The monitor jobs the session's realm recorded.
        monitor_jobs: usize,
    }

    /// Run one session with `shell` switched as given under `profile`, let
    /// its model call `monitor_start` once and answer what the session met.
    async fn session_meets(shell: bool, profile: Profile) -> Met {
        let temp = tempfile::tempdir().expect("tempdir");
        let (script, seen) = OneCallScript::new(
            MONITOR,
            serde_json::json!({
                "command": COMPLETES_AT_ONCE,
                "timeout_secs": 30,
            }),
        );
        let lifetime = Lifetime::open(temp.path(), shell, script).await;
        let session = Session::new();
        let session_id = session.id().clone();
        lifetime.run_session(session, profile).await;

        let monitor_jobs = lifetime.monitor_jobs(&session_id).await.len();
        let seen = seen.lock().expect("seen");
        let offered = seen.tools.first().cloned().expect("a first request");
        let call_refused = seen
            .messages
            .iter()
            .find_map(call_answer_is_error)
            .expect("the model is sent an answer to its monitor_start call");
        Met {
            offered,
            call_refused,
            monitor_jobs,
        }
    }

    fn offers(met: &Met, name: &str) -> bool {
        met.offered.iter().any(|offered| offered == name)
    }

    /// `shell` alone, with no other configuration, offers the whole family
    /// and a `monitor_start` call starts a durable monitor job.
    #[tokio::test]
    async fn a_shell_session_is_offered_the_whole_family_and_can_start_a_monitor() {
        let met = session_meets(true, Profile::open()).await;
        for name in SHELL_FAMILY {
            assert!(
                offers(&met, name),
                "a shell session is offered `{name}`: {:?}",
                met.offered
            );
        }
        assert!(
            !met.call_refused,
            "the session's `{MONITOR}` call is answered without an error"
        );
        assert_eq!(
            met.monitor_jobs, 1,
            "the call recorded one durable monitor job"
        );
    }

    /// A profile that denies the name keeps the four other shell tools,
    /// hides `monitor_start` and refuses a call by name.
    #[tokio::test]
    async fn a_denied_monitor_start_is_hidden_and_refused_by_name() {
        let met = session_meets(true, Profile::restricted(false, &[MONITOR])).await;
        for name in &SHELL_FAMILY[..4] {
            assert!(
                offers(&met, name),
                "the deny leaves `{name}` offered: {:?}",
                met.offered
            );
        }
        assert!(
            !offers(&met, MONITOR),
            "a denied `{MONITOR}` is not offered: {:?}",
            met.offered
        );
        assert!(met.call_refused, "a denied `{MONITOR}` call is refused");
        assert_eq!(met.monitor_jobs, 0, "a refused call records no job");
    }

    /// A read-only profile meets `monitor_start` as it meets `shell`: listed
    /// with its family, and every call refused.
    #[tokio::test]
    async fn a_read_only_session_is_refused_monitor_start_like_shell() {
        let met = session_meets(true, Profile::restricted(true, &[])).await;
        assert!(
            offers(&met, "shell") && offers(&met, MONITOR),
            "read-only hides no shell tool, `{MONITOR}` included: {:?}",
            met.offered
        );
        assert!(
            met.call_refused,
            "a read-only session's `{MONITOR}` call is refused"
        );
        assert_eq!(met.monitor_jobs, 0, "a refused call records no job");
    }

    /// Without `shell` the session has no tool of the family.
    #[tokio::test]
    async fn a_session_without_shell_has_no_monitor_start() {
        let met = session_meets(false, Profile::open()).await;
        for name in SHELL_FAMILY {
            assert!(
                !offers(&met, name),
                "a session without shell is not offered `{name}`: {:?}",
                met.offered
            );
        }
        assert!(
            met.call_refused,
            "a `{MONITOR}` call without shell is refused"
        );
        assert_eq!(met.monitor_jobs, 0, "a refused call records no job");
    }

    /// What a session meets whose `shell` is closed by name: neither `shell`
    /// nor `monitor_start` is offered, the family's three job tools still
    /// are, and a `monitor_start` call is refused and records nothing.
    fn assert_monitor_start_closed_with_shell(met: &Met, why: &str) {
        for name in ["shell", MONITOR] {
            assert!(
                !offers(met, name),
                "{why}: `{name}` is not offered: {:?}",
                met.offered
            );
        }
        for name in &SHELL_FAMILY[1..4] {
            assert!(
                offers(met, name),
                "{why}: `{name}` is still offered: {:?}",
                met.offered
            );
        }
        assert!(met.call_refused, "{why}: a `{MONITOR}` call is refused");
        assert_eq!(met.monitor_jobs, 0, "{why}: a refused call records no job");
    }

    /// `monitor_start` is never wider than `shell`: a profile whose deny
    /// list names only `shell` closes the monitor with it.
    #[tokio::test]
    async fn a_profile_deny_that_names_shell_closes_monitor_start_with_it() {
        let met = session_meets(true, Profile::restricted(false, &["shell"])).await;
        assert_monitor_start_closed_with_shell(&met, "the profile denies `shell`");
    }

    /// The same for a launch's own deny list, the road of a spawn's and of
    /// a fork's `tool_access_policy`.
    #[tokio::test]
    async fn a_launch_deny_list_that_names_shell_closes_monitor_start_with_it() {
        let met = session_meets(true, Profile::launch_denying(&["shell"])).await;
        assert_monitor_start_closed_with_shell(&met, "the launch denies `shell`");
    }

    /// The same for the session's own tool filter, the form `session/create`
    /// takes: a filter that denies `shell`.
    #[tokio::test]
    async fn a_session_tool_filter_that_denies_shell_closes_monitor_start_with_it() {
        let met = session_meets(true, Profile::filtering_out(&["shell"])).await;
        assert_monitor_start_closed_with_shell(&met, "the session filter denies `shell`");
    }

    /// And for an allow list that names `monitor_start` and the job tools
    /// but not `shell`: the monitor is not wider than the `shell` the list
    /// leaves out.
    #[tokio::test]
    async fn an_allow_list_that_names_monitor_start_and_not_shell_closes_it() {
        let met = session_meets(
            true,
            Profile::launch_allowing(&[
                MONITOR,
                "shell_job_status",
                "shell_jobs",
                "shell_job_cancel",
            ]),
        )
        .await;
        assert_monitor_start_closed_with_shell(&met, "the allow list leaves `shell` out");
    }

    /// The same for a turn's block list.
    #[tokio::test]
    async fn a_turn_block_list_that_names_shell_closes_monitor_start_with_it() {
        let met = session_meets(true, Profile::blocking(&["shell"])).await;
        assert_monitor_start_closed_with_shell(&met, "the turn blocks `shell`");
    }

    /// The same for a grant gate on the name `shell` (not on the family)
    /// before any grant.
    #[tokio::test]
    async fn a_grant_gate_on_the_name_shell_closes_monitor_start_with_it() {
        let met = session_meets(true, Profile::gating(&["shell"])).await;
        assert_monitor_start_closed_with_shell(&met, "a grant gate closes `shell`");
    }

    /// Run a session under `first`, stop the host, build the same session
    /// again under `again` and answer what it meets then, its model
    /// calling `monitor_start` once.
    async fn session_meets_after_a_restart(first: Profile, again: Profile) -> Met {
        let temp = tempfile::tempdir().expect("tempdir");
        let call = || {
            OneCallScript::new(
                MONITOR,
                serde_json::json!({ "command": COMPLETES_AT_ONCE, "timeout_secs": 30 }),
            )
        };
        let (script, _seen) = call();
        let lifetime = Lifetime::open(temp.path(), true, script).await;
        let session = Session::new();
        let session_id = session.id().clone();
        lifetime.run_session(session, first).await;
        lifetime.stand_down().await;

        let (script, seen) = call();
        let lifetime = Lifetime::open(temp.path(), true, script).await;
        let stored = lifetime
            .service
            .load_authoritative_session(&session_id)
            .await
            .expect("load the stored session")
            .expect("the session survives the restart");
        lifetime.run_session(stored, again).await;

        let monitor_jobs = lifetime.monitor_jobs(&session_id).await.len();
        let seen = seen.lock().expect("seen");
        let offered = seen.tools.first().cloned().expect("a first request");
        let call_refused = seen
            .messages
            .iter()
            .find_map(call_answer_is_error)
            .expect("the model is sent an answer to its monitor_start call");
        Met {
            offered,
            call_refused,
            monitor_jobs,
        }
    }

    /// A restart does not bring the monitor back: the profile's deny of
    /// `shell` is read again at the session's next build.
    #[tokio::test]
    async fn a_profile_deny_that_names_shell_still_closes_monitor_start_after_a_restart() {
        let met = session_meets_after_a_restart(
            Profile::restricted(false, &["shell"]),
            Profile::restricted(false, &["shell"]),
        )
        .await;
        assert_monitor_start_closed_with_shell(&met, "the profile denies `shell`, resumed");
    }

    /// Nor does a resume: the launch's deny list is the session's own
    /// record, restored when the session is built again with none given.
    #[tokio::test]
    async fn a_launch_deny_list_that_names_shell_still_closes_monitor_start_after_a_restart() {
        let met =
            session_meets_after_a_restart(Profile::launch_denying(&["shell"]), Profile::open())
                .await;
        assert_monitor_start_closed_with_shell(&met, "the launch denied `shell`, resumed");
    }

    /// How often the monitor's script started: it appends one line to
    /// `marker` each time it runs.
    fn runs(marker: &Path) -> usize {
        std::fs::read_to_string(marker)
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }

    /// A script that records each start in `marker` and completes at once.
    fn recording_script(marker: &Path) -> String {
        format!(
            "printf 'run\\n' >> '{}'; printf '%s\\n' '{{\"type\":\"complete\"}}'",
            marker.display()
        )
    }

    /// A script that records each start in `marker`, completes at once the
    /// first time and stays alive every later time, so a cancel finds the
    /// monitor running when it was started again.
    fn recording_script_that_stays_alive_when_run_again(marker: &Path) -> String {
        format!(
            "printf 'run\\n' >> '{0}'; if [ \"$(wc -l < '{0}')\" -gt 1 ]; then sleep 60; fi; \
             printf '%s\\n' '{{\"type\":\"complete\"}}'",
            marker.display()
        )
    }

    /// A session of `lifetime` whose model starts a replayable monitor
    /// running `command`. Answers the session and the recorded job.
    async fn a_session_starts_a_replayable_monitor(
        lifetime: &Lifetime,
        seen: &Arc<Mutex<Seen>>,
    ) -> (SessionId, meerkat_jobs::StoredJob) {
        let session = Session::new();
        let session_id = session.id().clone();
        lifetime.run_session(session, Profile::open()).await;
        let refused = seen
            .lock()
            .expect("seen")
            .messages
            .iter()
            .find_map(call_answer_is_error);
        assert_eq!(
            refused,
            Some(false),
            "the session's `{MONITOR}` call is answered without an error"
        );
        let recorded = lifetime.monitor_jobs(&session_id).await;
        assert_eq!(
            recorded.len(),
            1,
            "the call recorded one durable monitor job"
        );
        let recorded = recorded.into_iter().next().expect("the recorded monitor");
        (session_id, recorded)
    }

    /// The scripted call that starts a replayable monitor running `command`.
    fn a_replayable_monitor_call(command: String) -> (Arc<OneCallScript>, Arc<Mutex<Seen>>) {
        OneCallScript::new(
            MONITOR,
            serde_json::json!({
                "command": command,
                "timeout_secs": 120,
                "restart_class": "replayable",
            }),
        )
    }

    /// Poll until `job_id` has a terminal result or `wait` passed.
    async fn ended(
        job_store: &Arc<dyn DetachedJobStore>,
        job_id: &meerkat::JobId,
        wait: std::time::Duration,
    ) -> meerkat_jobs::JobSnapshot {
        let jobs = DetachedJobService::new(job_store.clone());
        let deadline = std::time::Instant::now() + wait;
        loop {
            let snapshot = jobs.get(job_id).await.expect("read job").expect("job");
            if snapshot.terminal_result.is_some() || std::time::Instant::now() >= deadline {
                return snapshot;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// One host lifetime in which a shell session's model starts a
    /// replayable monitor, and that leaves a monitor of the session whose
    /// worker was lost: a second job with the recorded monitor's own
    /// specification, whose first attempt holds a lease that expired long
    /// ago, as an abrupt host stop leaves a running monitor once its lease
    /// ran out. (A monitor's lease is its timeout plus a minute, so the row
    /// plants the lost attempt instead of waiting for a real one.) Answers
    /// the session and the lost monitor's job.
    async fn a_lifetime_that_loses_a_resumable_monitor(
        root: &Path,
        marker: &Path,
    ) -> (SessionId, meerkat::JobId) {
        a_lifetime_that_loses_a_resumable_monitor_running(root, marker, recording_script(marker))
            .await
    }

    /// As [`a_lifetime_that_loses_a_resumable_monitor`], with the monitor's
    /// script given.
    async fn a_lifetime_that_loses_a_resumable_monitor_running(
        root: &Path,
        marker: &Path,
        command: String,
    ) -> (SessionId, meerkat::JobId) {
        let (script, seen) = a_replayable_monitor_call(command);
        let lifetime = Lifetime::open(root, true, script).await;
        let (session_id, recorded) = a_session_starts_a_replayable_monitor(&lifetime, &seen).await;

        // The recorded monitor runs once and completes.
        let jobs = DetachedJobService::new(lifetime.job_store.clone());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let terminal = jobs
                .get(&recorded.job_id)
                .await
                .expect("read job")
                .expect("job")
                .terminal_result;
            if terminal.is_some() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the session's monitor never completed"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(runs(marker), 1, "the monitor's script ran once");

        let lost = a_lost_copy_of(&lifetime, &recorded, &session_id).await;
        lifetime.stand_down().await;
        (session_id, lost)
    }

    /// The lost monitor: the recorded specification of `recorded`, tool
    /// identity included, under an identity of its own, claimed by a worker
    /// that is gone and whose lease expired long ago.
    async fn a_lost_copy_of(
        lifetime: &Lifetime,
        recorded: &meerkat_jobs::StoredJob,
        session_id: &SessionId,
    ) -> meerkat::JobId {
        let jobs = DetachedJobService::new(lifetime.job_store.clone());
        let mut spec = recorded.spec.clone();
        spec.execution_intent_id =
            meerkat::ExecutionIntentId::from_string("monitor-call:lost-with-the-host")
                .expect("intent");
        spec.submission_key =
            meerkat::JobSubmissionKey::new(format!("monitor:{session_id}:lost-with-the-host"))
                .expect("submission key");
        let lost = jobs.submit(spec).await.expect("submit the lost monitor");
        jobs.claim_attempt(
            &lost.job_id,
            meerkat::AttemptClaim::new(
                meerkat::WorkerId::new("monitor-worker:gone").expect("worker"),
                1,
                10,
                meerkat::RunnerHandleRef::new("inproc-monitor:gone").expect("handle"),
            ),
        )
        .await
        .expect("the lost worker's claim");
        lost.job_id
    }

    /// What became of a lost monitor in the next host lifetime.
    struct After {
        /// How often the monitor's script started, the first run included.
        runs: usize,
        /// The job's terminal result, when it has one.
        terminal: Option<JobTerminalResult>,
    }

    /// Poll until the monitor ran again, its job ended, or `settle` passed.
    async fn settled(
        job_store: &Arc<dyn DetachedJobStore>,
        job_id: &meerkat::JobId,
        marker: &Path,
        settle: std::time::Duration,
    ) -> After {
        let jobs = DetachedJobService::new(job_store.clone());
        let deadline = std::time::Instant::now() + settle;
        loop {
            let terminal = jobs
                .get(job_id)
                .await
                .expect("read job")
                .expect("job")
                .terminal_result;
            let runs = runs(marker);
            if runs > 1 || terminal.is_some() || std::time::Instant::now() >= deadline {
                return After { runs, terminal };
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The next host lifetime: the session is built again with `shell`
    /// switched as given under `profile`, and its model lists its shell
    /// jobs, the read-only call that recovers them.
    async fn the_session_lists_its_jobs_after_a_restart(
        shell: bool,
        profile: Profile,
        settle: std::time::Duration,
    ) -> After {
        let temp = tempfile::tempdir().expect("tempdir");
        let marker = temp.path().join("monitor-runs");
        let (session_id, job_id) =
            a_lifetime_that_loses_a_resumable_monitor(temp.path(), &marker).await;

        let (script, _seen) = OneCallScript::new("shell_jobs", serde_json::json!({}));
        let lifetime = Lifetime::open(temp.path(), shell, script).await;
        let stored = lifetime
            .service
            .load_authoritative_session(&session_id)
            .await
            .expect("load the stored session")
            .expect("the session survives the restart");
        lifetime.run_session(stored, profile).await;
        settled(&lifetime.job_store, &job_id, &marker, settle).await
    }

    fn assert_ended_not_permitted(after: &After, why: &str) {
        assert_eq!(
            after.runs, 1,
            "{why}: the recorded monitor is not run again"
        );
        assert!(
            matches!(
                &after.terminal,
                Some(JobTerminalResult::NeedsAttention { reason }) if reason.as_str() == NOT_PERMITTED
            ),
            "{why}: the job ends as needing attention, `{NOT_PERMITTED}`: {:?}",
            after.terminal
        );
    }

    /// Nothing changed: after a restart the session's next shell job call
    /// runs its recorded replayable monitor again.
    #[tokio::test]
    async fn a_recorded_monitor_is_run_again_after_a_restart_when_nothing_changed() {
        let after = the_session_lists_its_jobs_after_a_restart(true, Profile::open(), SETTLE).await;
        assert_eq!(
            after.runs, 2,
            "the recorded monitor is run again once: terminal {:?}",
            after.terminal
        );
    }

    /// A deny the profile gained since the monitor started holds for its
    /// re-run: the monitor is not run again and its job ends.
    #[tokio::test]
    async fn a_recorded_monitor_is_not_run_again_when_its_name_is_denied_since() {
        let after = the_session_lists_its_jobs_after_a_restart(
            true,
            Profile::restricted(false, &[MONITOR]),
            SETTLE,
        )
        .await;
        assert_ended_not_permitted(&after, "the profile denies `monitor_start`");
    }

    /// A profile that became read-only since holds for the re-run too.
    #[tokio::test]
    async fn a_recorded_monitor_is_not_run_again_when_the_profile_is_read_only_since() {
        let after = the_session_lists_its_jobs_after_a_restart(
            true,
            Profile::restricted(true, &[]),
            SETTLE,
        )
        .await;
        assert_ended_not_permitted(&after, "the profile is read-only");
    }

    /// A grant gate that closes the name since, with no grant, holds for the
    /// re-run as well: the session can still list its jobs, and the
    /// recorded monitor is not run again.
    #[tokio::test]
    async fn a_recorded_monitor_is_not_run_again_when_a_grant_gate_closes_its_name_since() {
        let after =
            the_session_lists_its_jobs_after_a_restart(true, Profile::gating(&[MONITOR]), SETTLE)
                .await;
        assert_ended_not_permitted(&after, "a grant gate closes `monitor_start`");
    }

    /// A monitor the session's own tool starts says so in its job: the
    /// tool identity's version is `v2`, where the host's route and every
    /// earlier release record `v1`. Recovery tells the two apart by it.
    #[tokio::test]
    async fn the_sessions_own_tool_records_that_it_started_the_monitor() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (script, seen) = a_replayable_monitor_call(COMPLETES_AT_ONCE.to_string());
        let lifetime = Lifetime::open(temp.path(), true, script).await;
        let (_session_id, recorded) = a_session_starts_a_replayable_monitor(&lifetime, &seen).await;
        assert_eq!(
            (recorded.spec.tool.name(), recorded.spec.tool.version()),
            (MONITOR, "v2"),
            "the session's own tool records that it started the monitor"
        );
    }

    /// The re-run follows `shell` too: a profile that denies `shell` since
    /// (and so closes `monitor_start` with it) still lists its jobs, and
    /// the recorded monitor is not run again.
    #[tokio::test]
    async fn a_recorded_monitor_is_not_run_again_when_shell_is_denied_since() {
        let after = the_session_lists_its_jobs_after_a_restart(
            true,
            Profile::restricted(false, &["shell"]),
            SETTLE,
        )
        .await;
        assert_ended_not_permitted(&after, "the profile denies `shell`");
    }

    /// And a grant gate that closes the name `shell` since, with no grant.
    #[tokio::test]
    async fn a_recorded_monitor_is_not_run_again_when_a_grant_gate_closes_shell_since() {
        let after =
            the_session_lists_its_jobs_after_a_restart(true, Profile::gating(&["shell"]), SETTLE)
                .await;
        assert_ended_not_permitted(&after, "a grant gate closes `shell`");
    }

    /// A session tool filter that hides `shell` since, and so the monitor
    /// with it, stops the re-run too: the session can still list its jobs.
    #[tokio::test]
    async fn a_recorded_monitor_is_not_run_again_when_a_session_filter_hides_shell_since() {
        let after = the_session_lists_its_jobs_after_a_restart(
            true,
            Profile::filtering_out(&["shell"]),
            SETTLE,
        )
        .await;
        assert_ended_not_permitted(&after, "the session filter hides `shell`");
    }

    /// And a session tool filter that hides `monitor_start` itself.
    #[tokio::test]
    async fn a_recorded_monitor_is_not_run_again_when_a_session_filter_hides_it_since() {
        let after = the_session_lists_its_jobs_after_a_restart(
            true,
            Profile::filtering_out(&[MONITOR]),
            SETTLE,
        )
        .await;
        assert_ended_not_permitted(&after, "the session filter hides `monitor_start`");
    }

    /// An operator's own monitor for a session is not the session's to end.
    /// The host's route starts a replayable monitor for a shell session and
    /// a restart loses its worker. The session, built again under `profile`
    /// (it may not start a monitor), lists its shell jobs: the operator's
    /// monitor is neither run again nor ended, with no new attempt. The
    /// host's route then runs it again. The job is recorded as every
    /// release before this rule recorded any monitor, so the row is also
    /// the row of a monitor recorded before an upgrade. Its level is the
    /// pin row's: the route's own manager construction on the realm's real
    /// stores, not the RPC handler.
    async fn an_operators_monitor_is_left_by_a_member_that_may_not_start_one(
        profile: Profile,
        why: &str,
    ) {
        let temp = tempfile::tempdir().expect("tempdir");
        let marker = temp.path().join("monitor-runs");
        let (script, _seen) = OneCallScript::new("shell", serde_json::json!({ "command": "true" }));
        let lifetime = Lifetime::open(temp.path(), true, script).await;
        let session = Session::new();
        let session_id = session.id().clone();
        lifetime.run_session(session, Profile::open()).await;

        let operator = lifetime.operator_route_manager(temp.path(), &session_id);
        operator
            .spawn_monitor_for_call(
                &recording_script(&marker),
                None,
                30,
                "operator-recorded",
                MonitorStartOptions {
                    protocol: MonitorOutputProtocol::FramedJsonl,
                    restart_class: meerkat::RestartClass::Replayable,
                    limits: MonitorProtocolLimits::default(),
                    delivery: meerkat::JobDeliveryKind::Record,
                },
            )
            .await
            .expect("the operator's monitor start");
        let recorded = lifetime.monitor_jobs(&session_id).await;
        assert_eq!(recorded.len(), 1, "the operator's start recorded one job");
        let recorded = recorded.into_iter().next().expect("the operator's monitor");
        assert_eq!(
            recorded.spec.tool.version(),
            "v1",
            "the host's route records a monitor as every earlier release did"
        );
        let first = ended(
            &lifetime.job_store,
            &recorded.job_id,
            std::time::Duration::from_secs(30),
        )
        .await;
        assert!(
            first.terminal_result.is_some(),
            "the operator's monitor ran once"
        );
        assert_eq!(runs(&marker), 1, "the monitor's script ran once");
        let job_id = a_lost_copy_of(&lifetime, &recorded, &session_id).await;
        lifetime.stand_down().await;

        // The next lifetime: the member may not start a monitor and lists
        // its shell jobs.
        let (script, _seen) = OneCallScript::new("shell_jobs", serde_json::json!({}));
        let lifetime = Lifetime::open(temp.path(), true, script).await;
        let before = ended(&lifetime.job_store, &job_id, std::time::Duration::ZERO).await;
        let stored = lifetime
            .service
            .load_authoritative_session(&session_id)
            .await
            .expect("load the stored session")
            .expect("the session survives the restart");
        lifetime.run_session(stored, profile).await;
        tokio::time::sleep(QUIET).await;
        let left = ended(&lifetime.job_store, &job_id, std::time::Duration::ZERO).await;
        assert_eq!(runs(&marker), 1, "{why}: the member does not run it again");
        assert_eq!(
            (
                left.terminal_result.clone(),
                left.attempt_count,
                left.current_fence
            ),
            (None, before.attempt_count, before.current_fence),
            "{why}: the member does not end the operator's monitor or touch its job"
        );

        // The host's route recovers the session's jobs and runs it again.
        let operator = lifetime.operator_route_manager(temp.path(), &session_id);
        operator_starts_a_monitor(&operator, COMPLETES_AT_ONCE).await;
        let after = settled(&lifetime.job_store, &job_id, &marker, SETTLE).await;
        assert_eq!(
            after.runs, 2,
            "{why}: the host's route runs the operator's monitor again: terminal {:?}",
            after.terminal
        );
    }

    #[tokio::test]
    async fn an_operators_monitor_on_a_denied_member_is_left_to_the_hosts_route() {
        an_operators_monitor_is_left_by_a_member_that_may_not_start_one(
            Profile::restricted(false, &[MONITOR]),
            "the profile denies `monitor_start`",
        )
        .await;
    }

    #[tokio::test]
    async fn an_operators_monitor_on_a_read_only_member_is_left_to_the_hosts_route() {
        an_operators_monitor_is_left_by_a_member_that_may_not_start_one(
            Profile::restricted(true, &[]),
            "the profile is read-only",
        )
        .await;
    }

    /// A session whose shell family was turned off has no shell job call, so
    /// nothing of its own runs the recorded monitor again.
    #[tokio::test]
    async fn a_recorded_monitor_is_not_run_again_when_the_shell_family_is_off_since() {
        let after = the_session_lists_its_jobs_after_a_restart(false, Profile::open(), QUIET).await;
        assert_eq!(
            after.runs, 1,
            "the shell family is off: the recorded monitor is not run again"
        );
    }

    /// The operator starts a monitor of its own for the manager's session,
    /// which first recovers that session's recorded jobs.
    async fn operator_starts_a_monitor(operator: &JobManager, command: &str) -> ShellJobId {
        operator
            .spawn_monitor_for_call(
                command,
                None,
                30,
                "operator-submission",
                MonitorStartOptions {
                    protocol: MonitorOutputProtocol::FramedJsonl,
                    restart_class: meerkat::RestartClass::NonResumable,
                    limits: MonitorProtocolLimits::default(),
                    delivery: meerkat::JobDeliveryKind::Record,
                },
            )
            .await
            .expect("the operator's monitor start")
    }

    /// After a restart, an operator's cancel of a lost resumable monitor
    /// starts the monitor once more before it cancels it. The host's route
    /// first recovers the session's jobs under the host's authority, which
    /// claims a second attempt of the lost monitor and starts its script
    /// again; the cancel then stops that attempt. The row pins the second
    /// attempt and the cancelled end, not how far the script got before the
    /// cancel reached it. Its level is the pin row's: the route's own
    /// manager construction on the realm's real stores, not the RPC handler.
    #[tokio::test]
    async fn an_operators_cancel_of_a_lost_monitor_after_a_restart_starts_it_once_more_before_cancelling()
     {
        let temp = tempfile::tempdir().expect("tempdir");
        let marker = temp.path().join("monitor-runs");
        let (session_id, job_id) = a_lifetime_that_loses_a_resumable_monitor_running(
            temp.path(),
            &marker,
            recording_script_that_stays_alive_when_run_again(&marker),
        )
        .await;

        // The next lifetime: nothing of the session's own runs; the operator
        // cancels the lost monitor's job.
        let (script, _seen) = OneCallScript::new("shell_jobs", serde_json::json!({}));
        let lifetime = Lifetime::open(temp.path(), true, script).await;
        let lost = ended(&lifetime.job_store, &job_id, std::time::Duration::ZERO).await;
        assert_eq!(
            (lost.attempt_count, lost.terminal_result.clone()),
            (1, None),
            "the lost monitor has its one lost attempt and no end"
        );

        let operator = lifetime.operator_route_manager(temp.path(), &session_id);
        operator
            .cancel_job(&ShellJobId::from_string(job_id.as_str()))
            .await
            .expect("the operator's cancel of the lost monitor");

        let after = ended(&lifetime.job_store, &job_id, SETTLE).await;
        assert_eq!(
            after.attempt_count, 2,
            "the cancel's recovery started the lost monitor once more"
        );
        assert_eq!(
            after.terminal_result,
            Some(JobTerminalResult::Cancelled),
            "and the cancel then ended it"
        );
    }

    /// The safe order: a cancel accepted while the monitor still runs stops
    /// it, and nothing is run again after the restart. The operator's route
    /// cancels the session's running monitor in the first lifetime; the
    /// next lifetime's session lists its shell jobs, which recovers them,
    /// and the cancelled monitor keeps its one attempt and its cancelled
    /// end.
    #[tokio::test]
    async fn a_monitor_cancelled_while_it_runs_is_not_run_again_after_a_restart() {
        let temp = tempfile::tempdir().expect("tempdir");
        let marker = temp.path().join("monitor-runs");
        let (script, seen) = a_replayable_monitor_call(format!(
            "printf 'run\\n' >> '{}'; sleep 60",
            marker.display()
        ));
        let lifetime = Lifetime::open(temp.path(), true, script).await;
        let (session_id, recorded) = a_session_starts_a_replayable_monitor(&lifetime, &seen).await;
        let job_id = recorded.job_id;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while runs(&marker) == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "the monitor's script never started"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        // The operator cancels the running monitor through the host's route;
        // the session's worker sees the request at its next lease renewal.
        let operator = lifetime.operator_route_manager(temp.path(), &session_id);
        operator
            .cancel_job(&ShellJobId::from_string(job_id.as_str()))
            .await
            .expect("the operator's cancel of the running monitor");
        let cancelled = ended(
            &lifetime.job_store,
            &job_id,
            std::time::Duration::from_mins(1),
        )
        .await;
        assert_eq!(
            cancelled.terminal_result,
            Some(JobTerminalResult::Cancelled),
            "the cancel stops the running monitor"
        );
        lifetime.stand_down().await;

        // The next lifetime: the session lists its shell jobs.
        let (script, _seen) = OneCallScript::new("shell_jobs", serde_json::json!({}));
        let lifetime = Lifetime::open(temp.path(), true, script).await;
        let stored = lifetime
            .service
            .load_authoritative_session(&session_id)
            .await
            .expect("load the stored session")
            .expect("the session survives the restart");
        lifetime.run_session(stored, Profile::open()).await;
        tokio::time::sleep(QUIET).await;

        let after = ended(&lifetime.job_store, &job_id, std::time::Duration::ZERO).await;
        assert_eq!(
            runs(&marker),
            1,
            "the cancelled monitor is not run again after the restart"
        );
        assert_eq!(
            (after.attempt_count, after.terminal_result),
            (1, Some(JobTerminalResult::Cancelled)),
            "it keeps its one attempt and its cancelled end"
        );
    }

    /// A monitor the session's recovery ended stays ended. When the host's
    /// monitor route next recovers that session's jobs (an operator's
    /// monitor start, then a cancel of that operator's job), the ended
    /// monitor is not run again and its job is not touched: the same
    /// terminal result, the same attempt count, the same fence. The row's
    /// level is the pin row's below: the route's own manager construction
    /// on the realm's real stores, not the RPC handler.
    #[tokio::test]
    async fn a_monitor_ended_as_not_permitted_stays_ended_under_the_operators_route() {
        let temp = tempfile::tempdir().expect("tempdir");
        let marker = temp.path().join("monitor-runs");
        let (session_id, job_id) =
            a_lifetime_that_loses_a_resumable_monitor(temp.path(), &marker).await;

        // The next lifetime builds the session with the deny and its model
        // lists its shell jobs: the session's recovery ends the monitor.
        let (script, _seen) = OneCallScript::new("shell_jobs", serde_json::json!({}));
        let lifetime = Lifetime::open(temp.path(), true, script).await;
        let stored = lifetime
            .service
            .load_authoritative_session(&session_id)
            .await
            .expect("load the stored session")
            .expect("the session survives the restart");
        lifetime
            .run_session(stored, Profile::restricted(false, &[MONITOR]))
            .await;
        let ended = settled(&lifetime.job_store, &job_id, &marker, SETTLE).await;
        assert_ended_not_permitted(&ended, "the profile denies `monitor_start`");
        let jobs = DetachedJobService::new(lifetime.job_store.clone());
        let before = jobs.get(&job_id).await.expect("read job").expect("job");

        // The operator's route recovers the session's jobs twice.
        let operator = lifetime.operator_route_manager(temp.path(), &session_id);
        let started = operator_starts_a_monitor(&operator, "sleep 30").await;
        operator
            .cancel_job(&started)
            .await
            .expect("the operator's job cancel");
        tokio::time::sleep(QUIET).await;

        let after = jobs.get(&job_id).await.expect("read job").expect("job");
        assert_eq!(
            runs(&marker),
            1,
            "the operator's route does not run the ended monitor again"
        );
        assert_eq!(
            after.terminal_result, before.terminal_result,
            "the ended job keeps its terminal result"
        );
        assert_eq!(
            (after.attempt_count, after.current_fence),
            (before.attempt_count, before.current_fence),
            "the ended job gets no new attempt"
        );
    }

    /// The host's own monitor route is not bound by a member's deny: an
    /// operator's monitor start for a session runs that session's recorded
    /// resumable monitors again under the host's authority, whoever started
    /// them and whatever the session's profile denies. The row's level: it
    /// builds a job manager exactly as the host's monitor route builds its
    /// own, on the realm's real stores; it does not go through the RPC
    /// handler. The recorded monitor is one the session's own recovery has
    /// not ended yet: its turn here makes no shell job call.
    #[tokio::test]
    async fn an_operators_monitor_start_runs_a_recorded_monitor_again_whatever_the_profile_denies()
    {
        let temp = tempfile::tempdir().expect("tempdir");
        let marker = temp.path().join("monitor-runs");
        let (session_id, job_id) =
            a_lifetime_that_loses_a_resumable_monitor(temp.path(), &marker).await;

        // The next lifetime builds the session with the deny; its turn makes
        // a foreground shell call, which recovers no job. Then the operator
        // starts a monitor of its own for the session.
        let (script, _seen) = OneCallScript::new("shell", serde_json::json!({ "command": "true" }));
        let lifetime = Lifetime::open(temp.path(), true, script).await;
        let stored = lifetime
            .service
            .load_authoritative_session(&session_id)
            .await
            .expect("load the stored session")
            .expect("the session survives the restart");
        lifetime
            .run_session(stored, Profile::restricted(false, &[MONITOR]))
            .await;
        assert_eq!(
            runs(&marker),
            1,
            "the denied session's own turn runs nothing again"
        );

        let operator = lifetime.operator_route_manager(temp.path(), &session_id);
        operator_starts_a_monitor(&operator, COMPLETES_AT_ONCE).await;

        let after = settled(&lifetime.job_store, &job_id, &marker, SETTLE).await;
        assert_eq!(
            after.runs, 2,
            "the operator's start runs the session's recorded monitor again: terminal {:?}",
            after.terminal
        );
    }

    /// A command that records its own process id in `marker` and then stays
    /// alive for `secs` seconds with a child in its process group, as a
    /// background job that outlives its session's turn does.
    #[cfg(unix)]
    fn a_command_that_stays_alive(marker: &Path, secs: u32) -> String {
        format!(
            "printf '%s\\n' \"$$\" > '{}'; sleep {secs} & wait",
            marker.display()
        )
    }

    /// Whether any process of the process group `group` is alive: the null
    /// signal reaches the group.
    #[cfg(unix)]
    fn group_alive(group: nix::unistd::Pid) -> bool {
        nix::sys::signal::kill(nix::unistd::Pid::from_raw(-group.as_raw()), None).is_ok()
    }

    /// The durable jobs whose origin is `session_id`.
    async fn jobs_of(lifetime: &Lifetime, session_id: &SessionId) -> Vec<meerkat_jobs::StoredJob> {
        lifetime
            .job_store
            .list_all(16)
            .await
            .expect("list jobs")
            .into_iter()
            .filter(|job| &job.spec.origin_session_id == session_id)
            .collect()
    }

    /// One host lifetime in which a session's own `shell` call started one
    /// durable background job that runs `command`, which records its process
    /// in `marker`. Answers the lifetime, the session, the job and the
    /// job's process group, which is alive.
    #[cfg(unix)]
    async fn a_session_with_a_running_background_job(
        root: &Path,
        marker: &Path,
        command: String,
    ) -> (Lifetime, SessionId, meerkat::JobId, nix::unistd::Pid) {
        let (script, seen) = OneCallScript::new(
            "shell",
            serde_json::json!({
                "command": command,
                "background": true,
                "timeout_secs": 120,
            }),
        );
        let lifetime = Lifetime::open(root, true, script).await;
        let session = Session::new();
        let session_id = session.id().clone();
        lifetime.run_session(session, Profile::open()).await;

        let call_refused = seen
            .lock()
            .expect("seen")
            .messages
            .iter()
            .find_map(call_answer_is_error);
        assert_eq!(
            call_refused,
            Some(false),
            "staging: the session's background `shell` call is answered without an error"
        );
        let started = jobs_of(&lifetime, &session_id).await;
        assert_eq!(
            started.len(),
            1,
            "staging: the call recorded one durable job of the session"
        );
        let job_id = started[0].job_id.clone();
        let staged_by = std::time::Instant::now() + SETTLE;
        let pid = loop {
            let recorded = std::fs::read_to_string(marker)
                .ok()
                .and_then(|text| text.lines().next().map(str::to_string))
                .filter(|pid| !pid.is_empty());
            if let Some(pid) = recorded {
                break pid.trim().parse::<i32>().expect("a process id");
            }
            assert!(
                std::time::Instant::now() < staged_by,
                "staging: the job's command never started"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let group = nix::unistd::getpgid(Some(nix::unistd::Pid::from_raw(pid)))
            .expect("staging: the job's process is alive and has a process group");
        assert!(
            group_alive(group),
            "staging: the job's process group {group} is alive"
        );
        let running = ended(&lifetime.job_store, &job_id, std::time::Duration::ZERO).await;
        assert!(
            running.terminal_result.is_none() && !running.cancel_requested,
            "staging: the job is running and nothing asked it to end (terminal {:?}, cancel requested: {})",
            running.terminal_result,
            running.cancel_requested
        );
        (lifetime, session_id, job_id, group)
    }

    /// A session's background shell job does not outlive the session. Once
    /// the session is archived (the end a retired member's session meets,
    /// and the end of the old session when a member is respawned or reset
    /// onto a fresh one), the job is cancelled and its process group is
    /// gone.
    ///
    /// The row waits on facts, not on time. When the archive answers, the
    /// job's record holds the request to end it. The job's end is then read
    /// from its record, and only after that end is recorded is the process
    /// group required to be gone, by its own signal check and not by the
    /// record's word.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_archived_sessions_background_shell_job_is_ended() {
        let temp = tempfile::tempdir().expect("tempdir");
        let marker = temp.path().join("job-process");
        let (lifetime, session_id, job_id, group) = a_session_with_a_running_background_job(
            temp.path(),
            &marker,
            a_command_that_stays_alive(&marker, 120),
        )
        .await;

        lifetime
            .service
            .archive_with_machine_protocol(
                &session_id,
                meerkat::MachineSessionArchiveProtocol::from_machine(lifetime.adapter.as_ref()),
            )
            .await
            .expect("archive the session through machine authority");

        let asked = ended(&lifetime.job_store, &job_id, std::time::Duration::ZERO).await;
        assert!(
            asked.cancel_requested,
            "when the archive answers, the job's record holds the request to end it \
             (phase {:?}, terminal {:?})",
            asked.phase, asked.terminal_result
        );

        let after = ended(&lifetime.job_store, &job_id, SETTLE).await;
        assert_eq!(
            after.terminal_result,
            Some(JobTerminalResult::Cancelled),
            "the archived session's background job is cancelled (phase {:?}, cancel requested: {})",
            after.phase,
            after.cancel_requested
        );
        let gone_by = std::time::Instant::now() + SETTLE;
        while group_alive(group) {
            assert!(
                std::time::Instant::now() < gone_by,
                "the archived session's job is ended and its process group {group} is still alive"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let left: Vec<_> = jobs_of(&lifetime, &session_id)
            .await
            .into_iter()
            .filter(|job| job.terminal_result.is_none())
            .map(|job| job.job_id)
            .collect();
        assert!(
            left.is_empty(),
            "no job of the archived session is left running: {left:?}"
        );
    }

    /// The control: a session that is kept keeps its job. Its runtime
    /// registration is torn down without an archive, as a host stop tears
    /// it down; nothing asks the job to end and its process group runs on.
    /// The row then ends the job itself, by the request a host's cancel
    /// makes, so that it leaves no process behind.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_kept_sessions_background_shell_job_keeps_running() {
        let temp = tempfile::tempdir().expect("tempdir");
        let marker = temp.path().join("job-process");
        let (lifetime, _session_id, job_id, group) = a_session_with_a_running_background_job(
            temp.path(),
            &marker,
            a_command_that_stays_alive(&marker, 120),
        )
        .await;

        for registration in lifetime
            .adapter
            .current_session_registration_witnesses()
            .await
        {
            assert!(
                lifetime
                    .adapter
                    .unregister_session_registration_until_terminal_if_current(&registration)
                    .await
                    .expect("unregister the session's runtime registration"),
                "the session's current registration is torn down"
            );
        }

        let kept = ended(&lifetime.job_store, &job_id, std::time::Duration::ZERO).await;
        assert!(
            kept.terminal_result.is_none() && !kept.cancel_requested,
            "a kept session's job is not asked to end (terminal {:?}, cancel requested: {})",
            kept.terminal_result,
            kept.cancel_requested
        );
        assert!(
            group_alive(group),
            "a kept session's job runs on: its process group {group} is alive"
        );

        // Not part of what the row shows: end the job so no process is left.
        DetachedJobService::new(lifetime.job_store.clone())
            .request_cancel(&job_id)
            .await
            .expect("the row's own cancel of the kept job");
        let cleaned = ended(&lifetime.job_store, &job_id, SETTLE).await;
        assert_eq!(
            cleaned.terminal_result,
            Some(JobTerminalResult::Cancelled),
            "the row's own cancel ends the kept job"
        );
    }

    /// A job whose worker is gone while its lease still holds (a host that
    /// stopped; the lease runs on from the worker's last heartbeat) has no
    /// attempt to read a request, and its lease is not yet a lost one. The
    /// archive asks it, and it stays asked and not ended: this is the state
    /// a reader tells from an ended job, and it lasts until the lease has
    /// ended and an archive is asked for the session again.
    #[tokio::test]
    async fn an_archived_sessions_job_whose_lease_still_holds_stays_asked_and_not_ended() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (lifetime, session_id, recorded) = a_session_whose_own_job_ended(temp.path()).await;

        let held =
            an_unclaimed_copy_of(&lifetime, &recorded, &session_id, "held-lease", None).await;
        let now_ms = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the clock is past the epoch")
                .as_millis(),
        )
        .expect("the time in milliseconds fits");
        let jobs = DetachedJobService::new(lifetime.job_store.clone());
        jobs.claim_attempt(
            &held,
            meerkat::AttemptClaim::new(
                meerkat::WorkerId::new("shell-worker:stopped").expect("worker"),
                now_ms,
                now_ms + 3_600_000,
                meerkat::RunnerHandleRef::new("inproc-shell:stopped").expect("handle"),
            ),
        )
        .await
        .expect("the stopped worker's claim");

        lifetime
            .service
            .archive_with_machine_protocol(
                &session_id,
                meerkat::MachineSessionArchiveProtocol::from_machine(lifetime.adapter.as_ref()),
            )
            .await
            .expect("archive the session through machine authority");

        let asked = ended(&lifetime.job_store, &held, std::time::Duration::ZERO).await;
        assert!(
            asked.cancel_requested && asked.terminal_result.is_none(),
            "the job is asked and not ended (phase {:?}, cancel requested: {}, terminal {:?})",
            asked.phase,
            asked.cancel_requested,
            asked.terminal_result
        );

        // A second archive call finds the session archived and asks again;
        // the lease still holds, so the job stays as it is.
        let again = lifetime
            .service
            .archive_with_machine_protocol(
                &session_id,
                meerkat::MachineSessionArchiveProtocol::from_machine(lifetime.adapter.as_ref()),
            )
            .await;
        assert!(
            matches!(
                again,
                Err(meerkat_core::service::SessionError::NotFound { .. })
            ),
            "a second archive answers not found: {again:?}"
        );
        let still = ended(&lifetime.job_store, &held, std::time::Duration::ZERO).await;
        assert!(
            still.cancel_requested
                && still.terminal_result.is_none()
                && still.phase == asked.phase
                && still.attempt_count == asked.attempt_count,
            "while its lease holds the job stays asked and not ended \
             (phase {:?}, attempts {}, terminal {:?})",
            still.phase,
            still.attempt_count,
            still.terminal_result
        );
    }

    /// The read a member's retirement makes of its archived session: the
    /// session's shell jobs that have not ended, by job id, through the
    /// persistent service, this builder and the job store. A session that is
    /// not archived names nothing (its jobs were not asked to end). Once it
    /// is archived, the job that is asked and not ended is named (its worker
    /// is gone while its lease holds, so it stays so); the session's own job
    /// that had ended and a job the archive cancelled at once are not.
    #[tokio::test]
    async fn the_work_an_archived_session_left_not_ended_is_read_by_job_id() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (lifetime, session_id, recorded) = a_session_whose_own_job_ended(temp.path()).await;

        let held =
            an_unclaimed_copy_of(&lifetime, &recorded, &session_id, "held-lease", None).await;
        let now_ms = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the clock is past the epoch")
                .as_millis(),
        )
        .expect("the time in milliseconds fits");
        DetachedJobService::new(lifetime.job_store.clone())
            .claim_attempt(
                &held,
                meerkat::AttemptClaim::new(
                    meerkat::WorkerId::new("shell-worker:stopped").expect("worker"),
                    now_ms,
                    now_ms + 3_600_000,
                    meerkat::RunnerHandleRef::new("inproc-shell:stopped").expect("handle"),
                ),
            )
            .await
            .expect("the stopped worker's claim");
        let unclaimed =
            an_unclaimed_copy_of(&lifetime, &recorded, &session_id, "unclaimed", None).await;

        assert_eq!(
            lifetime
                .service
                .archived_session_background_work_not_ended(&session_id)
                .await
                .expect("read before the archive"),
            None,
            "a session that is not archived names nothing"
        );

        lifetime
            .service
            .archive_with_machine_protocol(
                &session_id,
                meerkat::MachineSessionArchiveProtocol::from_machine(lifetime.adapter.as_ref()),
            )
            .await
            .expect("archive the session through machine authority");

        let cancelled = ended(&lifetime.job_store, &unclaimed, std::time::Duration::ZERO).await;
        assert_eq!(
            cancelled.terminal_result,
            Some(JobTerminalResult::Cancelled),
            "staging: the archive cancelled the unclaimed job at once"
        );
        assert_eq!(
            lifetime
                .service
                .archived_session_background_work_not_ended(&session_id)
                .await
                .expect("read after the archive"),
            Some(vec![held.to_string()]),
            "the job that is asked and not ended is named, and no ended job is"
        );
    }

    /// A copy of the recorded job `recorded` that no worker has claimed,
    /// under an identity of its own (`tag`) and with `origin` as the session
    /// that started it; with `runner`, a job of that runner and not a shell
    /// job.
    async fn an_unclaimed_copy_of(
        lifetime: &Lifetime,
        recorded: &meerkat_jobs::StoredJob,
        origin: &SessionId,
        tag: &str,
        runner: Option<meerkat_jobs::RunnerIdentity>,
    ) -> meerkat::JobId {
        let jobs = DetachedJobService::new(lifetime.job_store.clone());
        let mut spec = recorded.spec.clone();
        spec.origin_session_id = origin.clone();
        if let Some(runner) = runner {
            spec.runner = runner;
        }
        spec.execution_intent_id =
            meerkat::ExecutionIntentId::from_string(format!("shell-call:{tag}")).expect("intent");
        spec.submission_key = meerkat::JobSubmissionKey::new(format!("shell:{origin}:{tag}"))
            .expect("submission key");
        jobs.submit(spec).await.expect("submit the copy").job_id
    }

    /// One host lifetime in which a session's own `shell` call recorded one
    /// durable background job, under the realm tag of a mob member's build,
    /// that ended by itself. Answers the lifetime, the session and that job,
    /// whose specification the rows copy.
    async fn a_session_whose_own_job_ended(
        root: &Path,
    ) -> (Lifetime, SessionId, meerkat_jobs::StoredJob) {
        let (script, seen) = OneCallScript::new(
            "shell",
            serde_json::json!({
                "command": "true",
                "background": true,
                "timeout_secs": 30,
            }),
        );
        let lifetime = Lifetime::open(root, true, script).await;
        let session = Session::new();
        let session_id = session.id().clone();
        lifetime.run_session(session, Profile::open()).await;

        let call_refused = seen
            .lock()
            .expect("seen")
            .messages
            .iter()
            .find_map(call_answer_is_error);
        assert_eq!(
            call_refused,
            Some(false),
            "staging: the session's background `shell` call is answered without an error"
        );
        let mut started = jobs_of(&lifetime, &session_id).await;
        assert_eq!(
            started.len(),
            1,
            "staging: the call recorded one durable job of the session"
        );
        let recorded = started.remove(0);
        assert_eq!(
            recorded.spec.realm_id,
            mob_realm().as_str(),
            "staging: the job is under the realm tag of the session's build, a mob's, \
             not the realm the store was opened as"
        );
        let finished = ended(&lifetime.job_store, &recorded.job_id, SETTLE).await;
        assert!(
            matches!(
                finished.terminal_result,
                Some(JobTerminalResult::Succeeded { .. })
            ),
            "staging: the session's own job ended by itself: {:?}",
            finished.terminal_result
        );
        // The job's end owes the session one run of its own. The rows that
        // start here archive a session at rest: one whose owed run is over.
        assert!(
            own_job_end_run_over(&lifetime, &session_id).await,
            "staging: the run the session is owed for its own job's end did not end"
        );
        (lifetime, session_id, recorded)
    }

    /// Waits until the run a session is owed for its own job's end is over:
    /// a completed run has taken every end in the session's completion feed
    /// (the registry's agent-applied cursor is at the feed's watermark), no
    /// turn is active and the registration is not leaving. `false` when a
    /// minute passes first.
    async fn own_job_end_run_over(lifetime: &Lifetime, session_id: &SessionId) -> bool {
        use meerkat::SessionService as _;
        let deadline = std::time::Instant::now() + std::time::Duration::from_mins(1);
        loop {
            let registry = lifetime.adapter.ops_lifecycle_registry(session_id).await;
            let taken = registry.is_some_and(|registry| {
                let feed = registry.completion_feed_handle();
                let batch = meerkat_core::completion_feed::CompletionFeed::list_since(&*feed, 0);
                !batch.entries.is_empty()
                    && registry.completion_cursor_snapshot().agent_applied_cursor >= batch.watermark
            });
            let active = lifetime
                .service
                .read(session_id)
                .await
                .ok()
                .map(|view| view.state.is_active);
            let leaving = lifetime.adapter.registration_leaving(session_id).await;
            if taken && active == Some(false) && !leaving {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    /// The end of an archived session's jobs reaches that session's shell
    /// jobs only. A job no worker runs is cancelled at once. A job another
    /// session started under the same realm tag, and a job of the same
    /// session that the shell family does not run (a host's own durable
    /// job), are left as they are: nothing is requested for them.
    ///
    /// The job cancelled at once commits its end with no shell worker to
    /// deliver it. The host's delivery pass takes it as it takes any other
    /// pending end: nothing is skipped and nothing stays pending.
    #[tokio::test]
    async fn an_archived_sessions_end_leaves_another_sessions_job_alone() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (lifetime, session_id, recorded) = a_session_whose_own_job_ended(temp.path()).await;

        // Three more jobs with that job's specification, none claimed by a
        // worker: one of the session, one of another session, and one of the
        // session under a runner the shell family does not start.
        let other_session = SessionId::new();
        let own =
            an_unclaimed_copy_of(&lifetime, &recorded, &session_id, "own-unclaimed", None).await;
        let foreign = an_unclaimed_copy_of(
            &lifetime,
            &recorded,
            &other_session,
            "another-session",
            None,
        )
        .await;
        let other_kind = an_unclaimed_copy_of(
            &lifetime,
            &recorded,
            &session_id,
            "another-kind",
            Some(meerkat_jobs::RunnerIdentity::new("host.own-job", "v1").expect("runner")),
        )
        .await;
        assert_eq!(
            recorded.spec.realm_id,
            lifetime
                .job_store
                .get(&foreign)
                .await
                .expect("read job")
                .expect("job")
                .spec
                .realm_id,
            "staging: the other session's job is under the archived session's realm tag"
        );

        lifetime
            .service
            .archive_with_machine_protocol(
                &session_id,
                meerkat::MachineSessionArchiveProtocol::from_machine(lifetime.adapter.as_ref()),
            )
            .await
            .expect("archive the session through machine authority");

        let own_after = ended(&lifetime.job_store, &own, std::time::Duration::ZERO).await;
        assert_eq!(
            own_after.terminal_result,
            Some(JobTerminalResult::Cancelled),
            "the archived session's unclaimed job is cancelled when the archive answers (phase {:?})",
            own_after.phase
        );
        for (what, job_id) in [
            ("another session's job", &foreign),
            ("the session's job of another kind", &other_kind),
        ] {
            let after = ended(&lifetime.job_store, job_id, std::time::Duration::ZERO).await;
            assert!(
                after.terminal_result.is_none() && !after.cancel_requested,
                "{what} is left as it is (terminal {:?}, cancel requested: {})",
                after.terminal_result,
                after.cancel_requested
            );
        }

        // The host's delivery pass over the pending ends, as its delivery
        // owner runs it.
        let pass = meerkat::JobOutboxProjector::new(
            lifetime.job_store.clone(),
            lifetime.runtime_inbox.clone(),
        )
        .bound_to_realm(mob_realm().to_string())
        .project_pending(16)
        .await
        .expect("list the pending ends");
        assert!(
            pass.skipped.is_empty(),
            "the delivery pass skips no end of the archived session's jobs: {:?}",
            pass.skipped
        );
        let pending: Vec<_> = lifetime
            .job_store
            .get(&own)
            .await
            .expect("read job")
            .expect("job")
            .outbox
            .into_iter()
            .filter(|entry| !entry.applied)
            .map(|entry| entry.delivery_sequence)
            .collect();
        assert!(
            pending.is_empty(),
            "the cancelled job's end is not left pending after the delivery pass: {pending:?}"
        );
    }

    /// A job of the archived session whose worker is gone (it claimed the
    /// job, and its lease expired long ago, as a host stop leaves a running
    /// job) has no attempt to read a cancel request. The archive ends it
    /// itself: the job is cancelled when the archive answers, and is not
    /// left as a running job that only holds a request.
    #[tokio::test]
    async fn an_archived_sessions_job_whose_worker_is_gone_is_cancelled() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (lifetime, session_id, recorded) = a_session_whose_own_job_ended(temp.path()).await;

        let lost =
            an_unclaimed_copy_of(&lifetime, &recorded, &session_id, "lost-worker", None).await;
        DetachedJobService::new(lifetime.job_store.clone())
            .claim_attempt(
                &lost,
                meerkat::AttemptClaim::new(
                    meerkat::WorkerId::new("shell-worker:gone").expect("worker"),
                    1,
                    10,
                    meerkat::RunnerHandleRef::new("inproc-shell:gone").expect("handle"),
                ),
            )
            .await
            .expect("the lost worker's claim");
        let before = ended(&lifetime.job_store, &lost, std::time::Duration::ZERO).await;
        assert!(
            before.terminal_result.is_none() && !before.cancel_requested,
            "staging: the lost worker's job is running, with no cancel requested \
             (phase {:?}, terminal {:?})",
            before.phase,
            before.terminal_result
        );

        lifetime
            .service
            .archive_with_machine_protocol(
                &session_id,
                meerkat::MachineSessionArchiveProtocol::from_machine(lifetime.adapter.as_ref()),
            )
            .await
            .expect("archive the session through machine authority");

        let after = ended(&lifetime.job_store, &lost, std::time::Duration::ZERO).await;
        assert_eq!(
            after.terminal_result,
            Some(JobTerminalResult::Cancelled),
            "the archived session's job whose worker is gone is cancelled when the archive \
             answers (phase {:?}, cancel requested: {})",
            after.phase,
            after.cancel_requested
        );
    }

    /// A session revived after its archive comes back without the
    /// background jobs its archive ended. A revival builds the session
    /// again; what that build's shell tools read is shown with a job
    /// manager built as a build of the session builds one. The jobs the
    /// archive ended read cancelled there, and the manager's recovery pass,
    /// which starts a lost job again or settles it, starts none of them: each
    /// stays cancelled with the attempts it had.
    #[tokio::test]
    async fn a_later_build_of_an_archived_session_reads_its_jobs_cancelled() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (lifetime, session_id, recorded) = a_session_whose_own_job_ended(temp.path()).await;

        let unclaimed =
            an_unclaimed_copy_of(&lifetime, &recorded, &session_id, "own-unclaimed", None).await;
        let lost =
            an_unclaimed_copy_of(&lifetime, &recorded, &session_id, "lost-worker", None).await;
        DetachedJobService::new(lifetime.job_store.clone())
            .claim_attempt(
                &lost,
                meerkat::AttemptClaim::new(
                    meerkat::WorkerId::new("shell-worker:gone").expect("worker"),
                    1,
                    10,
                    meerkat::RunnerHandleRef::new("inproc-shell:gone").expect("handle"),
                ),
            )
            .await
            .expect("the lost worker's claim");

        lifetime
            .service
            .archive_with_machine_protocol(
                &session_id,
                meerkat::MachineSessionArchiveProtocol::from_machine(lifetime.adapter.as_ref()),
            )
            .await
            .expect("archive the session through machine authority");

        let mut archived = Vec::new();
        for job_id in [&unclaimed, &lost] {
            let before = ended(&lifetime.job_store, job_id, std::time::Duration::ZERO).await;
            assert_eq!(
                before.terminal_result,
                Some(JobTerminalResult::Cancelled),
                "staging: the archive cancelled the session's job {job_id}"
            );
            archived.push(before);
        }

        let later_build = lifetime.operator_route_manager(temp.path(), &session_id);
        for before in &archived {
            let read = later_build
                .get_status(&ShellJobId::from_string(before.job_id.as_str()))
                .await
                .expect("the later build reads the job")
                .expect("the later build knows the session's job");
            assert!(
                matches!(
                    read.status,
                    meerkat_tools::builtin::shell::JobStatus::Cancelled { .. }
                ),
                "a later build of the session reads the job its archive ended as cancelled: {:?}",
                read.status
            );
            let after = ended(
                &lifetime.job_store,
                &before.job_id,
                std::time::Duration::ZERO,
            )
            .await;
            assert!(
                after.terminal_result == before.terminal_result
                    && after.phase == before.phase
                    && after.attempt_count == before.attempt_count,
                "the later build's recovery pass starts the cancelled job {} no more: \
                 phase {:?} then {:?}, attempts {} then {}, terminal {:?} then {:?}",
                before.job_id,
                before.phase,
                after.phase,
                before.attempt_count,
                after.attempt_count,
                before.terminal_result,
                after.terminal_result
            );
        }
    }

    /// One host lifetime in which a shell session's model starts a
    /// background shell job, and that leaves a shell job of the session
    /// running when the host stops: a second job with the recorded job's own
    /// specification, whose first attempt holds a lease that ran out long
    /// ago, as an abrupt host stop leaves a running job once its lease ran
    /// out. (A shell job's lease is its timeout plus a minute, so the row
    /// plants the lost attempt instead of waiting for a real one.) Answers
    /// the session and the lost job.
    async fn a_lifetime_that_loses_a_running_shell_job(root: &Path) -> (SessionId, meerkat::JobId) {
        a_lifetime_that_leaves_a_shell_job(root, LeftBehind::Running).await
    }

    /// The same lifetime, leaving a shell job of the session WAITING for a
    /// slot when the host stops: a second job with the recorded job's own
    /// specification that a limit holds back, as the session's queue records
    /// one. No host process of the next lifetime held it.
    async fn a_lifetime_that_leaves_a_shell_job_waiting(
        root: &Path,
    ) -> (SessionId, meerkat::JobId) {
        a_lifetime_that_leaves_a_shell_job(root, LeftBehind::Waiting).await
    }

    /// What a host lifetime leaves of a shell job when it stops.
    #[derive(Clone, Copy)]
    enum LeftBehind {
        /// Running, under a lease that ran out long ago.
        Running,
        /// Waiting for a slot of its session.
        Waiting,
    }

    async fn a_lifetime_that_leaves_a_shell_job(
        root: &Path,
        left: LeftBehind,
    ) -> (SessionId, meerkat::JobId) {
        let (script, seen) = OneCallScript::new(
            "shell",
            serde_json::json!({ "command": "printf done", "background": true }),
        );
        let lifetime = Lifetime::open(root, true, script).await;
        let session = Session::new();
        let session_id = session.id().clone();
        lifetime.run_session(session, Profile::open()).await;
        assert_eq!(
            seen.lock()
                .expect("seen")
                .messages
                .iter()
                .find_map(call_answer_is_error),
            Some(false),
            "the session's background `shell` call is answered without an error"
        );
        let recorded: Vec<_> = lifetime
            .job_store
            .list_all(16)
            .await
            .expect("list jobs")
            .into_iter()
            .filter(|job| job.spec.origin_session_id == session_id)
            .collect();
        assert_eq!(recorded.len(), 1, "the call recorded one durable shell job");
        let recorded = recorded.into_iter().next().expect("the recorded job");
        assert_eq!(recorded.spec.tool.name(), "shell");
        assert!(
            ended(&lifetime.job_store, &recorded.job_id, SETTLE)
                .await
                .terminal_result
                .is_some(),
            "the session's own background job ends in its lifetime"
        );

        let jobs = DetachedJobService::new(lifetime.job_store.clone());
        let mut spec = recorded.spec.clone();
        spec.execution_intent_id =
            meerkat::ExecutionIntentId::from_string("shell-call:lost-with-the-host")
                .expect("intent");
        spec.submission_key =
            meerkat::JobSubmissionKey::new(format!("shell:{session_id}:lost-with-the-host"))
                .expect("submission key");
        let lost = jobs.submit(spec).await.expect("submit the lost job");
        match left {
            LeftBehind::Running => {
                jobs.claim_attempt(
                    &lost.job_id,
                    meerkat::AttemptClaim::new(
                        meerkat::WorkerId::new("shell-worker:gone").expect("worker"),
                        1,
                        10,
                        meerkat::RunnerHandleRef::new("inproc-shell:gone").expect("handle"),
                    ),
                )
                .await
                .expect("the lost worker's claim");
            }
            LeftBehind::Waiting => {
                jobs.hold_for_capacity(&lost.job_id, meerkat_jobs::JobCapacityWait::Session)
                    .await
                    .expect("the job waits for a slot of its session");
            }
        }
        lifetime.stand_down().await;
        (session_id, lost.job_id)
    }

    /// For each request the scripted model was sent, in order: how many
    /// background job notices that name `job_id` its messages carry. A
    /// notice stays in the transcript, so every request after the one that
    /// told the job carries it too; told once is one notice per request.
    fn notices_of(seen: &Arc<Mutex<Seen>>, job_id: &meerkat::JobId) -> Vec<usize> {
        let told = format!("Background job `shell background job {job_id}`");
        seen.lock()
            .expect("seen")
            .messages
            .iter()
            .map(|messages| messages.to_string().matches(&told).count())
            .collect()
    }

    /// The job-end events that name `job_id` and that `events` holds once
    /// it has been quiet for a moment: each one's status and detail.
    async fn job_end_events(
        events: &mut meerkat_core::comms::EventStream,
        job_id: &meerkat::JobId,
    ) -> Vec<(meerkat_core::event::BackgroundJobTerminalStatus, String)> {
        use futures::StreamExt as _;
        let named = format!("shell background job {job_id}");
        let mut ends = Vec::new();
        while let Ok(Some(event)) =
            tokio::time::timeout(Duration::from_millis(500), events.next()).await
        {
            if let meerkat_core::AgentEvent::BackgroundJobCompleted {
                display_name,
                terminal_status,
                detail,
                ..
            } = event.payload
                && display_name == named
            {
                ends.push((terminal_status, detail));
            }
        }
        ends
    }

    /// What a job-end event says of a shell job whose worker was lost.
    fn told_as_lost() -> (meerkat_core::event::BackgroundJobTerminalStatus, String) {
        (
            meerkat_core::event::BackgroundJobTerminalStatus::Failed,
            "non-resumable shell worker was lost".to_string(),
        )
    }

    /// How the store holds the job `job_id` ended.
    async fn terminal_of(
        job_store: &Arc<dyn DetachedJobStore>,
        job_id: &meerkat::JobId,
    ) -> Option<JobTerminalResult> {
        DetachedJobService::new(job_store.clone())
            .get(job_id)
            .await
            .expect("read job")
            .expect("job")
            .terminal_result
    }

    /// A shell job was running when the host stopped. The session's next
    /// run, in the next host lifetime, calls no shell job tool (its one call
    /// is a foreground `shell`): its first model call is told the job was
    /// lost, once, with one job-end event; the end starts no run of its own,
    /// and a second run is not told again.
    #[tokio::test]
    async fn a_run_that_calls_no_shell_job_tool_is_told_once_of_the_job_the_host_lost() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (session_id, lost) = a_lifetime_that_loses_a_running_shell_job(temp.path()).await;

        let (script, seen) = OneCallScript::new("shell", serde_json::json!({ "command": "true" }));
        let lifetime = Lifetime::open(temp.path(), true, script).await;
        let stored = lifetime
            .service
            .load_authoritative_session(&session_id)
            .await
            .expect("load the stored session")
            .expect("the session survives the restart");
        let blocked = lifetime.build_session(stored, Profile::open()).await;
        let mut events = lifetime
            .service
            .subscribe_session_events(&session_id)
            .await
            .expect("subscribe to the session's events");
        lifetime.run_prompt(&session_id, &blocked).await;

        assert_eq!(
            terminal_of(&lifetime.job_store, &lost).await,
            Some(JobTerminalResult::WorkerLost),
            "the run found the job the host lost"
        );
        assert_eq!(
            seen.lock().expect("seen").tools.len(),
            2,
            "the run made its two model calls"
        );
        assert_eq!(
            notices_of(&seen, &lost),
            vec![1, 1],
            "the run's first model call is told the job was lost, once"
        );
        assert_eq!(
            job_end_events(&mut events, &lost).await,
            vec![told_as_lost()],
            "one job-end event"
        );

        // The end starts no run of its own.
        tokio::time::sleep(QUIET).await;
        assert_eq!(
            seen.lock().expect("seen").tools.len(),
            2,
            "no run starts for the end of the lost job"
        );

        // A second run is not told again.
        let mut events = lifetime
            .service
            .subscribe_session_events(&session_id)
            .await
            .expect("subscribe to the session's events again");
        lifetime.run_prompt(&session_id, &blocked).await;
        assert_eq!(
            notices_of(&seen, &lost),
            vec![1, 1, 1],
            "the second run made its one model call and is not told again"
        );
        assert!(
            job_end_events(&mut events, &lost).await.is_empty(),
            "the second run emits no job-end event for the lost job"
        );
    }

    /// A shell job was WAITING for a slot when the host stopped. It does not
    /// outlive the host process that held it: the session's next run, in the
    /// next host lifetime, calls no shell job tool, and its first model call
    /// is told that the job ended without having run, once, with one job-end
    /// event. The job is not started, the end starts no run of its own, and
    /// a second run is not told again.
    #[tokio::test]
    async fn a_run_is_told_once_of_the_job_left_waiting_across_a_restart() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (session_id, waiting) = a_lifetime_that_leaves_a_shell_job_waiting(temp.path()).await;

        let (script, seen) = OneCallScript::new("shell", serde_json::json!({ "command": "true" }));
        let lifetime = Lifetime::open(temp.path(), true, script).await;
        let stored = lifetime
            .service
            .load_authoritative_session(&session_id)
            .await
            .expect("load the stored session")
            .expect("the session survives the restart");
        let blocked = lifetime.build_session(stored, Profile::open()).await;
        let mut events = lifetime
            .service
            .subscribe_session_events(&session_id)
            .await
            .expect("subscribe to the session's events");
        lifetime.run_prompt(&session_id, &blocked).await;

        assert_eq!(
            terminal_of(&lifetime.job_store, &waiting).await,
            Some(JobTerminalResult::NeedsAttention {
                reason: meerkat_jobs::JobFailureCode::new("shell_job_left_waiting_at_host_restart")
                    .expect("code"),
            }),
            "the run ended the job the earlier process left waiting; it was not started"
        );
        assert_eq!(
            DetachedJobService::new(lifetime.job_store.clone())
                .get(&waiting)
                .await
                .expect("read job")
                .expect("job")
                .attempt_count,
            0,
            "no attempt of the job was ever claimed"
        );
        assert_eq!(
            seen.lock().expect("seen").tools.len(),
            2,
            "the run made its two model calls"
        );
        assert_eq!(
            notices_of(&seen, &waiting),
            vec![1, 1],
            "the run's first model call is told of the job's end, once"
        );
        assert_eq!(
            job_end_events(&mut events, &waiting).await,
            vec![(
                meerkat_core::event::BackgroundJobTerminalStatus::Failed,
                "the host process that held this shell job in its queue no longer serves this \
                 session; the job was not started"
                    .to_string(),
            )],
            "one job-end event"
        );

        // The end starts no run of its own.
        tokio::time::sleep(QUIET).await;
        assert_eq!(
            seen.lock().expect("seen").tools.len(),
            2,
            "no run starts for the end of the job"
        );

        // A second run is not told again.
        let mut events = lifetime
            .service
            .subscribe_session_events(&session_id)
            .await
            .expect("subscribe to the session's events again");
        lifetime.run_prompt(&session_id, &blocked).await;
        assert_eq!(
            notices_of(&seen, &waiting),
            vec![1, 1, 1],
            "the second run made its one model call and is not told again"
        );
        assert!(
            job_end_events(&mut events, &waiting).await.is_empty(),
            "the second run emits no job-end event for the job"
        );
    }

    /// The same for a run that is a single model call: that call is told.
    /// (Another session takes the scripted model's one tool call first.)
    #[tokio::test]
    async fn a_run_of_a_single_model_call_is_told_of_the_job_the_host_lost_in_that_call() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (session_id, lost) = a_lifetime_that_loses_a_running_shell_job(temp.path()).await;

        let (script, seen) = OneCallScript::new("shell", serde_json::json!({ "command": "true" }));
        let lifetime = Lifetime::open(temp.path(), true, script).await;
        lifetime.run_session(Session::new(), Profile::open()).await;
        assert_eq!(
            seen.lock().expect("seen").tools.len(),
            2,
            "the other session's run took the model's one tool call"
        );
        assert_eq!(
            terminal_of(&lifetime.job_store, &lost).await,
            None,
            "another session's run leaves the job as it is"
        );

        let stored = lifetime
            .service
            .load_authoritative_session(&session_id)
            .await
            .expect("load the stored session")
            .expect("the session survives the restart");
        let blocked = lifetime.build_session(stored, Profile::open()).await;
        let mut events = lifetime
            .service
            .subscribe_session_events(&session_id)
            .await
            .expect("subscribe to the session's events");
        lifetime.run_prompt(&session_id, &blocked).await;

        assert_eq!(
            seen.lock().expect("seen").tools.len(),
            3,
            "the session's run is a single model call"
        );
        assert_eq!(
            terminal_of(&lifetime.job_store, &lost).await,
            Some(JobTerminalResult::WorkerLost),
            "the run found the job the host lost"
        );
        assert_eq!(
            notices_of(&seen, &lost),
            vec![0, 0, 1],
            "the run's one model call is told the job was lost"
        );
        assert_eq!(
            job_end_events(&mut events, &lost).await,
            vec![told_as_lost()],
            "one job-end event"
        );
    }

    /// An agent's build that waits for its MCP servers polls the same entry
    /// before the agent exists. That poll finds nothing: the job the host
    /// lost is still running in the store after the build, the session left
    /// idle after it starts no run and keeps serving, and the first model
    /// call of its next run finds the job and is told, once.
    #[tokio::test]
    async fn a_build_that_waits_for_mcp_leaves_the_job_the_host_lost_to_the_first_model_call() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (session_id, lost) = a_lifetime_that_loses_a_running_shell_job(temp.path()).await;

        let (script, seen) = OneCallScript::new("shell", serde_json::json!({ "command": "true" }));
        let lifetime = Lifetime::open_waiting(temp.path(), true, script, true).await;
        let stored = lifetime
            .service
            .load_authoritative_session(&session_id)
            .await
            .expect("load the stored session")
            .expect("the session survives the restart");
        let blocked = lifetime.build_session(stored, Profile::open()).await;
        assert_eq!(
            terminal_of(&lifetime.job_store, &lost).await,
            None,
            "the build's poll leaves the job as it is"
        );

        // Left idle after the build: no run starts, and the session serves
        // its next prompt.
        tokio::time::sleep(QUIET).await;
        assert_eq!(
            seen.lock().expect("seen").tools.len(),
            0,
            "the build starts no run"
        );
        let mut events = lifetime
            .service
            .subscribe_session_events(&session_id)
            .await
            .expect("the session is still served after the quiet time");
        lifetime.run_prompt(&session_id, &blocked).await;

        assert_eq!(
            terminal_of(&lifetime.job_store, &lost).await,
            Some(JobTerminalResult::WorkerLost),
            "the run found the job the host lost"
        );
        assert_eq!(
            notices_of(&seen, &lost),
            vec![1, 1],
            "the run's first model call is told the job was lost, once"
        );
        assert_eq!(
            job_end_events(&mut events, &lost).await,
            vec![told_as_lost()],
            "one job-end event"
        );
    }
}

/// The job store a host's producers submit through (the bundle's producer
/// job store, which records a member's delivery address on a new job) judges
/// a limit on running jobs as the store beneath it does. The trait's two
/// capacity methods have defaults that judge nothing, so a wrapping store
/// that left them out would turn a realm's or a mob's limit off without a
/// word: this row goes through the wrapper itself.
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
mod producer_store_capacity {
    use meerkat::{
        AttemptClaim, CanonicalArgumentsHash, DetachedJobService, ExecutionIntentId,
        InteractionLineageId, JobSpec, JobSubmissionKey, RestartClass, RunnerHandleRef,
        RunnerIdentity, SessionId, ToolIdentity, WorkerId,
    };
    use meerkat_jobs::{
        CapacityAttemptClaim, JobCapacityLimit, JobCapacityRequest, JobCapacityScope,
    };

    fn shell_job(tag: &str) -> JobSpec {
        JobSpec::new(
            "default",
            SessionId::new(),
            ExecutionIntentId::new(),
            InteractionLineageId::new(),
            ToolIdentity::new("shell", "v1").expect("tool"),
            RunnerIdentity::new("meerkat.shell", "v1").expect("runner"),
            RestartClass::NonResumable,
            CanonicalArgumentsHash::new("sha256:capacity").expect("hash"),
            JobSubmissionKey::new(format!("capacity-{tag}")).expect("submission key"),
        )
    }

    fn claim(tag: &str) -> AttemptClaim {
        let now = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("a clock after the epoch")
                .as_millis(),
        )
        .expect("milliseconds fit");
        AttemptClaim::new(
            WorkerId::new(format!("worker-{tag}")).expect("worker"),
            now,
            now + 600_000,
            RunnerHandleRef::new(format!("handle-{tag}")).expect("handle"),
        )
    }

    #[tokio::test]
    async fn the_producer_job_store_judges_a_limit_as_the_store_beneath_it() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (_manifest, persistence) = meerkat::open_realm_persistence_in(
            temp.path(),
            "default",
            Some(meerkat_store::RealmBackend::Sqlite),
            Some(meerkat_store::RealmOrigin::Explicit),
        )
        .await
        .expect("open realm persistence");
        let producer = persistence.producer_job_store();
        assert!(
            producer.judges_capacity(),
            "the producer store says what the SQLite store beneath it says"
        );

        let jobs = DetachedJobService::new(producer);
        let first = jobs.submit(shell_job("first")).await.expect("submit");
        let second = jobs.submit(shell_job("second")).await.expect("submit");
        let one_in_the_store = JobCapacityRequest::new(
            vec!["meerkat.shell".to_string()],
            vec![JobCapacityLimit::new(JobCapacityScope::Store, 1)],
        );
        let claimed = jobs
            .claim_attempt_within_capacity(&first.job_id, claim("first"), &one_in_the_store)
            .await
            .expect("the first claim is judged");
        assert!(
            matches!(claimed, CapacityAttemptClaim::Claimed(_)),
            "the store has room for one: {claimed:?}"
        );
        let held = jobs
            .claim_attempt_within_capacity(&second.job_id, claim("second"), &one_in_the_store)
            .await
            .expect("the second claim is judged");
        assert!(
            matches!(
                held,
                CapacityAttemptClaim::Held {
                    scope: JobCapacityScope::Store,
                    limit: 1,
                    running: 1,
                    ..
                }
            ),
            "the one place is taken: {held:?}"
        );
    }
}

/// A background job's end wakes the agent that started it.
///
/// Each row runs the product path: a session on a runtime-backed service
/// (`build_runtime_backed_service`, the composition the surfaces use) on a
/// persistent realm in a temporary directory, the real `shell` tool and job
/// runner, and a stand-in model that keeps every request it is sent. The
/// stand-in takes no instruction from the row after the start turn: when a
/// request's new part (everything after its last assistant message) holds a
/// background-job block for a job it has not acted on, it builds one
/// `shell_job_status` call from that block's job id, and otherwise answers
/// plain text. No row uses a test-only switch of the product.
///
/// - R1 (the acceptance row): the agent starts a background job in its own
///   turn and goes idle. The job's end, and nothing else (no prompt, no
///   status read, no other input), gives that agent one new run whose first
///   request holds the job's durable record: its id as the start answer
///   named it, its status and its result. The agent's observed next action
///   is derived from the matched result: the stand-in's call carries the
///   result that record holds. A twin job of the same agent with another
///   result shows another action.
/// - R2: the session is taken down while its job runs (its registration
///   unregistered, its live actor discarded): the end starts no run.
/// - R3: the session is taken down and built again while its job runs, so
///   the registration the job was started under is replaced. The job ends;
///   the rebuilt session's recovery pass runs in a host turn, registers the
///   ended job with the new registration (the session is told the end
///   there) and no run follows: no request ever holds a durable record.
/// - R4: a job of another session wakes no run here.
/// - R5: a job the host started for the session, through the host's own
///   route on the session's operation registry and not by the agent's call,
///   starts no run when it ends.
/// - R6: a job that ends while its agent's turn is still running starts no
///   second run: that turn's own next request carries the notice.
/// - R7: one end starts at most one run, a later turn of the host's is not
///   given the end again, and the transcript keeps the record once.
/// - R8: a job of the agent's own that fails (its timeout) starts a run that
///   says failed. A job of the session whose worker was lost (a claimed
///   attempt whose lease ran out, as a host crash leaves it) starts none:
///   the session's recovery pass finds the loss in a host turn, the session
///   is told the end there, and no run follows. The loss of the agent's own
///   job inside the registration that started it is staged in the shell's
///   unit row on the starter job: the pass withdraws the starter fact before
///   it applies the failure.
/// - R9: the chain is a bounded behaviour. An agent whose every wake starts
///   another job gets eight such runs in a row; the ninth end starts none
///   (it is the ordinary notice). The agent holds a long job of its own all
///   along, so the registration keeps serving; a host prompt on the same
///   session reopens the chain, and the held job gets its turn last. The reset
///   itself (an admitted content input that is not the system's own) is
///   pinned in `meerkat-runtime` (`policy_table`, and the driver row in
///   `runtime_loop`), as is the refusal of the turn while a turn is active.
/// - R10: a cancellation that is only requested starts no run; the committed
///   cancellation starts one that says cancelled.
/// - R11: a notice-only wake that comes first does not take the turn away:
///   a host's job ends while the agent's own job still runs (no run, the
///   registration keeps serving), then the agent's job ends and starts its
///   run.
/// - R12: two of the agent's own jobs end together, while the turn that
///   started them waits for its last answer: one run after it, a record for
///   each with its own id and result, the agent acts on each, and each stays
///   in the transcript once.
///
/// - R13: an end told in a turn that failed is told again. A job the host
///   started (no wake, as R5) ends while the agent is idle; the first request
///   of the host's next prompt carries its notice and the provider fails that
///   request, so the turn fails. The prompt after it is told the end again,
///   once, in its new part; the prompt after that is not told; the end's
///   host event was emitted once.
/// - R14: the agent's own job ends while its turn runs, the request that
///   carries the notice fails and the turn with it. The end was taken by no
///   completed run, so the idle agent gets its one run with the durable
///   record. The failed turn's commit keeps the notice its request held in
///   the transcript, so the run's first request holds that one notice and
///   the record, and no further notice for the end; a later prompt is not
///   told and the record stays once.
/// - R16: two ends told in one failed turn are each told again once.
/// - R17: an end a completed turn took is not told again beside a later end
///   whose turn failed.
/// - R18: a turn cancelled while its request carried the notice takes
///   nothing: the next prompt is told the end.
/// - R19: a wake turn that fails gets no second wake, and the next turn's
///   first request tells its end once, by the record or by the notice, never
///   by both.
/// - R20, R21: a host's job ends while the agent's turn runs, that turn's
///   next request carries the notice, and the turn does not complete (R20:
///   the provider fails the request; R21: the turn is cancelled). The
///   session has no job of its own, yet the notice-only wake does not retire
///   it: the end is carried and not taken. The next prompt is told the end
///   once, the one after it is not, and the end's host event is emitted
///   once.
/// - R22, R23: the same unfinished turn, and then the registration that
///   carried the end is gone: the host unloads the session (the canonical
///   unregister, as a teardown of the runtime ends in) and builds it again.
///   The carry does not reach the new registration. R22 (the request
///   failed): the first prompt holds the failed turn's own notice, kept in
///   the transcript by its failure commit. R23 (the turn was cancelled): the
///   rebuilt session's first model-call boundary reads the job's record, and
///   its recovery pass reports the job by the ordinary notice, once.
///   In both, the rebuilt registration emits the end's host event once more
///   when that pass has registered the job: one before the unload, one after
///   the rebuild.
/// - R24, R25: as R22 and R23, but the registration goes away by the runtime
///   loop's own teardown: the service's live session is discarded, the next
///   run finds no session, its failure requires teardown, and the loop
///   unregisters without asking the verdict. The telling after the rebuild
///   is the same as in R22 (R24, the request had failed) and R23 (R25, the
///   turn had been cancelled).
///
/// What the rows do not cover: a process restart (the registry's unit rows
/// pin that a record read back after one names no starter), a monitor (its
/// declared delivery governs it; the shell's unit row pins that it declares
/// no starter job), and a published stock gateway (these rows compose the
/// service in the test process).
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
mod job_end_wakes_starter_rows {
    use std::collections::VecDeque;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use futures::StreamExt;
    use meerkat::surface::{
        build_runtime_backed_service, default_persistent_executor, materialize_session,
    };
    use meerkat::{
        AgentFactory, Config, CreateSessionRequest, FactoryAgentBuilder, PersistentSessionService,
        Session, SessionService,
    };
    use meerkat_client::types::LlmStream;
    use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
    use meerkat_core::types::SystemNoticeBlock;
    use meerkat_core::{AgentEvent, Message, SessionBuildOptions};
    use meerkat_runtime::completion::CompletionOutcome;
    use meerkat_runtime::{Input, MeerkatMachine, PromptInput, RuntimeDeliveryInbox};
    use meerkat_tools::builtin::shell::{
        DurableShellJobRuntime, JobManager, ShellConfig, ShellJobDeliveryProjector,
    };

    /// A turn the host asks for must return within this. A wait on it ends
    /// as soon as the turn returns, so the bound costs time only when a turn
    /// does not: it is sized for a loaded host, not for the turn.
    const TURN_BOUND: Duration = Duration::from_mins(2);
    /// A job's end must show (a new run, or the job's event) within this. A
    /// row that expects no run waits it out, so it stays well under a minute.
    const JOB_END_BOUND: Duration = Duration::from_secs(45);
    /// How long the cancellation row waits for the committed terminal: the
    /// runner observes a durable cancel request on its lease heartbeat.
    const CANCEL_BOUND: Duration = Duration::from_secs(90);
    /// How long a row waits for a registration it took down to be gone.
    const TAKE_DOWN_BOUND: Duration = Duration::from_mins(1);
    /// The host's realm. Every session of a row is built in it, except a
    /// session built as a mob member's ([`member_realm`]).
    const REALM: &str = "default";

    /// The realm a mob member's session is built in: the mob's own, which
    /// is not the host's [`REALM`].
    fn member_realm() -> meerkat_core::RealmId {
        meerkat_core::mob_realm_id("job-end-mob").expect("mob realm id")
    }
    /// How long a row keeps watching after the thing it waited for: a second
    /// run, or a run nobody is owed, would show there.
    const QUIET_WINDOW: Duration = Duration::from_secs(4);
    /// The period of a row's reads of its own counters and marker files.
    const SAMPLE: Duration = Duration::from_millis(20);
    /// The most characters of one text a row prints.
    const PRINTED_CHARS: usize = 600;
    /// The name a row keeps for the end of a session event channel.
    const CHANNEL_ENDED: &str = "(the event channel ended)";
    /// The prompt of every row's start turn.
    const START_PROMPT: &str = "start the job, then wait for it";
    /// The timeout of a job a row holds until a file exists: far past the
    /// row's own length. The shell's default for a background job is 30
    /// seconds, which a slow run of a row outlasts: the held job then ends
    /// by its timeout, and that end is told to the agent, or read as the
    /// end the row was waiting for.
    const HELD_JOB_TIMEOUT_SECS: u64 = 300;

    type ScriptedCall = (String, &'static str, serde_json::Value);
    type JobEndStatus = meerkat_core::event::BackgroundJobTerminalStatus;

    fn clip(text: &str) -> String {
        let mut clipped: String = text.chars().take(PRINTED_CHARS).collect();
        if text.chars().count() > PRINTED_CHARS {
            clipped.push_str(" ...(clipped)");
        }
        clipped
    }

    /// One background-job block of a system notice, as a request held it.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct JobBlock {
        job_id: String,
        status: JobEndStatus,
        detail: Option<String>,
        persisted: bool,
    }

    fn job_blocks(messages: &[Message]) -> Vec<JobBlock> {
        messages
            .iter()
            .filter_map(|message| match message {
                Message::SystemNotice(notice) => Some(notice),
                _ => None,
            })
            .flat_map(|notice| notice.blocks.iter())
            .filter_map(|block| match block {
                SystemNoticeBlock::BackgroundJob {
                    job_id,
                    status,
                    detail,
                    persisted,
                    ..
                } => Some(JobBlock {
                    job_id: job_id.clone(),
                    status: *status,
                    detail: detail.clone(),
                    persisted: *persisted,
                }),
                _ => None,
            })
            .collect()
    }

    /// The part of a request that is new since the model last answered:
    /// everything after its last assistant message.
    fn new_part(messages: &[Message]) -> &[Message] {
        let from = messages
            .iter()
            .rposition(|message| matches!(message, Message::BlockAssistant(_)))
            .map_or(0, |at| at + 1);
        &messages[from..]
    }

    fn user_texts(messages: &[Message]) -> Vec<String> {
        messages
            .iter()
            .filter_map(|message| match message {
                Message::User(user) => Some(meerkat_core::types::text_content(&user.content)),
                _ => None,
            })
            .collect()
    }

    /// The tool result that answers `call_id` in `messages`, as JSON text.
    fn answer_in(messages: &[Message], call_id: &str) -> Option<String> {
        messages.iter().find_map(|message| match message {
            Message::ToolResults { results, .. } => results
                .iter()
                .find(|result| result.tool_use_id == call_id)
                .map(|result| serde_json::to_string(result).expect("tool result as json")),
            _ => None,
        })
    }

    /// The job id a tool answer names: `job_` and a hyphenated hex id.
    fn job_id_in(text: &str) -> Option<String> {
        text.match_indices("job_").find_map(|(at, _)| {
            let id: String = text[at + 4..]
                .chars()
                .take_while(|c| c.is_ascii_hexdigit() || *c == '-')
                .collect();
            (id.len() >= 32).then(|| format!("job_{id}"))
        })
    }

    /// What the stand-in does with a job block it has not acted on.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum OnJobBlock {
        /// Read the job's status by the id the block names.
        ReadStatus,
        /// Start another background job (the chain row).
        StartAnotherJob,
        /// Use the job's RESULT: for a durable record it has not acted on,
        /// anywhere in the request, write the result the record carries (its
        /// detail) into the file named by the record's job id. The argument
        /// of the call is the result itself, so the action can only come
        /// from that job's record.
        UseResult,
    }

    /// One act of the stand-in: the request whose new part held the block,
    /// the block, and the id of the call it built from it.
    #[derive(Debug, Clone)]
    struct Acted {
        request: usize,
        block: JobBlock,
        call_id: String,
    }

    /// The stand-in model. Calls the row queued come first, one per request;
    /// with none queued it acts on a job block in the request's new part, or
    /// answers plain text. Every request is kept.
    struct StandIn {
        queue: Mutex<VecDeque<ScriptedCall>>,
        requests: Mutex<Vec<Vec<Message>>>,
        acted: Mutex<Vec<Acted>>,
        on_job_block: Mutex<OnJobBlock>,
        /// Where `UseResult` writes each job's result, one file per job id.
        results_dir: PathBuf,
        /// While set, a plain-text answer (the last request of a turn) waits
        /// until this file exists: the row decides when the turn may end.
        hold_answer_until: Mutex<Option<PathBuf>>,
        /// How many of the next requests whose new part holds a job block (a
        /// plain notice or a durable record) are answered with a provider
        /// error that is not retried: the turn that sent such a request
        /// fails. The stand-in is the provider here, so this is a provider
        /// failure, not a switch of the product.
        fail_job_block_requests: Mutex<usize>,
        /// While set, a request whose new part holds a job block is not
        /// answered until this file exists: the row cancels the turn while
        /// the request waits.
        hold_job_block_request_until: Mutex<Option<PathBuf>>,
        /// How many requests whose new part holds a job block are answered
        /// before the hold above applies: a row lets a turn's first telling
        /// through and holds a later one.
        pass_job_block_requests_before_hold: Mutex<usize>,
        /// The requests the stand-in failed, by index.
        failed: Mutex<Vec<usize>>,
    }

    impl StandIn {
        fn new(results_dir: PathBuf) -> Self {
            Self {
                queue: Mutex::new(VecDeque::new()),
                requests: Mutex::new(Vec::new()),
                acted: Mutex::new(Vec::new()),
                on_job_block: Mutex::new(OnJobBlock::ReadStatus),
                results_dir,
                hold_answer_until: Mutex::new(None),
                fail_job_block_requests: Mutex::new(0),
                hold_job_block_request_until: Mutex::new(None),
                pass_job_block_requests_before_hold: Mutex::new(0),
                failed: Mutex::new(Vec::new()),
            }
        }

        /// The next `count` requests whose new part holds a job block fail.
        fn fail_next_job_block_requests(&self, count: usize) {
            *self.fail_job_block_requests.lock().expect("fail switch") = count;
        }

        /// The requests the stand-in failed, by index.
        fn failed(&self) -> Vec<usize> {
            self.failed.lock().expect("failed").clone()
        }

        fn on_job_block(&self, mode: OnJobBlock) {
            *self.on_job_block.lock().expect("on job block") = mode;
        }

        /// The file the job of the stand-in's `act`-th act waits for, when
        /// that act started a job of the chain (`StartAnotherJob`). The
        /// chain row writes it once the run that started the job is over,
        /// so the job's end always finds the agent idle.
        fn chained_job_release(&self, act: usize) -> PathBuf {
            self.results_dir.join(format!("chain-go-{act}"))
        }

        /// What `UseResult` wrote for `job_id`, if it acted on that job.
        fn result_used_for(&self, job_id: &str) -> Option<String> {
            std::fs::read_to_string(self.results_dir.join(job_id)).ok()
        }

        fn push(&self, id: &str, name: &'static str, args: serde_json::Value) {
            self.queue
                .lock()
                .expect("queue")
                .push_back((id.to_string(), name, args));
        }

        /// How many model requests were made so far.
        fn calls(&self) -> usize {
            self.requests.lock().expect("requests").len()
        }

        fn request(&self, index: usize) -> Option<Vec<Message>> {
            self.requests.lock().expect("requests").get(index).cloned()
        }

        fn acted(&self) -> Vec<Acted> {
            self.acted.lock().expect("acted").clone()
        }

        /// The answer to the call `call_id` as the model was sent it.
        fn answer(&self, call_id: &str) -> Option<String> {
            let requests = self.requests.lock().expect("requests");
            requests
                .iter()
                .rev()
                .find_map(|messages| answer_in(messages, call_id))
        }
    }

    #[async_trait::async_trait]
    impl LlmClient for StandIn {
        fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            let index = {
                let mut requests = self.requests.lock().expect("requests");
                requests.push(request.messages.clone());
                requests.len() - 1
            };
            let holds_job_block = !job_blocks(new_part(&request.messages)).is_empty();
            if holds_job_block {
                let fail = {
                    let mut left = self.fail_job_block_requests.lock().expect("fail switch");
                    if *left > 0 {
                        *left -= 1;
                        true
                    } else {
                        false
                    }
                };
                if fail {
                    self.failed.lock().expect("failed").push(index);
                    return Box::pin(futures::stream::once(async {
                        Err(LlmError::InvalidRequest {
                            message: "the stand-in fails the request that carries a job's end"
                                .to_string(),
                        })
                    }));
                }
            }
            let hold_job_block_request = if holds_job_block {
                let passes = {
                    let mut left = self
                        .pass_job_block_requests_before_hold
                        .lock()
                        .expect("pass before hold");
                    if *left > 0 {
                        *left -= 1;
                        true
                    } else {
                        false
                    }
                };
                if passes {
                    None
                } else {
                    self.hold_job_block_request_until
                        .lock()
                        .expect("hold job block request")
                        .clone()
                }
            } else {
                None
            };
            let usage = LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    meerkat_core::Provider::OpenAI,
                    &request.model,
                    meerkat_core::Usage::default(),
                ),
            };
            let queued = self.queue.lock().expect("queue").pop_front();
            let next = queued.or_else(|| {
                let mut acted = self.acted.lock().expect("acted");
                let mode = *self.on_job_block.lock().expect("on job block");
                let candidates = if mode == OnJobBlock::UseResult {
                    job_blocks(&request.messages)
                        .into_iter()
                        .filter(|block| block.persisted)
                        .collect()
                } else {
                    job_blocks(new_part(&request.messages))
                };
                let block = candidates
                    .into_iter()
                    .find(|block| acted.iter().all(|done| done.block.job_id != block.job_id))?;
                let call_id = format!("stand_in_act_{}", acted.len());
                let call = match mode {
                    OnJobBlock::ReadStatus => (
                        call_id.clone(),
                        "shell_job_status",
                        serde_json::json!({ "job_id": block.job_id }),
                    ),
                    OnJobBlock::StartAnotherJob => (
                        call_id.clone(),
                        "shell",
                        held_background_job(&held_job(
                            &self.chained_job_release(acted.len()),
                            "chained",
                        )),
                    ),
                    OnJobBlock::UseResult => {
                        let result = block.detail.as_deref().unwrap_or_default();
                        (
                            call_id.clone(),
                            "shell",
                            serde_json::json!({
                                "command": format!(
                                    "printf '%s' '{result}' > '{}'",
                                    self.results_dir.join(&block.job_id).display()
                                )
                            }),
                        )
                    }
                };
                acted.push(Acted {
                    request: index,
                    block,
                    call_id,
                });
                Some(call)
            });
            let events = match next {
                Some((id, name, args)) => vec![
                    LlmEvent::ToolCallComplete {
                        id,
                        name: name.to_string(),
                        args,
                        meta: None,
                    },
                    usage,
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
                    },
                ],
                None => vec![
                    LlmEvent::TextDelta {
                        delta: "ok".to_string(),
                        meta: None,
                    },
                    usage,
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                    },
                ],
            };
            let hold = if events
                .iter()
                .any(|event| matches!(event, LlmEvent::TextDelta { .. }))
            {
                self.hold_answer_until.lock().expect("hold answer").clone()
            } else {
                None
            };
            let hold = hold.or(hold_job_block_request);
            Box::pin(
                futures::stream::once(async move {
                    if let Some(path) = hold {
                        while !path.exists() {
                            tokio::time::sleep(SAMPLE).await;
                        }
                    }
                    futures::stream::iter(events.into_iter().map(Ok))
                })
                .flatten(),
            )
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// One event of a session's own event channel.
    struct SeenEvent {
        at: Duration,
        name: String,
        /// The job id and typed terminal status of a
        /// `background_job_completed` event.
        job: Option<(String, JobEndStatus)>,
    }

    fn session_request() -> CreateSessionRequest {
        CreateSessionRequest {
            injected_context: Vec::new(),
            model: "gpt-5.4".to_string(),
            prompt: meerkat_core::ContentInput::Text(String::new()),
            system_prompt: meerkat::SystemPromptOverride::Set(
                "job end wakes its starting agent".to_string(),
            ),
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions::default()),
            labels: None,
        }
    }

    /// Keeps every event of `stream` with the time it arrived, and the
    /// moment the channel ends.
    fn collect_events(
        mut stream: meerkat_core::comms::EventStream,
        sink: Arc<Mutex<Vec<SeenEvent>>>,
        started: Instant,
    ) {
        tokio::spawn(async move {
            while let Some(envelope) = stream.next().await {
                let job = match &envelope.payload {
                    AgentEvent::BackgroundJobCompleted {
                        job_id,
                        terminal_status,
                        ..
                    } => Some((job_id.clone(), *terminal_status)),
                    _ => None,
                };
                sink.lock().expect("events").push(SeenEvent {
                    at: started.elapsed(),
                    name: meerkat_core::agent_event_type(&envelope.payload).to_string(),
                    job,
                });
            }
            sink.lock().expect("events").push(SeenEvent {
                at: started.elapsed(),
                name: CHANNEL_ENDED.to_string(),
                job: None,
            });
        });
    }

    /// The service, runtime and job store every session of a row shares.
    struct Host {
        row: &'static str,
        started: Instant,
        temp: tempfile::TempDir,
        adapter: Arc<MeerkatMachine>,
        service: Arc<PersistentSessionService<FactoryAgentBuilder>>,
        jobs: meerkat::DetachedJobService,
        job_store: Arc<dyn meerkat::DetachedJobStore>,
        blob_store: Arc<dyn meerkat_core::BlobStore>,
        runtime_inbox: RuntimeDeliveryInbox,
        runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
        shell: meerkat_core::config::ShellDefaults,
        /// The host's limits on shell processes: a host started again on
        /// the same store is started with them.
        shell_limits: meerkat_tools::builtin::shell::ShellHostLimits,
        stand_in: Arc<StandIn>,
        /// The model every session of the row asks for.
        model: String,
    }

    /// One session of a row, its event channel read from before its first
    /// turn. Every session of a row is answered by the row's one stand-in.
    struct Agent<'h> {
        host: &'h Host,
        session_id: meerkat::SessionId,
        events: Arc<Mutex<Vec<SeenEvent>>>,
    }

    impl Host {
        async fn open(row: &'static str) -> Self {
            let model = session_request().model;
            Self::open_answered_by(row, model, |stand_in| -> Arc<dyn LlmClient> { stand_in }).await
        }

        /// As `open`, with every session asking for `model` and answered by
        /// the client `client` makes of the row's stand-in. The stand-in
        /// itself answers in the scripted rows; a live row puts a provider's
        /// client in its seat and keeps the stand-in as the record of the
        /// requests made.
        async fn open_answered_by(
            row: &'static str,
            model: String,
            client: impl FnOnce(Arc<StandIn>) -> Arc<dyn LlmClient>,
        ) -> Self {
            Self::open_with_limits(
                row,
                model,
                client,
                meerkat_tools::builtin::shell::ShellHostLimits::default(),
            )
            .await
        }

        /// As `open`, with at most `limit` operations of one session running
        /// at once: a background call over it waits for a slot.
        async fn open_with_session_limit(row: &'static str, limit: usize) -> Self {
            let mut limits = meerkat_tools::builtin::shell::ShellHostLimits::default();
            limits.max_concurrent_processes = limit;
            let model = session_request().model;
            Self::open_with_limits(
                row,
                model,
                |stand_in| -> Arc<dyn LlmClient> { stand_in },
                limits,
            )
            .await
        }

        /// As `open_answered_by`, with the host's limits on shell processes.
        async fn open_with_limits(
            row: &'static str,
            model: String,
            client: impl FnOnce(Arc<StandIn>) -> Arc<dyn LlmClient>,
            shell_limits: meerkat_tools::builtin::shell::ShellHostLimits,
        ) -> Self {
            let started = Instant::now();
            println!(
                "OBS {row} row started at {} (UTC wall clock); every later time is milliseconds from here",
                chrono::Utc::now().to_rfc3339()
            );
            let temp = tempfile::tempdir().expect("tempdir");
            let results_dir = temp.path().join("results-used");
            std::fs::create_dir_all(&results_dir).expect("results directory");
            let stand_in = Arc::new(StandIn::new(results_dir));
            Self::start(row, started, temp, stand_in, model, client, shell_limits).await
        }

        /// Starts a host on the realm directory `temp`, every session
        /// answered by the client `client` makes of `stand_in`. A row that
        /// stops a host and starts another on the same directory keeps the
        /// stand-in, so its record of requests runs on.
        async fn start(
            row: &'static str,
            started: Instant,
            temp: tempfile::TempDir,
            stand_in: Arc<StandIn>,
            model: String,
            client: impl FnOnce(Arc<StandIn>) -> Arc<dyn LlmClient>,
            shell_limits: meerkat_tools::builtin::shell::ShellHostLimits,
        ) -> Self {
            let (_manifest, persistence) = meerkat::open_realm_persistence_in(
                temp.path(),
                REALM,
                Some(meerkat_store::RealmBackend::Sqlite),
                Some(meerkat_store::RealmOrigin::Explicit),
            )
            .await
            .expect("open realm persistence");
            let job_store = persistence.job_store();
            let blob_store = persistence.blob_store();
            let runtime_store = persistence.runtime_store();
            let runtime_inbox = RuntimeDeliveryInbox::new(runtime_store.clone());
            let jobs = meerkat::DetachedJobService::new(job_store.clone());

            let factory = AgentFactory::new(temp.path().join("sessions"))
                .shell(true)
                .with_shell_limits(shell_limits.clone());
            let mut config = Config::default();
            config.shell.program = "sh".to_string();
            config.shell.security_mode = meerkat_core::types::SecurityMode::Unrestricted;
            let shell = config.shell.clone();
            let mut builder = FactoryAgentBuilder::new(factory, config);
            builder.default_llm_client = Some(client(Arc::clone(&stand_in)));
            let (service, adapter) = build_runtime_backed_service(builder, 4, persistence)
                .expect("compose the runtime-backed service");
            Self {
                row,
                started,
                temp,
                adapter,
                service: Arc::new(service),
                jobs,
                job_store,
                blob_store,
                runtime_inbox,
                runtime_store,
                shell,
                shell_limits,
                stand_in,
                model,
            }
        }

        /// The job's durable record, read from the job store, as one line.
        async fn durable(&self, job_id: &str) -> (String, Option<meerkat::JobSnapshot>) {
            let found = self
                .jobs
                .get(&meerkat::JobId::new(job_id).expect("job id"))
                .await
                .expect("read the job record");
            match found {
                None => ("NO RECORD".to_string(), None),
                Some(snapshot) => (
                    format!(
                        "phase={:?} cancel_requested={} terminal_result={:?} attempts={}",
                        snapshot.phase,
                        snapshot.cancel_requested,
                        snapshot.terminal_result,
                        snapshot.attempt_count
                    ),
                    Some(snapshot),
                ),
            }
        }

        /// Waits until the job's durable record holds a terminal result.
        async fn durable_terminal_within(
            &self,
            job_id: &str,
            bound: Duration,
        ) -> Option<meerkat::JobTerminalResult> {
            let deadline = Instant::now() + bound;
            loop {
                let (_, snapshot) = self.durable(job_id).await;
                if let Some(result) = snapshot.and_then(|snapshot| snapshot.terminal_result) {
                    return Some(result);
                }
                if Instant::now() >= deadline {
                    return None;
                }
                tokio::time::sleep(SAMPLE).await;
            }
        }

        /// A job manager for `session_id` built as the host's own job route
        /// builds it: the session's own operation registry, the realm's
        /// stores, the session as origin.
        async fn host_route_manager(&self, session_id: &meerkat::SessionId) -> JobManager {
            let registry = self
                .adapter
                .ops_lifecycle_registry(session_id)
                .await
                .expect("the session's own operation registry");
            let projector: Arc<dyn ShellJobDeliveryProjector> =
                Arc::new(meerkat::JobOutboxProjector::new_for_realm(
                    self.job_store.clone(),
                    self.runtime_inbox.clone(),
                    REALM.to_string(),
                ));
            let durable = DurableShellJobRuntime::new(
                REALM,
                session_id.clone(),
                self.job_store.clone(),
                self.blob_store.clone(),
                projector,
            )
            .expect("the host route's durable runtime");
            JobManager::new(ShellConfig::from_defaults(
                &self.shell,
                self.temp.path().to_path_buf(),
            ))
            .bind_canonical_async_ops(session_id.clone(), registry)
            .with_durable_job_runtime(durable)
        }

        /// How far the session's stored operation snapshot holds job ends
        /// as taken by completed runs (its agent-applied cursor), read from
        /// the runtime store.
        async fn stored_taken_through(&self, session_id: &meerkat::SessionId) -> Option<u64> {
            self.runtime_store
                .load_ops_lifecycle(&meerkat_runtime::LogicalRuntimeId::for_session(session_id))
                .await
                .expect("read the stored operation snapshot")
                .map(|snapshot| snapshot.cursors.agent_applied_cursor)
        }

        /// Stops this host as a host stop does (every runtime registration
        /// unregistered, the session service shut down) and starts another
        /// on the same realm directory, answered by the same stand-in.
        async fn stopped_and_started_again(self) -> Self {
            let Host {
                row,
                started,
                temp,
                adapter,
                service,
                jobs,
                job_store,
                blob_store,
                runtime_inbox,
                runtime_store,
                shell: _,
                shell_limits,
                stand_in,
                model,
            } = self;
            for registration in adapter.current_session_registration_witnesses().await {
                assert!(
                    adapter
                        .unregister_session_registration_until_terminal_if_current(&registration)
                        .await
                        .expect("unregister the host's runtime registration"),
                    "the host's current registration is torn down"
                );
            }
            service
                .try_shutdown()
                .await
                .expect("shut the host's session service down");
            drop((
                adapter,
                service,
                jobs,
                job_store,
                blob_store,
                runtime_inbox,
                runtime_store,
            ));
            println!(
                "OBS {row} the host was stopped at +{} ms and another is started on the same store",
                started.elapsed().as_millis()
            );
            Self::start(
                row,
                started,
                temp,
                stand_in,
                model,
                |stand_in| -> Arc<dyn LlmClient> { stand_in },
                shell_limits,
            )
            .await
        }

        /// The live session is taken down as a host does it: its runtime
        /// registration is unregistered and its live actor discarded. The
        /// stored session stays.
        async fn take_down(&self, session_id: &meerkat::SessionId) {
            let row = self.row;
            let unregistered = self.adapter.unregister_session(session_id).await;
            let discarded = self.service.discard_live_session(session_id).await;
            // An unregister that outlasts its caller's grace answers that it
            // is still in progress. A row that rebuilds the session next
            // waits here until the registration is gone.
            let deadline = Instant::now() + TAKE_DOWN_BOUND;
            while self.adapter.contains_session(session_id).await && Instant::now() < deadline {
                tokio::time::sleep(SAMPLE).await;
            }
            let gone = !self.adapter.contains_session(session_id).await;
            println!(
                "OBS {row} session {session_id} taken down at +{} ms: unregister {unregistered:?}; discard {discarded:?}; its registration is gone: {gone}",
                self.now()
            );
            assert!(gone, "the registration that was taken down did not go");
        }

        /// Builds the stored session again: a new registration for it.
        async fn rebuild(&self, session_id: &meerkat::SessionId) -> Agent<'_> {
            let stored = self
                .service
                .load_authoritative_session(session_id)
                .await
                .expect("load the stored session")
                .expect("the store holds the session");
            self.build(stored).await
        }

        /// Waits for the runtime's own empty-resume retirement. No host
        /// unregister is requested: the rows judge automatic unloading.
        async fn automatically_unloaded(&self, session_id: &meerkat::SessionId) -> bool {
            let deadline = Instant::now() + TAKE_DOWN_BOUND;
            while self.adapter.contains_session(session_id).await && Instant::now() < deadline {
                tokio::time::sleep(SAMPLE).await;
            }
            let gone = !self.adapter.contains_session(session_id).await;
            // A registration that is still there says whether its unregister
            // has opened: one that is leaving refuses every input.
            let leaving = self.adapter.registration_leaving(session_id).await;
            let active = self
                .service
                .read(session_id)
                .await
                .ok()
                .map(|view| view.state.is_active);
            let taken = self.stored_taken_through(session_id).await;
            println!(
                "OBS {} session {session_id}: automatic unload observed={gone} at +{} ms; still there and leaving={leaving}; active={active:?}; stored agent-applied cursor={taken:?}",
                self.row,
                self.now()
            );
            gone
        }

        /// The registration a prompt goes to where no unload is due: `current`
        /// when it serves, a new one otherwise. A registration serves when it
        /// is in the map and is not leaving. One that is leaving is still in
        /// the map while its unregister runs, and refuses every input as not
        /// ready: the row waits until it is gone and builds the stored
        /// session again, as a host does.
        async fn serving_or_rebuilt<'h>(&'h self, current: Agent<'h>) -> Agent<'h> {
            let session_id = current.session_id.clone();
            let in_the_map = self.adapter.contains_session(&session_id).await;
            let leaving = self.adapter.registration_leaving(&session_id).await;
            // In the map before and after the read that said it is not
            // leaving: it served at that read.
            let serves = in_the_map && !leaving && self.adapter.contains_session(&session_id).await;
            println!(
                "OBS {} session {session_id} at +{} ms: its registration is in the map: {in_the_map}; leaving: {leaving}; it serves: {serves}",
                self.row,
                self.now()
            );
            if serves {
                return current;
            }
            assert!(
                self.automatically_unloaded(&session_id).await,
                "staging: the registration that did not serve did not go"
            );
            self.rebuild(&session_id).await
        }

        /// Watches for `QUIET_WINDOW`; the model requests made since
        /// `requests` by then.
        async fn requests_in_quiet_window(&self, requests: usize) -> usize {
            tokio::time::sleep(QUIET_WINDOW).await;
            self.stand_in.calls() - requests
        }

        fn now(&self) -> u128 {
            self.started.elapsed().as_millis()
        }

        /// Builds `session` on the service (a new one, or a stored one built
        /// again) and reads its event channel.
        async fn build(&self, session: Session) -> Agent<'_> {
            self.build_in(session, None).await
        }

        /// [`Self::build`] of a session whose build names `realm`. The
        /// session's own tools then keep its jobs under that realm, as a
        /// mob member's do, and not under the host's.
        async fn build_in(
            &self,
            session: Session,
            realm: Option<meerkat_core::RealmId>,
        ) -> Agent<'_> {
            let row = self.row;
            let session_id = session.id().clone();
            let service_for_executor = Arc::clone(&self.service);
            let adapter_for_executor = Arc::clone(&self.adapter);
            Box::pin(materialize_session(
                &self.service,
                &self.adapter,
                session,
                CreateSessionRequest {
                    model: self.model.clone(),
                    build: Some(SessionBuildOptions {
                        realm_id: realm,
                        ..SessionBuildOptions::default()
                    }),
                    ..session_request()
                },
                move |session_id| {
                    default_persistent_executor(
                        service_for_executor,
                        adapter_for_executor,
                        session_id,
                    )
                },
            ))
            .await
            .expect("materialize session");
            let events: Arc<Mutex<Vec<SeenEvent>>> = Arc::new(Mutex::new(Vec::new()));
            let stream = self
                .service
                .subscribe_session_events(&session_id)
                .await
                .expect("open the session's event channel");
            collect_events(stream, Arc::clone(&events), self.started);
            println!(
                "OBS {row} session {session_id} built at +{} ms; its event channel is read",
                self.now()
            );
            Agent {
                host: self,
                session_id,
                events,
            }
        }

        async fn agent(&self) -> Agent<'_> {
            self.build(Session::new()).await
        }

        /// A new session built as a mob member's is: its build names the
        /// mob's realm, not the host's.
        async fn member_agent(&self) -> Agent<'_> {
            self.build_in(Session::new(), Some(member_realm())).await
        }

        /// [`Self::rebuild`] of a session [`Self::member_agent`] built.
        async fn rebuild_member(&self, session_id: &meerkat::SessionId) -> Agent<'_> {
            let stored = self
                .service
                .load_authoritative_session(session_id)
                .await
                .expect("load the stored session")
                .expect("the store holds the session");
            self.build_in(stored, Some(member_realm())).await
        }

        /// When `path` first exists, within `bound`.
        async fn wait_for_file(&self, path: &Path, bound: Duration) -> Option<u128> {
            let deadline = Instant::now() + bound;
            loop {
                if path.exists() {
                    return Some(self.now());
                }
                if Instant::now() >= deadline {
                    return None;
                }
                tokio::time::sleep(SAMPLE).await;
            }
        }

        /// Waits until the stand-in was sent more than `requests` requests,
        /// within `bound`.
        async fn request_after(&self, requests: usize, bound: Duration) -> bool {
            let deadline = Instant::now() + bound;
            while self.stand_in.calls() <= requests && Instant::now() < deadline {
                tokio::time::sleep(SAMPLE).await;
            }
            self.stand_in.calls() > requests
        }
    }

    impl Agent<'_> {
        /// One turn the host asks for, within `TURN_BOUND`; the outcome as
        /// text.
        async fn host_prompt(&self, prompt: &str) -> String {
            let row = self.host.row;
            let asked = self.host.now();
            let accepted = self
                .host
                .adapter
                .accept_input_with_completion(
                    &self.session_id,
                    Input::Prompt(PromptInput::new(prompt, None)),
                )
                .await;
            let outcome = match accepted {
                Err(error) => format!("REFUSED at admission: {error:?}"),
                Ok((_outcome, None)) => "accepted without a completion handle".to_string(),
                Ok((_outcome, Some(handle))) => {
                    match tokio::time::timeout(TURN_BOUND, handle.wait()).await {
                        Ok(Ok(CompletionOutcome::Completed(_))) => "completed".to_string(),
                        Ok(Ok(other)) => format!("other outcome: {other:?}"),
                        Ok(Err(error)) => format!("waiter error: {error:?}"),
                        Err(_) => "timed out".to_string(),
                    }
                }
            };
            println!(
                "OBS {row} host prompt {prompt:?}: asked at +{asked} ms, returned at +{} ms: {outcome}; model requests so far {}",
                self.host.now(),
                self.host.stand_in.calls()
            );
            outcome
        }

        /// The agent starts one background job by its own `shell` call in a
        /// turn the host asks for; the job's id from the call's answer as
        /// the model was sent it.
        async fn start_job(&self, call_id: &str, command: &str) -> String {
            self.start_job_with(
                call_id,
                serde_json::json!({ "command": command, "background": true }),
            )
            .await
        }

        /// The agent starts one background job that the row holds until a
        /// file exists (`command` is a [`held_job`]), with a timeout the row
        /// cannot outlast ([`held_background_job`]): on the shell's default
        /// of 30 seconds a slow run of the row lets the job end by its
        /// timeout, and that end is told to the agent as any other.
        async fn start_held_job(&self, call_id: &str, command: &str) -> String {
            self.start_job_with(call_id, held_background_job(command))
                .await
        }

        async fn start_job_with(&self, call_id: &str, call: serde_json::Value) -> String {
            let row = self.host.row;
            self.host.stand_in.push(call_id, "shell", call);
            let outcome = self.host_prompt(START_PROMPT).await;
            assert_eq!(outcome, "completed", "the start turn did not complete");
            let answer = self
                .host
                .stand_in
                .answer(call_id)
                .expect("the start call was not answered");
            let job_id = job_id_in(&answer).expect("the start call's answer names no job id");
            println!(
                "OBS {row} the agent's own shell call {call_id} started {job_id}: {}",
                clip(&answer)
            );
            job_id
        }

        /// Starts a job whose end the row controls, and proves that its
        /// original run is over before the row arms the job-end behavior.
        async fn start_held_job_until_idle(
            &self,
            call_id: &str,
            release: &Path,
            token: &str,
        ) -> String {
            let from = self.host.now();
            let job_id = self
                .start_job_with(call_id, held_background_job(&held_job(release, token)))
                .await;
            assert!(
                self.no_run_in_flight_by(from, Instant::now() + TURN_BOUND)
                    .await,
                "the start run did not end while its job was held"
            );
            assert_eq!(
                self.is_active().await,
                Some(false),
                "the start turn is active"
            );
            let (_, snapshot) = self.host.durable(&job_id).await;
            assert!(
                snapshot.is_some_and(|snapshot| snapshot.terminal_result.is_none()),
                "the held job ended before the row released it"
            );
            job_id
        }

        /// Whether the session runs a turn now, by the service's own read.
        async fn is_active(&self) -> Option<bool> {
            self.host
                .service
                .read(&self.session_id)
                .await
                .ok()
                .map(|view| view.state.is_active)
        }

        /// Waits until no run of the session is in flight, by two facts:
        /// the service reads the session as not running a turn, and no run
        /// that started at or after `from_ms` is still open (as many runs
        /// are over, completed or failed, as started; an end recorded late
        /// for an earlier run can only add to the runs that are over, and
        /// the service's read covers that). `false` when `deadline` passes
        /// first.
        async fn no_run_in_flight_by(&self, from_ms: u128, deadline: Instant) -> bool {
            loop {
                let started = self.events_named("run_started", from_ms);
                let over = self.events_named("run_completed", from_ms)
                    + self.events_named("run_failed", from_ms);
                if over >= started && self.is_active().await == Some(false) {
                    return true;
                }
                if Instant::now() >= deadline {
                    return false;
                }
                tokio::time::sleep(SAMPLE).await;
            }
        }

        /// Waits until the session's operation registry holds the end of
        /// `job_id`: its completion feed is what a turn's next request, and
        /// a wake, read. `false` when `deadline` passes first.
        async fn end_in_the_registry_by(&self, job_id: &str, deadline: Instant) -> bool {
            loop {
                let registry = self
                    .host
                    .adapter
                    .ops_lifecycle_registry(&self.session_id)
                    .await;
                let ended = registry.is_some_and(|registry| {
                    let feed = registry.completion_feed_handle();
                    // An operation's display name holds its job's id.
                    meerkat_core::completion_feed::CompletionFeed::list_since(&*feed, 0)
                        .entries
                        .iter()
                        .any(|entry| entry.display_name.contains(job_id))
                });
                if ended {
                    return true;
                }
                if Instant::now() >= deadline {
                    return false;
                }
                tokio::time::sleep(SAMPLE).await;
            }
        }

        /// Beside a turn that starts a background job with the call
        /// `start_call` and then runs a foreground call held on `release`
        /// ([`held_foreground_call`]): waits until the session's registry
        /// holds that job's end, then lets the foreground call go. Whether
        /// the end came within the job-end bound; the call is let go either
        /// way, so the turn ends.
        async fn let_go_once_its_job_ended(&self, start_call: &str, release: &Path) -> bool {
            let deadline = Instant::now() + JOB_END_BOUND;
            let mut ended = false;
            while !ended && Instant::now() < deadline {
                let job_id = self
                    .host
                    .stand_in
                    .answer(start_call)
                    .as_deref()
                    .and_then(job_id_in);
                ended = match job_id {
                    Some(job_id) => {
                        self.end_in_the_registry_by(&job_id, Instant::now() + SAMPLE)
                            .await
                    }
                    None => {
                        tokio::time::sleep(SAMPLE).await;
                        false
                    }
                };
            }
            std::fs::write(release, b"go").expect("let the foreground call go");
            ended
        }

        /// How many events named `name` arrived at or after `from_ms`.
        fn events_named(&self, name: &str, from_ms: u128) -> usize {
            self.events
                .lock()
                .expect("events")
                .iter()
                .filter(|event| event.name == name && event.at.as_millis() >= from_ms)
                .count()
        }

        /// Every `background_job_completed` event that names `job_id`.
        fn job_events(&self, job_id: &str) -> Vec<(u128, JobEndStatus)> {
            self.events
                .lock()
                .expect("events")
                .iter()
                .filter_map(|event| match &event.job {
                    Some((id, status)) if id == job_id => Some((event.at.as_millis(), *status)),
                    _ => None,
                })
                .collect()
        }

        fn print_events(&self, from_ms: u128) {
            let row = self.host.row;
            let events = self.events.lock().expect("events");
            let line: Vec<String> = events
                .iter()
                .filter(|event| event.at.as_millis() >= from_ms)
                .map(|event| format!("+{} {}", event.at.as_millis(), event.name))
                .collect();
            println!(
                "OBS {row} session {} events from +{from_ms} ms: {}",
                self.session_id,
                line.join(", ")
            );
        }
    }

    /// The `shell` call of a background job that a row holds until a file
    /// exists: `command` with a timeout the row cannot outlast.
    fn held_background_job(command: &str) -> serde_json::Value {
        serde_json::json!({
            "command": command,
            "background": true,
            "timeout_secs": HELD_JOB_TIMEOUT_SECS,
        })
    }

    /// A job that waits for `release` to exist, then prints `token`.
    fn held_job(release: &Path, token: &str) -> String {
        format!(
            "while [ ! -f '{}' ]; do sleep 0.05; done; printf {token}",
            release.display()
        )
    }

    /// The `shell` call of a foreground command that a row holds until a file
    /// exists: the turn stays in that call until the row lets it go. It
    /// stands where a fixed sleep stood for "a job ends while the turn runs":
    /// the row lets the call go once the job's end is in the session's
    /// registry, however long a loaded host takes over that, so the turn's
    /// next request carries the end.
    fn held_foreground_call(release: &Path) -> serde_json::Value {
        serde_json::json!({
            "command": format!(
                "while [ ! -f '{}' ]; do sleep 0.05; done",
                release.display()
            ),
            "timeout_secs": HELD_JOB_TIMEOUT_SECS,
        })
    }

    /// A WholeBlob host unable to rebase could leave rounds 2 and 3
    /// without a checkpoint. The upgraded host can checkpoint round 2, but
    /// this proves nothing about a job originally submitted in round 3.
    #[tokio::test]
    async fn an_unversioned_run_does_not_duplicate_a_later_shell_job() {
        use meerkat_core::{
            RunCheckpointAuthority, RunCheckpointReceipt, RunId, RunResumePoint,
            SessionCheckpointer, SessionRunCursor, WholeBlobProvisionalTailAuthority,
        };

        struct Checkpoints;

        #[async_trait::async_trait]
        impl SessionCheckpointer for Checkpoints {
            async fn checkpoint_run(
                &self,
                session: &mut Session,
                run_id: &RunId,
                previous: Option<&RunCheckpointReceipt>,
            ) -> Result<Option<RunCheckpointReceipt>, meerkat_core::AgentError> {
                let sequence = previous.map_or(1, |prior| prior.candidate_sequence() + 1);
                let authority = WholeBlobProvisionalTailAuthority::issued(
                    session.id().clone(),
                    1,
                    "base".to_owned(),
                    run_id.clone(),
                    format!("candidate-{sequence}"),
                    sequence,
                )
                .expect("contiguous tail");
                Ok(Some(
                    RunCheckpointReceipt::issued(
                        RunCheckpointAuthority::WholeBlob(authority),
                        format!("digest-{sequence}"),
                        session.messages().len() as u64,
                    )
                    .expect("receipt"),
                ))
            }
        }

        let host = Host::open("legacy-submission").await;
        let mut build = meerkat::AgentBuildConfig::new(session_request().model);
        build.realm_id = Some(meerkat_core::RealmId::parse(REALM).expect("realm"));
        build.llm_client_override = Some(host.stand_in.clone());
        build.checkpointer = Some(Arc::new(Checkpoints));
        build.detached_job_store_override = Some(host.job_store.clone());
        build.blob_store_override = Some(host.blob_store.clone());
        build.shell_job_delivery_projector_override =
            Some(Arc::new(meerkat::JobOutboxProjector::new_for_realm(
                host.job_store.clone(),
                host.runtime_inbox.clone(),
                REALM.to_owned(),
            )));
        let mut config = Config::default();
        config.shell = host.shell.clone();
        let mut agent = AgentFactory::new(host.temp.path().join("upgrade"))
            .shell(true)
            .build_agent(build, &config)
            .await
            .expect("standalone agent with durable jobs");
        let session = agent.session().id().clone();

        // Direct dispatch uses the released session + call id key. Seed a
        // real completed job in that namespace without a process marker.
        let args = serde_json::json!({"command":"true", "background":true, "timeout_secs":30});
        let old = agent
            .dispatch_external_tool_call(meerkat_core::ToolCall::new(
                "fc_0".to_owned(),
                "shell".to_owned(),
                args.clone(),
            ))
            .await
            .expect("seed earlier submission");
        assert!(!old.result.is_error, "{:?}", old.result);
        let old_id = job_id_in(&old.result.text_content()).expect("legacy job id");
        assert!(matches!(
            host.durable_terminal_within(&old_id, JOB_END_BOUND).await,
            Some(meerkat::JobTerminalResult::Succeeded { .. })
        ));

        let run = RunId::new();
        let cursor = SessionRunCursor::new(run.clone(), vec![], 1, RunResumePoint::AwaitingModel);
        agent
            .session_mut()
            .push(Message::User(meerkat_core::types::UserMessage::text(
                START_PROMPT,
            )));
        agent
            .session_mut()
            .set_run_cursor(&cursor)
            .expect("legacy cursor");
        let previous = Checkpoints
            .checkpoint_run(agent.session_mut(), &run, None)
            .await
            .expect("checkpoint")
            .expect("receipt");
        host.stand_in
            .push("earlier", "shell", serde_json::json!({"command":"true"}));
        host.stand_in.push("fc_0", "shell", args.clone());
        agent
            .resume_run(cursor, previous, None, None, Vec::new())
            .await
            .expect("resume");
        let answer = host
            .stand_in
            .answer("fc_0")
            .expect("later call was answered");
        assert!(
            answer.contains("outcome_uncertain") && answer.contains(&old_id),
            "{answer}"
        );
        let jobs = host
            .job_store
            .list_for_origin(REALM, &session, 10)
            .await
            .expect("jobs");
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].job_id.as_str(), old_id);
        assert_eq!(jobs[0].machine_state.attempt_count, 1);

        // A new run on the same session may reuse the provider id.
        host.stand_in.push("fc_0", "shell", args);
        agent.run(START_PROMPT.into()).await.expect("fresh run");
        let jobs = host
            .job_store
            .list_for_origin(REALM, &session, 10)
            .await
            .expect("fresh jobs");
        assert_eq!(jobs.len(), 2);
        let new = jobs
            .iter()
            .find(|job| job.job_id.as_str() != old_id)
            .expect("fresh job id");
        assert!(matches!(
            host.durable_terminal_within(new.job_id.as_str(), JOB_END_BOUND)
                .await,
            Some(meerkat::JobTerminalResult::Succeeded { .. })
        ));
    }

    /// A provider can number calls from zero on every response. Even an
    /// identical command in a later round is a new submission. A changed
    /// command must not conflict with an earlier round's submission either.
    async fn jobs_for_reused_call_id(tool: &'static str, args: serde_json::Value) {
        let host = Host::open(tool).await;
        let agent = host.agent().await;
        let mut changed = args.clone();
        changed["timeout_secs"] = serde_json::json!(60);
        for call in [args.clone(), args, changed] {
            host.stand_in.push("fc_0", tool, call);
        }
        assert_eq!(agent.host_prompt(START_PROMPT).await, "completed");

        let jobs = host
            .job_store
            .list_for_origin(REALM, &agent.session_id, 10)
            .await
            .expect("read the session's durable jobs");
        assert_eq!(jobs.len(), 3, "one {tool} job per round");
        for job in jobs {
            assert_eq!(job.spec.tool.name(), tool);
            let result = host
                .durable_terminal_within(job.job_id.as_str(), JOB_END_BOUND)
                .await;
            assert!(
                matches!(result, Some(meerkat::JobTerminalResult::Succeeded { .. })),
                "the {tool} job should succeed: {result:?}"
            );
        }
    }

    #[tokio::test]
    async fn reused_call_id_across_rounds_starts_each_background_shell_job() {
        jobs_for_reused_call_id(
            "shell",
            serde_json::json!({"command": "true", "background": true, "timeout_secs": 30}),
        )
        .await;
    }

    #[tokio::test]
    async fn reused_call_id_across_rounds_starts_each_monitor() {
        jobs_for_reused_call_id(
            "monitor_start",
            serde_json::json!({
                "command": "printf '%s\\n' '{\"type\":\"complete\"}'",
                "timeout_secs": 30,
            }),
        )
        .await;
    }

    /// The acceptance row. The agent starts a background job in its own turn
    /// and goes idle; the job's end, and nothing else, gives it one run; the
    /// agent's observed next action in that run is derived from the matched
    /// result: the stand-in's call carries the result the record of THIS job
    /// holds. A twin job of the same agent with another result shows another
    /// action, so the action cannot come from anywhere but the record.
    #[tokio::test]
    async fn an_agents_background_job_end_wakes_it_into_a_turn_that_carries_the_result() {
        const FIRST_RESULT: &str = "r1-first-result-4f1c";
        const TWIN_RESULT: &str = "r1-twin-result-9b7e";
        let host = Host::open("R1").await;
        let row = host.row;
        let agent = host.agent().await;
        host.stand_in.on_job_block(OnJobBlock::UseResult);

        for (round, call_id, result) in [
            ("first", "r1_start", FIRST_RESULT),
            ("twin", "r1_twin_start", TWIN_RESULT),
        ] {
            let release = host.temp.path().join(format!("RELEASE-{round}"));
            let job_id = agent
                .start_held_job(call_id, &held_job(&release, result))
                .await;

            // Idle, by reads that are not the stand-in's: the start turn's
            // own completion returned above, the service says no turn runs,
            // and for a window with the job still held nothing asks the
            // model anything.
            let requests_idle = host.stand_in.calls();
            let acts_idle = host.stand_in.acted().len();
            let active_before = agent.is_active().await;
            tokio::time::sleep(Duration::from_secs(1)).await;
            let requests_while_held = host.stand_in.calls() - requests_idle;
            println!(
                "OBS {row} {round}: before the release the service says is_active={active_before:?}; model requests in 1 s with the job held: {requests_while_held}"
            );
            assert_eq!(active_before, Some(false), "the agent was not idle");
            assert_eq!(requests_while_held, 0, "the idle agent asked the model");
            assert_eq!(
                host.stand_in.result_used_for(&job_id),
                None,
                "the agent acted on a result before the job ended"
            );

            // The job's own end is the only thing that happens from here on:
            // the row sends no input and reads no job status until the new
            // run is over.
            let released_at = host.now();
            std::fs::write(&release, b"go").expect("release the job");
            let woke = host.request_after(requests_idle, JOB_END_BOUND).await;
            // The woken run is waited for until it is over, however long a
            // loaded host takes over it. The quiet window after it is for a
            // second run.
            let run_over = agent
                .no_run_in_flight_by(released_at, Instant::now() + TURN_BOUND)
                .await;
            tokio::time::sleep(QUIET_WINDOW).await;
            agent.print_events(released_at);

            let new_requests = host.stand_in.calls() - requests_idle;
            let runs_started = agent.events_named("run_started", released_at);
            let runs_completed = agent.events_named("run_completed", released_at);
            let first = host.stand_in.request(requests_idle).unwrap_or_default();
            let blocks = job_blocks(new_part(&first));
            let acted: Vec<Acted> = host.stand_in.acted().split_off(acts_idle);
            let used = host.stand_in.result_used_for(&job_id);
            println!(
                "OBS {row} {round}: after the release (+{released_at} ms) woke={woke}; no run in flight before the quiet window: {run_over}; new model requests {new_requests}; runs started {runs_started}, completed {runs_completed}"
            );
            println!(
                "OBS {row} {round}: job blocks in the new part of the first new request: {blocks:?}"
            );
            println!(
                "OBS {row} {round}: user messages in the new part of that request: {:?}",
                user_texts(new_part(&first))
            );
            println!(
                "OBS {row} {round}: the agent's next action: {acted:?}; the result it used for {job_id}: {used:?}"
            );

            assert!(woke, "the job's end started no model request");
            assert_eq!(runs_started, 1, "the end did not start exactly one run");
            assert_eq!(runs_completed, 1, "the new run did not complete");
            let record: Vec<&JobBlock> = blocks.iter().filter(|block| block.persisted).collect();
            assert_eq!(
                record.len(),
                1,
                "the new run's first request does not hold exactly one durable job record"
            );
            assert_eq!(
                record[0].job_id, job_id,
                "the record names another job than the start answer"
            );
            assert_eq!(record[0].status, JobEndStatus::Completed);
            assert_eq!(
                blocks.len(),
                1,
                "the request tells the job's end a second time beside its record: {blocks:?}"
            );
            assert_eq!(
                record[0].detail.as_deref(),
                Some(result),
                "the record does not carry this job's result"
            );
            assert!(
                blocks.iter().all(|block| block.job_id == job_id),
                "the request names a job other than the one that ended"
            );
            assert!(
                user_texts(new_part(&first)).is_empty(),
                "a user message is newer than the agent's last answer"
            );
            // The observed next action, derived from the matched result.
            assert_eq!(acted.len(), 1, "the agent did not act exactly once");
            assert_eq!(
                acted[0].request, requests_idle,
                "the action was not taken in the new run's first request"
            );
            assert_eq!(acted[0].block.job_id, job_id);
            assert!(acted[0].block.persisted);
            assert_eq!(
                used.as_deref(),
                Some(result),
                "the agent's next action did not use this job's result"
            );
            assert!(
                host.stand_in.answer(&acted[0].call_id).is_some(),
                "the agent's action was not answered"
            );
            assert_eq!(
                new_requests, 2,
                "the new run made other requests than the record's and the action's answer"
            );
        }
        assert_eq!(
            user_texts(
                &host
                    .stand_in
                    .request(host.stand_in.calls() - 1)
                    .unwrap_or_default()
            ),
            [START_PROMPT, START_PROMPT],
            "the transcript holds a user message other than the two start prompts"
        );
    }

    /// A job that waits for `release`, prints `token` and writes `finished`.
    fn held_job_with_marker(release: &Path, token: &str, finished: &Path) -> String {
        format!(
            "while [ ! -f '{}' ]; do sleep 0.05; done; printf {token}; echo done > '{}'",
            release.display(),
            finished.display()
        )
    }

    /// How many of the requests the stand-in was sent hold a durable job
    /// record: the content only a job end's own run is given.
    fn durable_records_in_any_request(host: &Host) -> usize {
        (0..host.stand_in.calls())
            .filter_map(|index| host.stand_in.request(index))
            .filter(|messages| job_blocks(messages).iter().any(|block| block.persisted))
            .count()
    }

    #[tokio::test]
    async fn a_job_whose_session_was_taken_down_starts_no_run_when_it_ends() {
        let host = Host::open("R2").await;
        let row = host.row;
        let agent = host.agent().await;
        let release = host.temp.path().join("RELEASE");
        let finished = host.temp.path().join("FINISHED");
        let job_id = agent
            .start_job(
                "r2_start",
                &held_job_with_marker(&release, "r2-token", &finished),
            )
            .await;
        let requests_idle = host.stand_in.calls();

        host.take_down(&agent.session_id).await;
        let (after_take_down, _) = host.durable(&job_id).await;
        println!("OBS {row} the job's durable record after the take-down: {after_take_down}");
        std::fs::write(&release, b"go").expect("release the job");
        let process_finished = host.wait_for_file(&finished, Duration::from_secs(3)).await;
        let terminal = host.durable_terminal_within(&job_id, JOB_END_BOUND).await;
        let unasked = host.requests_in_quiet_window(requests_idle).await;
        let (at_the_end, _) = host.durable(&job_id).await;
        println!(
            "OBS {row} after the release: the job's own process finished: {process_finished:?}; the durable terminal {terminal:?}; model requests {unasked}; the durable record: {at_the_end}"
        );

        assert!(
            process_finished.is_some() && terminal.is_some(),
            "the job did not end: the row shows nothing"
        );
        assert_eq!(
            unasked, 0,
            "the end of a job whose session was taken down asked the model"
        );
    }

    #[tokio::test]
    async fn a_job_taken_over_by_a_rebuilt_session_starts_no_run_when_it_ends() {
        let host = Host::open("R3").await;
        let row = host.row;
        let agent = host.agent().await;
        let release = host.temp.path().join("RELEASE");
        let finished = host.temp.path().join("FINISHED");
        let job_id = agent
            .start_job(
                "r3_start",
                &held_job_with_marker(&release, "r3-token", &finished),
            )
            .await;

        // The registration the agent started the job under is replaced: the
        // live session is taken down and the stored session is built again.
        host.take_down(&agent.session_id).await;
        let rebuilt = host.rebuild(&agent.session_id).await;
        let (after_rebuild, _) = host.durable(&job_id).await;
        println!("OBS {row} the job's durable record after the rebuild: {after_rebuild}");

        std::fs::write(&release, b"go").expect("release the job");
        let process_finished = host.wait_for_file(&finished, Duration::from_secs(3)).await;
        let terminal = host.durable_terminal_within(&job_id, JOB_END_BOUND).await;
        println!(
            "OBS {row} after the release: the job's own process finished: {process_finished:?}; the durable terminal: {terminal:?}"
        );
        let requests_before_recovery = host.stand_in.calls();
        let unasked_before_recovery = host
            .requests_in_quiet_window(requests_before_recovery)
            .await;
        println!(
            "OBS {row} model requests on the rebuilt session before its recovery pass ran: {unasked_before_recovery}"
        );

        // The rebuilt session's recovery pass runs at its first model-call
        // boundary: one host turn in which the stand-in reads the job's
        // status. The pass registers the ended job with the new registration.
        host.stand_in.push(
            "r3_status",
            "shell_job_status",
            serde_json::json!({ "job_id": job_id }),
        );
        let recovery_turn_from = host.now();
        let outcome = rebuilt.host_prompt("read the job's status").await;
        let status_answer = host.stand_in.answer("r3_status");
        println!(
            "OBS {row} the status answer on the rebuilt session: {}",
            clip(status_answer.as_deref().unwrap_or("NO ANSWER"))
        );
        let requests_after_turn = host.stand_in.calls();
        let unasked = host.requests_in_quiet_window(requests_after_turn).await;
        rebuilt.print_events(recovery_turn_from);
        let runs = rebuilt.events_named("run_started", recovery_turn_from);
        let noticed = rebuilt.events_named("background_job_completed", recovery_turn_from);
        let records = durable_records_in_any_request(&host);
        println!(
            "OBS {row} the rebuilt session: job-end events since the host's turn began {noticed}; runs started since then {runs}; model requests after that turn {unasked}; durable job records in any request {records}"
        );

        assert!(terminal.is_some(), "the job did not end");
        assert_eq!(
            unasked_before_recovery, 0,
            "the end asked the model before the rebuilt session used its shell"
        );
        assert_eq!(outcome, "completed", "the host's turn did not complete");
        assert!(
            status_answer.is_some_and(|answer| answer.contains(&job_id)),
            "the rebuilt session's shell does not know the job: its recovery pass did not run"
        );
        assert_eq!(
            noticed, 1,
            "the new registration was not told the job's end once: the recovery pass registered nothing"
        );
        assert_eq!(
            records, 0,
            "a request held a wake's durable record for the taken-over job"
        );
        assert_eq!(runs, 1, "a run other than the host's own turn started");
        assert_eq!(
            unasked, 0,
            "the taken-over job's end started a run on the rebuilt session"
        );
    }

    #[tokio::test]
    async fn another_sessions_job_wakes_no_run_here() {
        let host = Host::open("R4").await;
        let row = host.row;
        let here = host.agent().await;
        let other = host.agent().await;
        assert_eq!(here.host_prompt("say ok").await, "completed");
        let release = host.temp.path().join("RELEASE");
        let job_id = other
            .start_held_job("r4_start", &held_job(&release, "r4-token"))
            .await;
        let requests_idle = host.stand_in.calls();

        let released_at = host.now();
        std::fs::write(&release, b"go").expect("release the job");
        let woke = host.request_after(requests_idle, JOB_END_BOUND).await;
        tokio::time::sleep(QUIET_WINDOW).await;
        here.print_events(released_at);
        other.print_events(released_at);
        let runs_here = here.events_named("run_started", released_at);
        let runs_other = other.events_named("run_started", released_at);
        let job_events_here = here.job_events(&job_id).len();
        println!(
            "OBS {row} after the release: woke={woke}; runs started here {runs_here}, on the starter {runs_other}; events naming the job here {job_events_here}"
        );

        assert!(woke, "the job's end woke nobody: the row shows nothing");
        assert_eq!(runs_other, 1, "the starter did not get its one run");
        assert_eq!(runs_here, 0, "another session's job started a run here");
        assert_eq!(job_events_here, 0, "another session's job was noticed here");
    }

    #[tokio::test]
    async fn a_job_the_host_started_starts_no_run_when_it_ends() {
        let host = Host::open("R5").await;
        let row = host.row;
        let agent = host.agent().await;
        assert_eq!(agent.host_prompt("say ok").await, "completed");
        let requests_idle = host.stand_in.calls();
        let from = host.now();

        // The host's own route: a job manager on the session's own operation
        // registry, started by the host and not by the session's tool call.
        let manager = host.host_route_manager(&agent.session_id).await;
        let job_id = manager
            .spawn_job_for_call("sleep 1; printf r5-token", None, 30, "r5-host-call")
            .await
            .expect("the host starts a background job for the session")
            .to_string();
        println!("OBS {row} the host started {job_id} for the session at +{from} ms");
        let terminal = host.durable_terminal_within(&job_id, JOB_END_BOUND).await;
        let unasked = host.requests_in_quiet_window(requests_idle).await;
        agent.print_events(from);
        let runs = agent.events_named("run_started", from);
        let registered = host
            .adapter
            .ops_lifecycle_registry(&agent.session_id)
            .await
            .is_some();
        println!(
            "OBS {row} the host's job: the durable terminal {terminal:?}; runs started {runs}; model requests {unasked}; the session still has a registration: {registered}"
        );

        assert!(
            matches!(terminal, Some(meerkat::JobTerminalResult::Succeeded { .. })),
            "the host's job did not end"
        );
        assert_eq!(runs, 0, "the host's job started a run");
        assert_eq!(unasked, 0, "the host's job asked the model");
    }

    /// An end that starts no run is still told. A background operation that
    /// only the session's registry holds (it has no record of its own, as a
    /// detached wait of the mob tools has none) ends while the session is
    /// idle: no run starts, nothing asks the model, and the idle
    /// registration retires. The session is built again for its next
    /// prompt, and that prompt's first request tells the end.
    #[tokio::test]
    async fn an_end_that_starts_no_run_on_an_idle_session_is_told_at_the_next_prompt() {
        use meerkat_core::ops_lifecycle::{
            OperationId, OperationKind, OperationResult, OperationSpec, OpsLifecycleRegistry,
        };
        const NAME: &str = "u1 background operation 5d1e";
        let host = Host::open("U1").await;
        let row = host.row;
        let agent = host.agent().await;
        let prompt_from = host.now();
        assert_eq!(agent.host_prompt("say ok").await, "completed");
        assert!(
            agent
                .no_run_in_flight_by(prompt_from, Instant::now() + TURN_BOUND)
                .await,
            "the initial run did not end before the operation ended"
        );
        let requests_idle = host.stand_in.calls();
        let from = host.now();

        let registry = host
            .adapter
            .ops_lifecycle_registry(&agent.session_id)
            .await
            .expect("the session's own operation registry");
        let operation = OperationId::new();
        registry
            .register_operation(OperationSpec {
                id: operation.clone(),
                kind: OperationKind::BackgroundToolOp,
                owner_session_id: agent.session_id.clone(),
                display_name: NAME.to_string(),
                source_label: "u1".to_string(),
                operation_source: None,
                child_session_id: None,
                expect_peer_channel: false,
            })
            .expect("the operation is registered");
        registry
            .provisioning_succeeded(&operation)
            .expect("the operation starts");
        registry
            .complete_operation(
                &operation,
                OperationResult {
                    id: operation.clone(),
                    content: "u1-result".to_string(),
                    is_error: false,
                    duration_ms: 0,
                    tokens_used: 0,
                },
            )
            .expect("the operation ends");
        drop(registry);

        let unasked = host.requests_in_quiet_window(requests_idle).await;
        // The idle registration retires: the row waits until it is gone. One
        // read of the map after the window can find it while its unregister
        // still runs, and a prompt sent to it then is refused as not ready.
        let still_registered = !host.automatically_unloaded(&agent.session_id).await;
        assert_eq!(
            host.stand_in.calls() - requests_idle,
            unasked,
            "automatic unloading asked the model after the quiet window"
        );
        agent.print_events(from);
        let runs = agent.events_named("run_started", from);
        println!(
            "OBS {row} the operation ended with the session idle: runs started {runs}; model requests since {unasked}; the session still has its registration: {still_registered}"
        );
        assert_eq!(runs, 0, "the end started a run");
        assert_eq!(unasked, 0, "the end asked the model");
        assert!(
            !still_registered,
            "staging: the idle session was not unloaded after the end"
        );

        // The session is built again for its next prompt, as a host builds
        // it.
        let next = host.rebuild(&agent.session_id).await;
        let told_from = host.now();
        assert_eq!(next.host_prompt("say ok").await, "completed");
        let first = host.stand_in.request(requests_idle).unwrap_or_default();
        let told = job_blocks(new_part(&first));
        // Every request of the prompt, by what its new part told: the end
        // is news once.
        let told_as_news: Vec<(usize, Vec<JobBlock>)> = (requests_idle..host.stand_in.calls())
            .filter_map(|index| Some((index, job_blocks(new_part(&host.stand_in.request(index)?)))))
            .filter(|(_, blocks)| !blocks.is_empty())
            .collect();
        println!(
            "OBS {row} the next prompt: job blocks in the new part of its first request {told:?}; requests whose new part told a job {told_as_news:?}"
        );

        assert_eq!(
            told.len(),
            1,
            "the next prompt's first request does not tell the end once"
        );
        assert_eq!(told[0].status, JobEndStatus::Completed);
        assert!(
            !told[0].persisted,
            "the end was given as a record to act on"
        );
        assert_eq!(
            told_as_news.len(),
            1,
            "the end was news in more than one request of the next prompt"
        );

        // Told, the end is owed nothing more. The prompt after it goes to
        // the registration that told the end when that one still serves, and
        // to a new one when it has left: either way it tells no job.
        assert!(
            next.no_run_in_flight_by(told_from, Instant::now() + TURN_BOUND)
                .await,
            "the run that told the end did not end before the quiet window"
        );
        let requests_told = host.stand_in.calls();
        let quiet = host.requests_in_quiet_window(requests_told).await;
        let again = host.serving_or_rebuilt(next).await;
        assert_eq!(again.host_prompt("say ok").await, "completed");
        let told_again: Vec<(usize, Vec<JobBlock>)> = (requests_told..host.stand_in.calls())
            .filter_map(|index| Some((index, job_blocks(new_part(&host.stand_in.request(index)?)))))
            .filter(|(_, blocks)| !blocks.is_empty())
            .collect();
        println!(
            "OBS {row} the prompt after that: model requests in the quiet window {quiet}; requests whose new part told a job {told_again:?}"
        );
        assert_eq!(quiet, 0, "the told end asked the model");
        assert!(
            told_again.is_empty(),
            "the end was told again at a later prompt"
        );
    }

    /// A shell job is never told as terminated by the unloading of its
    /// session. Two shell jobs the host started for the session: one ends
    /// while the session is idle, the other is still running when the idle
    /// session is unloaded, so the unloading ends its operation while the
    /// job runs on. A shell job's end is told from the job's own record and
    /// its operation is no untold end of the registry, so the unloaded
    /// registration keeps no state of either. The session is built again
    /// and prompted while the long job runs, and again after it ended: no
    /// request tells the running job as ended, none tells a job as
    /// terminated, and none tells a job twice. What these prompts tell of
    /// the two ends is printed and not judged here: the rows on a job that
    /// runs across a stopped registration's end judge when a record's end
    /// is told.
    #[tokio::test]
    async fn a_job_still_running_at_the_unload_is_never_told_as_terminated() {
        let host = Host::open("U3").await;
        let row = host.row;
        let agent = host.agent().await;
        let prompt_from = host.now();
        assert_eq!(agent.host_prompt("say ok").await, "completed");
        assert!(
            agent
                .no_run_in_flight_by(prompt_from, Instant::now() + TURN_BOUND)
                .await,
            "the initial run did not end before the host started its jobs"
        );
        let requests_idle = host.stand_in.calls();
        let from = host.now();
        let told_as_news = |range: std::ops::Range<usize>| -> Vec<(usize, Vec<JobBlock>)> {
            range
                .filter_map(|index| {
                    Some((index, job_blocks(new_part(&host.stand_in.request(index)?))))
                })
                .filter(|(_, blocks)| !blocks.is_empty())
                .collect()
        };

        let manager = host.host_route_manager(&agent.session_id).await;
        let release = host.temp.path().join("RELEASE-LONG");
        let running = manager
            .spawn_job_for_call(
                &held_job(&release, "u3-long"),
                None,
                HELD_JOB_TIMEOUT_SECS,
                "u3-long-call",
            )
            .await
            .expect("the host starts the long job for the session")
            .to_string();
        let ended = manager
            .spawn_job_for_call("printf u3-short", None, 30, "u3-short-call")
            .await
            .expect("the host starts the short job for the session")
            .to_string();
        let short_terminal = host.durable_terminal_within(&ended, JOB_END_BOUND).await;
        let unasked = host.requests_in_quiet_window(requests_idle).await;
        let still_registered = !host.automatically_unloaded(&agent.session_id).await;
        assert_eq!(
            host.stand_in.calls() - requests_idle,
            unasked,
            "automatic unloading asked the model after the quiet window"
        );
        agent.print_events(from);
        let runs = agent.events_named("run_started", from);
        let (long_phase, long_snapshot) = host.durable(&running).await;
        println!(
            "OBS {row} the short job {ended}: terminal {short_terminal:?}; the long job {running}: {long_phase}, terminal {:?}; runs started {runs}; model requests since {unasked}; the session still has its registration: {still_registered}",
            long_snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.terminal_result.clone())
        );
        assert!(
            matches!(
                short_terminal,
                Some(meerkat::JobTerminalResult::Succeeded { .. })
            ),
            "the short job did not end"
        );
        assert_eq!(runs, 0, "a host's job started a run");
        assert_eq!(unasked, 0, "a host's job asked the model");
        assert!(
            long_snapshot.is_some_and(|snapshot| snapshot.terminal_result.is_none()),
            "staging: the long job is no longer running at the unload"
        );
        assert!(
            !still_registered,
            "staging: the idle session was not unloaded while the long job ran"
        );

        // The session is built again while the long job still runs.
        let next = host.rebuild(&agent.session_id).await;
        assert_eq!(next.host_prompt("say ok").await, "completed");
        let first_prompt = told_as_news(requests_idle..host.stand_in.calls());
        let (long_phase, long_snapshot) = host.durable(&running).await;
        println!(
            "OBS {row} the next prompt, the long job {long_phase}: requests whose new part told a job {first_prompt:?}"
        );
        assert!(
            long_snapshot.is_some_and(|snapshot| snapshot.terminal_result.is_none()),
            "staging: the long job ended before the next prompt was judged"
        );

        // The long job ends only after the rebuilt prompt was judged.
        std::fs::write(&release, b"go").expect("release the long job");
        let long_terminal = host
            .durable_terminal_within(&running, JOB_END_BOUND * 4)
            .await;
        let requests_after_first = host.stand_in.calls();
        let quiet = host.requests_in_quiet_window(requests_after_first).await;
        let again = if host.adapter.contains_session(&next.session_id).await {
            next
        } else {
            host.rebuild(&next.session_id).await
        };
        assert_eq!(again.host_prompt("say ok").await, "completed");
        let second_prompt = told_as_news(requests_after_first..host.stand_in.calls());
        println!(
            "OBS {row} the long job's terminal {long_terminal:?}; model requests in the quiet window {quiet}; the prompt after it: requests whose new part told a job {second_prompt:?}"
        );
        drop(manager);

        assert!(
            matches!(
                long_terminal,
                Some(meerkat::JobTerminalResult::Succeeded { .. })
            ),
            "the long job did not end"
        );
        let first_blocks: Vec<&JobBlock> =
            first_prompt.iter().flat_map(|(_, blocks)| blocks).collect();
        let second_blocks: Vec<&JobBlock> = second_prompt
            .iter()
            .flat_map(|(_, blocks)| blocks)
            .collect();
        // A block names its job by the id of what told it (an operation's id
        // from the registry's feed, a job's id from its record), so the
        // blocks are counted and not matched by a job's id: while the long
        // job runs only the short job's end can be told, and over both
        // prompts each of the two ends at most once.
        assert!(
            first_blocks.len() <= 1,
            "the next prompt told more than the one job that had ended: {first_blocks:?}"
        );
        assert!(
            first_blocks.len() + second_blocks.len() <= 2,
            "a job's end was told more than once: {first_blocks:?}, then {second_blocks:?}"
        );
        for block in first_blocks.iter().chain(&second_blocks) {
            assert_eq!(
                block.status,
                JobEndStatus::Completed,
                "a job that completed was told with another end: {block:?}"
            );
        }
    }

    /// The mixed case: an end with no record beside a shell job that runs
    /// on. A background operation that only the session's registry holds
    /// ends while the session is idle, and a shell job the host started for
    /// the session is still running when the idle session is unloaded. The
    /// registration keeps its operations for the untold end, without the
    /// shell job's operation: the session built again is told the end with
    /// no record at its next prompt, once, and is never told that the
    /// running job ended or was terminated, at that prompt or at the one
    /// after the job's real end.
    #[tokio::test]
    async fn an_untold_end_beside_a_running_shell_job_is_told_alone() {
        use meerkat_core::ops_lifecycle::{
            OperationId, OperationKind, OperationResult, OperationSpec, OpsLifecycleRegistry,
        };
        const NAME: &str = "u4 background operation 7c2a";
        let host = Host::open("U4").await;
        let row = host.row;
        let agent = host.agent().await;
        let prompt_from = host.now();
        assert_eq!(agent.host_prompt("say ok").await, "completed");
        assert!(
            agent
                .no_run_in_flight_by(prompt_from, Instant::now() + TURN_BOUND)
                .await,
            "the initial run did not end before the host started its jobs"
        );
        let requests_idle = host.stand_in.calls();
        let from = host.now();
        let told_as_news = |range: std::ops::Range<usize>| -> Vec<(usize, Vec<JobBlock>)> {
            range
                .filter_map(|index| {
                    Some((index, job_blocks(new_part(&host.stand_in.request(index)?))))
                })
                .filter(|(_, blocks)| !blocks.is_empty())
                .collect()
        };

        let manager = host.host_route_manager(&agent.session_id).await;
        let release = host.temp.path().join("RELEASE-LONG");
        let running = manager
            .spawn_job_for_call(
                &held_job(&release, "u4-long"),
                None,
                HELD_JOB_TIMEOUT_SECS,
                "u4-long-call",
            )
            .await
            .expect("the host starts the long job for the session")
            .to_string();
        let registry = host
            .adapter
            .ops_lifecycle_registry(&agent.session_id)
            .await
            .expect("the session's own operation registry");
        let operation = OperationId::new();
        registry
            .register_operation(OperationSpec {
                id: operation.clone(),
                kind: OperationKind::BackgroundToolOp,
                owner_session_id: agent.session_id.clone(),
                display_name: NAME.to_string(),
                source_label: "u4".to_string(),
                operation_source: None,
                child_session_id: None,
                expect_peer_channel: false,
            })
            .expect("the operation is registered");
        registry
            .provisioning_succeeded(&operation)
            .expect("the operation starts");
        registry
            .complete_operation(
                &operation,
                OperationResult {
                    id: operation.clone(),
                    content: "u4-result".to_string(),
                    is_error: false,
                    duration_ms: 0,
                    tokens_used: 0,
                },
            )
            .expect("the operation ends");
        drop(registry);

        let unasked = host.requests_in_quiet_window(requests_idle).await;
        let still_registered = !host.automatically_unloaded(&agent.session_id).await;
        assert_eq!(
            host.stand_in.calls() - requests_idle,
            unasked,
            "automatic unloading asked the model after the quiet window"
        );
        agent.print_events(from);
        let runs = agent.events_named("run_started", from);
        let (long_phase, long_snapshot) = host.durable(&running).await;
        println!(
            "OBS {row} the operation ended with the session idle; the long job {running}: {long_phase}; runs started {runs}; model requests since {unasked}; the session still has its registration: {still_registered}"
        );
        assert_eq!(runs, 0, "the end started a run");
        assert_eq!(unasked, 0, "the end asked the model");
        assert!(
            long_snapshot.is_some_and(|snapshot| snapshot.terminal_result.is_none()),
            "staging: the long job is no longer running at the unload"
        );
        assert!(
            !still_registered,
            "staging: the idle session was not unloaded while the long job ran"
        );

        // The session is built again while the long job still runs.
        let next = host.rebuild(&agent.session_id).await;
        assert_eq!(next.host_prompt("say ok").await, "completed");
        let first_prompt = told_as_news(requests_idle..host.stand_in.calls());
        let (long_phase, long_snapshot) = host.durable(&running).await;
        println!(
            "OBS {row} the next prompt, the long job {long_phase}: requests whose new part told a job {first_prompt:?}"
        );
        assert!(
            long_snapshot.is_some_and(|snapshot| snapshot.terminal_result.is_none()),
            "staging: the long job ended before the next prompt was judged"
        );

        // The long job ends only after the rebuilt prompt was judged.
        std::fs::write(&release, b"go").expect("release the long job");
        let long_terminal = host
            .durable_terminal_within(&running, JOB_END_BOUND * 4)
            .await;
        let requests_after_first = host.stand_in.calls();
        let quiet = host.requests_in_quiet_window(requests_after_first).await;
        let again = if host.adapter.contains_session(&next.session_id).await {
            next
        } else {
            host.rebuild(&next.session_id).await
        };
        assert_eq!(again.host_prompt("say ok").await, "completed");
        let second_prompt = told_as_news(requests_after_first..host.stand_in.calls());
        println!(
            "OBS {row} the long job's terminal {long_terminal:?}; model requests in the quiet window {quiet}; the prompt after it: requests whose new part told a job {second_prompt:?}"
        );
        drop(manager);

        assert!(
            matches!(
                long_terminal,
                Some(meerkat::JobTerminalResult::Succeeded { .. })
            ),
            "the long job did not end"
        );
        assert_eq!(
            first_prompt.len(),
            1,
            "the end with no record was not news in exactly one request of the next prompt"
        );
        assert_eq!(
            first_prompt[0].0, requests_idle,
            "the end was not told in the next prompt's first request"
        );
        let first_blocks = &first_prompt[0].1;
        assert_eq!(
            first_blocks.len(),
            1,
            "the next prompt told something else than the one end with no record: {first_blocks:?}"
        );
        // The block names the operation that ended: it is the end with no
        // record and not the running job told as ended.
        assert_eq!(
            first_blocks[0].job_id,
            operation.to_string(),
            "the next prompt told another end than the operation's"
        );
        assert_eq!(first_blocks[0].status, JobEndStatus::Completed);
        assert!(
            !first_blocks[0].persisted,
            "the end was given as a record to act on"
        );
        // At most the long job's own end, once, and not the operation's
        // again.
        let second_blocks: Vec<&JobBlock> = second_prompt
            .iter()
            .flat_map(|(_, blocks)| blocks)
            .collect();
        assert!(
            second_blocks.len() <= 1,
            "the prompt after the long job's end told more than that end: {second_blocks:?}"
        );
        for block in second_blocks {
            assert_ne!(
                block.job_id,
                operation.to_string(),
                "the end with no record was told again at a later prompt"
            );
            assert_eq!(
                block.status,
                JobEndStatus::Completed,
                "the job that completed was told with another end: {block:?}"
            );
        }
    }

    /// A shell job that still runs when its session's registration is
    /// stopped and then taken down. The unregister of a stopped registration
    /// keeps the operations snapshot by its own verdict, in the form the
    /// teardown last stored, which holds the running job's operation as
    /// ended by the teardown. The session is built again and prompted while
    /// the job runs, and prompted again after the job has ended.
    ///
    /// Answers the job blocks that were news in the requests of the first
    /// prompt, and those of the quiet window after the job's end with the
    /// second prompt; then the model requests made in that quiet window, and
    /// whether the session built again still had its registration at the
    /// window's end. Only one job exists, so every block is about it; a
    /// block's id is the id of what told the end, so the rows judge counts
    /// and statuses.
    async fn told_around_the_end_of_a_job_running_across_a_stopped_registrations_end(
        row: &'static str,
    ) -> (Vec<JobBlock>, Vec<JobBlock>, usize, bool) {
        let host = Host::open(row).await;
        let agent = host.agent().await;
        assert_eq!(agent.host_prompt("say ok").await, "completed");
        let told_as_news = |range: std::ops::Range<usize>| -> Vec<(usize, Vec<JobBlock>)> {
            range
                .filter_map(|index| {
                    Some((index, job_blocks(new_part(&host.stand_in.request(index)?))))
                })
                .filter(|(_, blocks)| !blocks.is_empty())
                .collect()
        };

        let manager = host.host_route_manager(&agent.session_id).await;
        let running = manager
            .spawn_job_for_call("sleep 20; printf u5-long", None, 120, "u5-long-call")
            .await
            .expect("the host starts the long job for the session")
            .to_string();

        // The registration is stopped, then taken down, while the job runs.
        let stopped = host
            .adapter
            .stop_runtime_executor(&agent.session_id, "u5: the session is stopped")
            .await;
        println!("OBS {row} the stop of the session's runtime: {stopped:?}");
        host.take_down(&agent.session_id).await;
        let (long_phase, long_snapshot) = host.durable(&running).await;
        println!("OBS {row} after the take-down the long job {running}: {long_phase}");
        assert!(
            long_snapshot.is_some_and(|snapshot| snapshot.terminal_result.is_none()),
            "staging: the long job is no longer running at the take-down"
        );

        // The session is built again while the long job still runs.
        let requests_at_rebuild = host.stand_in.calls();
        let next = host.rebuild(&agent.session_id).await;
        assert_eq!(next.host_prompt("say ok").await, "completed");
        let first_prompt = told_as_news(requests_at_rebuild..host.stand_in.calls());
        let (long_phase, long_snapshot) = host.durable(&running).await;
        println!(
            "OBS {row} the next prompt, the long job {long_phase}: requests whose new part told a job {first_prompt:?}"
        );
        assert!(
            long_snapshot.is_some_and(|snapshot| snapshot.terminal_result.is_none()),
            "staging: the long job ended before the next prompt was judged"
        );

        // The long job ends; the prompt after it.
        let long_terminal = host
            .durable_terminal_within(&running, JOB_END_BOUND * 4)
            .await;
        let requests_after_first = host.stand_in.calls();
        let quiet = host.requests_in_quiet_window(requests_after_first).await;
        let loaded_after_the_end = host.adapter.contains_session(&next.session_id).await;
        let again = if loaded_after_the_end {
            next
        } else {
            host.rebuild(&next.session_id).await
        };
        assert_eq!(again.host_prompt("say ok").await, "completed");
        let second_prompt = told_as_news(requests_after_first..host.stand_in.calls());
        println!(
            "OBS {row} the long job's terminal {long_terminal:?}; model requests in the quiet window {quiet}; the session still has its registration: {loaded_after_the_end}; the prompt after it: requests whose new part told a job {second_prompt:?}"
        );
        drop(manager);

        assert!(
            matches!(
                long_terminal,
                Some(meerkat::JobTerminalResult::Succeeded { .. })
            ),
            "staging: the long job did not end"
        );
        (
            first_prompt
                .into_iter()
                .flat_map(|(_, blocks)| blocks)
                .collect(),
            second_prompt
                .into_iter()
                .flat_map(|(_, blocks)| blocks)
                .collect(),
            quiet,
            loaded_after_the_end,
        )
    }

    /// A shell job's end is told from the job's own record, so a session
    /// built again after its stopped registration's end is not told that
    /// the job ended while the job still runs: the prompt it gets then
    /// tells no job.
    #[tokio::test]
    async fn a_job_running_across_a_stopped_registrations_end_is_not_told_as_ended_while_it_runs() {
        let (while_it_runs, ..) =
            told_around_the_end_of_a_job_running_across_a_stopped_registrations_end("U5").await;
        assert!(
            while_it_runs.is_empty(),
            "the prompt after the stopped registration's end told the job that still ran: {while_it_runs:?}"
        );
    }

    /// And once the job has ended, its record's end is told to the session
    /// built again: once, as completed, at the prompt after the end. The
    /// job's worker belongs to the registration that was taken down, which
    /// refuses the end; it asks the session's present manager to read at its
    /// next model-call boundary and does nothing else. So the end starts no
    /// run and asks the model nothing while the session is idle, and the
    /// idle session keeps its registration.
    #[tokio::test]
    async fn a_job_running_across_a_stopped_registrations_end_is_told_once_when_it_has_ended() {
        let (_, after_its_end, asked_while_idle, loaded_after_the_end) =
            told_around_the_end_of_a_job_running_across_a_stopped_registrations_end("U6").await;
        assert_eq!(
            asked_while_idle, 0,
            "the end of a job whose starting registration is gone asked the model"
        );
        assert!(
            loaded_after_the_end,
            "the end of the job unloaded the idle session built again"
        );
        assert_eq!(
            after_its_end.len(),
            1,
            "the job's end was not told once at the prompt after it: {after_its_end:?}"
        );
        assert_eq!(
            after_its_end[0].status,
            JobEndStatus::Completed,
            "the job that completed was told with another end: {:?}",
            after_its_end[0]
        );
    }

    #[tokio::test]
    async fn a_job_that_ends_while_its_agents_turn_runs_starts_no_second_run() {
        let host = Host::open("R6").await;
        let row = host.row;
        let agent = host.agent().await;
        // One turn: the agent starts a short job, then runs a foreground
        // command that the row holds until the job's end is in the session's
        // registry, so the job ends while the turn runs.
        let busy = host.temp.path().join("R6-BUSY-GO");
        host.stand_in.push(
            "r6_start",
            "shell",
            serde_json::json!({ "command": "printf r6-token", "background": true }),
        );
        host.stand_in
            .push("r6_busy", "shell", held_foreground_call(&busy));
        let from = host.now();
        let (outcome, ended_in_the_turn) = tokio::join!(
            agent.host_prompt(START_PROMPT),
            agent.let_go_once_its_job_ended("r6_start", &busy)
        );
        assert!(
            ended_in_the_turn,
            "staging: the job's end did not reach the session's registry while the turn's call was held"
        );
        let job_id = job_id_in(&host.stand_in.answer("r6_start").unwrap_or_default())
            .expect("the start call's answer names no job id");
        let requests_after_turn = host.stand_in.calls();
        let unasked = host.requests_in_quiet_window(requests_after_turn).await;
        agent.print_events(from);
        let runs = agent.events_named("run_started", from);
        // The requests whose new part named the job, with what they held.
        let told: Vec<(usize, Vec<JobBlock>)> = (0..host.stand_in.calls())
            .filter_map(|index| {
                let messages = host.stand_in.request(index)?;
                let blocks: Vec<JobBlock> = job_blocks(new_part(&messages))
                    .into_iter()
                    .filter(|block| block.job_id == job_id)
                    .collect();
                (!blocks.is_empty()).then_some((index, blocks))
            })
            .collect();
        let records = durable_records_in_any_request(&host);
        println!(
            "OBS {row} job {job_id}: the turn {outcome}; runs started {runs}; model requests after the turn {unasked}; requests whose new part named the job: {told:?}; durable job records in any request {records}"
        );

        assert_eq!(outcome, "completed");
        assert_eq!(
            told.len(),
            1,
            "the running turn's own requests did not carry the job's notice once"
        );
        assert!(
            told[0].0 < requests_after_turn,
            "the notice did not arrive within the running turn"
        );
        assert_eq!(told[0].1.len(), 1);
        assert_eq!(told[0].1[0].status, JobEndStatus::Completed);
        assert_eq!(
            records, 0,
            "the running turn was given a wake's durable record"
        );
        assert_eq!(runs, 1, "the job's end started a second run");
        assert_eq!(unasked, 0, "the job's end asked the model after the turn");
    }

    #[tokio::test]
    async fn one_job_end_starts_at_most_one_run_and_leaves_one_record() {
        let host = Host::open("R7").await;
        let row = host.row;
        let agent = host.agent().await;
        let from = host.now();
        let release = host.temp.path().join("RELEASE-JOB");
        let job_id = agent
            .start_held_job_until_idle("r7_start", &release, "r7-token")
            .await;
        let requests_idle = host.stand_in.calls();
        std::fs::write(&release, b"go").expect("release the idle agent's job");
        let woke = host.request_after(requests_idle, JOB_END_BOUND).await;
        assert!(
            agent
                .no_run_in_flight_by(from, Instant::now() + TURN_BOUND)
                .await,
            "the job-end run did not end before the quiet window"
        );
        // Twice the quiet window: a second run for the same end would show.
        tokio::time::sleep(QUIET_WINDOW * 2).await;
        let runs_before_prompt = agent.events_named("run_started", from);
        // A later turn of the host's: the same end must not come again, as
        // a record or as a plain notice.
        let requests_before_prompt = host.stand_in.calls();
        let outcome = agent.host_prompt("anything else?").await;
        let told_again: Vec<(usize, Vec<JobBlock>)> = (requests_before_prompt
            ..host.stand_in.calls())
            .filter_map(|index| {
                let messages = host.stand_in.request(index)?;
                let blocks: Vec<JobBlock> = job_blocks(new_part(&messages))
                    .into_iter()
                    .filter(|block| block.job_id == job_id)
                    .collect();
                (!blocks.is_empty()).then_some((index, blocks))
            })
            .collect();
        let last = host
            .stand_in
            .request(host.stand_in.calls() - 1)
            .unwrap_or_default();
        let records: Vec<JobBlock> = job_blocks(&last)
            .into_iter()
            .filter(|block| block.persisted)
            .collect();
        let after_prompt = host.stand_in.calls();
        let unasked = host.requests_in_quiet_window(after_prompt).await;
        agent.print_events(from);
        let runs = agent.events_named("run_started", from);
        let acted = host.stand_in.acted();
        println!(
            "OBS {row} job {job_id}: woke={woke}; runs started before the host's second prompt {runs_before_prompt}, in all {runs}; durable records in the last request {records:?}; job blocks in the new part of the later turn's requests {told_again:?}; acts {}; model requests after the last turn {unasked}",
            acted.len()
        );

        assert!(woke, "the job's end started no run");
        assert_eq!(
            runs_before_prompt, 2,
            "the start turn and one run for the end, no more"
        );
        assert_eq!(outcome, "completed");
        assert_eq!(runs, 3, "the host's second prompt and nothing else");
        assert_eq!(
            records.len(),
            1,
            "the transcript does not hold the job's durable record exactly once"
        );
        assert_eq!(records[0].job_id, job_id);
        assert!(
            told_again.is_empty(),
            "the later turn was told the job's end again: {told_again:?}"
        );
        assert_eq!(unasked, 0);
    }

    #[tokio::test]
    async fn a_failed_job_of_the_agents_own_starts_a_run_that_says_failed() {
        let host = Host::open("R8").await;
        let row = host.row;
        let agent = host.agent().await;
        let from = host.now();
        let job_id = agent
            .start_job_with(
                "r8_start",
                serde_json::json!({ "command": "sleep 60", "background": true, "timeout_secs": 2 }),
            )
            .await;
        let requests_idle = host.stand_in.calls();
        let woke = host.request_after(requests_idle, JOB_END_BOUND).await;
        tokio::time::sleep(QUIET_WINDOW).await;
        agent.print_events(from);
        let first = host.stand_in.request(requests_idle).unwrap_or_default();
        let blocks = job_blocks(new_part(&first));
        let runs = agent.events_named("run_started", from);
        let (durable, _) = host.durable(&job_id).await;
        println!(
            "OBS {row} job {job_id}: woke={woke}; runs started {runs}; job blocks in the new run's first request: {blocks:?}; the durable record: {durable}"
        );

        assert!(woke, "the failed job's end started no run");
        assert_eq!(runs, 2, "the start turn and one run for the failure");
        let record: Vec<&JobBlock> = blocks.iter().filter(|block| block.persisted).collect();
        assert_eq!(record.len(), 1);
        assert_eq!(record[0].job_id, job_id);
        assert_eq!(
            record[0].status,
            JobEndStatus::Failed,
            "the run does not say the job failed"
        );
    }

    /// The chain is a bounded behaviour: at most eight job-end turns in a
    /// row, then the ordinary notice. The agent also holds one long job of
    /// its own the whole time, so the registration keeps serving past the
    /// bound. The system's own prompt (a detached job's completion record)
    /// then gets its turn and does NOT reopen the chain: a job started in
    /// that turn ends and starts no run. A host prompt on the SAME session
    /// reopens it, and the held job still gets its own turn at the end.
    #[tokio::test]
    async fn a_chain_of_job_end_runs_stops_at_eight_until_a_prompt_is_admitted() {
        let host = Host::open("R9").await;
        let row = host.row;
        let agent = host.agent().await;
        let release = host.temp.path().join("RELEASE");
        let held = agent
            .start_job_with(
                "r9_held",
                held_background_job(&held_job(&release, "r9-held-result")),
            )
            .await;

        // Every wake starts another job: an agent that never stops by itself.
        host.stand_in.on_job_block(OnJobBlock::StartAnotherJob);
        let from = host.now();
        let first_release = host.temp.path().join("CHAIN-FIRST-GO");
        agent
            .start_job_with(
                "r9_start",
                held_background_job(&held_job(&first_release, "chained")),
            )
            .await;

        // The chain runs until an end starts no run. Read from facts, not
        // from the clock (a loaded host stretches every pause): a job of the
        // chain ends only when the row lets it, and the row lets it once the
        // run that started it is over, so its end is never told inside that
        // run. The first job goes when the start turn is over; then, eight
        // times: wait for the stand-in's next act, for the answer that names
        // the job it started, for that run to be over, and let that job go.
        // The eighth such job's end is the ninth of the chain: wait for it,
        // and only then watch the quiet window, in which a ninth job-end
        // run would show.
        let chain_deadline = Instant::now() + Duration::from_mins(5);
        let mut eighth_job = None;
        if agent.no_run_in_flight_by(from, chain_deadline).await {
            std::fs::write(&first_release, b"go").expect("let the chain's first job go");
            for act in 0..8 {
                while host.stand_in.acted().len() <= act && Instant::now() < chain_deadline {
                    tokio::time::sleep(SAMPLE).await;
                }
                let Some(call_id) = host
                    .stand_in
                    .acted()
                    .get(act)
                    .map(|done| done.call_id.clone())
                else {
                    break;
                };
                let mut started = None;
                while Instant::now() < chain_deadline {
                    started = host
                        .stand_in
                        .answer(&call_id)
                        .and_then(|answer| job_id_in(&answer));
                    if started.is_some() {
                        break;
                    }
                    tokio::time::sleep(SAMPLE).await;
                }
                if started.is_none() || !agent.no_run_in_flight_by(from, chain_deadline).await {
                    break;
                }
                std::fs::write(host.stand_in.chained_job_release(act), b"go")
                    .expect("let a job of the chain go");
                if act == 7 {
                    eighth_job = started;
                }
            }
        }
        let eighth_ended = match eighth_job.as_deref() {
            Some(job_id) => host
                .durable_terminal_within(job_id, JOB_END_BOUND)
                .await
                .is_some(),
            None => false,
        };
        tokio::time::sleep(QUIET_WINDOW).await;
        let runs = agent.events_named("run_started", from);
        let chained = host.stand_in.acted().len();
        println!(
            "OBS {row} the eighth job the stand-in started: {eighth_job:?}; it ended: {eighth_ended}"
        );
        let registered = host
            .adapter
            .ops_lifecycle_registry(&agent.session_id)
            .await
            .is_some();
        println!(
            "OBS {row} the chain stopped at +{} ms: runs started {runs} (the start turn and {} for job ends); jobs the stand-in started from a job block {chained}; the session still has its registration: {registered}",
            host.now(),
            runs.saturating_sub(1)
        );

        // The system's own prompt: a content input whose origin is the
        // system. It gets its turn, in which the stand-in (still starting a
        // job for every job block) starts one more job. The chain stays
        // stopped: that job's end starts no run.
        let system_from = host.now();
        let acts_before_system = host.stand_in.acted().len();
        let system_prompt = Input::Prompt(PromptInput::detached_job_completed(
            "job:r9-the-systems-own",
            meerkat_core::types::SystemNoticeMessage::persisted_background_job(
                "fork_off",
                "r9-the-systems-own",
                JobEndStatus::Completed,
                "the-systems-result".to_string(),
            ),
        ));
        let system_turn = match host
            .adapter
            .accept_input_with_completion(&agent.session_id, system_prompt)
            .await
        {
            Err(error) => format!("REFUSED at admission: {error:?}"),
            Ok((_outcome, None)) => "accepted without a completion handle".to_string(),
            Ok((_outcome, Some(handle))) => {
                match tokio::time::timeout(TURN_BOUND, handle.wait()).await {
                    Ok(Ok(CompletionOutcome::Completed(_))) => "completed".to_string(),
                    Ok(Ok(other)) => format!("other outcome: {other:?}"),
                    Ok(Err(error)) => format!("waiter error: {error:?}"),
                    Err(_) => "timed out".to_string(),
                }
            }
        };
        let started_in_system_turn: Vec<String> = host
            .stand_in
            .acted()
            .split_off(acts_before_system)
            .iter()
            .filter_map(|act| host.stand_in.answer(&act.call_id))
            .filter_map(|answer| job_id_in(&answer))
            .collect();
        // The jobs of the system's turn are jobs of the chain too: each
        // waits for the row, which lets them go now that the turn is over.
        for act in acts_before_system..host.stand_in.acted().len() {
            std::fs::write(host.stand_in.chained_job_release(act), b"go")
                .expect("let a job of the system's turn go");
        }
        let mut ended_after_system = Vec::new();
        for job_id in &started_in_system_turn {
            ended_after_system.push(
                host.durable_terminal_within(job_id, JOB_END_BOUND)
                    .await
                    .is_some(),
            );
        }
        tokio::time::sleep(QUIET_WINDOW).await;
        let runs_after_system = agent.events_named("run_started", system_from);
        println!(
            "OBS {row} the system's own prompt at +{system_from} ms: its turn {system_turn}; jobs the stand-in started in it {started_in_system_turn:?}; each ended {ended_after_system:?}; runs started since the prompt, a quiet window after the last end: {runs_after_system}"
        );

        // A prompt on the same session: the chain may start again. The
        // stand-in now only reads a job's status, so the row ends.
        host.stand_in.on_job_block(OnJobBlock::ReadStatus);
        let prompt_from = host.now();
        let release_after_prompt = host.temp.path().join("AFTER-THE-PROMPT-GO");
        let job_after_prompt = agent
            .start_job_with(
                "r9_again",
                held_background_job(&held_job(&release_after_prompt, "after-the-prompt")),
            )
            .await;
        // The job ends when the row lets it, after the turn that started it:
        // its end finds the agent idle and is the end of a new run.
        let start_turn_over = agent
            .no_run_in_flight_by(prompt_from, Instant::now() + TURN_BOUND)
            .await;
        let requests_after_prompt = host.stand_in.calls();
        std::fs::write(&release_after_prompt, b"go").expect("let the job after the prompt go");
        let woke_again = host
            .request_after(requests_after_prompt, JOB_END_BOUND)
            .await;
        // The run that end started is waited for until it is over: the row
        // counts the requests made so far once it is, and a request of that
        // run must not be taken for the held job's.
        let run_after_prompt_over = agent
            .no_run_in_flight_by(prompt_from, Instant::now() + TURN_BOUND)
            .await;
        tokio::time::sleep(QUIET_WINDOW).await;
        agent.print_events(prompt_from);
        let runs_after_prompt = agent.events_named("run_started", prompt_from);
        let first_after = host
            .stand_in
            .request(requests_after_prompt)
            .unwrap_or_default();
        let record_after: Vec<JobBlock> = job_blocks(new_part(&first_after))
            .into_iter()
            .filter(|block| block.persisted)
            .collect();
        println!(
            "OBS {row} after the host's prompt on the same session: job {job_after_prompt}; its end woke the agent: {woke_again}; no run in flight before the quiet window: {run_after_prompt_over}; runs started since the prompt {runs_after_prompt}; the durable record in the new run's first request: {record_after:?}"
        );

        // The job the agent held through all of it ends last.
        let requests_before_release = host.stand_in.calls();
        let release_from = host.now();
        std::fs::write(&release, b"go").expect("release the held job");
        let held_woke = host
            .request_after(requests_before_release, JOB_END_BOUND)
            .await;
        tokio::time::sleep(QUIET_WINDOW).await;
        let held_record: Vec<JobBlock> = job_blocks(new_part(
            &host
                .stand_in
                .request(requests_before_release)
                .unwrap_or_default(),
        ))
        .into_iter()
        .filter(|block| block.persisted)
        .collect();
        println!(
            "OBS {row} the held job {held}: its end woke the agent: {held_woke}; runs started since its release {}; its record: {held_record:?}",
            agent.events_named("run_started", release_from)
        );

        assert!(
            eighth_ended,
            "the eighth chained job did not end, so the bound was not reached"
        );
        assert_eq!(
            runs, 9,
            "the start turn and exactly eight runs for job ends, then none"
        );
        assert_eq!(chained, 8, "each of the eight runs started one more job");
        assert!(
            registered,
            "the ninth end's notice-only wake retired the registration the agent's own job runs in"
        );
        assert_eq!(
            system_turn, "completed",
            "the system's own prompt got no turn"
        );
        assert!(
            !started_in_system_turn.is_empty(),
            "no job was started in the system's turn, so its end shows nothing"
        );
        assert!(
            ended_after_system.iter().all(|ended| *ended),
            "a job started in the system's turn did not end: {ended_after_system:?}"
        );
        assert_eq!(
            runs_after_system, 1,
            "the system's own prompt reopened the chain: a job's end after it started a run"
        );
        assert!(
            start_turn_over,
            "the turn that started the job after the prompt was not over"
        );
        assert!(
            woke_again,
            "after a prompt on the same session a job's end did not start a run again"
        );
        assert_eq!(
            runs_after_prompt, 2,
            "the host's turn and one run for the job it started"
        );
        assert_eq!(record_after.len(), 1);
        assert_eq!(record_after[0].job_id, job_after_prompt);
        assert!(held_woke, "the held job's end started no run");
        assert_eq!(held_record.len(), 1);
        assert_eq!(held_record[0].job_id, held);
        assert_eq!(held_record[0].detail.as_deref(), Some("r9-held-result"));
    }

    /// A notice-only wake that comes first does not take the agent's turn
    /// away. The agent's own job is still running when a job the host
    /// started for the session ends: that end is a notice and starts no run,
    /// and the registration keeps serving because the agent's job is still
    /// owed its turn. The agent's job then ends and starts its one run.
    #[tokio::test]
    async fn an_own_job_keeps_its_turn_after_a_notice_only_wake_for_another_job() {
        let host = Host::open("R11").await;
        let row = host.row;
        let agent = host.agent().await;
        host.stand_in.on_job_block(OnJobBlock::UseResult);
        let release = host.temp.path().join("RELEASE");
        let own = agent
            .start_held_job("r11_start", &held_job(&release, "r11-own-result"))
            .await;
        let requests_idle = host.stand_in.calls();
        let from = host.now();

        // The host's job ends first: a notice-only wake.
        let manager = host.host_route_manager(&agent.session_id).await;
        let hosts = manager
            .spawn_job_for_call("sleep 1; printf r11-host-result", None, 30, "r11-host-call")
            .await
            .expect("the host starts a background job for the session")
            .to_string();
        let hosts_terminal = host.durable_terminal_within(&hosts, JOB_END_BOUND).await;
        let unasked = host.requests_in_quiet_window(requests_idle).await;
        let registered = host
            .adapter
            .ops_lifecycle_registry(&agent.session_id)
            .await
            .is_some();
        let (own_record_then, _) = host.durable(&own).await;
        println!(
            "OBS {row} the host's job {hosts} ended first: {hosts_terminal:?}; model requests since {unasked}; runs started {}; the session still has its registration: {registered}; the agent's own job then: {own_record_then}",
            agent.events_named("run_started", from)
        );

        // Then the agent's own job ends.
        let released_at = host.now();
        std::fs::write(&release, b"go").expect("release the job");
        let woke = host.request_after(requests_idle, JOB_END_BOUND).await;
        tokio::time::sleep(QUIET_WINDOW).await;
        agent.print_events(from);
        let runs = agent.events_named("run_started", released_at);
        let first = host.stand_in.request(requests_idle).unwrap_or_default();
        let record: Vec<JobBlock> = job_blocks(new_part(&first))
            .into_iter()
            .filter(|block| block.persisted)
            .collect();
        let used = host.stand_in.result_used_for(&own);
        println!(
            "OBS {row} the agent's own job {own}: woke={woke}; runs started since its release {runs}; its record: {record:?}; the result the agent used: {used:?}"
        );

        assert!(
            matches!(
                hosts_terminal,
                Some(meerkat::JobTerminalResult::Succeeded { .. })
            ),
            "the host's job did not end first"
        );
        assert_eq!(unasked, 0, "the host's job asked the model");
        assert!(
            registered,
            "the notice-only wake retired the registration the agent's own job runs in"
        );
        assert!(woke, "the agent's own job ended and started no run");
        assert_eq!(runs, 1, "the agent's own job did not start exactly one run");
        assert_eq!(record.len(), 1);
        assert_eq!(record[0].job_id, own);
        assert_eq!(used.as_deref(), Some("r11-own-result"));
        assert_eq!(
            host.stand_in.result_used_for(&hosts),
            None,
            "the agent acted on the host's job as on a result of its own"
        );
    }

    /// A job that waited for a slot. The session may run one operation at a
    /// time, and a job the host started for the session holds that place
    /// when the agent starts a background job of its own: the agent's job
    /// waits, and the agent goes idle. The host's job ends first: that end
    /// is a notice, starts no run, and does not retire the registration,
    /// which owes the waiting job its turn. The agent's job then starts,
    /// runs and ends, and the idle agent gets one run whose first request
    /// carries that job's record; the agent acts on the record's result with
    /// no prompt, as it does for a job that started at once.
    #[tokio::test]
    async fn a_job_that_waited_for_a_slot_wakes_its_agent_into_a_turn_that_carries_the_result() {
        const RESULT: &str = "q1-queued-result-7c2d";
        let host = Host::open_with_session_limit("Q1", 1).await;
        let row = host.row;
        let agent = host.agent().await;
        host.stand_in.on_job_block(OnJobBlock::UseResult);
        assert_eq!(agent.host_prompt("say ok").await, "completed");

        // The host's own job holds the session's one place.
        let release_holder = host.temp.path().join("RELEASE-holder");
        let manager = host.host_route_manager(&agent.session_id).await;
        let holder = manager
            .spawn_job_for_call(
                &held_job(&release_holder, "q1-holder-result"),
                None,
                HELD_JOB_TIMEOUT_SECS,
                "q1-host-call",
            )
            .await
            .expect("the host starts a background job for the session")
            .to_string();

        // The agent's own job: over the limit, so it waits.
        let release_own = host.temp.path().join("RELEASE-own");
        let own = agent
            .start_held_job("q1_start", &held_job(&release_own, RESULT))
            .await;
        let receipt = host.stand_in.answer("q1_start").unwrap_or_default();
        let (own_record_waiting, _) = host.durable(&own).await;
        let requests_idle = host.stand_in.calls();
        let active_before = agent.is_active().await;
        let from = host.now();
        println!(
            "OBS {row} the host's job {holder} holds the session's one place; the agent's own job {own} waits: {own_record_waiting}; is_active={active_before:?}"
        );
        assert!(
            receipt.contains("It has not started"),
            "the agent's own job did not wait for a slot: {}",
            clip(&receipt)
        );
        assert_eq!(active_before, Some(false), "the agent was not idle");

        // The host's job ends first, while the agent's job has not started.
        std::fs::write(&release_holder, b"go").expect("release the host's job");
        let holder_terminal = host.durable_terminal_within(&holder, JOB_END_BOUND).await;
        let unasked = host.requests_in_quiet_window(requests_idle).await;
        let registered = host
            .adapter
            .ops_lifecycle_registry(&agent.session_id)
            .await
            .is_some();
        let (own_record_then, _) = host.durable(&own).await;
        println!(
            "OBS {row} the host's job ended first: {holder_terminal:?}; model requests since {unasked}; runs started {}; the session still has its registration: {registered}; the agent's own job then: {own_record_then}",
            agent.events_named("run_started", from)
        );

        // Then the agent's own job, started by the queue, ends.
        let released_at = host.now();
        std::fs::write(&release_own, b"go").expect("release the agent's job");
        let woke = host.request_after(requests_idle, JOB_END_BOUND).await;
        tokio::time::sleep(QUIET_WINDOW).await;
        agent.print_events(from);
        let runs = agent.events_named("run_started", released_at);
        let first = host.stand_in.request(requests_idle).unwrap_or_default();
        let record: Vec<JobBlock> = job_blocks(new_part(&first))
            .into_iter()
            .filter(|block| block.persisted)
            .collect();
        let used = host.stand_in.result_used_for(&own);
        println!(
            "OBS {row} the agent's own job {own}: woke={woke}; runs started since its release {runs}; its record: {record:?}; user messages in the new part: {:?}; the result the agent used: {used:?}",
            user_texts(new_part(&first))
        );

        assert!(
            matches!(
                holder_terminal,
                Some(meerkat::JobTerminalResult::Succeeded { .. })
            ),
            "the host's job did not end first"
        );
        assert_eq!(unasked, 0, "the host's job asked the model");
        assert!(
            registered,
            "the end of the host's job retired the registration the waiting job is owed its turn in"
        );
        assert!(woke, "the job that waited ended and started no run");
        assert_eq!(runs, 1, "the job that waited did not start exactly one run");
        assert_eq!(
            record.len(),
            1,
            "the new run's first request does not hold exactly one durable job record"
        );
        assert_eq!(record[0].job_id, own);
        assert_eq!(record[0].status, JobEndStatus::Completed);
        assert_eq!(
            record[0].detail.as_deref(),
            Some(RESULT),
            "the record does not carry this job's result"
        );
        assert!(
            user_texts(new_part(&first)).is_empty(),
            "a user message is newer than the agent's last answer"
        );
        assert_eq!(
            used.as_deref(),
            Some(RESULT),
            "the agent's next action did not use this job's result"
        );
        assert_eq!(
            host.stand_in.result_used_for(&holder),
            None,
            "the agent acted on the host's job as on a result of its own"
        );
    }

    /// The control of the row above. The agent's job waits for a slot, and
    /// the session is taken down and built again before the job starts: the
    /// registration that took the job's call is gone. The rebuilt session's
    /// tools start the job at its first shell job call, and it runs and
    /// ends. That end starts no run and nothing asks the model, and the
    /// agent never acts on the job's result: a prompt that follows is given
    /// no record of the job to act on. What that prompt's requests hold of
    /// the end is printed and not judged here.
    #[tokio::test]
    async fn a_job_that_waited_for_a_slot_and_started_after_a_rebuild_starts_no_run() {
        const RESULT: &str = "q2-queued-result-3e9a";
        let host = Host::open_with_session_limit("Q2", 1).await;
        let row = host.row;
        let agent = host.agent().await;
        host.stand_in.on_job_block(OnJobBlock::UseResult);
        assert_eq!(agent.host_prompt("say ok").await, "completed");

        let release_holder = host.temp.path().join("RELEASE-holder");
        let manager = host.host_route_manager(&agent.session_id).await;
        // Both jobs are held by the row, with a timeout it cannot outlast:
        // on the shell's default of 30 seconds a slow run of the row lets
        // the host's job end by its timeout, or the waiting job by its own.
        let holder = manager
            .spawn_job_for_call(
                &held_job(&release_holder, "q2-holder-result"),
                None,
                HELD_JOB_TIMEOUT_SECS,
                "q2-host-call",
            )
            .await
            .expect("the host starts a background job for the session")
            .to_string();
        let release_own = host.temp.path().join("RELEASE-own");
        let finished = host.temp.path().join("FINISHED-own");
        let own = agent
            .start_job_with(
                "q2_start",
                held_background_job(&held_job_with_marker(&release_own, RESULT, &finished)),
            )
            .await;
        let receipt = host.stand_in.answer("q2_start").unwrap_or_default();
        assert!(
            receipt.contains("It has not started"),
            "the agent's own job did not wait for a slot: {}",
            clip(&receipt)
        );

        // The registration that took the job's call is replaced while the
        // job waits.
        host.take_down(&agent.session_id).await;
        let rebuilt = host.rebuild(&agent.session_id).await;
        let (after_rebuild, _) = host.durable(&own).await;
        println!(
            "OBS {row} the host's job {holder} still runs; the waiting job's durable record after the rebuild: {after_rebuild}"
        );

        // The rebuilt session's first shell job call runs the pass over its
        // queue: nothing of the new registration holds the place, so the
        // job starts.
        host.stand_in.push(
            "q2_status",
            "shell_job_status",
            serde_json::json!({ "job_id": own }),
        );
        let status_from = host.now();
        let outcome = rebuilt.host_prompt("read the job's status").await;
        let status_answer = host.stand_in.answer("q2_status");
        println!(
            "OBS {row} the status answer on the rebuilt session: {}",
            clip(status_answer.as_deref().unwrap_or("NO ANSWER"))
        );
        assert_eq!(outcome, "completed", "the host's turn did not complete");
        assert!(
            rebuilt
                .no_run_in_flight_by(status_from, Instant::now() + TURN_BOUND)
                .await,
            "the status run did not end before the job was released"
        );

        // The job ends with the agent idle.
        let requests_idle = host.stand_in.calls();
        let released_at = host.now();
        std::fs::write(&release_own, b"go").expect("release the agent's job");
        let process_finished = host.wait_for_file(&finished, JOB_END_BOUND).await;
        let terminal = host.durable_terminal_within(&own, JOB_END_BOUND).await;
        let unasked = host.requests_in_quiet_window(requests_idle).await;
        // Judged before the wait below: a job that did not run and end on
        // the rebuilt session retires nothing.
        assert!(
            process_finished.is_some(),
            "the waiting job was not started by the rebuilt session"
        );
        assert!(
            matches!(terminal, Some(meerkat::JobTerminalResult::Succeeded { .. })),
            "the job did not end"
        );
        // An end outside a run retires an idle registration that is owed no
        // turn: the row waits until it is gone. One read of the map after
        // the window can find it while its unregister still runs, and a
        // prompt sent to it then is refused as not ready.
        let still_registered = !host.automatically_unloaded(&agent.session_id).await;
        assert_eq!(
            host.stand_in.calls() - requests_idle,
            unasked,
            "automatic unloading asked the model after the quiet window"
        );
        rebuilt.print_events(released_at);
        let runs = rebuilt.events_named("run_started", released_at);
        println!(
            "OBS {row} the job started after the rebuild: its process finished {process_finished:?}; the durable terminal {terminal:?}; runs started since its release {runs}; model requests since {unasked}; the result the agent used: {:?}",
            host.stand_in.result_used_for(&own)
        );
        assert_eq!(runs, 0, "the end started a run on the rebuilt session");
        assert_eq!(unasked, 0, "the end asked the model");

        // A prompt that follows: the session is built again for it, as a
        // host builds it.
        println!(
            "OBS {row} the rebuilt session still has its registration after the end: {still_registered}"
        );
        assert!(
            !still_registered,
            "staging: the idle session was not unloaded after the end"
        );
        let next = host.rebuild(&agent.session_id).await;
        assert_eq!(next.host_prompt("say ok").await, "completed");
        let reported: Vec<JobBlock> = (requests_idle..host.stand_in.calls())
            .filter_map(|index| host.stand_in.request(index))
            .flat_map(|messages| job_blocks(&messages))
            .filter(|block| block.job_id == own)
            .collect();
        println!("OBS {row} the job's end in the requests of the next prompt: {reported:?}");
        std::fs::write(&release_holder, b"go").expect("release the host's job");

        assert!(
            reported.iter().all(|block| !block.persisted),
            "the end was given to the next prompt as a record to act on: {reported:?}"
        );
        assert_eq!(
            host.stand_in.result_used_for(&own),
            None,
            "the agent acted on the job's result"
        );
    }

    /// Two of the agent's own jobs end together. Both end while the turn
    /// that started them is still waiting for its last answer, so neither is
    /// told in that turn; when the turn ends, one run carries the record of
    /// each, each with its own id and result, the agent acts on each result,
    /// and each record stays in the transcript once.
    #[tokio::test]
    async fn two_own_jobs_that_end_together_get_one_run_with_a_record_each() {
        let host = Host::open("R12").await;
        let row = host.row;
        let agent = host.agent().await;
        host.stand_in.on_job_block(OnJobBlock::UseResult);
        let release = host.temp.path().join("RELEASE");
        let answer = host.temp.path().join("ANSWER");
        for (call_id, result) in [
            ("r12_first", "r12-first-result"),
            ("r12_second", "r12-second-result"),
        ] {
            host.stand_in.push(
                call_id,
                "shell",
                held_background_job(&held_job(&release, result)),
            );
        }
        // The turn's last answer waits for the row.
        *host.stand_in.hold_answer_until.lock().expect("hold answer") = Some(answer.clone());
        let from = host.now();
        let (outcome, (first, second)) = futures::future::join(agent.host_prompt(START_PROMPT), async {
            // The third request is the turn's last: both start calls are
            // answered by then.
            assert!(
                host.request_after(2, TURN_BOUND).await,
                "the turn did not reach its last request"
            );
            let job_of = |call_id: &str| {
                job_id_in(&host.stand_in.answer(call_id).unwrap_or_default())
                    .expect("the start call's answer names no job id")
            };
            let (first, second) = (job_of("r12_first"), job_of("r12_second"));
            std::fs::write(&release, b"go").expect("release both jobs");
            let first_end = host.durable_terminal_within(&first, JOB_END_BOUND).await;
            let second_end = host.durable_terminal_within(&second, JOB_END_BOUND).await;
            // Both ends are in the session's registry before the turn may
            // end.
            let registry_deadline = Instant::now() + JOB_END_BOUND;
            let first_in_the_registry = agent
                .end_in_the_registry_by(&first, registry_deadline)
                .await;
            let second_in_the_registry = agent
                .end_in_the_registry_by(&second, registry_deadline)
                .await;
            println!(
                "OBS {row} both jobs ended while the turn waited for its last answer (+{} ms): {first} {first_end:?}; {second} {second_end:?}; in the session's registry: {first_in_the_registry}, {second_in_the_registry}; model requests so far {}",
                host.now(),
                host.stand_in.calls()
            );
            assert!(first_end.is_some() && second_end.is_some(), "a job did not end");
            assert!(
                first_in_the_registry && second_in_the_registry,
                "staging: an end did not reach the session's registry while the turn's last answer was held"
            );
            std::fs::write(&answer, b"go").expect("let the turn end");
            (first, second)
        })
        .await;
        assert_eq!(outcome, "completed", "the start turn did not complete");
        let requests_after_turn = host.stand_in.calls();
        assert_eq!(
            requests_after_turn, 3,
            "the start turn made a request after the jobs ended"
        );
        let turn_ended_at = host.now();
        let woke = host.request_after(requests_after_turn, JOB_END_BOUND).await;
        // The woken run acts on one result per request: it is waited for
        // until it is over, however long a loaded host takes over it. The
        // quiet window after it is for a second run.
        let run_over = agent
            .no_run_in_flight_by(turn_ended_at, Instant::now() + TURN_BOUND)
            .await;
        tokio::time::sleep(QUIET_WINDOW).await;
        agent.print_events(from);
        let runs = agent.events_named("run_started", turn_ended_at);
        let first_request = host
            .stand_in
            .request(requests_after_turn)
            .unwrap_or_default();
        let told = job_blocks(new_part(&first_request));
        let told_beside_the_records = told.iter().filter(|block| !block.persisted).count();
        let mut records: Vec<JobBlock> = told.into_iter().filter(|block| block.persisted).collect();
        records.sort_by(|a, b| a.job_id.cmp(&b.job_id));
        let used = (
            host.stand_in.result_used_for(&first),
            host.stand_in.result_used_for(&second),
        );
        println!(
            "OBS {row} after the turn ended (+{turn_ended_at} ms): woke={woke}; no run in flight before the quiet window: {run_over}; runs started {runs}; durable records in the new run's first request: {records:?}; the results the agent used: {used:?}"
        );

        // A later turn of the host's: each record is in the transcript once.
        let later = agent.host_prompt("anything else?").await;
        let last = host
            .stand_in
            .request(host.stand_in.calls() - 1)
            .unwrap_or_default();
        let kept = |job_id: &str| {
            job_blocks(&last)
                .iter()
                .filter(|block| block.persisted && block.job_id == job_id)
                .count()
        };
        println!(
            "OBS {row} a later turn {later}: records kept for {first}: {}; for {second}: {}",
            kept(&first),
            kept(&second)
        );

        assert!(woke, "the two ends started no run");
        assert_eq!(runs, 1, "the two ends did not start exactly one run");
        assert_eq!(
            told_beside_the_records, 0,
            "the request tells an end a second time beside its record"
        );
        let mut expected = [
            (first.clone(), "r12-first-result"),
            (second.clone(), "r12-second-result"),
        ];
        expected.sort();
        assert_eq!(
            records
                .iter()
                .map(|block| (block.job_id.clone(), block.status, block.detail.as_deref()))
                .collect::<Vec<_>>(),
            expected
                .iter()
                .map(|(job_id, result)| (job_id.clone(), JobEndStatus::Completed, Some(*result)))
                .collect::<Vec<_>>(),
            "the run does not carry one record per job, each with its own id and bare result"
        );
        assert_eq!(
            used,
            (
                Some("r12-first-result".to_string()),
                Some("r12-second-result".to_string())
            ),
            "the agent did not act on each job's own result"
        );
        assert_eq!(later, "completed");
        assert_eq!(
            (kept(&first), kept(&second)),
            (1, 1),
            "each record is in the transcript once"
        );
    }

    #[tokio::test]
    async fn a_job_whose_worker_was_lost_starts_no_run() {
        let host = Host::open("R8-lost").await;
        let row = host.row;
        let agent = host.agent().await;
        assert_eq!(agent.host_prompt("say ok").await, "completed");

        // A background shell job of this session whose worker was lost: its
        // attempt was claimed and the claim's lease ran out, as a host crash
        // leaves a job the agent started in an earlier life of the host.
        let receipt = host
            .jobs
            .submit(
                meerkat::JobSpec::new(
                    REALM,
                    agent.session_id.clone(),
                    meerkat::ExecutionIntentId::new(),
                    meerkat::InteractionLineageId::new(),
                    meerkat::ToolIdentity::new("shell", "v1").expect("tool"),
                    meerkat::RunnerIdentity::new("meerkat.shell", "v1").expect("runner"),
                    meerkat::RestartClass::NonResumable,
                    meerkat::CanonicalArgumentsHash::new("sha256:lost").expect("hash"),
                    meerkat::JobSubmissionKey::new("r8-lost-worker").expect("submission key"),
                )
                .with_terminal_application(meerkat::JobTerminalApplication::Producer),
            )
            .await
            .expect("submit");
        host.jobs
            .claim_attempt(
                &receipt.job_id,
                meerkat::AttemptClaim::new(
                    meerkat::WorkerId::new("worker-before-crash").expect("worker"),
                    10,
                    10_000,
                    meerkat::RunnerHandleRef::new("pid-before-crash").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        let job_id = receipt.job_id.to_string();
        let (planted, _) = host.durable(&job_id).await;
        println!("OBS {row} the job as the crash left it: {job_id}: {planted}");

        // The session's recovery pass runs when its shell is next used: one
        // host turn in which the stand-in reads the job's status.
        host.stand_in.push(
            "r8_lost_status",
            "shell_job_status",
            serde_json::json!({ "job_id": job_id }),
        );
        let from = host.now();
        let outcome = agent.host_prompt("read the job's status").await;
        println!(
            "OBS {row} the status answer: {}",
            clip(
                host.stand_in
                    .answer("r8_lost_status")
                    .as_deref()
                    .unwrap_or("NO ANSWER")
            )
        );
        let requests_after_turn = host.stand_in.calls();
        let unasked = host.requests_in_quiet_window(requests_after_turn).await;
        agent.print_events(from);
        let runs = agent.events_named("run_started", from);
        let noticed = agent.events_named("background_job_completed", from);
        let records = durable_records_in_any_request(&host);
        let (durable, snapshot) = host.durable(&job_id).await;
        println!(
            "OBS {row} the durable record after the pass: {durable}; job-end events {noticed}; runs started {runs}; model requests after the turn {unasked}; durable job records in any request {records}"
        );

        assert_eq!(outcome, "completed");
        assert_eq!(
            snapshot.and_then(|snapshot| snapshot.terminal_result),
            Some(meerkat::JobTerminalResult::WorkerLost),
            "the recovery pass did not find the worker lost"
        );
        assert_eq!(
            noticed, 1,
            "the session was not told the lost job's end once"
        );
        assert_eq!(runs, 1, "a run other than the host's own turn started");
        assert_eq!(unasked, 0, "the lost worker's end asked the model");
        assert_eq!(
            records, 0,
            "a request held a wake's durable record for the lost job"
        );
    }

    #[tokio::test]
    async fn a_requested_cancellation_starts_no_run_and_the_committed_one_starts_one() {
        let host = Host::open("R10").await;
        let row = host.row;
        let agent = host.agent().await;
        let from = host.now();
        let job_id = agent.start_job("r10_start", "sleep 300").await;
        let requests_idle = host.stand_in.calls();

        // The host records a cancel request in the job store. The request is
        // not an end: the runner observes it on its lease heartbeat, contains
        // the process and commits the terminal.
        let requested = host
            .jobs
            .request_cancel(&meerkat::JobId::new(job_id.as_str()).expect("job id"))
            .await
            .expect("request the cancel");
        let requests_at_the_request = host.stand_in.calls() - requests_idle;
        println!(
            "OBS {row} cancel requested at +{} ms: cancel_requested={} terminal_result={:?}; model requests by then {requests_at_the_request}",
            host.now(),
            requested.cancel_requested,
            requested.terminal_result
        );
        let woke = host.request_after(requests_idle, CANCEL_BOUND).await;
        let (durable_at_wake, _) = host.durable(&job_id).await;
        tokio::time::sleep(QUIET_WINDOW).await;
        agent.print_events(from);
        let first = host.stand_in.request(requests_idle).unwrap_or_default();
        let blocks = job_blocks(new_part(&first));
        let runs = agent.events_named("run_started", from);
        println!(
            "OBS {row} job {job_id}: woke={woke} at about +{} ms; the durable record then: {durable_at_wake}; runs started {runs}; job blocks in the new run's first request: {blocks:?}",
            host.now()
        );

        assert!(
            requested.cancel_requested && requested.terminal_result.is_none(),
            "the request was not a request alone"
        );
        assert_eq!(
            requests_at_the_request, 0,
            "the request alone asked the model"
        );
        assert!(woke, "the committed cancellation started no run");
        assert!(
            durable_at_wake.contains("terminal_result=Some(Cancelled)"),
            "the run started before the cancellation was committed: {durable_at_wake}"
        );
        assert_eq!(runs, 2, "the start turn and one run for the cancellation");
        let record: Vec<&JobBlock> = blocks.iter().filter(|block| block.persisted).collect();
        assert_eq!(record.len(), 1);
        assert_eq!(record[0].job_id, job_id);
        assert_eq!(record[0].status, JobEndStatus::Cancelled);
    }

    /// The archive of a session asks the jobs it left running to end, by
    /// the request a host's cancel makes. For a live session that request,
    /// once the job's own attempt commits it, gives the agent that started
    /// the job one turn (the row above). An archived session must get none.
    /// Three scenes on one session, each watched for a run and for a model
    /// request:
    ///
    /// - the job the agent started is running under its own attempt when the
    ///   session is archived: the archive records the request and the
    ///   attempt commits the cancellation on a later lease heartbeat;
    /// - a job of the same session that no worker runs (submitted to the
    ///   store and never claimed, so no registry holds a starter fact for
    ///   it) is cancelled at once inside the archive call;
    /// - the session is archived a second time, which finds it archived and
    ///   every job ended.
    ///
    /// The archive does not unregister a registration its caller holds (the
    /// caller does, afterwards), so the row prints, and does not assert,
    /// whether the registration was still loaded when each end landed. What
    /// decides is the model requests: every session of the row is answered
    /// by the row's one stand-in, so a turn for anyone would show there. The
    /// session's event channel ends with the archive, so the count of runs
    /// started can only fail for a run before that.
    #[tokio::test]
    async fn an_archive_that_cancels_the_agents_own_job_starts_no_run() {
        let host = Host::open("R13").await;
        let row = host.row;
        let agent = host.agent().await;
        let from = host.now();
        let job_id = agent.start_job("r13_start", "sleep 300").await;
        let unclaimed = host
            .jobs
            .submit(
                meerkat::JobSpec::new(
                    REALM,
                    agent.session_id.clone(),
                    meerkat::ExecutionIntentId::new(),
                    meerkat::InteractionLineageId::new(),
                    meerkat::ToolIdentity::new("shell", "v1").expect("tool"),
                    meerkat::RunnerIdentity::new("meerkat.shell", "v1").expect("runner"),
                    meerkat::RestartClass::NonResumable,
                    meerkat::CanonicalArgumentsHash::new("sha256:unclaimed").expect("hash"),
                    meerkat::JobSubmissionKey::new("r13-unclaimed").expect("submission key"),
                )
                .with_terminal_application(meerkat::JobTerminalApplication::Producer),
            )
            .await
            .expect("submit the unclaimed job")
            .job_id
            .to_string();
        let requests_idle = host.stand_in.calls();
        let runs_idle = agent.events_named("run_started", from);
        let archive = || async {
            host.service
                .archive_with_machine_protocol(
                    &agent.session_id,
                    meerkat::MachineSessionArchiveProtocol::from_machine(host.adapter.as_ref()),
                )
                .await
        };

        // The first archive.
        let archived = archive().await;
        let loaded_at_return = host.adapter.contains_session(&agent.session_id).await;
        let (running_at_return, running_snapshot) = host.durable(&job_id).await;
        let (unclaimed_at_return, unclaimed_snapshot) = host.durable(&unclaimed).await;
        println!(
            "OBS {row} the archive answered {:?} at +{} ms; the registration is still loaded: {loaded_at_return}; the agent's job: {running_at_return}; the unclaimed job: {unclaimed_at_return}",
            archived.as_ref().map(|()| "ok"),
            host.now()
        );
        let committed = host.durable_terminal_within(&job_id, CANCEL_BOUND).await;
        let loaded_at_commit = host.adapter.contains_session(&agent.session_id).await;
        let unasked = host.requests_in_quiet_window(requests_idle).await;
        agent.print_events(from);
        let runs = agent.events_named("run_started", from) - runs_idle;
        let (after_commit, _) = host.durable(&job_id).await;
        println!(
            "OBS {row} the agent's job after its attempt read the request: terminal {committed:?} at about +{} ms; the registration is still loaded: {loaded_at_commit}; model requests since the archive {unasked}; runs started since the archive {runs}; the record: {after_commit}",
            host.now()
        );

        assert!(archived.is_ok(), "the archive failed: {archived:?}");
        assert_eq!(
            unclaimed_snapshot.and_then(|snapshot| snapshot.terminal_result),
            Some(meerkat::JobTerminalResult::Cancelled),
            "the job no worker ran was not cancelled inside the archive call"
        );
        assert!(
            running_snapshot.is_some_and(|snapshot| snapshot.cancel_requested),
            "the archive did not ask the agent's running job to end"
        );
        assert_eq!(
            committed,
            Some(meerkat::JobTerminalResult::Cancelled),
            "the agent's job did not end as cancelled: the row shows nothing"
        );
        assert_eq!(
            unasked, 0,
            "a job the archive cancelled asked the model for the archived session"
        );
        assert_eq!(
            runs, 0,
            "a job the archive cancelled started a run for the archived session"
        );

        // The archive again: it finds the session archived and no job left
        // to ask.
        let again = archive().await;
        let unasked_again = host.requests_in_quiet_window(requests_idle).await;
        let runs_again = agent.events_named("run_started", from) - runs_idle;
        let (after_again, _) = host.durable(&job_id).await;
        let (unclaimed_after_again, _) = host.durable(&unclaimed).await;
        println!(
            "OBS {row} the second archive answered {:?}; model requests since the first archive {unasked_again}; runs started {runs_again}; the agent's job: {after_again}; the unclaimed job: {unclaimed_after_again}",
            again.as_ref().map(|()| "ok").map_err(ToString::to_string)
        );
        assert!(
            again.is_err(),
            "a second archive of an archived session answered ok"
        );
        assert_eq!(
            (unasked_again, runs_again),
            (0, 0),
            "the repeated archive asked the model or started a run"
        );
        assert_eq!(
            (after_again, unclaimed_after_again),
            (after_commit, unclaimed_at_return),
            "the repeated archive changed the record of a job that had ended"
        );
    }

    /// How long the two rows below watch after an archive. The worker of a
    /// running shell job renews its lease every ten seconds, so this covers
    /// the renewal that finds the job ended and what the worker does next.
    const RENEWAL_WINDOW: Duration = Duration::from_secs(16);

    /// A job that writes the id of its own process to `pid_file` and then
    /// sleeps in that same process.
    fn job_that_names_its_process(pid_file: &Path) -> String {
        format!("echo $$ > '{}'; exec sleep 300", pid_file.display())
    }

    /// Whether the process a job named in `pid_file` still exists. `None`
    /// where the row cannot tell (the file is unreadable, or the platform
    /// has no process directory to read).
    fn named_process_exists(pid_file: &Path) -> Option<bool> {
        let pid = std::fs::read_to_string(pid_file).ok()?;
        let processes = Path::new("/proc");
        if !processes.join("self").exists() {
            return None;
        }
        Some(processes.join(pid.trim()).exists())
    }

    /// The at-once scene of the row above, for a job that holds a starter
    /// fact. The job is one the agent started by its own call, so the
    /// session's operation registry holds the starter fact for it, and its
    /// attempt is gone when the session is archived: the archive's request
    /// then ends it at once, inside the archive call, and no later attempt
    /// commits anything.
    ///
    /// The attempt is made gone the way the store itself finds a lost one:
    /// the row observes the job's lease as expired through the job store's
    /// own service, with a clock value one millisecond past the lease's end.
    /// No process is killed for it. The worker of the row's own process
    /// still holds the job's process until its next lease renewal is
    /// refused; the row watches past that renewal and requires that the
    /// worker has ended the process by then, so what the worker does on
    /// finding the job ended is inside the watched window.
    ///
    /// As above, what decides is the model requests (every session of the
    /// row is answered by the row's one stand-in), the registration is
    /// printed and not asserted, and the session's event channel ends with
    /// the archive.
    #[tokio::test]
    async fn an_archive_that_ends_at_once_a_job_the_agent_started_starts_no_run() {
        let host = Host::open("R14").await;
        let row = host.row;
        let agent = host.agent().await;
        let from = host.now();
        let pid_file = host.temp.path().join("r14-job-process");
        let job_id = agent
            .start_job("r14_start", &job_that_names_its_process(&pid_file))
            .await;
        let starter_fact = host
            .adapter
            .ops_lifecycle_registry(&agent.session_id)
            .await
            .expect("the session's own operation registry")
            .starter_job_outstanding();

        // The attempt is gone: its lease is observed as expired.
        let (_, running) = host.durable(&job_id).await;
        let running = running.expect("the started job's record");
        let lease_end = running
            .lease_expires_at_ms
            .expect("the running job holds a lease");
        let lost = host
            .jobs
            .observe_lease_expired(
                &running.job_id,
                meerkat::AttemptWriteAuthority {
                    attempt_id: running
                        .current_attempt_id
                        .clone()
                        .expect("the running job's attempt"),
                    fence: running.current_fence,
                },
                lease_end + 1,
            )
            .await;
        let (lost_record, lost_snapshot) = host.durable(&job_id).await;
        let process_before = named_process_exists(&pid_file);
        println!(
            "OBS {row} staging at +{} ms: a starter fact is outstanding: {starter_fact:?}; the lease observed as expired: {:?}; the job: {lost_record}; its process exists: {process_before:?}",
            host.now(),
            lost.as_ref().map(|_| "ok").map_err(ToString::to_string)
        );
        assert!(
            matches!(starter_fact, Ok(true)),
            "staging: the registry holds no outstanding starter fact for the agent's job: {starter_fact:?}"
        );
        assert!(
            lost.is_ok(),
            "staging: the lease was not observed as expired: {lost:?}"
        );
        assert!(
            lost_snapshot.is_some_and(|snapshot| {
                snapshot.terminal_result.is_none() && !snapshot.cancel_requested
            }),
            "staging: the job whose attempt is gone already ended or was asked to: {lost_record}"
        );
        let requests_idle = host.stand_in.calls();
        let runs_idle = agent.events_named("run_started", from);

        let archived = host
            .service
            .archive_with_machine_protocol(
                &agent.session_id,
                meerkat::MachineSessionArchiveProtocol::from_machine(host.adapter.as_ref()),
            )
            .await;
        let loaded_at_return = host.adapter.contains_session(&agent.session_id).await;
        let (at_return, snapshot_at_return) = host.durable(&job_id).await;
        println!(
            "OBS {row} the archive answered {:?} at +{} ms; the registration is still loaded: {loaded_at_return}; the agent's job: {at_return}",
            archived.as_ref().map(|()| "ok"),
            host.now()
        );
        tokio::time::sleep(RENEWAL_WINDOW).await;
        let unasked = host.stand_in.calls() - requests_idle;
        let loaded_after = host.adapter.contains_session(&agent.session_id).await;
        let process_after = named_process_exists(&pid_file);
        agent.print_events(from);
        let runs = agent.events_named("run_started", from) - runs_idle;
        let (after, _) = host.durable(&job_id).await;
        println!(
            "OBS {row} at +{} ms, past the worker's next renewal: the job's process exists: {process_after:?}; the registration is still loaded: {loaded_after}; model requests since the archive {unasked}; runs started since the archive {runs}; the record: {after}",
            host.now()
        );

        assert!(archived.is_ok(), "the archive failed: {archived:?}");
        assert_eq!(
            snapshot_at_return.and_then(|snapshot| snapshot.terminal_result),
            Some(meerkat::JobTerminalResult::Cancelled),
            "the agent's job whose attempt is gone was not cancelled inside the archive call"
        );
        assert_ne!(
            process_after,
            Some(true),
            "the worker still holds the job's process: its answer to the ended job is not inside the window"
        );
        assert_eq!(
            unasked, 0,
            "a job the archive ended at once asked the model for the archived session"
        );
        assert_eq!(
            runs, 0,
            "a job the archive ended at once started a run for the archived session"
        );
        assert_eq!(
            after, at_return,
            "the record of the job the archive ended changed afterwards"
        );
    }

    /// A step after an archive's commit that refuses every time it is asked.
    struct RefusingPostCommitStep {
        asked: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl meerkat_runtime::MachineSessionArchivePostCommitHook for RefusingPostCommitStep {
        async fn after_runtime_retire_commit(
            &self,
        ) -> Result<(), meerkat_runtime::RuntimeControlPlaneError> {
            self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(meerkat_runtime::RuntimeControlPlaneError::StoreError(
                "the row's step after the commit refuses".to_string(),
            ))
        }
    }

    /// An archive attempt that stops after its commit leaves the session's
    /// registration loaded, its runtime retired and its background work
    /// running; a later attempt finds the session archived and asks that
    /// work to end. The row drives that later attempt with a job the agent
    /// started still running under its own attempt, so the request and the
    /// committed cancellation land with the registration loaded by
    /// construction:
    ///
    /// - the first attempt commits the runtime's retirement and is then
    ///   stopped by a step after the commit that refuses (the service's own
    ///   seam for such a step; the row holds no turn boundary of the idle
    ///   session for it);
    /// - the second attempt is the plain archive. It is answered as the
    ///   archive of an archived session and asks the job to end; the job's
    ///   own attempt commits the cancellation on a later lease renewal.
    ///
    /// Neither attempt, the time between them, nor the committed
    /// cancellation may give the archived session a turn. What decides is
    /// the model requests, as in the rows above.
    ///
    /// Not driven here: the two earlier returns of an archive attempt, taken
    /// when it finds a terminal an earlier attempt left unpublished. They
    /// ask the same work to end by the same store request; no step of the
    /// composition this row builds leaves such a terminal behind.
    #[tokio::test]
    async fn an_archive_found_committed_by_a_later_attempt_starts_no_run() {
        let host = Host::open("R15").await;
        let row = host.row;
        let agent = host.agent().await;
        let from = host.now();
        let pid_file = host.temp.path().join("r15-job-process");
        let job_id = agent
            .start_job("r15_start", &job_that_names_its_process(&pid_file))
            .await;
        let starter_fact = host
            .adapter
            .ops_lifecycle_registry(&agent.session_id)
            .await
            .expect("the session's own operation registry")
            .starter_job_outstanding();
        assert!(
            matches!(starter_fact, Ok(true)),
            "staging: the registry holds no outstanding starter fact for the agent's job: {starter_fact:?}"
        );
        let requests_idle = host.stand_in.calls();
        let runs_idle = agent.events_named("run_started", from);

        // The first attempt: its commit lands, the step after it refuses.
        let step = Arc::new(RefusingPostCommitStep {
            asked: std::sync::atomic::AtomicUsize::new(0),
        });
        let first = host
            .service
            .archive_with_machine_protocol_under_runtime_turn_boundary_and_hook_before(
                &agent.session_id,
                meerkat::MachineSessionArchiveProtocol::from_machine(host.adapter.as_ref()),
                meerkat_core::time_compat::Instant::now() + CANCEL_BOUND,
                Some(step.clone()),
            )
            .await;
        let first_at = host.now();
        let asked = step.asked.load(std::sync::atomic::Ordering::SeqCst);
        let loaded_after_first = host.adapter.contains_session(&agent.session_id).await;
        let runtime_after_first = meerkat_runtime::RuntimeControlPlane::runtime_state(
            host.adapter.as_ref(),
            &meerkat_runtime::LogicalRuntimeId::for_session(&agent.session_id),
        )
        .await;
        let (after_first, snapshot_after_first) = host.durable(&job_id).await;
        let unasked_between = host.requests_in_quiet_window(requests_idle).await;
        println!(
            "OBS {row} the first attempt answered {:?} at +{first_at} ms; its step after the commit was asked {asked} time(s); the registration is still loaded: {loaded_after_first}; the runtime: {runtime_after_first:?}; the agent's job: {after_first}; model requests in the window after it {unasked_between}",
            first.as_ref().map(|()| "ok").map_err(ToString::to_string)
        );
        assert!(
            first.is_err() && asked >= 1,
            "staging: the first attempt was not stopped by its step after the commit: {first:?}, asked {asked}"
        );
        assert!(
            loaded_after_first
                && matches!(
                    runtime_after_first,
                    Ok(meerkat_runtime::RuntimeState::Retired)
                ),
            "staging: the stopped attempt did not leave a loaded registration with a retired runtime: loaded {loaded_after_first}, runtime {runtime_after_first:?}"
        );
        assert!(
            snapshot_after_first.is_some_and(|snapshot| {
                snapshot.terminal_result.is_none() && !snapshot.cancel_requested
            }),
            "staging: the stopped attempt already asked the job to end: {after_first}"
        );

        // The second attempt finds the archive committed.
        let second = host
            .service
            .archive_with_machine_protocol(
                &agent.session_id,
                meerkat::MachineSessionArchiveProtocol::from_machine(host.adapter.as_ref()),
            )
            .await;
        let loaded_after_second = host.adapter.contains_session(&agent.session_id).await;
        let (after_second, snapshot_after_second) = host.durable(&job_id).await;
        println!(
            "OBS {row} the second attempt answered {:?} at +{} ms; the registration is still loaded: {loaded_after_second}; the agent's job: {after_second}",
            second.as_ref().map(|()| "ok").map_err(ToString::to_string),
            host.now()
        );
        let committed = host.durable_terminal_within(&job_id, CANCEL_BOUND).await;
        let loaded_at_commit = host.adapter.contains_session(&agent.session_id).await;
        let unasked = host.requests_in_quiet_window(requests_idle).await;
        agent.print_events(from);
        let runs = agent.events_named("run_started", from) - runs_idle;
        let (after_commit, _) = host.durable(&job_id).await;
        println!(
            "OBS {row} the agent's job after its attempt read the request: terminal {committed:?} at about +{} ms; the registration is still loaded: {loaded_at_commit}; its process exists: {:?}; model requests since the first attempt {unasked}; runs started since the first attempt {runs}; the record: {after_commit}",
            host.now(),
            named_process_exists(&pid_file)
        );

        assert!(
            matches!(second, Err(meerkat::SessionError::NotFound { .. })),
            "the second attempt did not find the archive committed: {second:?}"
        );
        assert!(
            snapshot_after_second.is_some_and(|snapshot| snapshot.cancel_requested),
            "the attempt that found the archive committed did not ask the agent's job to end"
        );
        assert_eq!(
            committed,
            Some(meerkat::JobTerminalResult::Cancelled),
            "the agent's job did not end as cancelled: the row shows nothing"
        );
        assert_eq!(
            (unasked_between, unasked),
            (0, 0),
            "an attempt at the archive, or the job it ended, asked the model for the archived session"
        );
        assert_eq!(
            runs, 0,
            "an attempt at the archive, or the job it ended, started a run for the archived session"
        );
    }

    /// The requests in `range` whose new part held a job block, each with
    /// the blocks it held there.
    fn told_in(host: &Host, range: std::ops::Range<usize>) -> Vec<(usize, Vec<JobBlock>)> {
        range
            .filter_map(|index| {
                let messages = host.stand_in.request(index)?;
                let blocks = job_blocks(new_part(&messages));
                (!blocks.is_empty()).then_some((index, blocks))
            })
            .collect()
    }

    /// A job the host starts for the session through its own route (not by
    /// the agent's call, so no wake comes of it, as R5), waited for until
    /// its durable record is terminal: its job id.
    async fn host_job_ended(host: &Host, agent: &Agent<'_>, command: &str, call: &str) -> String {
        let row = host.row;
        let manager = host.host_route_manager(&agent.session_id).await;
        let job_id = manager
            .spawn_job_for_call(command, None, 30, call)
            .await
            .expect("the host starts a background job for the session")
            .to_string();
        let terminal = host.durable_terminal_within(&job_id, JOB_END_BOUND).await;
        println!(
            "OBS {row} the host started {job_id} for the session; its durable terminal {terminal:?} at +{} ms",
            host.now()
        );
        assert!(
            matches!(terminal, Some(meerkat::JobTerminalResult::Succeeded { .. })),
            "the host's job did not end"
        );
        job_id
    }

    /// [`host_job_ended`] while a turn of the agent is in a foreground call
    /// held on `release` ([`held_foreground_call`]): the call is let go once
    /// the session's registry holds the job's end, so the turn's next
    /// request carries it however long a loaded host takes over the job.
    async fn host_job_ended_in_a_held_call(
        host: &Host,
        agent: &Agent<'_>,
        command: &str,
        call: &str,
        release: &Path,
    ) -> String {
        let job_id = host_job_ended(host, agent, command, call).await;
        let in_the_registry = agent
            .end_in_the_registry_by(&job_id, Instant::now() + JOB_END_BOUND)
            .await;
        std::fs::write(release, b"go").expect("let the foreground call go");
        assert!(
            in_the_registry,
            "staging: the host job's end did not reach the session's registry while the turn's call was held"
        );
        job_id
    }

    /// How many `background_job_completed` events the session's channel
    /// carried at or after `from_ms`.
    fn job_end_events(agent: &Agent<'_>, from_ms: u128) -> usize {
        agent
            .events
            .lock()
            .expect("events")
            .iter()
            .filter(|event| event.job.is_some() && event.at.as_millis() >= from_ms)
            .count()
    }

    #[tokio::test]
    async fn a_host_jobs_end_told_in_a_turn_that_failed_is_told_again_in_the_next_turn() {
        let host = Host::open("R13").await;
        let row = host.row;
        let agent = host.agent().await;
        // The agent's own held job keeps the registration serving while it
        // is idle: a session whose only business is a host's job is retired
        // by the notice-only wake (R5), and the next prompt would meet no
        // registration.
        let keep = host.temp.path().join("RELEASE-KEEP");
        let kept = agent
            .start_held_job("r13_keep", &held_job(&keep, "r13-kept"))
            .await;
        let from = host.now();
        let job_id = host_job_ended(&host, &agent, "printf r13-token", "r13-host-call").await;
        let idle = host.stand_in.calls();
        let unasked = host.requests_in_quiet_window(idle).await;

        // The provider fails the request that carries the end: the turn
        // that told it fails.
        host.stand_in.fail_next_job_block_requests(1);
        let failed_turn = agent.host_prompt("what is new?").await;
        let after_failed = host.stand_in.calls();
        let failed = host.stand_in.failed();
        let carried = told_in(&host, idle..after_failed);
        let unasked_after_failure = host.requests_in_quiet_window(after_failed).await;

        let next_turn = agent.host_prompt("and now?").await;
        let after_next = host.stand_in.calls();
        let told_again = told_in(&host, after_failed..after_next);

        let later_turn = agent.host_prompt("anything else?").await;
        let told_later = told_in(&host, after_next..host.stand_in.calls());
        agent.print_events(from);
        let events = job_end_events(&agent, from);
        println!(
            "OBS {row} job {job_id}: model requests while idle after its end {unasked}; the turn whose request failed: {failed_turn}; failed requests {failed:?}; what they carried {carried:?}; model requests after the failed turn {unasked_after_failure}"
        );
        println!(
            "OBS {row} job {job_id}: the next turn {next_turn}, told {told_again:?}; the turn after it {later_turn}, told {told_later:?}; background_job_completed events {events}"
        );

        // The row is over: the held job may end.
        std::fs::write(&keep, b"go").expect("release the held job");
        let kept_terminal = host.durable_terminal_within(&kept, JOB_END_BOUND).await;
        println!("OBS {row} the held job {kept} ended after the row: {kept_terminal:?}");

        assert_eq!(unasked, 0, "the host's job asked the model");
        assert_ne!(
            failed_turn, "completed",
            "the turn whose request failed completed"
        );
        assert_eq!(failed.len(), 1, "one request was failed");
        assert_eq!(
            carried.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
            failed,
            "the failed request is the one that carried the end"
        );
        assert_eq!(carried[0].1.len(), 1);
        assert!(
            !carried[0].1[0].persisted,
            "a host's job has no wake record"
        );
        assert_eq!(
            unasked_after_failure, 0,
            "the end told in the failed turn started a run"
        );
        assert_eq!(next_turn, "completed");
        assert_eq!(
            told_again.len(),
            1,
            "the next turn was not told the end again in one request: {told_again:?}"
        );
        assert_eq!(
            told_again[0].1, carried[0].1,
            "the next turn is told the same end, once"
        );
        assert_eq!(later_turn, "completed");
        assert!(
            told_later.is_empty(),
            "the end a completed turn took was told again: {told_later:?}"
        );
        assert_eq!(events, 1, "one host event per end");
    }

    #[tokio::test]
    async fn an_own_jobs_end_whose_notice_turn_failed_wakes_the_idle_agent_once() {
        let host = Host::open("R14").await;
        let row = host.row;
        let agent = host.agent().await;
        // One turn: the agent starts a job, then runs a foreground command
        // that the row holds until the job's end is in the session's
        // registry, so the job ends while the turn runs and the turn's next
        // request carries the notice. The provider fails that request.
        let busy = host.temp.path().join("R14-BUSY-GO");
        host.stand_in.push(
            "r14_start",
            "shell",
            serde_json::json!({ "command": "sleep 1; printf r14-token", "background": true }),
        );
        host.stand_in
            .push("r14_busy", "shell", held_foreground_call(&busy));
        host.stand_in.fail_next_job_block_requests(1);
        let from = host.now();
        let (failed_turn, ended_in_the_turn) = tokio::join!(
            agent.host_prompt(START_PROMPT),
            agent.let_go_once_its_job_ended("r14_start", &busy)
        );
        assert!(
            ended_in_the_turn,
            "staging: the job's end did not reach the session's registry while the turn's call was held"
        );
        let job_id = job_id_in(&host.stand_in.answer("r14_start").unwrap_or_default())
            .expect("the start call's answer names no job id");
        let after_failed = host.stand_in.calls();
        let failed = host.stand_in.failed();
        let carried = told_in(&host, 0..after_failed);
        let runs_at_failure = agent.events_named("run_started", from);

        // The end was taken by no completed run: the idle agent gets its one
        // run, and nothing else happens after it.
        let woke = host.request_after(after_failed, JOB_END_BOUND).await;
        tokio::time::sleep(QUIET_WINDOW * 2).await;
        let after_wake = host.stand_in.calls();
        let runs_after_wake = agent.events_named("run_started", from);
        let wake_first = host.stand_in.request(after_failed).unwrap_or_default();
        let wake_blocks = job_blocks(new_part(&wake_first));
        let (wake_records, wake_notices): (Vec<JobBlock>, Vec<JobBlock>) = wake_blocks
            .iter()
            .cloned()
            .partition(|block| block.persisted);
        let told_in_wake = told_in(&host, after_failed..after_wake);

        let later_turn = agent.host_prompt("anything else?").await;
        let told_later = told_in(&host, after_wake..host.stand_in.calls());
        let last = host
            .stand_in
            .request(host.stand_in.calls() - 1)
            .unwrap_or_default();
        let records: Vec<JobBlock> = job_blocks(&last)
            .into_iter()
            .filter(|block| block.persisted)
            .collect();
        let unasked = host.requests_in_quiet_window(host.stand_in.calls()).await;
        agent.print_events(from);
        let runs = agent.events_named("run_started", from);
        println!(
            "OBS {row} job {job_id}: the turn whose request failed: {failed_turn}; failed requests {failed:?}; what they carried {carried:?}; runs started by then {runs_at_failure}"
        );
        println!(
            "OBS {row} job {job_id}: woke={woke}; runs started after the wake {runs_after_wake}; job blocks in the new part of the wake's first request {wake_blocks:?}; requests of the wake that named a job {told_in_wake:?}"
        );
        println!(
            "OBS {row} job {job_id}: the later turn {later_turn}, told {told_later:?}; durable records in the last request {records:?}; runs in all {runs}; model requests after the last turn {unasked}"
        );

        assert_ne!(
            failed_turn, "completed",
            "the turn whose request failed completed"
        );
        assert_eq!(failed.len(), 1, "one request was failed");
        assert_eq!(
            carried.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
            failed,
            "the failed request is the one that carried the notice"
        );
        assert_eq!(carried[0].1.len(), 1);
        assert_eq!(carried[0].1[0].job_id, job_id);
        assert!(
            !carried[0].1[0].persisted,
            "the running turn was given a wake's record"
        );
        assert_eq!(runs_at_failure, 1, "the start turn only");
        assert!(woke, "the end no completed run took started no run");
        assert_eq!(
            runs_after_wake, 2,
            "the start turn and one run for the end, no more"
        );
        assert_eq!(
            wake_records.len(),
            1,
            "the wake's first request does not hold the durable record once: {wake_blocks:?}"
        );
        assert_eq!(wake_records[0].job_id, job_id);
        assert_eq!(wake_records[0].status, JobEndStatus::Completed);
        // The failed turn's commit kept the notice its request held; the
        // wake adds the record and no further notice for the end.
        assert_eq!(
            wake_notices, carried[0].1,
            "the notices beside the record are not exactly the ones the failed request held"
        );
        assert_eq!(
            told_in_wake.len(),
            1,
            "the wake's run named the job in one request only: {told_in_wake:?}"
        );
        assert_eq!(later_turn, "completed");
        assert!(
            told_later.is_empty(),
            "the later turn was told the job's end again: {told_later:?}"
        );
        assert_eq!(
            records.len(),
            1,
            "the transcript does not hold the job's durable record exactly once"
        );
        assert_eq!(records[0].job_id, job_id);
        assert_eq!(
            runs, 3,
            "the start turn, the wake and the host's later prompt"
        );
        assert_eq!(unasked, 0);
    }

    #[tokio::test]
    async fn two_ends_told_in_a_failed_turn_are_each_told_again_once() {
        let host = Host::open("R16").await;
        let row = host.row;
        let agent = host.agent().await;
        // The agent's own held job keeps the registration serving while it
        // is idle: a session whose only business is a host's job is retired
        // by the notice-only wake (R5), and the next prompt would meet no
        // registration.
        let keep = host.temp.path().join("RELEASE-KEEP");
        let kept = agent
            .start_held_job("r16_keep", &held_job(&keep, "r16-kept"))
            .await;
        let from = host.now();
        let first = host_job_ended(&host, &agent, "printf r16-first", "r16-first-call").await;
        let second = host_job_ended(&host, &agent, "printf r16-second", "r16-second-call").await;
        let idle = host.stand_in.calls();

        host.stand_in.fail_next_job_block_requests(1);
        let failed_turn = agent.host_prompt("what is new?").await;
        let after_failed = host.stand_in.calls();
        let carried = told_in(&host, idle..after_failed);

        let next_turn = agent.host_prompt("and now?").await;
        let after_next = host.stand_in.calls();
        let told_again = told_in(&host, after_failed..after_next);

        let later_turn = agent.host_prompt("anything else?").await;
        let told_later = told_in(&host, after_next..host.stand_in.calls());
        agent.print_events(from);
        let events = job_end_events(&agent, from);
        println!(
            "OBS {row} jobs {first} and {second}: the turn whose request failed: {failed_turn}, carried {carried:?}; the next turn {next_turn}, told {told_again:?}; the turn after it {later_turn}, told {told_later:?}; background_job_completed events {events}"
        );

        // The row is over: the held job may end.
        std::fs::write(&keep, b"go").expect("release the held job");
        let kept_terminal = host.durable_terminal_within(&kept, JOB_END_BOUND).await;
        println!("OBS {row} the held job {kept} ended after the row: {kept_terminal:?}");

        assert_ne!(
            failed_turn, "completed",
            "the turn whose request failed completed"
        );
        assert_eq!(carried.len(), 1, "one request carried the ends");
        assert_eq!(carried[0].1.len(), 2, "the failed request held both ends");
        assert_ne!(carried[0].1[0].job_id, carried[0].1[1].job_id);
        assert_eq!(next_turn, "completed");
        assert_eq!(
            told_again.len(),
            1,
            "the next turn was not told the ends in one request: {told_again:?}"
        );
        assert_eq!(
            told_again[0].1, carried[0].1,
            "each end is told again, once"
        );
        assert_eq!(later_turn, "completed");
        assert!(
            told_later.is_empty(),
            "an end a completed turn took was told again: {told_later:?}"
        );
        assert_eq!(events, 2, "one host event per end");
    }

    #[tokio::test]
    async fn an_end_a_committed_turn_took_is_not_retold_beside_a_later_end_whose_turn_failed() {
        let host = Host::open("R17").await;
        let row = host.row;
        let agent = host.agent().await;
        // The agent's own held job keeps the registration serving while it
        // is idle: a session whose only business is a host's job is retired
        // by the notice-only wake (R5), and the next prompt would meet no
        // registration.
        let keep = host.temp.path().join("RELEASE-KEEP");
        let kept = agent
            .start_held_job("r17_keep", &held_job(&keep, "r17-kept"))
            .await;
        let from = host.now();
        let taken = host_job_ended(&host, &agent, "printf r17-taken", "r17-taken-call").await;
        let idle = host.stand_in.calls();
        // A turn that completes takes the first end.
        let taking_turn = agent.host_prompt("what is new?").await;
        let after_taking = host.stand_in.calls();
        let told_taken = told_in(&host, idle..after_taking);

        // A second end; the turn that tells it fails.
        let later = host_job_ended(&host, &agent, "printf r17-later", "r17-later-call").await;
        host.stand_in.fail_next_job_block_requests(1);
        let failed_turn = agent.host_prompt("and now?").await;
        let after_failed = host.stand_in.calls();
        let carried = told_in(&host, after_taking..after_failed);

        let next_turn = agent.host_prompt("once more?").await;
        let told_next = told_in(&host, after_failed..host.stand_in.calls());
        agent.print_events(from);
        let events = job_end_events(&agent, from);
        println!(
            "OBS {row} jobs {taken} (taken) and {later} (its turn failed): the taking turn {taking_turn}, told {told_taken:?}; the turn whose request failed: {failed_turn}, carried {carried:?}; the next turn {next_turn}, told {told_next:?}; background_job_completed events {events}"
        );

        // The row is over: the held job may end.
        std::fs::write(&keep, b"go").expect("release the held job");
        let kept_terminal = host.durable_terminal_within(&kept, JOB_END_BOUND).await;
        println!("OBS {row} the held job {kept} ended after the row: {kept_terminal:?}");

        assert_eq!(taking_turn, "completed");
        assert_eq!(told_taken.len(), 1);
        assert_eq!(told_taken[0].1.len(), 1);
        let taken_block = told_taken[0].1[0].clone();
        assert_ne!(
            failed_turn, "completed",
            "the turn whose request failed completed"
        );
        assert_eq!(carried.len(), 1, "one request carried the later end");
        assert_eq!(
            carried[0].1.len(),
            1,
            "the failed request told the taken end again: {carried:?}"
        );
        assert_ne!(carried[0].1[0].job_id, taken_block.job_id);
        assert_eq!(next_turn, "completed");
        assert_eq!(
            told_next.len(),
            1,
            "the next turn was not told the later end in one request: {told_next:?}"
        );
        assert_eq!(
            told_next[0].1, carried[0].1,
            "the next turn is told the later end only, once"
        );
        assert_eq!(events, 2, "one host event per end");
    }

    #[tokio::test]
    async fn a_cancelled_turn_that_carried_a_notice_does_not_take_the_end() {
        let host = Host::open("R18").await;
        let row = host.row;
        let agent = host.agent().await;
        // The agent's own held job keeps the registration serving while it
        // is idle: a session whose only business is a host's job is retired
        // by the notice-only wake (R5), and the next prompt would meet no
        // registration.
        let keep = host.temp.path().join("RELEASE-KEEP");
        let kept = agent
            .start_held_job("r18_keep", &held_job(&keep, "r18-kept"))
            .await;
        let from = host.now();
        let job_id = host_job_ended(&host, &agent, "printf r18-token", "r18-host-call").await;
        let idle = host.stand_in.calls();

        // The request that carries the end is not answered: the row cancels
        // the turn while it waits.
        let never = host.temp.path().join("R18-NEVER-RELEASED");
        *host
            .stand_in
            .hold_job_block_request_until
            .lock()
            .expect("hold job block request") = Some(never);
        let cancel = async {
            let sent = host.request_after(idle, TURN_BOUND).await;
            let interrupted = host
                .adapter
                .hard_cancel_current_run(&agent.session_id, "R18 cancels the carrying turn")
                .await;
            (sent, format!("{interrupted:?}"))
        };
        let (cancelled_turn, (sent, interrupted)) =
            tokio::join!(agent.host_prompt("what is new?"), cancel);
        *host
            .stand_in
            .hold_job_block_request_until
            .lock()
            .expect("hold job block request") = None;
        let after_cancelled = host.stand_in.calls();
        let carried = told_in(&host, idle..after_cancelled);
        let unasked_after_cancel = host.requests_in_quiet_window(after_cancelled).await;

        let next_turn = agent.host_prompt("and now?").await;
        let after_next = host.stand_in.calls();
        let told_again = told_in(&host, after_cancelled..after_next);
        let later_turn = agent.host_prompt("anything else?").await;
        let told_later = told_in(&host, after_next..host.stand_in.calls());
        agent.print_events(from);
        println!(
            "OBS {row} job {job_id}: the carrying request was sent: {sent}; the interrupt answered {interrupted}; the cancelled turn: {cancelled_turn}, carried {carried:?}; model requests after it {unasked_after_cancel}"
        );
        println!(
            "OBS {row} job {job_id}: the next turn {next_turn}, told {told_again:?}; the turn after it {later_turn}, told {told_later:?}"
        );

        // The row is over: the held job may end.
        std::fs::write(&keep, b"go").expect("release the held job");
        let kept_terminal = host.durable_terminal_within(&kept, JOB_END_BOUND).await;
        println!("OBS {row} the held job {kept} ended after the row: {kept_terminal:?}");

        assert!(sent, "the turn sent no request");
        assert_ne!(cancelled_turn, "completed", "the cancelled turn completed");
        assert_eq!(
            carried.len(),
            1,
            "the cancelled turn's request carried the end"
        );
        assert_eq!(
            unasked_after_cancel, 0,
            "the end told in the cancelled turn started a run"
        );
        assert_eq!(next_turn, "completed");
        assert_eq!(
            told_again.len(),
            1,
            "the turn after the cancelled one was not told the end in one request: {told_again:?}"
        );
        assert_eq!(told_again[0].1, carried[0].1);
        assert_eq!(later_turn, "completed");
        assert!(
            told_later.is_empty(),
            "the end a completed turn took was told again: {told_later:?}"
        );
    }

    #[tokio::test]
    async fn a_wake_turn_that_fails_gets_no_second_wake_and_its_end_is_told_in_the_next_turn() {
        let host = Host::open("R19").await;
        let row = host.row;
        let agent = host.agent().await;
        let from = host.now();
        let release = host.temp.path().join("RELEASE-JOB");
        let job_id = agent
            .start_held_job_until_idle("r19_start", &release, "r19-token")
            .await;
        let idle = host.stand_in.calls();
        // The wake's first request carries the durable record; the provider
        // fails it.
        host.stand_in.fail_next_job_block_requests(1);
        std::fs::write(&release, b"go").expect("release after the failure is armed");
        let woke = host.request_after(idle, JOB_END_BOUND).await;
        assert!(
            agent
                .no_run_in_flight_by(from, Instant::now() + TURN_BOUND)
                .await,
            "the job-end run did not end before the quiet window"
        );
        // Twice the quiet window: a second wake for the same end would show.
        tokio::time::sleep(QUIET_WINDOW * 2).await;
        let after_wake = host.stand_in.calls();
        let failed = host.stand_in.failed();
        let carried = told_in(&host, idle..after_wake);
        let runs_after_wake = agent.events_named("run_started", from);

        let next_turn = agent.host_prompt("anything new?").await;
        let after_next = host.stand_in.calls();
        let next_first = host.stand_in.request(after_wake).unwrap_or_default();
        let named_in_next_first: Vec<JobBlock> = job_blocks(&next_first)
            .into_iter()
            .filter(|block| block.job_id == job_id)
            .collect();
        let told_next = told_in(&host, after_wake..after_next);

        let later_turn = agent.host_prompt("anything else?").await;
        let told_later = told_in(&host, after_next..host.stand_in.calls());
        let unasked = host.requests_in_quiet_window(host.stand_in.calls()).await;
        agent.print_events(from);
        let runs = agent.events_named("run_started", from);
        println!(
            "OBS {row} job {job_id}: woke={woke}; failed requests {failed:?}; what the wake's requests carried {carried:?}; runs started after the wake's window {runs_after_wake}"
        );
        println!(
            "OBS {row} job {job_id}: the next turn {next_turn}; blocks naming the job anywhere in its first request {named_in_next_first:?}; told in its new parts {told_next:?}; the later turn {later_turn}, told {told_later:?}; runs in all {runs}; model requests after the last turn {unasked}"
        );

        assert!(woke, "the job's end started no run");
        assert_eq!(failed.len(), 1, "one request was failed");
        assert_eq!(
            carried.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
            failed,
            "the wake made one request, the failed one"
        );
        assert_eq!(carried[0].1.len(), 1);
        assert!(
            carried[0].1[0].persisted,
            "the wake carried the durable record"
        );
        assert_eq!(
            runs_after_wake, 2,
            "the start turn and one wake: a wake turn that fails gets no second wake"
        );
        assert_eq!(next_turn, "completed");
        assert_eq!(
            named_in_next_first.len(),
            1,
            "the next turn's first request does not tell the end exactly once (by the record or by the notice, never both): {named_in_next_first:?}"
        );
        assert_eq!(later_turn, "completed");
        assert!(
            told_later.is_empty(),
            "the end a completed turn took was told again: {told_later:?}"
        );
        assert_eq!(
            runs, 4,
            "the start turn, the wake and the host's two prompts"
        );
        assert_eq!(unasked, 0);
    }

    /// One turn of the agent that told a host job's end and did not
    /// complete, as R20 to R23 make it.
    struct UnfinishedTurn {
        job_id: String,
        /// The turn's outcome, as text.
        outcome: String,
        first_sent: bool,
        carrying_sent: bool,
        interrupted: Option<String>,
        /// The stand-in's request count after the turn.
        after: usize,
        /// What the turn's requests carried in their new parts, by request.
        carried: Vec<(usize, Vec<JobBlock>)>,
    }

    /// One turn of the agent runs a foreground command; meanwhile the host
    /// starts a job for the session (no wake of its own, as R5) and the job
    /// ends, so the turn's next request carries the notice. That turn does
    /// not complete: the provider fails the request (`cancel` false), or the
    /// row cancels the turn while the request waits (`cancel` true).
    async fn unfinished_turn_that_told_a_host_jobs_end(
        host: &Host,
        agent: &Agent<'_>,
        tag: &str,
        cancel: bool,
    ) -> UnfinishedTurn {
        // The foreground command is held until the host job's end is in the
        // session's registry.
        let busy = host.temp.path().join(format!("{tag}-BUSY-GO"));
        host.stand_in
            .push(&format!("{tag}_busy"), "shell", held_foreground_call(&busy));
        if cancel {
            let never = host.temp.path().join("NEVER-RELEASED");
            *host
                .stand_in
                .hold_job_block_request_until
                .lock()
                .expect("hold job block request") = Some(never);
        } else {
            host.stand_in.fail_next_job_block_requests(1);
        }
        let before = host.stand_in.calls();
        let meanwhile = async {
            // The turn's first request is out: its foreground command runs.
            let first_sent = host.request_after(before, TURN_BOUND).await;
            let job_id = host_job_ended_in_a_held_call(
                host,
                agent,
                &format!("printf {tag}-token"),
                &format!("{tag}-host-call"),
                &busy,
            )
            .await;
            // The turn's second request carries the notice.
            let carrying_sent = host.request_after(before + 1, TURN_BOUND).await;
            let interrupted = if cancel {
                Some(format!(
                    "{:?}",
                    host.adapter
                        .hard_cancel_current_run(
                            &agent.session_id,
                            "the row cancels the carrying turn"
                        )
                        .await
                ))
            } else {
                None
            };
            (first_sent, job_id, carrying_sent, interrupted)
        };
        let (outcome, (first_sent, job_id, carrying_sent, interrupted)) =
            tokio::join!(agent.host_prompt("wait a while"), meanwhile);
        *host
            .stand_in
            .hold_job_block_request_until
            .lock()
            .expect("hold job block request") = None;
        let after = host.stand_in.calls();
        let carried = told_in(host, before..after);
        UnfinishedTurn {
            job_id,
            outcome,
            first_sent,
            carrying_sent,
            interrupted,
            after,
            carried,
        }
    }

    /// The flow of R20 and R21. One turn of the agent runs a foreground
    /// command; meanwhile the host starts a job for the session (no wake of
    /// its own, as R5) and the job ends, so the turn's next request carries
    /// the notice. That turn does not complete: the provider fails the
    /// request (`cancel` false), or the row cancels the turn while the
    /// request waits (`cancel` true). No completed run took the end, and the
    /// session has no job of its own. The notice-only wake that follows must
    /// not retire the registration: its operation state holds the end as
    /// carried and not taken, and an unregister would delete that state, so
    /// a session built again would be told only by what its transcript or
    /// its shell's recovery pass happen to hold. The registration keeps
    /// serving, and the next turn is told the end by the carry, once.
    async fn end_told_in_an_unfinished_turn_keeps_the_registration(
        row: &'static str,
        cancel: bool,
    ) {
        let host = Host::open(row).await;
        let agent = host.agent().await;
        let tag = row.to_lowercase();
        let from = host.now();
        let UnfinishedTurn {
            job_id,
            outcome: unfinished_turn,
            first_sent,
            carrying_sent,
            interrupted,
            after: after_unfinished,
            carried,
        } = unfinished_turn_that_told_a_host_jobs_end(&host, &agent, &tag, cancel).await;
        let failed = host.stand_in.failed();

        // The notice-only wake has had its time: twice the quiet window.
        tokio::time::sleep(QUIET_WINDOW * 2).await;
        let unasked_idle = host.stand_in.calls() - after_unfinished;
        let channel_ended = agent.events_named(CHANNEL_ENDED, from);
        let registered = host
            .adapter
            .ops_lifecycle_registry(&agent.session_id)
            .await
            .is_some();

        let next_turn = agent.host_prompt("what is new?").await;
        let after_next = host.stand_in.calls();
        let told_next = told_in(&host, after_unfinished..after_next);
        let later_turn = agent.host_prompt("anything else?").await;
        let after_later = host.stand_in.calls();
        let told_later = told_in(&host, after_next..after_later);
        let unasked = host.requests_in_quiet_window(after_later).await;
        agent.print_events(from);
        let events = job_end_events(&agent, from);
        println!(
            "OBS {row} job {job_id}: the turn's first request was sent: {first_sent}; its carrying request was sent: {carrying_sent}; the interrupt answered {interrupted:?}; the unfinished turn: {unfinished_turn}; failed requests {failed:?}; what the turn's requests carried {carried:?}"
        );
        println!(
            "OBS {row} job {job_id}: while idle after the turn: model requests {unasked_idle}; the event channel ended {channel_ended} time(s); the session still has a registration: {registered}"
        );
        println!(
            "OBS {row} job {job_id}: the next turn {next_turn}, told {told_next:?}; the turn after it {later_turn}, told {told_later:?}; model requests after it {unasked}; background_job_completed events {events}"
        );

        assert!(first_sent && carrying_sent, "the turn sent no two requests");
        assert_ne!(
            unfinished_turn, "completed",
            "the turn that was to fail or be cancelled completed"
        );
        assert_eq!(carried.len(), 1, "one request of the turn carried the end");
        assert_eq!(carried[0].1.len(), 1);
        assert!(
            !carried[0].1[0].persisted,
            "a host's job has no wake record"
        );
        assert_eq!(unasked_idle, 0, "the end started a run of its own");
        assert_eq!(
            channel_ended, 0,
            "the registration that holds an end no completed run took was retired"
        );
        assert!(
            registered,
            "the session that holds an end no completed run took has no registration"
        );
        assert_eq!(next_turn, "completed");
        assert_eq!(
            told_next.len(),
            1,
            "the next turn was not told the end in one request: {told_next:?}"
        );
        assert_eq!(
            told_next[0].1, carried[0].1,
            "the next turn is told the same end, once"
        );
        assert_eq!(later_turn, "completed");
        assert!(
            told_later.is_empty(),
            "the end a completed turn took was told again: {told_later:?}"
        );
        assert_eq!(unasked, 0);
        assert_eq!(events, 1, "one host event per end");
    }

    #[tokio::test]
    async fn an_end_told_in_a_failed_turn_keeps_the_idle_session_loaded_and_is_told_in_the_next_turn()
     {
        end_told_in_an_unfinished_turn_keeps_the_registration("R20", false).await;
    }

    #[tokio::test]
    async fn an_end_told_in_a_cancelled_turn_keeps_the_idle_session_loaded_and_is_told_in_the_next_turn()
     {
        end_told_in_an_unfinished_turn_keeps_the_registration("R21", true).await;
    }

    /// How the registration that carried the end goes away in R22 to R25.
    #[derive(Clone, Copy)]
    enum Unload {
        /// The host unloads the session itself.
        HostTakesDown,
        /// A run fails in a way that requires the runtime to tear the session
        /// down: the loop itself begins the unregister, and asks no verdict.
        RunRequiresTeardown,
    }

    /// The flow of R22 to R25: what tells the agent of an end once the
    /// registration that carried it is gone. The unfinished turn is the one
    /// of R20 and R21. Then the registration goes away by the canonical
    /// unregister, which deletes its operation state, the carry with it:
    /// the host unloads the session itself (R22, R23), or a run fails in a
    /// way that requires teardown and the runtime loop unregisters (R24,
    /// R25). The host builds the stored session again, and nothing of the
    /// carry reaches the new registration. What tells the agent is what the
    /// session had before the carry existed: the failed turn's own notice,
    /// where its failure committed it to the transcript (`cancel` false),
    /// and the shell's recovery pass, which finds the job in the durable job
    /// store at the rebuilt session's first model-call boundary and reports its
    /// end by the ordinary notice (as R3). The rebuilt registration emits
    /// no second host event: the event was emitted before the unload, and
    /// the job's durable record holds that.
    async fn end_told_in_an_unfinished_turn_then_unloaded(
        row: &'static str,
        cancel: bool,
        unload: Unload,
    ) {
        let host = Host::open(row).await;
        let agent = host.agent().await;
        let tag = row.to_lowercase();
        let from = host.now();
        let UnfinishedTurn {
            job_id,
            outcome: unfinished_turn,
            first_sent,
            carrying_sent,
            interrupted,
            after: after_unfinished,
            carried,
        } = unfinished_turn_that_told_a_host_jobs_end(&host, &agent, &tag, cancel).await;
        let events_before = job_end_events(&agent, from);

        // The registration that carried the end goes away.
        match unload {
            Unload::HostTakesDown => host.take_down(&agent.session_id).await,
            Unload::RunRequiresTeardown => {
                // The service's live session is discarded under the
                // registration, so the next run of the session finds no
                // session to apply to: its executor answers that the session
                // is unavailable, a failure that requires teardown, and the
                // runtime loop begins the unregister itself. The host
                // unregisters nothing here. Which run comes first is not the
                // row's to choose: the loop's own resume for the idle
                // completion wake, or the prompt the row sends. The row
                // requires what the host sees in any order: the
                // registration is there right after the discard; the prompt
                // ends as the teardown (its own run found no session: the
                // executor asked for the teardown; or it was admitted and
                // another run's teardown ended it; or it was refused because
                // the registration was already destroyed); the model is
                // asked nothing; and the registration is gone. In the first
                // two forms the printed outcome names the teardown. In the
                // third the row sees only that the registration was there
                // after the discard and is destroyed when the prompt
                // arrives: that a run's teardown took it, and not the
                // discard itself a moment later, is read from the code and
                // not asserted here.
                let discarded = host.service.discard_live_session(&agent.session_id).await;
                let discarded_at = host.now();
                let registered_after_discard =
                    host.adapter.contains_session(&agent.session_id).await;
                let torn_down_turn = agent.host_prompt("are you there?").await;
                let deadline = Instant::now() + TAKE_DOWN_BOUND;
                while host.adapter.contains_session(&agent.session_id).await
                    && Instant::now() < deadline
                {
                    tokio::time::sleep(SAMPLE).await;
                }
                let gone = !host.adapter.contains_session(&agent.session_id).await;
                let gone_at = host.now();
                let asked = host.stand_in.calls() - after_unfinished;
                println!(
                    "OBS {row} the live session was discarded at +{discarded_at} ms: {discarded:?}; the registration was still there after it: {registered_after_discard}; the prompt after the discard: {torn_down_turn}; model requests since the unfinished turn {asked}; the registration is gone: {gone}, seen at +{gone_at} ms"
                );
                assert!(
                    registered_after_discard,
                    "discarding the live session took the registration away at once"
                );
                let own_run_found_no_session = torn_down_turn.starts_with(
                    "other outcome: AbandonedWithError { reason: \"executor requested SessionUnavailable teardown",
                );
                let ended_by_the_teardown =
                    torn_down_turn.starts_with("other outcome: RuntimeTerminated");
                let refused_by_a_destroyed_registration = torn_down_turn
                    .starts_with("REFUSED at admission: NotReady { state: Destroyed }");
                assert!(
                    own_run_found_no_session
                        || ended_by_the_teardown
                        || refused_by_a_destroyed_registration,
                    "the prompt after the discard did not end as the teardown of a session with no live state: {torn_down_turn}"
                );
                assert_eq!(
                    asked, 0,
                    "the model was asked after the live session was discarded"
                );
                assert!(
                    gone,
                    "the registration whose live session was discarded stayed in place"
                );
            }
        }
        // The host builds the stored session again.
        let rebuilt = host.rebuild(&agent.session_id).await;
        let rebuilt_from = host.now();
        let recovered = host
            .adapter
            .ops_lifecycle_registry(&agent.session_id)
            .await
            .map(|registry| {
                let feed = registry.completion_feed_handle();
                let batch = meerkat_core::completion_feed::CompletionFeed::list_since(&*feed, 0);
                (
                    registry.completion_cursor_snapshot().agent_applied_cursor,
                    batch.entries.len(),
                )
            });

        let first_turn = rebuilt.host_prompt("what is new?").await;
        let after_first = host.stand_in.calls();
        let told_first = told_in(&host, after_unfinished..after_first);
        let second_turn = rebuilt.host_prompt("anything else?").await;
        let after_second = host.stand_in.calls();
        let told_second = told_in(&host, after_first..after_second);
        // The host events the rebuilt session emitted before its shell was
        // used, read after a moment for the channel.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let events_before_shell = job_end_events(&rebuilt, rebuilt_from);
        // A turn in which the rebuilt session's shell is used: its recovery
        // pass has run by then at the latest (R3).
        host.stand_in.push(
            &format!("{tag}_status"),
            "shell_job_status",
            serde_json::json!({ "job_id": job_id }),
        );
        let shell_turn = rebuilt.host_prompt("read the job's status").await;
        let after_shell = host.stand_in.calls();
        let told_shell = told_in(&host, after_second..after_shell);
        tokio::time::sleep(Duration::from_millis(500)).await;
        let events_after_shell = job_end_events(&rebuilt, rebuilt_from);
        let status_answer = host.stand_in.answer(&format!("{tag}_status"));
        let last_turn = rebuilt.host_prompt("and after that?").await;
        let after_last = host.stand_in.calls();
        let told_last = told_in(&host, after_shell..after_last);
        let unasked = host.requests_in_quiet_window(after_last).await;
        rebuilt.print_events(rebuilt_from);
        let events_after = job_end_events(&rebuilt, rebuilt_from);
        println!(
            "OBS {row} job {job_id}: the turn's first request was sent: {first_sent}; its carrying request was sent: {carrying_sent}; the interrupt answered {interrupted:?}; the unfinished turn: {unfinished_turn}; what the turn's requests carried {carried:?}; background_job_completed events before the unload {events_before}"
        );
        println!(
            "OBS {row} job {job_id}: the rebuilt registration's operation state (agent-applied cursor, feed entries): {recovered:?}; the first prompt {first_turn}, told {told_first:?}; the second prompt {second_turn}, told {told_second:?}"
        );
        println!(
            "OBS {row} job {job_id}: the turn that uses the shell {shell_turn}, the status answer {}, told {told_shell:?}; the turn after it {last_turn}, told {told_last:?}; model requests after it {unasked}; background_job_completed events after the rebuild: before the shell's first use {events_before_shell}, after it {events_after_shell}, in all {events_after}",
            clip(status_answer.as_deref().unwrap_or("NO ANSWER"))
        );

        assert!(first_sent && carrying_sent, "the turn sent no two requests");
        assert_ne!(
            unfinished_turn, "completed",
            "the turn that was to fail or be cancelled completed"
        );
        assert_eq!(carried.len(), 1, "one request of the turn carried the end");
        assert_eq!(carried[0].1.len(), 1);
        assert_eq!(events_before, 1, "the end's host event before the unload");
        assert_eq!(
            recovered,
            Some((0, 0)),
            "the rebuilt registration holds operation state of the one that was unloaded"
        );
        assert_eq!(first_turn, "completed");
        assert_eq!(second_turn, "completed");
        assert_eq!(shell_turn, "completed");
        assert_eq!(last_turn, "completed");
        if cancel {
            // Nothing kept the cancelled turn's notice, and the carry went
            // with the registration. The job's record holds an end no
            // completed run took, so the rebuilt session's first model-call
            // boundary reads it: the first prompt's first request tells the
            // end once, by the ordinary notice, and no later turn tells it.
            assert_eq!(
                told_first.len(),
                1,
                "the first prompt was not told the end in one request: {told_first:?}"
            );
            assert_eq!(told_first[0].1.len(), 1);
            assert!(
                !told_first[0].1[0].persisted,
                "the recovery pass reports by the ordinary notice"
            );
            assert_eq!(told_first[0].1[0].status, JobEndStatus::Completed);
            assert!(
                told_second.is_empty() && told_shell.is_empty(),
                "a later turn was told the end again: {told_second:?} {told_shell:?}"
            );
        } else {
            // The failed turn's commit kept the notice its request held: the
            // first prompt's first request holds exactly that notice, once.
            assert_eq!(
                told_first.len(),
                1,
                "the first prompt was not told the end in one request: {told_first:?}"
            );
            assert_eq!(
                told_first[0].1, carried[0].1,
                "the first prompt holds the failed turn's own notice"
            );
            assert!(
                told_second.is_empty() && told_shell.is_empty(),
                "a later turn was told the end again: {told_second:?} {told_shell:?}"
            );
        }
        assert!(
            told_last.is_empty(),
            "the turn after the shell's use was told the end again: {told_last:?}"
        );
        assert_eq!(unasked, 0);
        // The end's host event was emitted before the unload and the job's
        // durable record says so: the rebuilt session tells the agent the
        // end, which no completed run took, and emits no second event, at
        // its first prompt or after it.
        assert_eq!(
            (events_before_shell, events_after_shell, events_after),
            (0, 0, 0),
            "the rebuilt session emitted a host event for an end whose event was emitted before the unload"
        );
    }

    #[tokio::test]
    async fn an_end_told_in_a_failed_turn_is_told_by_that_turns_notice_after_the_session_is_unloaded_and_rebuilt()
     {
        end_told_in_an_unfinished_turn_then_unloaded("R22", false, Unload::HostTakesDown).await;
    }

    #[tokio::test]
    async fn an_end_told_in_a_cancelled_turn_is_told_at_the_first_prompt_after_the_session_is_unloaded_and_rebuilt()
     {
        end_told_in_an_unfinished_turn_then_unloaded("R23", true, Unload::HostTakesDown).await;
    }

    #[tokio::test]
    async fn an_end_told_in_a_failed_turn_is_told_by_that_turns_notice_after_a_run_that_requires_teardown()
     {
        end_told_in_an_unfinished_turn_then_unloaded("R24", false, Unload::RunRequiresTeardown)
            .await;
    }

    #[tokio::test]
    async fn an_end_told_in_a_cancelled_turn_is_told_at_the_first_prompt_after_a_run_that_requires_teardown()
     {
        end_told_in_an_unfinished_turn_then_unloaded("R25", true, Unload::RunRequiresTeardown)
            .await;
    }

    /// Every job block of each request in `range`, by request: the whole
    /// request, not only its new part.
    fn job_blocks_in_whole(
        host: &Host,
        range: std::ops::Range<usize>,
    ) -> Vec<(usize, Vec<JobBlock>)> {
        range
            .map(|index| {
                (
                    index,
                    job_blocks(&host.stand_in.request(index).unwrap_or_default()),
                )
            })
            .collect()
    }

    /// The flow of R26 and R30. Two ends overlap on the live path, the later
    /// one new. A turn that did not complete told the first: the row
    /// cancelled it (`cancel` true: the carry holds the end, and nothing
    /// keeps its notice in the transcript), or its request failed (`cancel`
    /// false: the failure's commit also keeps the notice in the transcript).
    /// The second job ends while the session is idle. The next turn's first
    /// request holds each end once, under its own job: the first again, with
    /// no second host event and no second notice beside a kept one, and the
    /// second for the first time, with its event. That completed turn takes
    /// both, and the turn after it is told neither.
    async fn a_later_end_beside_an_end_an_unfinished_turn_told(row: &'static str, cancel: bool) {
        let host = Host::open(row).await;
        let agent = host.agent().await;
        let tag = row.to_lowercase();
        let from = host.now();
        let UnfinishedTurn {
            job_id: first,
            outcome: unfinished_turn,
            after: after_unfinished,
            carried,
            ..
        } = unfinished_turn_that_told_a_host_jobs_end(&host, &agent, &tag, cancel).await;
        let events_after_first = job_end_events(&agent, from);

        // The second job ends while the session is idle and the first end
        // is carried, taken by no completed run.
        let second = host_job_ended(
            &host,
            &agent,
            &format!("printf {tag}-second"),
            &format!("{tag}-second-call"),
        )
        .await;
        let unasked_idle = host.requests_in_quiet_window(after_unfinished).await;
        let registered = host
            .adapter
            .ops_lifecycle_registry(&agent.session_id)
            .await
            .is_some();

        let next_turn = agent.host_prompt("what is new?").await;
        let after_next = host.stand_in.calls();
        let told_next = told_in(&host, after_unfinished..after_next);
        let whole_next = job_blocks_in_whole(&host, after_unfinished..after_next);
        let later_turn = agent.host_prompt("anything else?").await;
        let after_later = host.stand_in.calls();
        let told_later = told_in(&host, after_next..after_later);
        let unasked = host.requests_in_quiet_window(after_later).await;
        agent.print_events(from);
        let events = job_end_events(&agent, from);
        println!(
            "OBS {row} jobs {first} and {second}: the unfinished turn: {unfinished_turn}, carried {carried:?}; host events after it {events_after_first}; while idle with the second end: model requests {unasked_idle}, the session still has a registration: {registered}"
        );
        println!(
            "OBS {row} jobs {first} and {second}: the next turn {next_turn}, told {told_next:?}; every job block of its requests {whole_next:?}"
        );
        println!(
            "OBS {row} jobs {first} and {second}: the turn after it {later_turn}, told {told_later:?}; model requests after it {unasked}; background_job_completed events {events}"
        );

        assert_ne!(
            unfinished_turn, "completed",
            "the turn that was to fail or be cancelled completed"
        );
        assert_eq!(
            carried.len(),
            1,
            "one request of the unfinished turn carried an end"
        );
        assert_eq!(
            carried[0].1.len(),
            1,
            "the unfinished turn was told one end"
        );
        assert_eq!(events_after_first, 1, "the first end's host event");
        assert_eq!(unasked_idle, 0, "an end started a run of its own");
        assert!(
            registered,
            "the session lost its registration while an end was carried"
        );
        assert_eq!(next_turn, "completed");
        assert_eq!(
            told_next.len(),
            1,
            "the next turn was not told the ends in one request: {told_next:?}"
        );
        let blocks = &told_next[0].1;
        assert_eq!(
            blocks.len(),
            2,
            "the next turn's request does not hold each end once: {blocks:?}"
        );
        assert!(
            blocks.contains(&carried[0].1[0]),
            "the end the unfinished turn was told is not told again as it was: {blocks:?}"
        );
        let later_end: Vec<&JobBlock> = blocks
            .iter()
            .filter(|block| **block != carried[0].1[0])
            .collect();
        assert_eq!(later_end.len(), 1, "the later end is told once: {blocks:?}");
        assert_ne!(
            later_end[0].job_id, carried[0].1[0].job_id,
            "the later end took the earlier end's identity"
        );
        assert_eq!(later_end[0].status, JobEndStatus::Completed);
        assert!(
            later_end[0]
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains(&format!("{tag}-second"))),
            "the later end does not carry its own result: {later_end:?}"
        );
        // The whole request, not only its new part: no notice for either
        // end sits earlier in the transcript beside the one told now.
        let first_request = &whole_next[0].1;
        for told in blocks {
            assert_eq!(
                first_request
                    .iter()
                    .filter(|block| block.job_id == told.job_id)
                    .count(),
                1,
                "the next turn's first request does not hold the end {} once: {first_request:?}",
                told.job_id
            );
        }
        assert_eq!(later_turn, "completed");
        assert!(
            told_later.is_empty(),
            "an end a completed turn took was told again: {told_later:?}"
        );
        assert_eq!(unasked, 0);
        assert_eq!(events, 2, "one host event per end");
    }

    #[tokio::test]
    async fn a_later_end_is_told_beside_the_end_a_cancelled_turn_told_and_each_is_taken_once() {
        a_later_end_beside_an_end_an_unfinished_turn_told("R26", true).await;
    }

    #[tokio::test]
    async fn a_later_end_is_told_beside_the_end_a_failed_turn_told_and_neither_is_told_twice() {
        a_later_end_beside_an_end_an_unfinished_turn_told("R30", false).await;
    }

    /// R27. Two ends overlap inside one turn that does not complete. The
    /// turn runs two foreground commands; a host's job ends during each. The
    /// request after the first command tells the first end and is answered;
    /// the request after the second tells the second end only (the first is
    /// told once within the run), is held, and the row cancels the turn
    /// there. The run carried both and took neither. The next turn is told
    /// each of them once, under its own job, with no further host event; it
    /// takes both, and the turn after it is told neither.
    #[tokio::test]
    async fn two_ends_a_cancelled_turn_told_in_two_requests_are_each_told_again_once() {
        let host = Host::open("R27").await;
        let row = host.row;
        let agent = host.agent().await;
        // Each foreground command is held until the end of the host's job
        // that ends during it is in the session's registry.
        let busy_one = host.temp.path().join("R27-BUSY-ONE-GO");
        let busy_two = host.temp.path().join("R27-BUSY-TWO-GO");
        host.stand_in
            .push("r27_busy_one", "shell", held_foreground_call(&busy_one));
        host.stand_in
            .push("r27_busy_two", "shell", held_foreground_call(&busy_two));
        let never = host.temp.path().join("NEVER-RELEASED");
        *host
            .stand_in
            .pass_job_block_requests_before_hold
            .lock()
            .expect("pass before hold") = 1;
        *host
            .stand_in
            .hold_job_block_request_until
            .lock()
            .expect("hold job block request") = Some(never);
        let from = host.now();
        let before = host.stand_in.calls();
        let meanwhile = async {
            // The first command runs; the first job ends during it.
            let first_sent = host.request_after(before, TURN_BOUND).await;
            let first = host_job_ended_in_a_held_call(
                &host,
                &agent,
                "printf r27-first",
                "r27-first-call",
                &busy_one,
            )
            .await;
            // The second request tells the first end and starts the second
            // command; the second job ends during it.
            let second_sent = host.request_after(before + 1, TURN_BOUND).await;
            let second = host_job_ended_in_a_held_call(
                &host,
                &agent,
                "printf r27-second",
                "r27-second-call",
                &busy_two,
            )
            .await;
            // The third request tells the second end and is held.
            let third_sent = host.request_after(before + 2, TURN_BOUND).await;
            let interrupted = format!(
                "{:?}",
                host.adapter
                    .hard_cancel_current_run(&agent.session_id, "R27 cancels the carrying turn")
                    .await
            );
            (
                first_sent && second_sent && third_sent,
                first,
                second,
                interrupted,
            )
        };
        let (cancelled_turn, (sent, first, second, interrupted)) =
            tokio::join!(agent.host_prompt("wait twice"), meanwhile);
        *host
            .stand_in
            .hold_job_block_request_until
            .lock()
            .expect("hold job block request") = None;
        let after_cancelled = host.stand_in.calls();
        let carried = told_in(&host, before..after_cancelled);
        let events_after_cancelled = job_end_events(&agent, from);
        let unasked_idle = host.requests_in_quiet_window(after_cancelled).await;

        let next_turn = agent.host_prompt("what is new?").await;
        let after_next = host.stand_in.calls();
        let told_next = told_in(&host, after_cancelled..after_next);
        let whole_next = job_blocks_in_whole(&host, after_cancelled..after_next);
        let later_turn = agent.host_prompt("anything else?").await;
        let after_later = host.stand_in.calls();
        let told_later = told_in(&host, after_next..after_later);
        let unasked = host.requests_in_quiet_window(after_later).await;
        agent.print_events(from);
        let events = job_end_events(&agent, from);
        println!(
            "OBS {row} jobs {first} and {second}: the turn's three requests were sent: {sent}; the interrupt answered {interrupted}; the cancelled turn: {cancelled_turn}, carried {carried:?}; host events after it {events_after_cancelled}; model requests while idle {unasked_idle}"
        );
        println!(
            "OBS {row} jobs {first} and {second}: the next turn {next_turn}, told {told_next:?}; every job block of its requests {whole_next:?}"
        );
        println!(
            "OBS {row} jobs {first} and {second}: the turn after it {later_turn}, told {told_later:?}; model requests after it {unasked}; background_job_completed events {events}"
        );

        assert!(sent, "the turn sent no three requests");
        assert_ne!(cancelled_turn, "completed", "the cancelled turn completed");
        assert_eq!(
            carried.len(),
            2,
            "two requests of the cancelled turn told an end: {carried:?}"
        );
        assert_eq!(
            carried[0].1.len(),
            1,
            "the second request told the first end"
        );
        assert_eq!(
            carried[1].1.len(),
            1,
            "the third request told the second end only: the first is told once within the run"
        );
        assert_ne!(carried[0].1[0].job_id, carried[1].1[0].job_id);
        assert_eq!(events_after_cancelled, 2, "one host event per end");
        assert_eq!(unasked_idle, 0, "an end started a run of its own");
        assert_eq!(next_turn, "completed");
        // Each end appears once in the next turn's first request, whole:
        // the model is told each of them once in that turn.
        let first_request = &whole_next[0].1;
        for told in [&carried[0].1[0], &carried[1].1[0]] {
            assert_eq!(
                first_request
                    .iter()
                    .filter(|block| block.job_id == told.job_id)
                    .count(),
                1,
                "the next turn's first request does not hold the end {} once: {first_request:?}",
                told.job_id
            );
        }
        assert_eq!(later_turn, "completed");
        assert!(
            told_later.is_empty(),
            "an end a completed turn took was told again: {told_later:?}"
        );
        assert_eq!(unasked, 0);
        assert_eq!(events, 2, "telling an end again emits no second host event");
    }

    /// R28. Two ends overlap and are carried across an unload. A cancelled
    /// turn told the first; the second job ends while the session is idle;
    /// then the host unloads the session and builds it again. The carry does
    /// not reach the new registration (R23), and each job's record holds an
    /// end no completed run took: the rebuilt session's first model-call
    /// boundary reads them, so its first prompt reports both, each under its
    /// own job, once; the turns after it are told neither.
    #[tokio::test]
    async fn two_ends_carried_across_an_unload_are_each_told_once_at_the_first_prompt() {
        let host = Host::open("R28").await;
        let row = host.row;
        let agent = host.agent().await;
        let UnfinishedTurn {
            job_id: first,
            outcome: cancelled_turn,
            after: after_cancelled,
            carried,
            ..
        } = unfinished_turn_that_told_a_host_jobs_end(&host, &agent, "r28", true).await;
        let second = host_job_ended(&host, &agent, "printf r28-second", "r28-second-call").await;
        let unasked_idle = host.requests_in_quiet_window(after_cancelled).await;

        host.take_down(&agent.session_id).await;
        let rebuilt = host.rebuild(&agent.session_id).await;
        let rebuilt_from = host.now();
        let first_turn = rebuilt.host_prompt("what is new?").await;
        let after_first = host.stand_in.calls();
        let told_first = told_in(&host, after_cancelled..after_first);
        host.stand_in.push(
            "r28_status",
            "shell_job_status",
            serde_json::json!({ "job_id": second }),
        );
        let shell_turn = rebuilt.host_prompt("read the second job's status").await;
        let after_shell = host.stand_in.calls();
        let told_shell = told_in(&host, after_first..after_shell);
        let whole_shell = job_blocks_in_whole(&host, after_first..after_shell);
        let last_turn = rebuilt.host_prompt("and after that?").await;
        let after_last = host.stand_in.calls();
        let told_last = told_in(&host, after_shell..after_last);
        let unasked = host.requests_in_quiet_window(after_last).await;
        rebuilt.print_events(rebuilt_from);
        let events_after = job_end_events(&rebuilt, rebuilt_from);
        println!(
            "OBS {row} jobs {first} and {second}: the cancelled turn: {cancelled_turn}, carried {carried:?}; model requests while idle {unasked_idle}; after the rebuild the first prompt {first_turn}, told {told_first:?}"
        );
        println!(
            "OBS {row} jobs {first} and {second}: the turn that uses the shell {shell_turn}, told {told_shell:?}; every job block of its requests {whole_shell:?}"
        );
        println!(
            "OBS {row} jobs {first} and {second}: the turn after it {last_turn}, told {told_last:?}; model requests after it {unasked}; background_job_completed events after the rebuild {events_after}"
        );

        assert_ne!(cancelled_turn, "completed", "the cancelled turn completed");
        assert_eq!(
            carried.len(),
            1,
            "one request of the cancelled turn carried an end"
        );
        assert_eq!(unasked_idle, 0, "an end started a run of its own");
        assert_eq!(first_turn, "completed");
        assert_eq!(shell_turn, "completed");
        let told: Vec<&JobBlock> = told_first
            .iter()
            .flat_map(|(_, blocks)| blocks.iter())
            .collect();
        assert_eq!(
            told.len(),
            2,
            "the first prompt was not told each end once: {told_first:?}"
        );
        assert!(
            told_shell.is_empty(),
            "the turn that uses the shell was told an end the first prompt told: {told_shell:?}"
        );
        assert_ne!(
            told[0].job_id, told[1].job_id,
            "one end took the other's identity"
        );
        let mut results: Vec<&str> = told
            .iter()
            .filter_map(|block| block.detail.as_deref())
            .collect();
        results.sort_unstable();
        assert_eq!(
            results.len(),
            2,
            "an end is told without its result: {told:?}"
        );
        assert!(
            results[0].contains("r28-second") && results[1].contains("r28-token"),
            "the two ends do not carry their own results: {results:?}"
        );
        assert_eq!(last_turn, "completed");
        assert!(
            told_last.is_empty(),
            "an end the first prompt took was told again: {told_last:?}"
        );
        assert_eq!(unasked, 0);
        // The first end's host event was emitted before the unload, in the
        // cancelled turn; the second job ended while the session was idle,
        // so no request had held it and no event had been emitted for it.
        // After the rebuild there is one event, and it is the second end's.
        let second_end = told
            .iter()
            .find(|block| {
                block
                    .detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains("r28-second"))
            })
            .map(|block| block.job_id.clone());
        let emitted_after: Vec<String> = rebuilt
            .events
            .lock()
            .expect("events")
            .iter()
            .filter(|event| event.at.as_millis() >= rebuilt_from)
            .filter_map(|event| event.job.as_ref().map(|(job_id, _)| job_id.clone()))
            .collect();
        assert_eq!(
            events_after, 1,
            "the rebuilt session did not emit exactly the one event that was still owed: {emitted_after:?}"
        );
        assert_eq!(
            emitted_after.first().cloned(),
            second_end,
            "the event after the rebuild is not the end's whose event was never emitted"
        );
    }

    /// R29. An end that a completed turn took, and then an unload. A host's
    /// job ends while the agent's turn runs; the turn's next request tells
    /// it and the turn completes: the end is settled. The host unloads the
    /// session and builds it again. The registration built next tells the
    /// agent nothing of the settled end, neither before nor at the first use
    /// of its shell, and emits no host event for it: the job's durable
    /// record holds that a completed run took the end, so the shell's
    /// recovery pass does not register it again. `shell_job_status` still
    /// answers the job from its record.
    #[tokio::test]
    async fn an_end_a_completed_turn_took_and_the_registration_built_after_an_unload() {
        let host = Host::open("R29").await;
        let row = host.row;
        let agent = host.agent().await;
        // The foreground command is held until the host job's end is in the
        // session's registry.
        let busy = host.temp.path().join("R29-BUSY-GO");
        host.stand_in
            .push("r29_busy", "shell", held_foreground_call(&busy));
        let from = host.now();
        let before = host.stand_in.calls();
        let meanwhile = async {
            let first_sent = host.request_after(before, TURN_BOUND).await;
            let job_id = host_job_ended_in_a_held_call(
                &host,
                &agent,
                "printf r29-token",
                "r29-host-call",
                &busy,
            )
            .await;
            (first_sent, job_id)
        };
        let (settling_turn, (first_sent, job_id)) =
            tokio::join!(agent.host_prompt("wait a while"), meanwhile);
        let after_settled = host.stand_in.calls();
        let told_settling = told_in(&host, before..after_settled);
        let events_before = job_end_events(&agent, from);
        let follow_up = agent.host_prompt("anything else?").await;
        let after_follow_up = host.stand_in.calls();
        let told_follow_up = told_in(&host, after_settled..after_follow_up);

        host.take_down(&agent.session_id).await;
        let rebuilt = host.rebuild(&agent.session_id).await;
        let rebuilt_from = host.now();
        let first_turn = rebuilt.host_prompt("what is new?").await;
        let after_first = host.stand_in.calls();
        let told_first = told_in(&host, after_follow_up..after_first);
        host.stand_in.push(
            "r29_status",
            "shell_job_status",
            serde_json::json!({ "job_id": job_id }),
        );
        let shell_turn = rebuilt.host_prompt("read the job's status").await;
        let after_shell = host.stand_in.calls();
        let told_shell = told_in(&host, after_first..after_shell);
        let status_answer = host.stand_in.answer("r29_status").unwrap_or_default();
        let last_turn = rebuilt.host_prompt("and after that?").await;
        let after_last = host.stand_in.calls();
        let told_last = told_in(&host, after_shell..after_last);
        let unasked = host.requests_in_quiet_window(after_last).await;
        rebuilt.print_events(rebuilt_from);
        let events_after = job_end_events(&rebuilt, rebuilt_from);
        println!(
            "OBS {row} job {job_id}: the turn's first request was sent: {first_sent}; the settling turn {settling_turn}, told {told_settling:?}; host events {events_before}; the turn after it {follow_up}, told {told_follow_up:?}; the status answer after the rebuild {}",
            clip(&status_answer)
        );
        println!(
            "OBS {row} job {job_id}: after the unload and the rebuild: the first prompt {first_turn}, told {told_first:?}; the turn that uses the shell {shell_turn}, told {told_shell:?}; the turn after it {last_turn}, told {told_last:?}; model requests after it {unasked}; background_job_completed events after the rebuild {events_after}"
        );

        assert!(first_sent, "the turn sent no request");
        assert_eq!(
            settling_turn, "completed",
            "the turn that told the end did not complete"
        );
        assert_eq!(
            told_settling.len(),
            1,
            "one request of the turn told the end"
        );
        assert_eq!(events_before, 1, "the end's host event");
        assert_eq!(follow_up, "completed");
        assert!(
            told_follow_up.is_empty(),
            "the end a completed turn took was told again: {told_follow_up:?}"
        );
        assert_eq!(first_turn, "completed");
        assert_eq!(shell_turn, "completed");
        assert_eq!(last_turn, "completed");
        assert_eq!(unasked, 0);
        assert!(
            told_first.is_empty() && told_shell.is_empty() && told_last.is_empty(),
            "the registration built after the unload told the agent an end that a completed turn had taken: first {told_first:?}, shell {told_shell:?}, last {told_last:?}"
        );
        assert_eq!(
            events_after, 0,
            "the rebuilt session emitted a host event for a settled end"
        );
        assert!(
            status_answer.contains("completed") && status_answer.contains("r29-token"),
            "the job's status is not answered from its record after the rebuild: {status_answer}"
        );
    }

    /// R32. An end whose host event was never emitted. A host's job ends
    /// while the session is idle, so no turn's boundary places it in a
    /// request and no event is emitted for it. The host unloads the session
    /// and builds it again. The job's durable record holds that the event
    /// is still owed and that no completed run took the end: the rebuilt
    /// session's first model-call boundary reads it, so the first prompt
    /// tells the agent the end once and the event is emitted once there,
    /// and a later turn is told nothing and emits nothing.
    #[tokio::test]
    async fn an_end_whose_event_was_never_emitted_gets_its_one_event_after_the_session_is_rebuilt()
    {
        let host = Host::open("R32").await;
        let row = host.row;
        let agent = host.agent().await;
        let from = host.now();
        let idle = host.stand_in.calls();
        let job_id = host_job_ended(&host, &agent, "printf r32-token", "r32-host-call").await;
        let unasked_idle = host.requests_in_quiet_window(idle).await;
        let events_before = job_end_events(&agent, from);

        host.take_down(&agent.session_id).await;
        let rebuilt = host.rebuild(&agent.session_id).await;
        let rebuilt_from = host.now();
        let first_turn = rebuilt.host_prompt("what is new?").await;
        let after_first = host.stand_in.calls();
        let told_first = told_in(&host, idle..after_first);
        tokio::time::sleep(Duration::from_millis(500)).await;
        let events_before_shell = job_end_events(&rebuilt, rebuilt_from);
        host.stand_in.push(
            "r32_status",
            "shell_job_status",
            serde_json::json!({ "job_id": job_id }),
        );
        let shell_turn = rebuilt.host_prompt("read the job's status").await;
        let after_shell = host.stand_in.calls();
        let told_shell = told_in(&host, after_first..after_shell);
        tokio::time::sleep(Duration::from_millis(500)).await;
        let events_after_shell = job_end_events(&rebuilt, rebuilt_from);
        let last_turn = rebuilt.host_prompt("and after that?").await;
        let after_last = host.stand_in.calls();
        let told_last = told_in(&host, after_shell..after_last);
        let unasked = host.requests_in_quiet_window(after_last).await;
        rebuilt.print_events(rebuilt_from);
        let events_after = job_end_events(&rebuilt, rebuilt_from);
        println!(
            "OBS {row} job {job_id}: model requests while idle after its end {unasked_idle}; host events before the unload {events_before}"
        );
        println!(
            "OBS {row} job {job_id}: after the unload and the rebuild: the first prompt {first_turn}, told {told_first:?}, host events by then {events_before_shell}; the turn that uses the shell {shell_turn}, told {told_shell:?}, host events by then {events_after_shell}; the turn after it {last_turn}, told {told_last:?}; model requests after it {unasked}; host events after the rebuild in all {events_after}"
        );

        assert_eq!(unasked_idle, 0, "the host's job asked the model");
        assert_eq!(
            events_before, 0,
            "a host event was emitted for an end no request had held"
        );
        assert_eq!(first_turn, "completed");
        assert_eq!(shell_turn, "completed");
        assert_eq!(last_turn, "completed");
        assert_eq!(
            told_first.len(),
            1,
            "the first prompt was not told the end in one request: {told_first:?}"
        );
        assert_eq!(told_first[0].1.len(), 1);
        assert_eq!(told_first[0].1[0].status, JobEndStatus::Completed);
        assert!(
            told_shell.is_empty() && told_last.is_empty(),
            "a turn after the first prompt was told the end again: {told_shell:?} {told_last:?}"
        );
        assert_eq!(unasked, 0);
        assert_eq!(
            (events_before_shell, events_after_shell, events_after),
            (1, 1, 1),
            "the end whose event was never emitted did not get exactly one event at the first prompt"
        );
    }

    /// The members of the job machine's stored state as 0.9.19 wrote them: a
    /// copy of the member names of its jobs store's `PersistedMachineState`
    /// (the jobs crate's SQLite store source at the tag v0.9.19, lines 124 to
    /// 157), sorted. The jobs crate's own row holds the same copy.
    const RELEASED_JOB_MACHINE_STATE_MEMBERS: &[&str] = &[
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

    /// The realm's jobs database under the row's directory.
    fn jobs_database(host: &Host) -> PathBuf {
        fn find(dir: &Path, found: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).expect("read a directory of the row") {
                let path = entry.expect("a directory entry").path();
                if path.is_dir() {
                    find(&path, found);
                } else if path.file_name().is_some_and(|name| name == "jobs.sqlite3") {
                    found.push(path);
                }
            }
        }
        let mut found = Vec::new();
        find(host.temp.path(), &mut found);
        assert_eq!(
            found.len(),
            1,
            "one jobs database under the row's directory: {found:?}"
        );
        found.remove(0)
    }

    /// Puts the stored document of the running job `job_id` into the form
    /// 0.9.19 wrote: its machine state loses the two end facts and holds
    /// exactly the released members. Answers false, and writes nothing,
    /// while the job's record is not in the running phase.
    fn rewrite_running_job_in_the_released_form(database: &Path, job_id: &str) -> bool {
        let connection =
            meerkat_sqlite::Connection::open(database).expect("open the jobs database");
        connection
            .busy_timeout(Duration::from_secs(5))
            .expect("wait for the store's own writes");
        connection
            .execute_batch("BEGIN IMMEDIATE")
            .expect("begin the rewrite");
        let stored: Vec<u8> = connection
            .query_row(
                "SELECT job_json FROM detached_jobs WHERE job_id = ?1",
                [job_id],
                |row| row.get(0),
            )
            .expect("the job's stored document");
        let mut document: serde_json::Value =
            serde_json::from_slice(&stored).expect("the stored document is JSON");
        let state = document["job"]["machine_state"]
            .as_object_mut()
            .expect("the document holds the machine state");
        if state["lifecycle_phase"] != "running" {
            connection
                .execute_batch("ROLLBACK")
                .expect("leave the record as it is");
            return false;
        }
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
            members, RELEASED_JOB_MACHINE_STATE_MEMBERS,
            "without the two end facts the machine state is not the released form"
        );
        let rewritten = serde_json::to_vec(&document).expect("encode the document");
        let changed = connection
            .execute(
                "UPDATE detached_jobs SET job_json = ?1 WHERE job_id = ?2",
                (&rewritten, job_id),
            )
            .expect("write the released form");
        assert_eq!(changed, 1, "one job row is rewritten");
        connection
            .execute_batch("COMMIT")
            .expect("commit the rewrite");
        true
    }

    /// R34. A job that a release without the end facts claimed, ended by
    /// this one. The host starts a job for the session; while it runs, its
    /// stored record is put into the form 0.9.19 wrote (the machine state
    /// without `end_host_event` and `end_taken_by_completed_run`), which is
    /// the record of a job that release claimed and left running. The job
    /// then ends here. Its end was committed by this release, so it cannot
    /// have been emitted before: the next turn is told the end once and the
    /// end's one host event is emitted there; a later turn is told nothing
    /// and nothing more is emitted.
    #[tokio::test]
    async fn a_job_claimed_in_the_released_form_and_ended_here_is_told_once_with_one_event() {
        let host = Host::open("R34").await;
        let row = host.row;
        let agent = host.agent().await;
        // The agent's own held job keeps the registration serving while it
        // is idle, as in R13.
        let keep = host.temp.path().join("RELEASE-KEEP");
        let kept = agent
            .start_held_job("r34_keep", &held_job(&keep, "r34-kept"))
            .await;
        let from = host.now();
        let idle = host.stand_in.calls();

        let release = host.temp.path().join("RELEASE-R34");
        let manager = host.host_route_manager(&agent.session_id).await;
        let job_id = manager
            .spawn_job_for_call(&held_job(&release, "r34-token"), None, 30, "r34-host-call")
            .await
            .expect("the host starts a background job for the session")
            .to_string();
        let database = jobs_database(&host);
        let deadline = Instant::now() + JOB_END_BOUND;
        let mut rewritten = false;
        while !rewritten && Instant::now() < deadline {
            rewritten = rewrite_running_job_in_the_released_form(&database, &job_id);
            if !rewritten {
                tokio::time::sleep(SAMPLE).await;
            }
        }
        assert!(
            rewritten,
            "the job's record did not reach the running phase"
        );
        let (while_running, _) = host.durable(&job_id).await;
        println!(
            "OBS {row} job {job_id}: its record was put into the released form while it ran at +{} ms: {while_running}",
            host.now()
        );

        std::fs::write(&release, b"go").expect("release the job");
        let terminal = host.durable_terminal_within(&job_id, JOB_END_BOUND).await;
        println!(
            "OBS {row} job {job_id}: its durable terminal {terminal:?} at +{} ms",
            host.now()
        );
        assert!(
            matches!(terminal, Some(meerkat::JobTerminalResult::Succeeded { .. })),
            "the job did not end"
        );
        let unasked_idle = host.requests_in_quiet_window(idle).await;
        let events_idle = job_end_events(&agent, from);

        let next_turn = agent.host_prompt("what is new?").await;
        let after_next = host.stand_in.calls();
        let told = told_in(&host, idle..after_next);
        tokio::time::sleep(Duration::from_millis(500)).await;
        let events_next = job_end_events(&agent, from);

        let later_turn = agent.host_prompt("anything else?").await;
        let after_later = host.stand_in.calls();
        let told_later = told_in(&host, after_next..after_later);
        tokio::time::sleep(Duration::from_millis(500)).await;
        agent.print_events(from);
        let events = job_end_events(&agent, from);
        println!(
            "OBS {row} job {job_id}: model requests while idle after its end {unasked_idle}, host events by then {events_idle}; the next turn {next_turn}, told {told:?}, host events by then {events_next}; the turn after it {later_turn}, told {told_later:?}; host events in all {events}"
        );

        // The row is over: the held job may end.
        std::fs::write(&keep, b"go").expect("release the held job");
        let kept_terminal = host.durable_terminal_within(&kept, JOB_END_BOUND).await;
        println!("OBS {row} the held job {kept} ended after the row: {kept_terminal:?}");

        assert_eq!(unasked_idle, 0, "the host's job asked the model");
        assert_eq!(
            events_idle, 0,
            "a host event was emitted for an end no request had held"
        );
        assert_eq!(next_turn, "completed");
        assert_eq!(
            told.len(),
            1,
            "the next turn was not told the end in one request: {told:?}"
        );
        assert_eq!(told[0].1.len(), 1);
        assert_eq!(told[0].1[0].status, JobEndStatus::Completed);
        assert_eq!(later_turn, "completed");
        assert!(
            told_later.is_empty(),
            "the end a completed turn took was told again: {told_later:?}"
        );
        assert_eq!(
            (events_next, events),
            (1, 1),
            "an end committed by this release did not get exactly one host event in the turn that told it"
        );
    }

    /// The flow of R35 and R36: a job-end turn that is cut off, and the host
    /// started again, as after a kill of the host in that turn.
    ///
    /// The agent starts a job of its own and goes idle; the job's end gives
    /// it its job-end turn, whose first request holds the job's durable
    /// record. That turn does not complete. With `after_a_committed_round`
    /// the stand-in answers the first request with a call, so the round
    /// commits and the record with it, and the row cancels the turn while its
    /// second request waits. Without it the row cancels the turn while its
    /// first request waits. The host is then stopped and another started on
    /// the same store: the registration that told the end is gone, and no
    /// completed turn took the end. The session's next turn uses its shell,
    /// which finds the job again.
    ///
    /// The end is owed to that turn, once. Its request names the job's end
    /// by one block: where the transcript kept the durable record, by the
    /// record and by no notice beside it. The end's host event was emitted
    /// by the cut turn and is not emitted again. A later turn is told
    /// nothing.
    async fn job_end_turn_cut_off_then_the_host_started_again(
        row: &'static str,
        after_a_committed_round: bool,
    ) {
        let host = Host::open(row).await;
        let agent = host.agent().await;
        let session_id = agent.session_id.clone();
        let from = host.now();
        let release = host.temp.path().join("RELEASE-JOB");
        let job_id = agent
            .start_held_job_until_idle("cut_start", &release, "cut-token")
            .await;
        let idle = host.stand_in.calls();

        let never = host.temp.path().join("NEVER-RELEASED");
        let cut_at = if after_a_committed_round {
            // The first request is answered with a call (the stand-in reads
            // the job's status); the turn's closing answer waits.
            *host.stand_in.hold_answer_until.lock().expect("hold answer") = Some(never);
            idle + 1
        } else {
            // The first request, which carries the record, waits.
            *host
                .stand_in
                .hold_job_block_request_until
                .lock()
                .expect("hold job block request") = Some(never);
            idle
        };
        std::fs::write(&release, b"go").expect("release after the cut is armed");
        let waiting = host.request_after(cut_at, JOB_END_BOUND).await;
        let interrupted = format!(
            "{:?}",
            host.adapter
                .hard_cancel_current_run(&session_id, "the row cuts the job-end turn off")
                .await
        );
        *host.stand_in.hold_answer_until.lock().expect("hold answer") = None;
        *host
            .stand_in
            .hold_job_block_request_until
            .lock()
            .expect("hold job block request") = None;
        let after_cut = host.stand_in.calls();
        let unasked_after_cut = host.requests_in_quiet_window(after_cut).await;
        let carried = told_in(&host, idle..after_cut);
        let last_of_the_cut_turn = host
            .stand_in
            .request(after_cut.saturating_sub(1))
            .unwrap_or_default();
        let held_by_the_cut_turn = job_blocks(&last_of_the_cut_turn);
        agent.print_events(from);
        let events_before = job_end_events(&agent, from);
        println!(
            "OBS {row} job {job_id}: the job-end turn's request {cut_at} was waiting: {waiting}; the interrupt answered {interrupted}; its requests carried {carried:?}; its last request held {held_by_the_cut_turn:?}; model requests after it {unasked_after_cut}; host events before the stop {events_before}"
        );
        drop(agent);

        let host = host.stopped_and_started_again().await;
        let rebuilt = host.rebuild(&session_id).await;
        let rebuilt_from = host.now();
        let before_shell = host.stand_in.calls();
        host.stand_in.push(
            "cut_status",
            "shell_job_status",
            serde_json::json!({ "job_id": job_id }),
        );
        let shell_turn = rebuilt.host_prompt("read the job's status").await;
        let after_shell = host.stand_in.calls();
        let told_shell = told_in(&host, before_shell..after_shell);
        let whole_shell = job_blocks(
            &host
                .stand_in
                .request(after_shell.saturating_sub(1))
                .unwrap_or_default(),
        );
        let later_turn = rebuilt.host_prompt("anything else?").await;
        let after_later = host.stand_in.calls();
        let told_later = told_in(&host, after_shell..after_later);
        let whole_later = job_blocks(
            &host
                .stand_in
                .request(after_later.saturating_sub(1))
                .unwrap_or_default(),
        );
        let unasked = host.requests_in_quiet_window(after_later).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        rebuilt.print_events(rebuilt_from);
        let events_after = job_end_events(&rebuilt, rebuilt_from);
        println!(
            "OBS {row} job {job_id} on the host started again: the turn that uses the shell {shell_turn}, told in its new parts {told_shell:?}, its last request held {whole_shell:?}; the turn after it {later_turn}, told {told_later:?}, its last request held {whole_later:?}; model requests after it {unasked}; host events {events_after}"
        );

        assert!(
            waiting,
            "the job-end turn did not reach the request to cut at"
        );
        assert_eq!(
            carried.len(),
            1,
            "the job-end turn told the end in one request: {carried:?}"
        );
        assert_eq!(carried[0].1.len(), 1);
        assert!(
            carried[0].1[0].persisted,
            "the job-end turn carried the durable record"
        );
        assert_eq!(carried[0].1[0].job_id, job_id);
        assert_eq!(
            unasked_after_cut, 0,
            "the cut job-end turn was followed by another run"
        );
        assert_eq!(
            events_before, 1,
            "the cut turn emitted the end's host event once"
        );
        if after_a_committed_round {
            assert_eq!(
                held_by_the_cut_turn.len(),
                1,
                "the committed round holds the record: {held_by_the_cut_turn:?}"
            );
        }

        assert_eq!(shell_turn, "completed");
        assert_eq!(
            whole_shell.len(),
            1,
            "the request of the turn the end is owed to does not name it by exactly one block: {whole_shell:?}"
        );
        if after_a_committed_round {
            assert!(
                whole_shell[0].persisted && whole_shell[0].job_id == job_id,
                "the one block is not the durable record the transcript kept: {whole_shell:?}"
            );
            assert!(
                told_shell.is_empty(),
                "a notice was added beside the durable record the transcript kept: {told_shell:?}"
            );
        }
        assert_eq!(later_turn, "completed");
        assert!(
            told_later.is_empty(),
            "the end a completed turn took was told again: {told_later:?}"
        );
        assert!(
            whole_later.len() <= 1,
            "a later request names the end by more than one block: {whole_later:?}"
        );
        assert_eq!(unasked, 0);
        assert_eq!(
            events_after, 0,
            "the end's host event was emitted a second time on the host started again"
        );
    }

    /// R35. The job-end turn is cut off after a committed round, then the
    /// host is started again: the transcript keeps the durable record, and
    /// the turn the end is owed to gets no notice beside it.
    #[tokio::test]
    async fn an_end_whose_job_end_turn_was_cut_off_after_a_committed_round_is_told_by_its_record_alone_after_the_host_is_started_again()
     {
        job_end_turn_cut_off_then_the_host_started_again("R35", true).await;
    }

    /// R36. The job-end turn is cut off before any round committed, then the
    /// host is started again: the turn the end is owed to is told it by one
    /// block.
    #[tokio::test]
    async fn an_end_whose_job_end_turn_was_cut_off_before_a_round_is_told_once_after_the_host_is_started_again()
     {
        job_end_turn_cut_off_then_the_host_started_again("R36", false).await;
    }

    /// R31. Two of the agent's own jobs overlap on the carried path. One
    /// turn starts both and runs a foreground command; the first job ends
    /// while the turn runs, the turn's next request carries its notice, and
    /// the provider fails that request: the first end is carried, taken by
    /// no completed run. The idle agent is given its job-end turn for it,
    /// and the row holds that turn's first request, which carries the first
    /// job's durable record. While that delivery is pending the second job
    /// ends. The pending delivery is not displaced: the first job's record
    /// is told under its own id with its own result, the second job's end is
    /// told under its own id with its own result, each once, each with one
    /// host event, and a later turn is told neither again.
    #[tokio::test]
    async fn a_second_own_job_that_ends_while_the_first_ends_job_end_turn_is_pending_displaces_nothing()
     {
        use meerkat_core::completion_feed::CompletionFeed;

        async fn registry_end_after(feed: &dyn CompletionFeed, after: u64) {
            tokio::time::timeout(JOB_END_BOUND, feed.wait_for_advance(after))
                .await
                .expect("the released job's end never reached the session registry");
            let batch = feed.list_since(after);
            assert_eq!(batch.entries.len(), 1, "only the released job may end");
            println!("OBS R31 registry completion after {after}: {batch:?}");
        }

        let host = Host::open("R31").await;
        let row = host.row;
        let agent = host.agent().await;
        let release = host.temp.path().join("RELEASE-SECOND");
        let release_first = host.temp.path().join("RELEASE-FIRST");
        let release_busy = host.temp.path().join("RELEASE-BUSY");
        let busy_entered = host.temp.path().join("BUSY-ENTERED");
        let pending = host.temp.path().join("PENDING-DELIVERY");
        host.stand_in.push(
            "r31_first",
            "shell",
            held_background_job(&held_job(&release_first, "r31-first")),
        );
        host.stand_in.push(
            "r31_second",
            "shell",
            held_background_job(&held_job(&release, "r31-second")),
        );
        host.stand_in.push(
            "r31_busy",
            "shell",
            serde_json::json!({
                "command": format!(
                    "printf entered > '{}'; {}",
                    busy_entered.display(),
                    held_job(&release_busy, "r31-busy")
                ),
                "timeout_secs": HELD_JOB_TIMEOUT_SECS,
            }),
        );
        // The provider fails the request that carries the first end; the
        // next request that carries a job block (the job-end turn's first)
        // waits for the row.
        host.stand_in.fail_next_job_block_requests(1);
        *host
            .stand_in
            .hold_job_block_request_until
            .lock()
            .expect("hold job block request") = Some(pending.clone());
        let from = host.now();
        let start_turn = agent.host_prompt(START_PROMPT);
        tokio::pin!(start_turn);
        let both_starts_and_busy_call = async {
            let deadline = Instant::now() + TURN_BOUND;
            loop {
                if host.stand_in.answer("r31_first").is_some()
                    && host.stand_in.answer("r31_second").is_some()
                    && busy_entered.exists()
                {
                    return true;
                }
                if Instant::now() >= deadline {
                    return false;
                }
                tokio::time::sleep(SAMPLE).await;
            }
        };
        let staged = tokio::select! {
            staged = both_starts_and_busy_call => staged,
            outcome = &mut start_turn => {
                println!("OBS R31 the start turn ended before both jobs and the busy call: {outcome}");
                false
            }
        };
        assert!(
            staged,
            "both jobs and the held foreground call were not started"
        );
        let job_of = |call_id: &str| {
            job_id_in(&host.stand_in.answer(call_id).unwrap_or_default())
                .expect("the start call's answer names no job id")
        };
        let (first, second) = (job_of("r31_first"), job_of("r31_second"));
        assert_eq!(agent.is_active().await, Some(true));
        let registry = host
            .adapter
            .ops_lifecycle_registry(&agent.session_id)
            .await
            .expect("the session's own operation registry");
        let feed = registry.completion_feed_handle();
        let before_first = feed.watermark();
        std::fs::write(&release_first, b"go").expect("release the first of two started jobs");
        let first_end = host.durable_terminal_within(&first, JOB_END_BOUND).await;
        assert!(matches!(
            first_end,
            Some(meerkat::JobTerminalResult::Succeeded { .. })
        ));
        registry_end_after(&*feed, before_first).await;
        std::fs::write(&release_busy, b"go").expect("let the running turn carry the first end");
        let failed_turn = start_turn.await;
        let failed = host.stand_in.failed();
        // The held wake request may already have arrived when the failed
        // prompt returns. The failed request itself marks this boundary.
        let after_failed = failed
            .first()
            .copied()
            .expect("the start turn reached no failed request")
            + 1;
        let carried = told_in(&host, 0..after_failed);
        let events_at_failure = job_end_events(&agent, from);

        // The first end's delivery is pending: the job-end turn's first
        // request is held. The second job ends meanwhile.
        let woke = host.request_after(after_failed, JOB_END_BOUND).await;
        let pending_request = host.stand_in.request(after_failed).unwrap_or_default();
        let pending_blocks = job_blocks(new_part(&pending_request));
        let before_second = feed.watermark();
        std::fs::write(&release, b"go").expect("release the second job");
        let second_end = host.durable_terminal_within(&second, JOB_END_BOUND).await;
        // Durable storage can lead the registry projection. Observe the
        // registry before letting the pending request finish its run.
        registry_end_after(&*feed, before_second).await;
        let requests_while_pending = host.stand_in.calls() - after_failed;
        std::fs::write(&pending, b"go").expect("answer the pending request");
        assert!(
            agent
                .no_run_in_flight_by(from, Instant::now() + TURN_BOUND)
                .await,
            "the pending job-end run did not end before the quiet window"
        );
        tokio::time::sleep(QUIET_WINDOW * 2).await;
        let after_wake = host.stand_in.calls();
        let unasked_after_wake = host.requests_in_quiet_window(after_wake).await;
        let runs_after_wake = agent.events_named("run_started", from);
        let told_after_failure = told_in(&host, after_failed..after_wake);
        let events_after_wake = job_end_events(&agent, from);

        let later_turn = agent.host_prompt("anything else?").await;
        let after_later = host.stand_in.calls();
        let told_later = told_in(&host, after_wake..after_later);
        let last_turn = agent.host_prompt("and now?").await;
        let told_last = told_in(&host, after_later..host.stand_in.calls());
        let last = host
            .stand_in
            .request(host.stand_in.calls() - 1)
            .unwrap_or_default();
        let kept = job_blocks(&last);
        let unasked = host.requests_in_quiet_window(host.stand_in.calls()).await;
        agent.print_events(from);
        let events = job_end_events(&agent, from);
        let runs = agent.events_named("run_started", from);
        println!(
            "OBS {row} jobs {first} and {second}: the turn whose request failed: {failed_turn}; failed requests {failed:?}; what they carried {carried:?}; host events by then {events_at_failure}"
        );
        println!(
            "OBS {row} jobs {first} and {second}: woke={woke}; the pending request's job blocks {pending_blocks:?}; the second job's durable terminal {second_end:?}; requests while the delivery was pending {requests_while_pending}"
        );
        println!(
            "OBS {row} jobs {first} and {second}: after the pending request was answered: requests that named a job {told_after_failure:?}; runs started so far {runs_after_wake}; host events so far {events_after_wake}; model requests in the quiet window after {unasked_after_wake}"
        );
        println!(
            "OBS {row} jobs {first} and {second}: the later turn {later_turn}, told {told_later:?}; the last turn {last_turn}, told {told_last:?}; job blocks in the last request {kept:?}; runs in all {runs}; host events in all {events}; model requests after the last turn {unasked}"
        );

        assert_ne!(
            failed_turn, "completed",
            "the turn whose request failed completed"
        );
        assert_eq!(failed.len(), 1, "one request was failed");
        assert_eq!(
            carried.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
            failed,
            "the failed request is the one that carried the first end"
        );
        assert_eq!(carried[0].1.len(), 1, "the failed turn was told one end");
        assert_eq!(carried[0].1[0].job_id, first);
        assert_eq!(events_at_failure, 1, "the first end's host event");
        assert!(woke, "the end no completed run took started no run");
        assert!(
            matches!(
                second_end,
                Some(meerkat::JobTerminalResult::Succeeded { .. })
            ),
            "the second job did not end while the delivery was pending"
        );
        assert_eq!(
            requests_while_pending, 1,
            "the pending delivery was not pending while the second job ended"
        );
        // a, b: the pending delivery holds the first job's record, under its
        // own id and with its own result, and the second end changed nothing
        // of it.
        let pending_records: Vec<&JobBlock> = pending_blocks
            .iter()
            .filter(|block| block.persisted)
            .collect();
        assert_eq!(
            pending_records.len(),
            1,
            "the pending delivery does not hold one durable record: {pending_blocks:?}"
        );
        assert_eq!(pending_records[0].job_id, first);
        assert_eq!(pending_records[0].status, JobEndStatus::Completed);
        assert!(
            pending_records[0]
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("r31-first")),
            "the first job's record does not carry its own result: {pending_records:?}"
        );
        // c: in the transcript after everything, each end is there once. The
        // first: its record once, and beside it only the notice the failed
        // turn's commit kept (the stated limit of R14). The second: one
        // block, under its own id, with its own result.
        let of = |job_id: &str| -> Vec<&JobBlock> {
            kept.iter().filter(|block| block.job_id == job_id).collect()
        };
        let first_kept = of(&first);
        assert_eq!(
            first_kept.iter().filter(|block| block.persisted).count(),
            1,
            "the transcript does not hold the first job's record once: {first_kept:?}"
        );
        assert_eq!(
            first_kept
                .iter()
                .filter(|block| !block.persisted)
                .map(|block| (**block).clone())
                .collect::<Vec<_>>(),
            carried[0].1,
            "the notices beside the first job's record are not exactly the ones the failed request held"
        );
        let second_kept = of(&second);
        assert_eq!(
            second_kept.len(),
            1,
            "the transcript does not hold the second job's end once: {second_kept:?}"
        );
        assert_eq!(second_kept[0].status, JobEndStatus::Completed);
        assert!(
            second_kept[0]
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("r31-second")),
            "the second job's end does not carry its own result: {second_kept:?}"
        );
        assert_eq!(
            kept.len(),
            first_kept.len() + second_kept.len(),
            "the transcript holds a job block of neither job: {kept:?}"
        );
        assert_eq!(events, 2, "one host event per end");
        // The second end was told in the job-end turn that was running when
        // it arrived (as R6): it starts no run of its own.
        assert_eq!(
            runs_after_wake, 2,
            "the start turn and one job-end turn, no more"
        );
        assert_eq!(
            runs, 4,
            "the start turn, the job-end turn and the host's two later prompts"
        );
        // d: nothing is left to tell.
        assert_eq!(unasked_after_wake, 0);
        assert_eq!(later_turn, "completed");
        assert_eq!(last_turn, "completed");
        assert!(
            told_later.is_empty() && told_last.is_empty(),
            "an end a completed turn took was told again: {told_later:?}, {told_last:?}"
        );
        assert_eq!(unasked, 0);
    }

    /// R33. A host is stopped and another is started on the same store. Three
    /// ends stand behind it. One a completed turn took (and that turn's
    /// commit wrote the take to the store). One was told in a turn whose
    /// request failed: its host event was emitted, and no completed run took
    /// it. One came while the session was idle: no request held it and no
    /// event was emitted for it. The session built on the new host emits
    /// one event, for the third end only; it tells the agent the second end
    /// (by the failed turn's own notice) and the third, each once, and
    /// nothing of the first; a later turn is told nothing.
    #[tokio::test]
    async fn each_end_is_emitted_once_and_a_settled_end_is_told_no_more_after_the_host_is_started_again()
     {
        let host = Host::open("R33").await;
        let row = host.row;
        let agent = host.agent().await;
        let session_id = agent.session_id.clone();
        let from = host.now();

        // The settled end: told in a turn that completes. Its foreground
        // command is held until the host job's end is in the session's
        // registry.
        let settled_busy = host.temp.path().join("R33-SETTLED-BUSY-GO");
        host.stand_in
            .push("r33_busy", "shell", held_foreground_call(&settled_busy));
        let before = host.stand_in.calls();
        let meanwhile = async {
            let first_sent = host.request_after(before, TURN_BOUND).await;
            let job_id = host_job_ended_in_a_held_call(
                &host,
                &agent,
                "printf r33-settled",
                "r33-settled-call",
                &settled_busy,
            )
            .await;
            (first_sent, job_id)
        };
        let (settling_turn, (first_sent, settled)) =
            tokio::join!(agent.host_prompt("wait a while"), meanwhile);
        let after_settled = host.stand_in.calls();
        let told_settling = told_in(&host, before..after_settled);
        let stored_taken = host.stored_taken_through(&session_id).await;

        // The unsettled end: told in a turn whose request fails.
        let UnfinishedTurn {
            job_id: unsettled,
            outcome: unfinished_turn,
            after: after_unfinished,
            carried,
            ..
        } = unfinished_turn_that_told_a_host_jobs_end(&host, &agent, "r33", false).await;

        // The end whose event is still owed: its job ends while the session
        // is idle.
        let owed = host_job_ended(&host, &agent, "printf r33-owed", "r33-owed-call").await;
        let unasked_idle = host.requests_in_quiet_window(after_unfinished).await;
        let events_before = job_end_events(&agent, from);
        drop(agent);

        let host = host.stopped_and_started_again().await;
        let rebuilt = host.rebuild(&session_id).await;
        let rebuilt_from = host.now();
        let first_turn = rebuilt.host_prompt("what is new?").await;
        let after_first = host.stand_in.calls();
        let told_first = told_in(&host, after_unfinished..after_first);
        host.stand_in.push(
            "r33_status",
            "shell_job_status",
            serde_json::json!({ "job_id": owed }),
        );
        let shell_turn = rebuilt.host_prompt("read the job's status").await;
        let after_shell = host.stand_in.calls();
        let told_shell = told_in(&host, after_first..after_shell);
        let last_turn = rebuilt.host_prompt("and after that?").await;
        let after_last = host.stand_in.calls();
        let told_last = told_in(&host, after_shell..after_last);
        let unasked = host.requests_in_quiet_window(after_last).await;
        rebuilt.print_events(rebuilt_from);
        let events_after = job_end_events(&rebuilt, rebuilt_from);
        let emitted_after: Vec<String> = rebuilt
            .events
            .lock()
            .expect("events")
            .iter()
            .filter(|event| event.at.as_millis() >= rebuilt_from)
            .filter_map(|event| event.job.as_ref().map(|(job_id, _)| job_id.clone()))
            .collect();
        println!(
            "OBS {row} jobs {settled} (settled), {unsettled} (unsettled), {owed} (event owed): the turn's first request was sent: {first_sent}; the settling turn {settling_turn}, told {told_settling:?}; the stored snapshot holds ends as taken through {stored_taken:?}; the turn whose request failed: {unfinished_turn}, carried {carried:?}; model requests while idle {unasked_idle}; host events before the stop {events_before}"
        );
        println!(
            "OBS {row} on the host started again: the first prompt {first_turn}, told {told_first:?}; the turn that uses the shell {shell_turn}, told {told_shell:?}; the turn after it {last_turn}, told {told_last:?}; model requests after it {unasked}; host events {events_after}: {emitted_after:?}"
        );

        assert!(first_sent, "the settling turn sent no request");
        assert_eq!(
            settling_turn, "completed",
            "the turn that told the first end did not complete"
        );
        assert_eq!(
            told_settling.len(),
            1,
            "one request of the settling turn told the end"
        );
        assert_eq!(told_settling[0].1.len(), 1);
        let settled_end = told_settling[0].1[0].clone();
        assert!(
            stored_taken.is_some_and(|through| through >= 1),
            "the completed turn's commit did not write the end it took to the store: {stored_taken:?}"
        );
        assert_ne!(
            unfinished_turn, "completed",
            "the turn whose request was to fail completed"
        );
        assert_eq!(
            carried.len(),
            1,
            "one request of the failed turn carried an end"
        );
        assert_eq!(
            carried[0].1.len(),
            1,
            "the failed turn was told the settled end again: {carried:?}"
        );
        let unsettled_end = carried[0].1[0].clone();
        assert_ne!(unsettled_end.job_id, settled_end.job_id);
        assert_eq!(unasked_idle, 0, "an end started a run of its own");
        assert_eq!(
            events_before, 2,
            "the two ends a request held each had their host event before the stop"
        );

        assert_eq!(first_turn, "completed");
        assert_eq!(shell_turn, "completed");
        assert_eq!(last_turn, "completed");
        let told_after: Vec<&JobBlock> = told_first
            .iter()
            .chain(told_shell.iter())
            .flat_map(|(_, blocks)| blocks.iter())
            .collect();
        assert!(
            told_after
                .iter()
                .all(|block| block.job_id != settled_end.job_id),
            "the host started again told the agent an end a completed turn had taken: {told_after:?}"
        );
        assert_eq!(
            told_after
                .iter()
                .filter(|block| ***block == unsettled_end)
                .count(),
            1,
            "the end no completed run took was not told once on the host started again: {told_after:?}"
        );
        let owed_ends: Vec<&&JobBlock> = told_after
            .iter()
            .filter(|block| {
                block
                    .detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains("r33-owed"))
            })
            .collect();
        assert_eq!(
            owed_ends.len(),
            1,
            "the end that came while the session was idle was not told once: {told_after:?}"
        );
        assert_eq!(
            told_after.len(),
            2,
            "the host started again told something else: {told_after:?}"
        );
        assert!(
            told_last.is_empty(),
            "an end a completed turn took was told again: {told_last:?}"
        );
        assert_eq!(unasked, 0);
        assert_eq!(
            emitted_after,
            vec![owed_ends[0].job_id.clone()],
            "the host started again did not emit exactly the one event that was still owed"
        );
        assert_eq!(events_after, 1);
    }

    /// R34. A mob member's session on a host of another realm. The session's
    /// build names the mob's realm, so its own tools keep its jobs under
    /// that realm; the host's own job route for the session is built under
    /// the host's realm on the session's registry, after the session's
    /// tools. The agent's own job ends while its turn runs; the turn's next
    /// request tells it and the turn completes: the end is settled, and the
    /// job's durable record holds that a completed run took it. The host
    /// unloads the session and builds it again, and its route after it. The
    /// registration built next tells the agent nothing of the settled end,
    /// neither before nor at the first use of its shell, and emits no host
    /// event for it; `shell_job_status` still answers the job from its
    /// record.
    #[tokio::test]
    async fn a_member_realm_sessions_settled_end_stays_settled_beside_the_hosts_route_of_another_realm()
     {
        let host = Host::open("R34").await;
        let row = host.row;
        let agent = host.member_agent().await;
        let session_id = agent.session_id.clone();
        // The host's own job route for the session, built after the
        // session's tools: the host's realm on the session's registry.
        let route = host.host_route_manager(&session_id).await;
        // One turn: the agent starts a short job, then runs a foreground
        // command that the row holds until the job's end is in the session's
        // registry, so the job ends while the turn runs.
        let busy = host.temp.path().join("R34-BUSY-GO");
        host.stand_in.push(
            "r34_start",
            "shell",
            serde_json::json!({ "command": "printf r34-token", "background": true }),
        );
        host.stand_in
            .push("r34_busy", "shell", held_foreground_call(&busy));
        let from = host.now();
        let before = host.stand_in.calls();
        let (settling_turn, ended_in_the_turn) = tokio::join!(
            agent.host_prompt(START_PROMPT),
            agent.let_go_once_its_job_ended("r34_start", &busy)
        );
        assert!(
            ended_in_the_turn,
            "staging: the job's end did not reach the session's registry while the turn's call was held"
        );
        let job_id = job_id_in(&host.stand_in.answer("r34_start").unwrap_or_default())
            .expect("the start call's answer names no job id");
        let after_settled = host.stand_in.calls();
        let told_settling = told_in(&host, before..after_settled);
        let events_before = job_end_events(&agent, from);
        let follow_up = agent.host_prompt("anything else?").await;
        let after_follow_up = host.stand_in.calls();
        let told_follow_up = told_in(&host, after_settled..after_follow_up);
        let stored = meerkat::DetachedJobStore::get(
            host.job_store.as_ref(),
            &meerkat::JobId::new(job_id.as_str()).expect("job id"),
        )
        .await
        .expect("read the job's record")
        .expect("the store holds the job");
        let stored_realm = stored.spec.realm_id.clone();
        let taken_recorded = stored.machine_state.end_taken_by_completed_run;
        drop(route);

        host.take_down(&session_id).await;
        let rebuilt = host.rebuild_member(&session_id).await;
        let route = host.host_route_manager(&session_id).await;
        let rebuilt_from = host.now();
        let first_turn = rebuilt.host_prompt("what is new?").await;
        let after_first = host.stand_in.calls();
        let told_first = told_in(&host, after_follow_up..after_first);
        host.stand_in.push(
            "r34_status",
            "shell_job_status",
            serde_json::json!({ "job_id": job_id }),
        );
        let shell_turn = rebuilt.host_prompt("read the job's status").await;
        let after_shell = host.stand_in.calls();
        let told_shell = told_in(&host, after_first..after_shell);
        let status_answer = host.stand_in.answer("r34_status").unwrap_or_default();
        let last_turn = rebuilt.host_prompt("and after that?").await;
        let after_last = host.stand_in.calls();
        let told_last = told_in(&host, after_shell..after_last);
        let unasked = host.requests_in_quiet_window(after_last).await;
        rebuilt.print_events(rebuilt_from);
        let events_after = job_end_events(&rebuilt, rebuilt_from);
        drop(route);
        println!(
            "OBS {row} job {job_id} kept under realm {stored_realm:?} (the host's is {REALM:?}): the turn {settling_turn}, told {told_settling:?}; background_job_completed events before the unload {events_before}; its record holds the take of a completed run: {taken_recorded}; the follow-up {follow_up}, told {told_follow_up:?}"
        );
        println!(
            "OBS {row} job {job_id}: after the unload and the rebuild: the first prompt {first_turn}, told {told_first:?}; the shell turn {shell_turn}, told {told_shell:?}; the last prompt {last_turn}, told {told_last:?}; model requests after it {unasked}; background_job_completed events after the rebuild {events_after}; the status answer {}",
            clip(&status_answer)
        );

        assert_eq!(
            stored_realm,
            member_realm().as_str(),
            "staging: the member session's own job is kept under the mob's realm"
        );
        assert_ne!(
            stored_realm, REALM,
            "staging: the mob's realm is the host's own"
        );
        assert_eq!(
            settling_turn, "completed",
            "the turn that told the end did not complete"
        );
        assert_eq!(
            told_settling.len(),
            1,
            "one request of the turn told the end: {told_settling:?}"
        );
        assert_eq!(told_settling[0].1.len(), 1);
        assert_eq!(told_settling[0].1[0].job_id, job_id);
        assert_eq!(events_before, 1, "the end's host event");
        assert_eq!(follow_up, "completed");
        assert!(
            told_follow_up.is_empty(),
            "the end a completed turn took was told again: {told_follow_up:?}"
        );
        assert!(
            taken_recorded,
            "the job's durable record does not hold that a completed run took the end"
        );
        assert_eq!(first_turn, "completed");
        assert_eq!(shell_turn, "completed");
        assert_eq!(last_turn, "completed");
        assert_eq!(unasked, 0);
        assert!(
            told_first.is_empty() && told_shell.is_empty() && told_last.is_empty(),
            "the registration built after the unload told the agent an end that a completed turn had taken: first {told_first:?}, shell {told_shell:?}, last {told_last:?}"
        );
        assert_eq!(
            events_after, 0,
            "the rebuilt session emitted a host event for a settled end"
        );
        assert!(
            status_answer.contains("completed") && status_answer.contains("r34-token"),
            "the job's status is not answered from its record after the rebuild: {status_answer}"
        );
    }

    /// The live row: R1's rig with a provider's model in the stand-in's
    /// seat. Nothing is scripted: the model is given one instruction, starts
    /// the background job by its own call, ends its turn, and is woken by the
    /// job's end alone. The job's result is a token made only after the agent
    /// was seen idle, so it is in no prompt and no file before the job ends;
    /// the instruction's next step (write the result into a file named by
    /// the job id) can use nothing but this job's own result, which the
    /// record of the woken run carries. A model may read the job's status
    /// before it writes (the ordinary notice of the same request names that
    /// tool); the row counts such reads and refuses any other call.
    /// Every assertion reads a typed fact (the requests as the agent made
    /// them, the stored transcript, the session's events, the file the call
    /// wrote), never the model's prose. One entry per provider of the live
    /// lane. An entry that is selected fails without that provider's key:
    /// it never passes unrun.
    #[cfg(any(feature = "openai", feature = "gemini", feature = "anthropic"))]
    mod live_row {
        use super::*;
        use meerkat_core::AssistantBlock;
        use meerkat_llm_core::{LlmReplayProjection, PreparedLlmRequest};

        /// A turn of the live model must return within this.
        const LIVE_TURN_BOUND: Duration = Duration::from_mins(3);
        /// How long the row watches the idle agent with the job held.
        const LIVE_IDLE_WINDOW: Duration = Duration::from_secs(3);
        /// The prompt of the turn that shows the registration still serves.
        const LAST_PROMPT: &str = "Reply with the single word: done";

        /// The first of `vars` that is set to a value. A variable set to the
        /// empty string counts as absent: an empty key is no key, and a
        /// selected row fails on it like on a missing one.
        fn first_env(vars: &[&str]) -> Option<String> {
            vars.iter()
                .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        }

        /// A provider's client in the stand-in's seat. It sends every
        /// request on to the provider unchanged and keeps, in the stand-in's
        /// own record of requests, the transcript each request was made from
        /// (the canonical one, before the provider's replay projection).
        struct LiveModel {
            provider: Arc<dyn LlmClient>,
            seat: Arc<StandIn>,
            /// The transcript the agent last handed over for a request.
            transcript: Mutex<Vec<Message>>,
        }

        impl LiveModel {
            fn keep(&self, messages: &[Message]) {
                *self.transcript.lock().expect("transcript") = messages.to_vec();
            }

            fn record_request(&self, lowered: &[Message]) {
                let kept = self.transcript.lock().expect("transcript").clone();
                let messages = if kept.is_empty() {
                    lowered.to_vec()
                } else {
                    kept
                };
                self.seat.requests.lock().expect("requests").push(messages);
            }
        }

        #[async_trait::async_trait]
        impl LlmClient for LiveModel {
            async fn prepare_controller_credential(
                &self,
            ) -> Result<(), meerkat_core::auth::AuthError> {
                self.provider.prepare_controller_credential().await
            }

            fn controller_model_selection(&self) -> Option<meerkat_core::ControllerModelSelection> {
                self.provider.controller_model_selection()
            }

            fn plain_model_route(
                &self,
                logical_model: &str,
            ) -> Result<meerkat_llm_core::PlainModelRoute, meerkat_core::ControllerFactsUnavailable>
            {
                self.provider.plain_model_route(logical_model)
            }

            fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
                self.provider.reasoning_route()
            }

            fn reasoning_route_of(
                &self,
                projection: &LlmReplayProjection,
            ) -> Option<meerkat_core::ReasoningRouteObservation> {
                self.provider.reasoning_route_of(projection)
            }

            fn project_replay_request(
                &self,
                messages: &[Message],
            ) -> Result<LlmReplayProjection, LlmError> {
                self.keep(messages);
                self.provider.project_replay_request(messages)
            }

            fn project_replay_messages(
                &self,
                messages: &[Message],
            ) -> Result<Vec<Message>, LlmError> {
                self.provider.project_replay_messages(messages)
            }

            fn output_token_limit(&self) -> Option<u32> {
                self.provider.output_token_limit()
            }

            fn prompt_token_limit(&self, output_budget: u32) -> Option<u32> {
                self.provider.prompt_token_limit(output_budget)
            }

            fn request_pressure(
                &self,
                request: &LlmRequest,
            ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
                self.provider.request_pressure(request)
            }

            fn prepared_request_pressure(
                &self,
                request: &PreparedLlmRequest,
            ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
                self.provider.prepared_request_pressure(request)
            }

            fn authored_cache_breakpoints(
                &self,
                request: &LlmRequest,
                canonical_messages: &[Message],
            ) -> Result<Vec<meerkat_core::ProviderCacheBreakpointClaim>, LlmError> {
                self.provider
                    .authored_cache_breakpoints(request, canonical_messages)
            }

            fn prepared_cache_breakpoints(
                &self,
                request: &PreparedLlmRequest,
                canonical_messages: &[Message],
            ) -> Result<Vec<meerkat_core::ProviderCacheBreakpointClaim>, LlmError> {
                self.keep(canonical_messages);
                self.provider
                    .prepared_cache_breakpoints(request, canonical_messages)
            }

            fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
                self.record_request(&request.messages);
                self.provider.stream(request)
            }

            fn stream_prepared<'a>(&'a self, request: &'a PreparedLlmRequest) -> LlmStream<'a> {
                self.record_request(&request.request().messages);
                self.provider.stream_prepared(request)
            }

            fn provider(&self) -> meerkat_core::Provider {
                self.provider.provider()
            }

            async fn health_check(&self) -> Result<(), LlmError> {
                self.provider.health_check().await
            }

            fn compile_schema(
                &self,
                output_schema: &meerkat_core::OutputSchema,
            ) -> Result<meerkat_core::schema::CompiledSchema, meerkat_core::schema::SchemaError>
            {
                self.provider.compile_schema(output_schema)
            }
        }

        /// The stored transcript of the session, as the service reads it.
        async fn transcript(host: &Host, session_id: &meerkat::SessionId) -> Vec<Message> {
            host.service
                .load_authoritative_session(session_id)
                .await
                .expect("load the stored session")
                .expect("the store holds the session")
                .messages()
                .to_vec()
        }

        /// Every tool call the model made in `messages`: its name and its
        /// arguments.
        fn calls_in(messages: &[Message]) -> Vec<(String, serde_json::Value)> {
            messages
                .iter()
                .filter_map(|message| match message {
                    Message::BlockAssistant(assistant) => Some(assistant),
                    _ => None,
                })
                .flat_map(|assistant| assistant.tool_calls())
                .map(|call| {
                    (
                        call.name.to_string(),
                        serde_json::from_str(call.args.get()).unwrap_or(serde_json::Value::Null),
                    )
                })
                .collect()
        }

        /// The `command` of a `shell` call's arguments.
        fn command_of(args: &serde_json::Value) -> &str {
            args.get("command")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
        }

        /// What `messages` hold, one line each, in their own words: what the
        /// model was told, what it said, what it called and what it was
        /// answered.
        fn told(messages: &[Message]) -> Vec<String> {
            let mut lines = Vec::new();
            for message in messages {
                match message {
                    Message::System(_) => {}
                    Message::User(user) => lines.push(format!(
                        "USER MESSAGE: {}",
                        clip(&meerkat_core::types::text_content(&user.content))
                    )),
                    Message::SystemNotice(notice) => lines.push(format!(
                        "NOTICE (not a user message): {}",
                        clip(&notice.model_projection_text())
                    )),
                    Message::BlockAssistant(assistant) => {
                        for block in &assistant.blocks {
                            match block {
                                AssistantBlock::Text { text, .. } => {
                                    lines.push(format!("MODEL TEXT: {}", clip(text)));
                                }
                                AssistantBlock::ToolUse { id, name, args, .. } => lines.push(
                                    format!("MODEL CALL {name} [{id}]: {}", clip(args.get())),
                                ),
                                AssistantBlock::Reasoning { text, .. } => {
                                    lines.push(format!("MODEL REASONING: {}", clip(text)));
                                }
                                _ => lines.push("MODEL BLOCK of another kind".to_string()),
                            }
                        }
                        lines.push(format!("MODEL STOP: {:?}", assistant.stop_reason));
                    }
                    Message::ToolResults { results, .. } => {
                        for result in results {
                            lines.push(format!(
                                "TOOL ANSWER: {}",
                                clip(&serde_json::to_string(result).expect("tool result as json"))
                            ));
                        }
                    }
                }
            }
            lines
        }

        fn print_told(row: &str, what: &str, messages: &[Message]) {
            for (at, line) in told(messages).iter().enumerate() {
                println!("OBS {row} {what} [{at}] {line}");
            }
        }

        /// The one instruction the model is given. `job` is the script the
        /// background job runs; `results` is where the last step writes.
        fn instruction(job: &Path, results: &Path) -> String {
            format!(
                "Do exactly this, in order.\n\
                 \n\
                 Step 1. Call the `shell` tool once with `background` set to true and exactly this command:\n\
                 sh '{job}'\n\
                 The call returns at once with the id of a background job. The job runs for a while and then prints one line, its result. Nobody can know that result before the job ends.\n\
                 \n\
                 Step 2. As soon as you have the job id, end your turn with a one-line text reply. Do not wait for the job. Do not read, check or poll its status. Do not call any other tool.\n\
                 \n\
                 Step 3. Later, with no further message from me, you will be told that the job ended and what its result is. Then call the `shell` tool once, not in the background, with exactly this command, where RESULT is the job's result and JOB_ID is the job's id:\n\
                 printf '%s' 'RESULT' > '{results}/JOB_ID'\n\
                 After that call, end your turn with a one-line text reply.",
                job = job.display(),
                results = results.display()
            )
        }

        impl Agent<'_> {
            /// One turn the host asks for, within `bound`; the outcome as
            /// text.
            async fn host_prompt_within(&self, prompt: &str, bound: Duration) -> String {
                let row = self.host.row;
                let asked = self.host.now();
                let accepted = self
                    .host
                    .adapter
                    .accept_input_with_completion(
                        &self.session_id,
                        Input::Prompt(PromptInput::new(prompt, None)),
                    )
                    .await;
                let outcome = match accepted {
                    Err(error) => format!("REFUSED at admission: {error:?}"),
                    Ok((_outcome, None)) => "accepted without a completion handle".to_string(),
                    Ok((_outcome, Some(handle))) => {
                        match tokio::time::timeout(bound, handle.wait()).await {
                            Ok(Ok(CompletionOutcome::Completed(_))) => "completed".to_string(),
                            Ok(Ok(other)) => format!("other outcome: {other:?}"),
                            Ok(Err(error)) => format!("waiter error: {error:?}"),
                            Err(_) => "timed out".to_string(),
                        }
                    }
                };
                println!(
                    "OBS {row} host prompt asked at +{asked} ms, returned at +{} ms: {outcome}; model requests so far {}",
                    self.host.now(),
                    self.host.stand_in.calls()
                );
                outcome
            }

            /// Waits until a run that started at or after `from_ms` is over
            /// (completed or failed), within `bound`.
            async fn run_over_within(&self, from_ms: u128, bound: Duration) -> bool {
                let deadline = Instant::now() + bound;
                loop {
                    let over = self.events_named("run_completed", from_ms)
                        + self.events_named("run_failed", from_ms);
                    if over > 0 {
                        return true;
                    }
                    if Instant::now() >= deadline {
                        return false;
                    }
                    tokio::time::sleep(SAMPLE).await;
                }
            }
        }

        #[cfg(feature = "openai")]
        #[tokio::test]
        #[ignore = "lane:e2e-live"]
        async fn e2e_openai_background_job_end_wakes_the_model_into_a_turn_that_uses_the_result() {
            let api_key = first_env(&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"])
                .expect("this live row needs OPENAI_API_KEY (or RKAT_OPENAI_API_KEY)");
            job_end_wakes_the_live_model(
                "R1-live-openai",
                "gpt-5.4",
                Arc::new(meerkat_client::OpenAiClient::new(api_key)),
            )
            .await;
        }

        #[cfg(feature = "gemini")]
        #[tokio::test]
        #[ignore = "lane:e2e-live"]
        async fn e2e_gemini_background_job_end_wakes_the_model_into_a_turn_that_uses_the_result() {
            let api_key = first_env(&["RKAT_GEMINI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"])
                .expect(
                    "this live row needs GOOGLE_API_KEY (or GEMINI_API_KEY/RKAT_GEMINI_API_KEY)",
                );
            job_end_wakes_the_live_model(
                "R1-live-gemini",
                "gemini-3.5-flash",
                Arc::new(meerkat_client::GeminiClient::new(api_key)),
            )
            .await;
        }

        #[cfg(feature = "anthropic")]
        #[tokio::test]
        #[ignore = "lane:e2e-live"]
        async fn e2e_anthropic_background_job_end_wakes_the_model_into_a_turn_that_uses_the_result()
        {
            let api_key = first_env(&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"])
                .expect("this live row needs ANTHROPIC_API_KEY (or RKAT_ANTHROPIC_API_KEY)");
            job_end_wakes_the_live_model(
                "R1-live-anthropic",
                "claude-opus-4-8",
                Arc::new(
                    meerkat_client::AnthropicClient::new(api_key)
                        .expect("build the Anthropic client"),
                ),
            )
            .await;
        }

        /// The row, for one provider's client and the model the sessions
        /// ask it for.
        async fn job_end_wakes_the_live_model(
            row: &'static str,
            model: &'static str,
            provider: Arc<dyn LlmClient>,
        ) {
            let provider_name = provider.provider().as_str();
            let host =
                Host::open_answered_by(row, model.to_string(), |seat| -> Arc<dyn LlmClient> {
                    Arc::new(LiveModel {
                        provider,
                        seat,
                        transcript: Mutex::new(Vec::new()),
                    })
                })
                .await;
            let agent = host.agent().await;
            println!(
                "OBS {row} the model: {model}, answered by the {provider_name} provider's own client"
            );

            // The job the model is to start: it waits for the release file,
            // prints what the file holds and removes the file, so the result
            // is in the job's own output and nowhere else.
            let release = host.temp.path().join("RELEASE");
            let job = host.temp.path().join("job.sh");
            std::fs::write(
                &job,
                format!(
                    "while [ ! -f '{release}' ]; do sleep 0.05; done\ncat '{release}'\nrm -f '{release}'\n",
                    release = release.display()
                ),
            )
            .expect("write the job script");
            let results = host.stand_in.results_dir.clone();
            let instruction = instruction(&job, &results);
            println!("OBS {row} the instruction, verbatim:\n{instruction}");

            // The start turn: the model's own.
            let outcome = agent
                .host_prompt_within(&instruction, LIVE_TURN_BOUND)
                .await;
            let at_idle = if outcome == "completed" {
                transcript(&host, &agent.session_id).await
            } else {
                host.stand_in
                    .request(host.stand_in.calls().saturating_sub(1))
                    .unwrap_or_default()
            };
            print_told(row, "start turn", &at_idle);
            assert_eq!(outcome, "completed", "the start turn did not complete");
            let mut started: Vec<String> = Vec::new();
            for result in at_idle.iter().filter_map(|message| match message {
                Message::ToolResults { results, .. } => Some(results),
                _ => None,
            }) {
                for job_id in result.iter().filter_map(|result| {
                    job_id_in(&serde_json::to_string(result).expect("tool result as json"))
                }) {
                    if !started.contains(&job_id) {
                        started.push(job_id);
                    }
                }
            }
            let start_calls = calls_in(&at_idle);
            println!(
                "OBS {row} the start turn: model requests {}; the model's calls {start_calls:?}; job ids its answers name {started:?}",
                host.stand_in.calls()
            );
            assert_eq!(
                started.len(),
                1,
                "the model did not start exactly one background job in its start turn"
            );
            assert!(
                matches!(
                    start_calls.as_slice(),
                    [(name, args)] if name == "shell"
                        && args.get("background") == Some(&serde_json::Value::Bool(true))
                ),
                "the model's start turn made other calls than the one background start"
            );
            let job_id = started[0].clone();

            // Idle, as R1 reads it: the start turn's completion returned,
            // the service says no turn runs, the job is still held (its
            // durable record has no terminal), and for a window nothing asks
            // the model anything.
            let requests_idle = host.stand_in.calls();
            let active_before = agent.is_active().await;
            tokio::time::sleep(LIVE_IDLE_WINDOW).await;
            let requests_while_held = host.stand_in.calls() - requests_idle;
            let (held, held_snapshot) = host.durable(&job_id).await;
            println!(
                "OBS {row} before the release the service says is_active={active_before:?}; model requests in {} s with the job held: {requests_while_held}; the job's durable record: {held}",
                LIVE_IDLE_WINDOW.as_secs()
            );
            assert_eq!(active_before, Some(false), "the agent was not idle");
            assert_eq!(requests_while_held, 0, "the idle agent asked the model");
            assert!(
                held_snapshot.is_some_and(|snapshot| snapshot.terminal_result.is_none()),
                "the job ended before the row released it"
            );
            assert_eq!(
                host.stand_in.result_used_for(&job_id),
                None,
                "the agent wrote a result before the job ended"
            );

            // The result is made only now: no prompt, request, transcript or
            // file held it while the job ran.
            let token = format!("live-{}", uuid::Uuid::new_v4().simple());
            let staged = host.temp.path().join("RELEASE.staged");
            std::fs::write(&staged, &token).expect("stage the result");
            let idle_len = at_idle.len();
            let released_at = host.now();
            std::fs::rename(&staged, &release).expect("release the job");
            println!("OBS {row} released at +{released_at} ms with the result {token}");

            // The job's own end is the only thing that happens from here on:
            // the row sends no input and reads no job status until the new
            // run is over.
            let woke = host.request_after(requests_idle, JOB_END_BOUND).await;
            let over = agent.run_over_within(released_at, LIVE_TURN_BOUND).await;
            tokio::time::sleep(QUIET_WINDOW).await;
            agent.print_events(released_at);

            let new_requests = host.stand_in.calls() - requests_idle;
            let runs_started = agent.events_named("run_started", released_at);
            let runs_completed = agent.events_named("run_completed", released_at);
            let runs_failed = agent.events_named("run_failed", released_at);
            let first = host.stand_in.request(requests_idle).unwrap_or_default();
            let blocks = job_blocks(new_part(&first));
            let after = transcript(&host, &agent.session_id).await;
            assert!(
                after.len() >= idle_len,
                "the stored transcript is shorter than it was at idle"
            );
            let (before, new) = after.split_at(idle_len);
            print_told(row, "woken turn", new);
            let calls = calls_in(new);
            let used = host.stand_in.result_used_for(&job_id);
            let records: Vec<JobBlock> = job_blocks(new)
                .into_iter()
                .filter(|block| block.persisted)
                .collect();
            println!(
                "OBS {row} after the release: woke={woke}; the run was over within the bound: {over}; runs started {runs_started}, completed {runs_completed}, failed {runs_failed}; new model requests {new_requests}"
            );
            println!(
                "OBS {row} job blocks in the new part of the first new request: {blocks:?}; user messages there: {:?}",
                user_texts(new_part(&first))
            );
            println!(
                "OBS {row} the new part of the stored transcript: {} messages, user messages {:?}, durable job records {records:?}",
                new.len(),
                user_texts(new)
            );
            println!("OBS {row} the model's calls in the woken turn: {calls:?}");
            let carries = |(name, args): &(String, serde_json::Value)| {
                name == "shell" && command_of(args).contains(&token)
            };
            let (uses, others): (Vec<_>, Vec<_>) = calls.iter().partition(|call| carries(call));
            let status_reads = others
                .iter()
                .filter(|(name, args)| {
                    name == "shell_job_status"
                        && args.get("job_id").and_then(serde_json::Value::as_str)
                            == Some(job_id.as_str())
                })
                .count();
            println!(
                "OBS {row} calls of the woken run that carry the result: {}; its first call is one of them: {}; its other calls: {}, of which reads of this job's status: {status_reads}",
                uses.len(),
                calls.first().is_some_and(carries),
                others.len()
            );
            println!(
                "OBS {row} the file named by {job_id} holds {used:?}; equal to the result: {}; equal after trimming: {}",
                used.as_deref() == Some(token.as_str()),
                used.as_deref().map(str::trim) == Some(token.as_str())
            );

            assert!(woke, "the job's end started no model request");
            assert!(over, "the woken run was not over within the bound");
            assert_eq!(runs_started, 1, "the end did not start exactly one run");
            assert_eq!(runs_completed, 1, "the new run did not complete");
            let record: Vec<&JobBlock> = blocks.iter().filter(|block| block.persisted).collect();
            assert_eq!(
                record.len(),
                1,
                "the new run's first request does not hold exactly one durable job record"
            );
            assert_eq!(
                record[0].job_id, job_id,
                "the record names another job than the start answer"
            );
            assert_eq!(record[0].status, JobEndStatus::Completed);
            assert_eq!(
                blocks.len(),
                1,
                "the request tells the job's end a second time beside its record: {blocks:?}"
            );
            assert_eq!(
                record[0].detail.as_deref(),
                Some(token.as_str()),
                "the record does not carry this job's result"
            );
            assert!(
                user_texts(new_part(&first)).is_empty(),
                "a user message is newer than the agent's last answer"
            );
            assert!(
                user_texts(new).is_empty(),
                "the new part of the transcript holds a user message"
            );
            assert_eq!(
                records.len(),
                1,
                "the new part of the transcript does not hold the job's record once"
            );
            // The token was used by nothing before the job ended.
            assert!(
                calls_in(before)
                    .iter()
                    .all(|(_, args)| !args.to_string().contains(&token)),
                "a call made before the release carries the result"
            );
            // The model's next step, derived from the matched result: one
            // `shell` call of the woken run carries the result and names the
            // job, and the file named by the job id holds exactly it. A model
            // may read this job's status before it (the ordinary notice of
            // the same request names that tool); it calls nothing else.
            assert_eq!(
                uses.len(),
                1,
                "the woken run did not use the job's result in exactly one call"
            );
            assert!(
                command_of(&uses[0].1).contains(&job_id),
                "the call that carries the result does not name the job"
            );
            assert_eq!(
                others.len(),
                status_reads,
                "the woken run made a call that neither uses the result nor reads this job's status"
            );
            assert_eq!(
                used.as_deref(),
                Some(token.as_str()),
                "the file named by the job id does not hold exactly the job's result"
            );

            // The registration still serves: it is there, and the same
            // session takes a host's turn.
            let registered = host
                .adapter
                .ops_lifecycle_registry(&agent.session_id)
                .await
                .is_some();
            let last = agent.host_prompt_within(LAST_PROMPT, LIVE_TURN_BOUND).await;
            let at_the_end = transcript(&host, &agent.session_id).await;
            println!(
                "OBS {row} the session still has its registration: {registered}; a host's turn on it: {last}; model requests in all {}; user messages in the whole transcript: {}",
                host.stand_in.calls(),
                user_texts(&at_the_end).len()
            );
            assert!(registered, "the woken run retired the registration");
            assert_eq!(
                last, "completed",
                "the session took no turn after the woken run"
            );
            assert_eq!(
                user_texts(&at_the_end),
                [instruction.as_str(), LAST_PROMPT],
                "the transcript holds a user message other than the host's two prompts"
            );
        }
    }
}
