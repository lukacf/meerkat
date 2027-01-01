//! Build this same example against each checkout. Only rehearse.py creates state.
//! No private codecs, generated-machine replacements or live delivery targets.
use meerkat::{
    JobDeliveryApplication, JobDeliveryApplyError, JobDeliverySink, JobOutboxProjector,
    JobRuntimeDeliveryApplier, SessionId,
};
use meerkat_jobs::{
    AttemptClaim, CanonicalArgumentsHash, DetachedJobError, DetachedJobService, DetachedJobStore,
    ExecutionIntentId, InteractionLineageId, JobDeliveryKind, JobId, JobNotification, JobSpec,
    JobSubmissionKey, JobSubscription, JobSubscriptionId, MemoryDetachedJobStore, RestartClass,
    RunnerHandleRef, RunnerIdentity, SqliteDetachedJobStore, ToolIdentity, WorkerId,
};
use meerkat_runtime::{LogicalRuntimeId, RuntimeDeliveryInbox, store::SqliteRuntimeStore};
use serde_json::{Value, json};
use std::{env, fs, sync::Arc};
use tokio::sync::Mutex;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Default)]
struct Sink(Mutex<Vec<JobDeliveryApplication>>);

#[async_trait::async_trait]
impl JobDeliverySink for Sink {
    async fn apply(
        &self,
        application: JobDeliveryApplication,
    ) -> std::result::Result<(), JobDeliveryApplyError> {
        self.0.lock().await.push(application);
        Ok(())
    }
}

fn origin(session: &SessionId) -> Result<JobSubscription> {
    Ok(JobSubscription::new(
        JobSubscriptionId::new("origin")?,
        session.clone(),
        JobDeliveryKind::Notification,
    ))
}

