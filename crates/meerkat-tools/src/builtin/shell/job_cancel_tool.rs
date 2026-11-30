//! Shell job cancel tool implementation
//!
//! This module provides the [`ShellJobCancelTool`] which cancels a running
//! background shell job.

use async_trait::async_trait;
use meerkat_core::ToolDef;
use meerkat_core::types::{ToolProvenance, ToolSourceKind};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

use super::job_manager::{CancelJobDisposition, JobManager};
use super::types::JobId;
use crate::builtin::{BuiltinTool, BuiltinToolError, ToolOutput};

/// Tool for cancelling a running background shell job
///
/// Sends termination signals to the job's process and updates its status
/// to [`JobStatus::Cancelled`](super::JobStatus::Cancelled).
#[derive(Debug)]
pub struct ShellJobCancelTool {
    /// Shared job manager instance
    job_manager: Arc<JobManager>,
}

impl ShellJobCancelTool {
    /// Create a new ShellJobCancelTool with the given job manager
    pub fn new(job_manager: Arc<JobManager>) -> Self {
        Self { job_manager }
    }

    fn status_label(disposition: CancelJobDisposition) -> &'static str {
        match disposition {
            CancelJobDisposition::CancellationRequested => "cancellation_requested",
            CancelJobDisposition::Cancelled => "cancelled",
        }
    }
}

/// Input arguments for the job cancel tool
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
struct JobCancelInput {
    /// The job ID to cancel
    #[schemars(description = "The job ID to cancel")]
    job_id: String,
}

#[async_trait]
impl BuiltinTool for ShellJobCancelTool {
    fn name(&self) -> &'static str {
        "shell_job_cancel"
    }

    fn def(&self) -> ToolDef {
        ToolDef {
            audience: Default::default(),
            name: "shell_job_cancel".into(),
            description: "Request cancellation of a running background shell job; live processes acknowledge terminal cancellation only after containment".into(),
            input_schema: crate::schema::schema_for::<JobCancelInput>(),
            provenance: Some(ToolProvenance {
                kind: ToolSourceKind::Shell,
                source_id: "shell".into(),
                artifact: None,
            }),
        }
    }

    fn default_enabled(&self) -> bool {
        false
    }

    /// Terminates a running process.
    fn mutation_class(&self) -> meerkat_core::ToolMutationClass {
        meerkat_core::ToolMutationClass::Mutating
    }

    async fn call(&self, args: Value) -> Result<ToolOutput, BuiltinToolError> {
        self.call_with_entry(args, None).await
    }

    async fn call_with_context(
        &self,
        call: meerkat_core::ToolCallView<'_>,
        args: Value,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<ToolOutput, BuiltinToolError> {
        let enter: &(dyn Fn() -> Result<(), meerkat_core::ToolError> + Send + Sync) =
            &|| context.enter_reviewed_effect(call, None).map(drop);
        self.call_with_entry(args, Some(enter)).await
    }

    fn review_entry_support(&self) -> meerkat_core::approval::review::ReviewEntrySupport {
        meerkat_core::approval::review::ReviewEntrySupport::ConsumesAtEntry
    }
}

