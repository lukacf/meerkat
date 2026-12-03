//! A lost callback job whose cancel was requested, at the SDK gateway.
//!
//! A cancel request stands until the job ends. When the gateway observes
//! that the worker of a callback job is lost (its lease ran out and the SDK
//! host does not report the attempt live), a job whose cancel was requested
//! ends cancelled, by that request, before the loss is classified or a
//! retry is considered: it is not scheduled again and no attempt of it is
//! started. The gateway observes a loss in two places, and both end such a
//! job:
//! - the reconcile pass over the stored callback jobs
//!   ([`super::CallbackToolDispatcher::reconcile_detached_jobs`]), which
//!   goes on to the attempts after it;
//! - the lease tracker of one attempt
//!   ([`super::reconcile_missing_callback_after_lease`]).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::{
    Base64BlobStoreAdapter, BinaryBlobStore, CallbackToolDispatcher, CallbackToolSpec,
    DetachedCallbackJobRuntime, GatewayRuntimeDelivery, ObjectStoreBlobStore, StdioCallbackBridge,
    reconcile_missing_callback_after_lease,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The callback tool of these rows and its runner.
const TOOL: &str = "host_tool";
const RUNNER: &str = "host.callback";

/// The gateway's job runtime of a launch that speaks for its composition,
/// over stores in memory.
fn gateway_job_runtime() -> DetachedCallbackJobRuntime {
    let binary: Arc<dyn BinaryBlobStore> = Arc::new(ObjectStoreBlobStore::memory());
    let blobs: Arc<dyn meerkat_core::BlobStore> = Arc::new(Base64BlobStoreAdapter::new(binary));
    let jobs: Arc<dyn meerkat::DetachedJobStore> = Arc::new(meerkat::MemoryDetachedJobStore::new());
    let delivery = GatewayRuntimeDelivery::new(
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
        Arc::clone(&jobs),
    );
    DetachedCallbackJobRuntime::new(
        crate::storage_provider::DEFAULT_MEERKAT_LEVEL_REALM_ID,
        jobs,
        blobs,
    )
    .with_runtime_delivery(&delivery)
    .with_launch_authority(crate::mob_composition_manifest::CompositionAuthority::Authoritative)
}

/// A replayable callback job of the rows' runner whose worker claimed it
/// with a lease that lapsed 100 ms after the epoch and is gone: the next
/// observation finds it lost, and a replayable job that is lost is run
/// again.
async fn job_of_a_lost_worker(
    runtime: &DetachedCallbackJobRuntime,
) -> TestResult<(meerkat::JobId, meerkat::AttemptClaimReceipt)> {
    let key = uuid::Uuid::new_v4();
    let receipt = runtime
        .service
        .submit(meerkat::JobSpec::new(
            runtime.realm_id.clone(),
            meerkat_core::SessionId::new(),
            meerkat::ExecutionIntentId::new(),
            meerkat::InteractionLineageId::new(),
            meerkat::ToolIdentity::new(TOOL, "1")?,
            meerkat::RunnerIdentity::new(RUNNER, "1")?,
            meerkat::RestartClass::Replayable,
            meerkat::CanonicalArgumentsHash::new(format!("hash-{key}"))?,
            meerkat::JobSubmissionKey::new(format!("key-{key}"))?,
        ))
        .await?;
    let claim = runtime
        .service
        .claim_attempt(
            &receipt.job_id,
            meerkat::AttemptClaim::new(
                meerkat::WorkerId::new("worker")?,
                1,
                100,
                meerkat::RunnerHandleRef::new("runner-handle")?,
            ),
        )
        .await?;
    Ok((receipt.job_id, claim))
}

