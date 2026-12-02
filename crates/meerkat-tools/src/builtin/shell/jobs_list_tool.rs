//! Shell jobs list tool implementation
//!
//! This module provides the [`ShellJobsListTool`] which lists all background
//! shell jobs and their status.

use crate::schema::empty_object_schema;
use async_trait::async_trait;
use meerkat_core::ToolDef;
use meerkat_core::types::{ToolProvenance, ToolSourceKind};
use serde_json::Value;
use std::sync::Arc;

use super::job_manager::JobManager;
use crate::builtin::{BuiltinTool, BuiltinToolError, ToolOutput};

/// Tool for listing all background shell jobs
///
/// Returns an array of [`JobSummary`](super::JobSummary) with basic info about each job.
#[derive(Debug)]
pub struct ShellJobsListTool {
    /// Shared job manager instance
    job_manager: Arc<JobManager>,
}

impl ShellJobsListTool {
    /// Create a new ShellJobsListTool with the given job manager
    pub fn new(job_manager: Arc<JobManager>) -> Self {
        Self { job_manager }
    }
}

#[async_trait]
impl BuiltinTool for ShellJobsListTool {
    fn name(&self) -> &'static str {
        "shell_jobs"
    }

    fn def(&self) -> ToolDef {
        ToolDef {
            audience: Default::default(),
            name: "shell_jobs".into(),
            description: "List all background shell jobs".into(),
            input_schema: empty_object_schema(),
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

    /// Job-registry read.
    fn mutation_class(&self) -> meerkat_core::ToolMutationClass {
        meerkat_core::ToolMutationClass::ReadOnly
    }

    async fn call(&self, _args: Value) -> Result<ToolOutput, BuiltinToolError> {
        let jobs = self
            .job_manager
            .list_jobs()
            .await
            .map_err(BuiltinToolError::from)?;
        // The jobs that a limit on running processes holds back, read beside
        // the list: each such entry also says why it waits.
        let waiting = self
            .job_manager
            .waiting_job_queues()
            .await
            .map_err(BuiltinToolError::from)?;

        let mut entries = Vec::with_capacity(jobs.len());
        for job in jobs {
            let waits = matches!(job.status, super::types::JobSummaryStatus::Queued)
                .then(|| {
                    waiting
                        .iter()
                        .find_map(|(id, facts)| (*id == job.id).then_some(facts))
                })
                .flatten();
            let mut entry = serde_json::to_value(&job)
                .map_err(|e| BuiltinToolError::execution_failed(e.to_string()))?;
            if let Some(waits) = waits {
                entry["queue"] = serde_json::to_value(waits)
                    .map_err(|e| BuiltinToolError::execution_failed(e.to_string()))?;
            }
            entries.push(entry);
        }
        Ok(ToolOutput::Json(Value::Array(entries)))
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
    use serde_json::json;

    // ==================== ShellJobsListTool Struct Tests ====================

    #[test]
    fn test_shell_jobs_list_tool_struct() {
        let config = ShellConfig::default();
        let manager = Arc::new(JobManager::new(config));
        let _tool = ShellJobsListTool::new(Arc::clone(&manager));

        // Tool should hold Arc<JobManager>
        assert!(Arc::strong_count(&manager) >= 2);
    }

    // ==================== BuiltinTool Trait Tests ====================

    #[test]
    fn test_shell_jobs_list_tool_builtin() {
        // Verify ShellJobsListTool implements BuiltinTool trait
        fn assert_builtin_tool<T: BuiltinTool>() {}
        assert_builtin_tool::<ShellJobsListTool>();
    }

    #[test]
    fn test_shell_jobs_list_tool_name() {
        let config = ShellConfig::default();
        let manager = Arc::new(JobManager::new(config));
        let tool = ShellJobsListTool::new(manager);

        assert_eq!(tool.name(), "shell_jobs");
    }

    #[test]
    fn test_shell_jobs_list_tool_schema() {
        let config = ShellConfig::default();
        let manager = Arc::new(JobManager::new(config));
        let tool = ShellJobsListTool::new(manager);

        let def = tool.def();

        assert_eq!(def.name, "shell_jobs");
        assert!(def.description.contains("List") || def.description.contains("list"));

        // Verify schema structure - should be empty object (no required params)
        let schema = &def.input_schema;
        assert_eq!(schema["type"], "object");

        // Properties should be empty
        let props = schema.get("properties").unwrap();
        assert!(props.as_object().is_none_or(serde_json::Map::is_empty));

        // Should have empty required fields array
        assert_eq!(schema["required"], serde_json::json!([]));
    }

    // ==================== Output Tests ====================

    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: spawns shell processes"]
    async fn integration_real_shell_jobs_list_tool_output() {
        let jobs = RealShellJobs::on_sh();
        let tool = ShellJobsListTool::new(Arc::clone(&jobs.manager));

        // Initially empty
        let result = tool.call(json!({})).await.unwrap().into_json().unwrap();
        let listed = result.as_array().unwrap();
        assert!(listed.is_empty());

        // Spawn some jobs
        let id1 = jobs.manager.spawn_job("echo one", None, 30).await.unwrap();
        let id2 = jobs.manager.spawn_job("echo two", None, 30).await.unwrap();

        // Now should have 2 jobs
        let result = tool.call(json!({})).await.unwrap().into_json().unwrap();
        let listed = result.as_array().unwrap();
        assert_eq!(listed.len(), 2);

        // Each job should have JobSummary fields
        for job in listed {
            assert!(job.get("id").is_some());
            assert!(job.get("command").is_some());
            assert!(job.get("status").is_some());
            assert!(job.get("started_at_unix").is_some());
        }

        // They are the two that were spawned, each with its command.
        let mut pairs: Vec<(&str, &str)> = listed
            .iter()
            .map(|job| {
                (
                    job["id"].as_str().unwrap(),
                    job["command"].as_str().unwrap(),
                )
            })
            .collect();
        pairs.sort_unstable();
        let mut spawned = vec![(id1.0.as_str(), "echo one"), (id2.0.as_str(), "echo two")];
        spawned.sort_unstable();
        assert_eq!(pairs, spawned);

        // Both then run to their end, each with its own output, and the
        // list says so.
        for (id, said) in [(&id1, "one"), (&id2, "two")] {
            let ended = jobs.terminal_status(id).await;
            assert!(
                matches!(
                    &ended,
                    JobStatus::Completed { exit_code: Some(0), stdout, .. } if stdout.trim() == said
                ),
                "the job that echoes {said} ends completed with that output: {ended:?}"
            );
        }
        let result = tool.call(json!({})).await.unwrap().into_json().unwrap();
        let listed = result.as_array().unwrap();
        assert_eq!(listed.len(), 2);
        for job in listed {
            assert_eq!(job["status"], "completed", "{job}");
        }
    }

    #[tokio::test]
    async fn test_shell_jobs_list_tool_empty_list() {
        let config = ShellConfig::default();
        let manager = Arc::new(JobManager::new(config));
        let tool = ShellJobsListTool::new(manager);

        // Empty list should return empty array
        let result = tool.call(json!({})).await.unwrap().into_json().unwrap();
        let jobs = result.as_array().unwrap();
        assert!(jobs.is_empty());
    }
}