impl ShellJobCancelTool {
    /// The entry runs inside the job manager, after the job lookup and the
    /// terminal validation and before the cancellation request.
    async fn call_with_entry(
        &self,
        args: Value,
        entry: super::custody_spawn::EntryHook<'_>,
    ) -> Result<ToolOutput, BuiltinToolError> {
        let input: JobCancelInput = serde_json::from_value(args)
            .map_err(|e| BuiltinToolError::invalid_args(e.to_string()))?;

        let job_id = JobId::from_string(&input.job_id);

        let disposition = self
            .job_manager
            .cancel_job_entering(&job_id, entry)
            .await
            .map_err(BuiltinToolError::from)?;

        Ok(ToolOutput::Json(json!({
            "job_id": input.job_id,
            "status": Self::status_label(disposition)
        })))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::builtin::shell::config::ShellConfig;
    #[cfg(feature = "integration-real-tests")]
    use crate::builtin::shell::real_shell_job_fixture::RealShellJobs;
    #[cfg(feature = "integration-real-tests")]
    use crate::builtin::shell::types::JobStatus;

    // ==================== ShellJobCancelTool Struct Tests ====================

    #[test]
    fn test_shell_job_cancel_tool_struct() {
        let config = ShellConfig::default();
        let manager = Arc::new(JobManager::new(config));
        let _tool = ShellJobCancelTool::new(Arc::clone(&manager));

        // Tool should hold Arc<JobManager>
        assert!(Arc::strong_count(&manager) >= 2);
    }

    // ==================== BuiltinTool Trait Tests ====================

    #[test]
    fn test_shell_job_cancel_tool_builtin() {
        // Verify ShellJobCancelTool implements BuiltinTool trait
        fn assert_builtin_tool<T: BuiltinTool>() {}
        assert_builtin_tool::<ShellJobCancelTool>();
    }

    #[test]
    fn test_shell_job_cancel_tool_name() {
        let config = ShellConfig::default();
        let manager = Arc::new(JobManager::new(config));
        let tool = ShellJobCancelTool::new(manager);

        assert_eq!(tool.name(), "shell_job_cancel");
    }

    #[test]
    fn test_shell_job_cancel_tool_schema() {
        let config = ShellConfig::default();
        let manager = Arc::new(JobManager::new(config));
        let tool = ShellJobCancelTool::new(manager);

        let def = tool.def();

        assert_eq!(def.name, "shell_job_cancel");
        assert!(def.description.contains("Cancel") || def.description.contains("cancel"));

        // Verify schema structure
        let schema = &def.input_schema;
        assert_eq!(schema["type"], "object");

        // Check job_id property exists
        let props = &schema["properties"];
        assert!(props.get("job_id").is_some());
        assert_eq!(props["job_id"]["type"], "string");

        // Check required fields
        let required = schema["required"].as_array().unwrap();
        assert!(required.contains(&json!("job_id")));
    }

    #[test]
    fn cancellation_request_is_not_reported_as_terminal_acknowledgement() {
        assert_eq!(
            ShellJobCancelTool::status_label(CancelJobDisposition::CancellationRequested),
            "cancellation_requested"
        );
        assert_eq!(
            ShellJobCancelTool::status_label(CancelJobDisposition::Cancelled),
            "cancelled"
        );
    }

    // ==================== Output Tests ====================

    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: spawns shell processes"]
    async fn integration_real_shell_job_cancel_tool_output() {
        let jobs = RealShellJobs::on_sh();
        let tool = ShellJobCancelTool::new(Arc::clone(&jobs.manager));

        // Spawn a long-running job. This row is about a request for a job
        // that runs, so it waits until a worker has claimed the job.
        let job_id = jobs.manager.spawn_job("sleep 60", None, 120).await.unwrap();
        let claimed = jobs.claimed_status(&job_id).await;
        assert!(
            matches!(claimed, JobStatus::Running { .. }),
            "the job runs before it is cancelled: {claimed:?}"
        );

        // Cancel it
        let result = tool
            .call(json!({
                "job_id": job_id.0
            }))
            .await
            .unwrap();

        // Verify output
        let result = result.into_json().unwrap();
        assert_eq!(result["job_id"], job_id.0);
        assert_eq!(result["status"], "cancellation_requested");

        // The request is then carried out: the job ends cancelled, long
        // before `sleep 60` would end by itself.
        let ended = jobs.terminal_status(&job_id).await;
        assert!(
            matches!(ended, JobStatus::Cancelled { .. }),
            "the job the request was for ends cancelled: {ended:?}"
        );
    }

    // ==================== Error Tests ====================

    #[tokio::test]
    async fn test_shell_job_cancel_tool_requires_durable_runtime() {
        let config = ShellConfig::default();
        let manager = Arc::new(JobManager::new(config));
        let tool = ShellJobCancelTool::new(manager);

        // Try to cancel non-existent job
        let result = tool
            .call(json!({
                "job_id": "job_nonexistent123456789012"
            }))
            .await;

        assert!(matches!(result, Err(BuiltinToolError::ExecutionFailed(_))));

        if let Err(BuiltinToolError::ExecutionFailed(msg)) = result {
            assert!(msg.contains("durable realm job/blob runtime"));
        }
    }

    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: spawns shell processes"]
    async fn integration_real_shell_job_cancel_tool_not_running() {
        let jobs = RealShellJobs::on_sh();
        let tool = ShellJobCancelTool::new(Arc::clone(&jobs.manager));

        // Spawn a quick job and wait for its end
        let job_id = jobs.manager.spawn_job("echo done", None, 30).await.unwrap();
        let ended = jobs.terminal_status(&job_id).await;
        assert!(
            matches!(
                &ended,
                JobStatus::Completed { exit_code: Some(0), stdout, .. } if stdout.trim() == "done"
            ),
            "Job should be completed for this test: {ended:?}"
        );

        // Try to cancel already-completed job
        let result = tool
            .call(json!({
                "job_id": job_id.0
            }))
            .await;

        assert!(
            matches!(
                &result,
                Err(BuiltinToolError::ExecutionFailed(msg)) if msg == "Job is not running"
            ),
            "a completed job is not cancelled, and the tool says why: {result:?}"
        );
    }

    #[tokio::test]
    async fn test_shell_job_cancel_tool_invalid_args() {
        let config = ShellConfig::default();
        let manager = Arc::new(JobManager::new(config));
        let tool = ShellJobCancelTool::new(manager);

        // Missing job_id
        let result = tool.call(json!({})).await;
        assert!(matches!(result, Err(BuiltinToolError::InvalidArgs(_))));
    }
}