/// `job_id` ended cancelled on the one attempt it had: nothing claimed it
/// again.
async fn assert_ended_by_its_cancel_request(
    runtime: &DetachedCallbackJobRuntime,
    job_id: &meerkat::JobId,
) -> TestResult {
    let stored = runtime.service.get(job_id).await?.expect("stored job");
    assert_eq!(
        stored.terminal_result,
        Some(meerkat::JobTerminalResult::Cancelled),
        "a lost job whose cancel was requested ends cancelled: {stored:?}"
    );
    assert_eq!(
        stored.attempt_count, 1,
        "no attempt of the job is started again: {stored:?}"
    );
    Ok(())
}

/// The reconcile pass ends a lost job whose cancel was requested by that
/// request and goes on: the lost job listed with it, whose cancel nobody
/// requested, is taken on from the loss as before.
#[tokio::test]
async fn a_reconcile_pass_ends_a_lost_job_by_its_cancel_request_and_goes_on() -> TestResult {
    let runtime = gateway_job_runtime();
    let (cancel_requested, _) = job_of_a_lost_worker(&runtime).await?;
    runtime.service.request_cancel(&cancel_requested).await?;
    let (other, _) = job_of_a_lost_worker(&runtime).await?;

    let (stdout_tx, mut stdout_rx) = tokio::sync::mpsc::channel(8);
    let bridge = StdioCallbackBridge::new(stdout_tx);
    let dispatcher = CallbackToolDispatcher::new(
        bridge.clone(),
        "build-1".to_string(),
        vec![
            CallbackToolSpec::parse(&json!({
                "name": TOOL,
                "execution": {
                    "mode": "detached",
                    "runner": {"name": RUNNER, "version": "1"},
                    "restart_class": "replayable",
                    "idempotency_scope": "interaction_and_arguments",
                    "submission_timeout_ms": 30000
                }
            }))
            .expect("tool spec"),
        ],
        Some(runtime.clone()),
    );
    let reconcile = tokio::spawn(async move { dispatcher.reconcile_detached_jobs().await });
    // The SDK host reports neither attempt live.
    let request_line = tokio::time::timeout(Duration::from_secs(20), stdout_rx.recv())
        .await?
        .expect("the pass offers the two attempts to the host");
    let request: Value = serde_json::from_str(&request_line)?;
    bridge
        .route_callback_response(json!({
            "jsonrpc": "2.0",
            "id": request["id"].clone(),
            "result": { "live_attempts": [] }
        }))
        .await;
    let reconciled = tokio::time::timeout(Duration::from_secs(20), reconcile).await??;

    assert_eq!(reconciled, Ok(()), "the pass fails for neither job");
    assert_ended_by_its_cancel_request(&runtime, &cancel_requested).await?;
    let other = runtime.service.get(&other).await?.expect("stored job");
    assert!(
        other.terminal_result.is_none() && other.phase != meerkat::JobPhase::LossObserved,
        "the pass went on to the job after it, which is run again: {other:?}"
    );
    Ok(())
}

/// The lease tracker of one attempt ends a lost job whose cancel was
/// requested by that request: it schedules no retry and starts no attempt.
#[tokio::test]
async fn the_lease_tracker_ends_a_lost_job_by_its_cancel_request() -> TestResult {
    let runtime = gateway_job_runtime();
    let (job_id, claim) = job_of_a_lost_worker(&runtime).await?;
    runtime.service.request_cancel(&job_id).await?;
    let authority = meerkat_contracts::JobAttemptAuthority {
        job_id: job_id.to_string(),
        attempt_id: claim.attempt_id.to_string(),
        fence: claim.fence.get(),
    };
    // No SDK host answers: once the lease is over that is a missing worker.
    let no_host = StdioCallbackBridge::new(tokio::sync::mpsc::channel(1).0);

    let tracked = tokio::time::timeout(
        Duration::from_secs(20),
        reconcile_missing_callback_after_lease(runtime.clone(), no_host, authority),
    )
    .await?;

    assert_eq!(tracked, Ok(()), "the tracker fails for no such job");
    assert_ended_by_its_cancel_request(&runtime, &job_id).await
}