async fn seed(
    case: &str,
    store: Arc<SqliteDetachedJobStore>,
    projector: &JobOutboxProjector,
    inbox: &RuntimeDeliveryInbox,
) -> Result<()> {
    let session = SessionId::new();
    let explicit = matches!(case, "empty-notification" | "empty-terminal");
    // Normal producers must still emit arrays. Only the negative-control branch
    // stages a typed future row in memory, then uses the actual SQLite encoder.
    let source: Arc<dyn DetachedJobStore> = if explicit {
        Arc::new(MemoryDetachedJobStore::new())
    } else {
        store.clone()
    };
    let service = DetachedJobService::new(source.clone());
    let receipt = service
        .submit(JobSpec::new(
            "default",
            session.clone(),
            ExecutionIntentId::new(),
            InteractionLineageId::new(),
            ToolIdentity::new("monitor", "v1")?,
            RunnerIdentity::new("monitor.script", "v1")?,
            RestartClass::CheckpointResumable,
            CanonicalArgumentsHash::new("sha256:monitor")?,
            JobSubmissionKey::new(case)?,
        ))
        .await?;
    assert!(!receipt.deduplicated);
    let id = receipt.job_id;
    let last = JobSubscriptionId::new("last")?;
    service
        .subscribe(
            &id,
            JobSubscription::new(last.clone(), SessionId::new(), JobDeliveryKind::Record),
        )
        .await?;
    service.unsubscribe(&id, &last).await?;
    let claim = service
        .claim_attempt(
            &id,
            AttemptClaim::new(
                WorkerId::new("monitor-worker")?,
                1,
                100,
                RunnerHandleRef::new("monitor-handle")?,
            ),
        )
        .await?;
    if case != "empty-terminal" {
        service
            .emit_notification(
                &id,
                (&claim).into(),
                2,
                JobNotification::new("n1", "monitor:release", "Release observed", "v1 is out")?,
            )
            .await?;
    }
    service
        .complete_attempt(&id, (&claim).into(), 3, None)
        .await?;
    let mut job = source.get(&id).await?.ok_or("missing job")?;
    assert_eq!(
        job.outbox.len(),
        if case == "empty-terminal" { 1 } else { 2 }
    );
    let normal = if case == "legacy" {
        json!([])
    } else {
        json!([origin(&session)?])
    };
    for entry in &job.outbox {
        assert_eq!(serde_json::to_value(&entry.targets)?, normal);
    }
    if explicit {
        job.outbox[0].targets = serde_json::from_value(json!({"manifest_v1": []}))?;
        store.insert_deduplicated(job.clone()).await?;
    }
    assert_eq!(store.get(&id).await?.as_ref(), Some(&job));
    for entry in &job.outbox {
        let prepared = projector.prepare(entry).await?;
        let payload: Value = serde_json::from_slice(prepared.submission.payload())?;
        assert_eq!(payload["targets"], serde_json::to_value(&entry.targets)?);
        let accepted = prepared.submit(inbox).await?;
        assert!(!accepted.deduplicated);
        assert_eq!(accepted.sequence, entry.delivery_sequence);
        // Simulate death before the acknowledgement reaches the job store.
    }
    fs::write("identity.json", serde_json::to_vec(&(id, session, case))?)?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let phase = env::args().nth(1).ok_or("missing rehearsal phase")?;
    let root = env::current_dir()?;
    if fs::read(root.join(".recipient-rehearsal"))? != b"disposable\n" {
        return Err("missing fixture guard".into());
    }
    let store = Arc::new(SqliteDetachedJobStore::open(root.join("jobs.sqlite3"))?);
    let inbox = RuntimeDeliveryInbox::new(Arc::new(SqliteRuntimeStore::new_whole_blob(
        root.join("runtime.sqlite3"),
    )?));
    let projector = JobOutboxProjector::new(store.clone(), inbox.clone());
    match phase.as_str() {
        "legacy" | "current" | "empty-notification" | "empty-terminal" => {
            seed(&phase, store, &projector, &inbox).await?
        }
        "reject" | "resume" | "reopen" => {
            let (id, session, case): (JobId, SessionId, String) =
                serde_json::from_slice(&fs::read("identity.json")?)?;
            let runtime = LogicalRuntimeId::for_session(&session);
            let count = if case == "empty-terminal" { 1 } else { 2 };
            let empty = case.starts_with("empty-");
            let sink = Arc::new(Sink::default());
            let applier = JobRuntimeDeliveryApplier::new(inbox.clone(), sink.clone());
            let pending = inbox.list_pending(&runtime, 10).await?;
            if phase == "reopen" {
                assert!(pending.is_empty());
                assert!(
                    applier
                        .apply_pending(&runtime, 10)
                        .await?
                        .applied
                        .is_empty()
                );
                assert!(sink.0.lock().await.is_empty());
            } else {
                assert_eq!(pending.len(), count);
                assert_eq!(inbox.applied_cursor(&runtime).await?, 0);
            }
            if phase == "reject" {
                assert!(empty);
                let payload: Value = serde_json::from_slice(pending[0].submission.payload())?;
                assert_eq!(payload["targets"], json!({"manifest_v1":[]}));
                let err = store
                    .get(&id)
                    .await
                    .expect_err("prior store accepted manifest_v1");
                assert!(
                    matches!(&err, DetachedJobError::Store(msg)
                    if msg.contains("invalid type: map, expected a sequence")),
                    "{err}"
                );
                let drain = applier.apply_pending(&runtime, 10).await?;
                let blocked = drain.blocked.ok_or("prior reader did not block")?;
                assert_eq!(blocked.runtime_sequence, 1);
                assert!(
                    blocked
                        .error
                        .contains("invalid type: map, expected a sequence"),
                    "{}",
                    blocked.error
                );
                assert!(drain.applied.is_empty());
                assert!(sink.0.lock().await.is_empty());
                assert_eq!(inbox.applied_cursor(&runtime).await?, 0);
                assert_eq!(inbox.list_pending(&runtime, 10).await?, pending);
            } else {
                if phase == "resume" {
                    let pass = projector.project_pending(10).await?;
                    assert!(pass.is_fully_projected());
                    assert_eq!(pass.projected.len(), count);
                    assert!(
                        pass.projected
                            .iter()
                            .all(|r| r.runtime_deduplicated && r.job_id == id)
                    );
                    let drain = applier.apply_pending(&runtime, 10).await?;
                    assert!(drain.is_fully_drained());
                    assert_eq!(drain.applied.len(), count);
                    let delivered = sink.0.lock().await;
                    assert_eq!(delivered.len(), count - usize::from(empty));
                    let expected = origin(&session)?;
                    for (index, application) in delivered.iter().enumerate() {
                        assert!(matches!(application, JobDeliveryApplication::Notification {
                            job_id, subscription, delivery_sequence, ..
                        } if job_id == &id && subscription == &expected
                             && *delivery_sequence == (index + 1 + usize::from(empty)) as u64));
                    }
                }
                assert_eq!(inbox.applied_cursor(&runtime).await?, count as u64);
                assert!(inbox.list_pending(&runtime, 10).await?.is_empty());
                let job = store.get(&id).await?.ok_or("missing job after rewrite")?;
                assert_eq!(job.outbox.len(), count);
                for entry in job.outbox {
                    assert!(entry.applied);
                    let targets = if empty && entry.delivery_sequence == 1 {
                        json!({"manifest_v1":[]})
                    } else if case == "legacy" {
                        json!([])
                    } else {
                        json!([origin(&session)?])
                    };
                    assert_eq!(serde_json::to_value(entry.targets)?, targets);
                }
            }
        }
        _ => return Err("unknown rehearsal phase".into()),
    }
    println!("recipient-rollout {} {phase} ok", env!("CARGO_PKG_VERSION"));
    Ok(())
}
