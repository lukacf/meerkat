//! Integration tests for shell job sharing between ShellTool and job control tools.
//!
//! These tests verify that background jobs spawned via the `shell` tool are visible
//! to the `shell_jobs`, `shell_job_status`, and `shell_job_cancel` tools.

#![allow(clippy::panic, clippy::unwrap_used)]

use meerkat_core::AgentToolDispatcher;
use meerkat_core::ToolCallView;
use meerkat_core::error::ToolError;
use meerkat_core::ops_lifecycle::OperationStatus;
use meerkat_tools::builtin::shell::ShellConfig;
use meerkat_tools::builtin::shell::{DurableShellJobRuntime, ShellJobDeliveryProjector};
use meerkat_tools::builtin::{
    BuiltinToolConfig, CompositeDispatcher, MemoryTaskStore, ToolPolicyLayer,
};
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;

async fn dispatch_json(
    dispatcher: &dyn AgentToolDispatcher,
    name: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, ToolError> {
    dispatch_json_as(dispatcher, "test-1", name, args).await
}

/// One call under the provider call id `id`. A background launch is keyed
/// by its call id: a second launch under the same id with another command
/// is refused as a changed submission, so each launch of a row that makes
/// several needs an id of its own.
async fn dispatch_json_as(
    dispatcher: &dyn AgentToolDispatcher,
    id: &str,
    name: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, ToolError> {
    let args_raw = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
    let call = ToolCallView {
        id,
        name,
        args: &args_raw,
    };
    let outcome = dispatcher.dispatch(call).await?;
    let text = outcome.result.text_content();
    serde_json::from_str(&text).or(Ok(serde_json::Value::String(text)))
}

/// Dispatch a tool whose result reaches the model as compact text
/// (`shell_job_status`) and return that text.
async fn dispatch_text(
    dispatcher: &dyn AgentToolDispatcher,
    name: &str,
    args: serde_json::Value,
) -> Result<String, ToolError> {
    let args_raw = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
    let call = ToolCallView {
        id: "test-1",
        name,
        args: &args_raw,
    };
    Ok(dispatcher.dispatch(call).await?.result.text_content())
}

/// Create a CompositeDispatcher with shell tools enabled.
fn create_dispatcher_with_shell(
    temp_dir: &TempDir,
) -> Result<CompositeDispatcher, Box<dyn std::error::Error>> {
    let shell_config = ShellConfig {
        enabled: true,
        project_root: temp_dir.path().to_path_buf(),
        shell: "sh".to_string(), // Use sh for portability
        ..Default::default()
    };

    let config = BuiltinToolConfig {
        policy: ToolPolicyLayer::new()
            .enable_tool("shell")
            .enable_tool("shell_job_status")
            .enable_tool("shell_jobs")
            .enable_tool("shell_job_cancel"),
        ..Default::default()
    };

    let store = Arc::new(MemoryTaskStore::new());
    let session_id = meerkat_core::types::SessionId::new();
    let ops_registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry> =
        Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
    let dispatcher = CompositeDispatcher::new_with_ops_lifecycle(
        store,
        &config,
        Some(temp_dir.path().to_path_buf()),
        Some(shell_config),
        None,
        Some(session_id.to_string()),
        Some(ops_registry),
    )?;
    Ok(dispatcher)
}

/// A delivery projection that accepts every job: the rows that launch real
/// jobs need durable stores, not a session to deliver a job's end into.
struct AcceptingDeliveryProjection;

#[async_trait::async_trait]
impl ShellJobDeliveryProjector for AcceptingDeliveryProjection {
    async fn project_job(&self, _job_id: &str) -> Result<(), String> {
        Ok(())
    }
}

/// Create a CompositeDispatcher whose shell serves `background`: the same
/// tools over a durable job runtime, with its job and blob stores in
/// `temp_dir` beside the project root. Without that runtime the shell tool
/// refuses a background launch ("background shell execution requires
/// canonical session, operation, and durable storage binding"), so the rows
/// that launch real jobs use this dispatcher.
fn create_dispatcher_with_durable_shell(
    temp_dir: &TempDir,
) -> Result<CompositeDispatcher, Box<dyn std::error::Error>> {
    let work = temp_dir.path().join("work");
    std::fs::create_dir_all(&work)?;
    let work = work.canonicalize()?;
    let shell_config = ShellConfig {
        enabled: true,
        project_root: work.clone(),
        shell: "sh".to_string(),
        ..Default::default()
    };

    let config = BuiltinToolConfig {
        policy: ToolPolicyLayer::new()
            .enable_tool("shell")
            .enable_tool("shell_job_status")
            .enable_tool("shell_jobs")
            .enable_tool("shell_job_cancel"),
        ..Default::default()
    };

    let session_id = meerkat_core::types::SessionId::new();
    let job_store: Arc<dyn meerkat_jobs::DetachedJobStore> = Arc::new(
        meerkat_jobs::SqliteDetachedJobStore::open(temp_dir.path().join("jobs.db"))?,
    );
    let blob_store: Arc<dyn meerkat_core::BlobStore> = Arc::new(meerkat_store::FsBlobStore::new(
        temp_dir.path().join("blobs"),
    ));
    let durable = DurableShellJobRuntime::new(
        "test-realm",
        session_id.clone(),
        job_store,
        blob_store,
        Arc::new(AcceptingDeliveryProjection),
    )?;
    let ops_registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry> =
        Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
    let dispatcher = CompositeDispatcher::new_with_ops_lifecycle_and_durable_shell(
        Arc::new(MemoryTaskStore::new()),
        &config,
        Some(work),
        Some(shell_config),
        None,
        Some(session_id.to_string()),
        Some(ops_registry),
        Some(durable),
    )?;
    Ok(dispatcher)
}

/// How long a row waits for a job to reach a status. A job of these rows is
/// claimed and cancelled within a second on an idle host; the bound is for
/// a loaded one.
const STATUS_WAIT: Duration = Duration::from_secs(30);

/// The job's status text, read through `shell_job_status`, once `reached`
/// holds for it. An error with the last text read when it does not within
/// [`STATUS_WAIT`].
async fn status_text_when(
    dispatcher: &dyn AgentToolDispatcher,
    job_id: &str,
    reached: impl Fn(&str) -> bool,
) -> Result<String, Box<dyn std::error::Error>> {
    let started = Instant::now();
    loop {
        let text =
            dispatch_text(dispatcher, "shell_job_status", json!({ "job_id": job_id })).await?;
        if reached(&text) {
            return Ok(text);
        }
        if started.elapsed() >= STATUS_WAIT {
            return Err(
                format!("the awaited status was not reached in {STATUS_WAIT:?}: {text}").into(),
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// P1 Bug Test: ShellTool and job control tools must share the same JobManager.
///
/// When a job is spawned via the `shell` tool with `background: true`, the returned
/// job_id must be visible via `shell_jobs` and queryable via `shell_job_status`.
///
/// This test will FAIL if ShellTool creates its own internal JobManager instead of
/// sharing the JobManager with job control tools.
#[tokio::test]
#[ignore = "integration-real: spawns shell processes"]
async fn integration_real_p1_shell_tool_shares_job_manager_with_job_control_tools()
-> Result<(), Box<dyn std::error::Error>> {
    let temp_dir = TempDir::new()?;
    let dispatcher = create_dispatcher_with_durable_shell(&temp_dir)?;

    // Step 1: Spawn a background job via the shell tool
    let spawn_result = dispatch_json(
        &dispatcher,
        "shell",
        json!({
            "command": "sleep 60",
            "background": true
        }),
    )
    .await?;

    // Extract the job_id from the response
    let job_id = spawn_result
        .get("job_id")
        .and_then(|v| v.as_str())
        .ok_or("shell tool should return job_id for background jobs")?;

    assert!(
        job_id.starts_with("job_"),
        "job_id should have job_ prefix, got: {job_id}"
    );
    // A durable submission answers before a worker claims the job.
    assert_eq!(
        spawn_result.get("status").and_then(|v| v.as_str()),
        Some("queued"),
        "the shell tool's answer to a background launch: {spawn_result}"
    );

    // Step 2: Verify the job is queryable via shell_job_status, and wait
    // through it until a worker has claimed the job. If the JobManagers
    // aren't shared, this returns an error.
    let queued = format!("job {job_id} queued");
    let claimed = status_text_when(&dispatcher, job_id, |text| !text.starts_with(&queued)).await?;
    assert!(
        claimed.starts_with(&format!("job {job_id} running")),
        "shell_job_status should name the job and its status, got: {claimed}"
    );

    // Step 3: Verify the job is visible via shell_jobs (list all jobs)
    let list_result = dispatch_json(&dispatcher, "shell_jobs", json!({})).await?;

    let jobs = list_result
        .as_array()
        .ok_or("shell_jobs should return an array")?;

    // This is the key assertion that will fail if JobManagers aren't shared
    assert!(
        !jobs.is_empty(),
        "BUG: shell_jobs returns empty list! ShellTool has its own JobManager \
         instead of sharing with job control tools. Jobs spawned via shell tool \
         are invisible to shell_jobs/shell_job_status/shell_job_cancel."
    );

    // Find our specific job
    let our_job = jobs
        .iter()
        .find(|j| j.get("id").and_then(|v| v.as_str()) == Some(job_id));

    assert!(
        our_job.is_some(),
        "Job {job_id} spawned via shell tool should be visible in shell_jobs list. \
         Jobs found: {jobs:?}"
    );

    // Verify job status is running
    let job = our_job.unwrap();
    assert_eq!(
        job.get("status").and_then(|v| v.as_str()),
        Some("running"),
        "Job should be running"
    );

    // Step 4: Verify the job can be cancelled via shell_job_cancel
    let cancel_result =
        dispatch_json(&dispatcher, "shell_job_cancel", json!({ "job_id": job_id })).await;

    assert!(
        cancel_result.is_ok(),
        "BUG: shell_job_cancel failed for job {}! Error: {:?}. \
         ShellTool uses a different JobManager than shell_job_cancel.",
        job_id,
        cancel_result.err()
    );
    // The answer to a request for a running job: the request, not its end.
    let cancel_result = cancel_result?;
    assert_eq!(
        cancel_result.get("status").and_then(|v| v.as_str()),
        Some("cancellation_requested"),
        "shell_job_cancel's answer for a running job: {cancel_result}"
    );

    // Verify the job then ends cancelled, long before `sleep 60` would end.
    let cancelled = format!("job {job_id} cancelled");
    status_text_when(&dispatcher, job_id, |text| text.starts_with(&cancelled)).await?;

    Ok(())
}

/// Regression test: Multiple background jobs should all be tracked.
#[tokio::test]
#[ignore = "integration-real: spawns shell processes"]
async fn integration_real_multiple_background_jobs_tracked()
-> Result<(), Box<dyn std::error::Error>> {
    let temp_dir = TempDir::new()?;
    let dispatcher = create_dispatcher_with_durable_shell(&temp_dir)?;

    // Spawn 3 background jobs, each under its own call id
    let mut job_ids = Vec::new();
    for i in 0..3 {
        let result = dispatch_json_as(
            &dispatcher,
            &format!("launch-{i}"),
            "shell",
            json!({
                "command": format!("sleep {}", 60 + i),
                "background": true
            }),
        )
        .await?;

        let job_id = result
            .get("job_id")
            .and_then(|v| v.as_str())
            .unwrap()
            .to_string();
        job_ids.push(job_id);
    }

    // Verify all 3 jobs are visible
    let list_result = dispatch_json(&dispatcher, "shell_jobs", json!({})).await?;
    let jobs = list_result.as_array().unwrap();

    assert_eq!(
        jobs.len(),
        3,
        "All 3 background jobs should be visible. Got: {jobs:?}"
    );

    // Verify each job_id is in the list
    for job_id in &job_ids {
        let found = jobs
            .iter()
            .any(|j| j.get("id").and_then(|v| v.as_str()) == Some(job_id));
        assert!(found, "Job {job_id} should be in the list");
    }

    // Clean up: cancel all jobs, and wait until each has ended cancelled, so
    // that no `sleep` outlives the row.
    for job_id in &job_ids {
        dispatch_json(&dispatcher, "shell_job_cancel", json!({ "job_id": job_id })).await?;
    }
    for job_id in &job_ids {
        let cancelled = format!("job {job_id} cancelled");
        status_text_when(&dispatcher, job_id, |text| text.starts_with(&cancelled)).await?;
    }

    Ok(())
}

/// Phase 1 red-ok background-op target for the shared lifecycle seam.
#[tokio::test]
async fn ops_registry_integration_red_ok_background_job_visibility_survives_until_cancel()
-> Result<(), Box<dyn std::error::Error>> {
    let temp_dir = TempDir::new()?;
    let dispatcher = create_dispatcher_with_shell(&temp_dir)?;
    let job_manager = dispatcher
        .shell_job_manager()
        .ok_or("shell job manager should be available when shell tools are enabled")?;

    let job_id = job_manager
        .register_synthetic_running_job("synthetic-background-op", None, 30)
        .await?
        .to_string();

    let listed = dispatch_json(&dispatcher, "shell_jobs", json!({})).await?;
    let jobs = listed
        .as_array()
        .ok_or("shell_jobs should return an array")?;
    assert!(
        jobs.iter()
            .any(|job| job.get("id").and_then(|value| value.as_str()) == Some(job_id.as_str())),
        "synthetic background op should remain visible through shell_jobs"
    );

    let before_cancel =
        dispatch_text(&dispatcher, "shell_job_status", json!({ "job_id": job_id })).await?;
    assert!(
        before_cancel.starts_with(&format!("job {job_id} running")),
        "background op should remain observable while in flight, got: {before_cancel}"
    );
    let running_snapshot = job_manager
        .ops_lifecycle_snapshot(&meerkat_tools::builtin::shell::JobId::from_string(
            job_id.as_str(),
        ))
        .await
        .map_err(|error| -> Box<dyn std::error::Error> { Box::new(error) })?
        .ok_or("background job should register shared lifecycle state")?;
    assert_eq!(running_snapshot.status, OperationStatus::Running);

    dispatch_json(
        &dispatcher,
        "shell_job_cancel",
        json!({ "job_id": job_id.as_str() }),
    )
    .await?;

    let after_cancel =
        dispatch_text(&dispatcher, "shell_job_status", json!({ "job_id": job_id })).await?;
    assert!(
        after_cancel.starts_with(&format!("job {job_id} cancelled")),
        "background op should surface a terminal cancelled state, got: {after_cancel}"
    );
    let cancelled_snapshot = job_manager
        .ops_lifecycle_snapshot(&meerkat_tools::builtin::shell::JobId::from_string(
            job_id.as_str(),
        ))
        .await
        .map_err(|error| -> Box<dyn std::error::Error> { Box::new(error) })?
        .ok_or("cancelled job should retain shared lifecycle snapshot")?;
    assert_eq!(cancelled_snapshot.status, OperationStatus::Cancelled);

    Ok(())
}
