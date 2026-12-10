//! Shell tool types for background job execution
//!
//! This module defines the app-facing types for shell job management including
//! [`JobId`], [`JobStatus`], [`BackgroundJob`], and [`JobSummary`].
use meerkat_core::ExecutionPlacement;
use serde::{Deserialize, Serialize};

use super::output::{exit_status_phrase, push_streams};

/// Unique identifier for background jobs
///
/// Format: "job_" + UUID v7 (36 chars)
/// Example: "job_01hx7z8k-9m2n-3p4q-5r6s-7t8u9v"
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct JobId(pub String);

impl JobId {
    /// Create a new JobId with a generated UUID v7
    ///
    /// The format is "job_" followed by a lowercase UUID v7.
    pub fn new() -> Self {
        Self(format!("job_{}", meerkat_core::time_compat::new_uuid_v7()))
    }

    /// Create a JobId from an existing string
    pub fn from_string(s: impl Into<String>) -> Self {
        Self(s.into())
    }
}

impl Default for JobId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for JobId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl AsRef<str> for JobId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Status of a background job in its lifecycle
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
#[non_exhaustive]
pub enum JobStatus {
    /// Submission is durable but no worker attempt has been claimed yet.
    Queued,
    /// Job is currently executing
    Running {
        /// Unix timestamp when the job started
        started_at_unix: u64,
    },

    /// Job completed successfully
    Completed {
        /// Exit code from the process (None if process was killed)
        exit_code: Option<i32>,
        /// Standard output captured from the process
        stdout: String,
        /// Standard error captured from the process
        stderr: String,
        /// Duration of execution in seconds
        duration_secs: f64,
    },

    /// Job failed to execute (spawn error, etc.)
    Failed {
        /// Error message describing the failure
        error: String,
        /// Duration before failure in seconds
        duration_secs: f64,
    },

    /// Job was cancelled by user
    Cancelled {
        /// Duration before cancellation in seconds
        duration_secs: f64,
    },
    /// The in-process non-resumable worker was lost across restart.
    WorkerLost {
        /// Typed operator-safe loss summary.
        error: String,
    },
    /// The job requires explicit operator/agent action.
    NeedsAttention {
        /// Typed operator-safe reason.
        error: String,
    },
}

impl JobStatus {
    /// The compact text the model sees for this status: the state, and for a
    /// completed job its exit status and output.
    pub(super) fn render_for_model(&self) -> String {
        match self {
            Self::Queued => "queued".to_string(),
            Self::Running { started_at_unix } => {
                format!("running (started at unix time {started_at_unix})")
            }
            Self::Completed { .. } => format!("completed: {}", self.render_completion_detail()),
            Self::Failed {
                error,
                duration_secs,
            } => format!("failed after {duration_secs:.1}s: {error}"),
            Self::Cancelled { duration_secs } => format!("cancelled after {duration_secs:.1}s"),
            Self::WorkerLost { error } => format!("worker lost: {error}"),
            Self::NeedsAttention { error } => format!("needs attention: {error}"),
        }
    }

    /// The detail a background-job completion notice appends after the
    /// terminal state it already names: the exit status and output of a
    /// completed job, otherwise the reason or duration.
    pub(super) fn render_completion_detail(&self) -> String {
        match self {
            Self::Completed {
                exit_code,
                stdout,
                stderr,
                duration_secs,
            } => {
                let mut text = exit_status_phrase(*exit_code, *duration_secs);
                push_streams(&mut text, stdout, stderr);
                text
            }
            Self::Failed {
                error,
                duration_secs,
            } => format!("{error} (after {duration_secs:.1}s)"),
            Self::Cancelled { duration_secs } => format!("after {duration_secs:.1}s"),
            Self::WorkerLost { error } | Self::NeedsAttention { error } => error.clone(),
            Self::Queued => "queued".to_string(),
            Self::Running { started_at_unix } => {
                format!("running (started at unix time {started_at_unix})")
            }
        }
    }
}

/// Lightweight lifecycle status for job list summaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum JobSummaryStatus {
    /// Submission is durable but has not been claimed.
    Queued,
    /// Job is currently executing.
    Running,
    /// Job completed successfully.
    Completed,
    /// Job failed to execute or terminated unsuccessfully.
    Failed,
    /// Job was cancelled by user or lifecycle retirement.
    Cancelled,
    /// The committed worker attempt was lost.
    WorkerLost,
    /// The job requires explicit attention.
    NeedsAttention,
}

impl From<&JobStatus> for JobSummaryStatus {
    fn from(status: &JobStatus) -> Self {
        match status {
            JobStatus::Queued => Self::Queued,
            JobStatus::Running { .. } => Self::Running,
            JobStatus::Completed { .. } => Self::Completed,
            JobStatus::Failed { .. } => Self::Failed,
            JobStatus::Cancelled { .. } => Self::Cancelled,
            JobStatus::WorkerLost { .. } => Self::WorkerLost,
            JobStatus::NeedsAttention { .. } => Self::NeedsAttention,
        }
    }
}

/// The scope whose limit on running shell processes holds a queued job back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum JobQueueScope {
    /// The job's own session.
    Session,
    /// The mob whose member started the job.
    Mob,
    /// The realm.
    Realm,
}

impl JobQueueScope {
    fn noun(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Mob => "mob",
            Self::Realm => "realm",
        }
    }
}

/// Why a queued job waits and where it stands: present on a job that a limit
/// on running shell processes holds back, absent otherwise.
///
/// Non-exhaustive: the shell builds it; a reader names the members it reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct JobQueueFacts {
    /// The scope whose limit had no room when the job was last judged.
    pub scope: JobQueueScope,
    /// That scope's limit on shell processes that run at once.
    pub limit: u64,
    /// The job's place among its own session's waiting jobs, by submission
    /// order, from 1. It is an upper bound: a job of the session ahead of it
    /// that is cancelled does not start first. Under a mob's or the realm's
    /// limit, jobs of other sessions wait for the same slots; they are not
    /// counted here, and no session reads another's.
    pub position: u64,
}

impl JobQueueFacts {
    pub(super) fn render_for_model(&self) -> String {
        format!(
            "position {} in this session's queue, waiting for a slot (limit {} per {})",
            self.position,
            self.limit,
            self.scope.noun()
        )
    }
}

/// A background job in the job management system
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackgroundJob {
    /// Unique identifier for this job
    pub id: JobId,
    /// The command being executed
    pub command: String,
    /// Working directory for the command (None means current directory)
    pub working_dir: Option<String>,
    /// Execution placement metadata for the command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<ExecutionPlacement>,
    /// Timeout in seconds for the command
    pub timeout_secs: u64,
    /// Unix timestamp when the job started (preserved across status transitions)
    pub started_at_unix: u64,
    /// Current status of the job
    pub status: JobStatus,
}

impl BackgroundJob {
    /// The compact text `shell_job_status` returns to the model: the job id
    /// and its status, and for a completed job its exit status and output.
    /// Placement paths, timeouts and timestamps stay in the typed value. For
    /// a job that a limit holds back the tool adds why it waits
    /// ([`JobQueueFacts`]), which is read beside this value.
    pub(super) fn render_for_model(&self) -> String {
        format!("job {} {}", self.id, self.status.render_for_model())
    }
}

/// Lightweight job info for listing
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JobSummary {
    /// Unique identifier for this job
    pub id: JobId,
    /// The command being executed
    pub command: String,
    /// Lightweight typed lifecycle status.
    pub status: JobSummaryStatus,
    /// Unix timestamp when the job started
    pub started_at_unix: u64,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    // ==================== JobId Tests ====================

    #[test]
    fn test_job_id_format() {
        let id = JobId::new();

        // Should start with "job_"
        assert!(id.0.starts_with("job_"), "JobId should start with 'job_'");

        // Should be job_ (4 chars) + UUID (36 chars) = 40 chars total
        assert_eq!(id.0.len(), 40, "JobId should be 40 characters");

        // The UUID part should be valid
        let uuid_part = &id.0[4..];
        assert!(uuid::Uuid::parse_str(uuid_part).is_ok());
    }

    #[test]
    fn test_job_id_new_unique() {
        let id1 = JobId::new();
        let id2 = JobId::new();

        // Should generate different IDs
        assert_ne!(id1, id2, "Generated JobIds should be unique");
    }

    #[test]
    fn test_job_id_serde_roundtrip() {
        let id = JobId::from_string("job_01hx7z8k9m2n3p4q5r6s7t8u9v");

        // Serialize to JSON
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, "\"job_01hx7z8k9m2n3p4q5r6s7t8u9v\"");

        // Deserialize back
        let parsed: JobId = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, id);
    }

    #[test]
    fn test_job_id_display() {
        let id = JobId::from_string("job_01hx7z8k9m2n3p4q5r6s7t8u9v");
        assert_eq!(format!("{id}"), "job_01hx7z8k9m2n3p4q5r6s7t8u9v");
    }

    #[test]
    fn test_job_id_as_ref() {
        let id = JobId::from_string("job_01hx7z8k9m2n3p4q5r6s7t8u9v");
        let s: &str = id.as_ref();
        assert_eq!(s, "job_01hx7z8k9m2n3p4q5r6s7t8u9v");
    }

    #[test]
    fn test_job_id_default() {
        let id = JobId::default();
        assert!(id.0.starts_with("job_"));
        assert_eq!(id.0.len(), 40);
    }

    // ==================== Model Rendering Tests ====================

    fn job(status: JobStatus) -> BackgroundJob {
        BackgroundJob {
            id: JobId::from_string("job_1"),
            command: "make".to_string(),
            working_dir: Some("/abs/project".to_string()),
            placement: None,
            timeout_secs: 30,
            started_at_unix: 1_700_000_000,
            status,
        }
    }

    #[test]
    fn background_job_renders_compact_text_for_the_model() {
        let completed = job(JobStatus::Completed {
            exit_code: Some(2),
            stdout: "built\n".to_string(),
            stderr: "warning: x\n".to_string(),
            duration_secs: 1.25,
        });
        assert_eq!(
            completed.render_for_model(),
            "job job_1 completed: exit code 2 (1.2s)\nbuilt\n[stderr]\nwarning: x"
        );
        let silent = job(JobStatus::Completed {
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            duration_secs: 0.5,
        });
        assert_eq!(
            silent.render_for_model(),
            "job job_1 completed: terminated by a signal, no exit code (0.5s)\n(no output)"
        );
        assert_eq!(
            job(JobStatus::Queued).render_for_model(),
            "job job_1 queued"
        );
        assert_eq!(
            job(JobStatus::Running {
                started_at_unix: 1_700_000_000
            })
            .render_for_model(),
            "job job_1 running (started at unix time 1700000000)"
        );
        assert_eq!(
            job(JobStatus::Failed {
                error: "background job timed out".to_string(),
                duration_secs: 30.0,
            })
            .render_for_model(),
            "job job_1 failed after 30.0s: background job timed out"
        );
        assert_eq!(
            job(JobStatus::Cancelled { duration_secs: 2.0 }).render_for_model(),
            "job job_1 cancelled after 2.0s"
        );
        let text = completed.render_for_model();
        assert!(!text.contains("/abs/project") && !text.contains("timeout_secs"));
    }

    #[test]
    fn completion_detail_omits_the_state_the_notice_already_names() {
        let completed = JobStatus::Completed {
            exit_code: Some(0),
            stdout: "ok\n".to_string(),
            stderr: String::new(),
            duration_secs: 0.04,
        };
        assert_eq!(
            completed.render_completion_detail(),
            "exit code 0 (0.0s)\nok"
        );
        assert_eq!(
            JobStatus::Failed {
                error: "shell_wait_failed".to_string(),
                duration_secs: 1.0,
            }
            .render_completion_detail(),
            "shell_wait_failed (after 1.0s)"
        );
        assert_eq!(
            JobStatus::WorkerLost {
                error: "lost".to_string()
            }
            .render_completion_detail(),
            "lost"
        );
    }

    // ==================== JobStatus Tests ====================

    #[test]
    fn test_job_status_variants() {
        // Test that all variants can be constructed
        let running = JobStatus::Running {
            started_at_unix: 1706123456,
        };
        let completed = JobStatus::Completed {
            exit_code: Some(0),
            stdout: "output".to_string(),
            stderr: "".to_string(),
            duration_secs: 1.5,
        };
        let failed = JobStatus::Failed {
            error: "spawn error".to_string(),
            duration_secs: 0.1,
        };
        let cancelled = JobStatus::Cancelled { duration_secs: 5.0 };

        // Verify they are distinct
        assert_ne!(running, completed);
        assert_ne!(completed, failed);
        assert_ne!(failed, cancelled);
    }

    #[test]
    fn test_job_status_serde_roundtrip() {
        // Test Running
        let running = JobStatus::Running {
            started_at_unix: 1706123456,
        };
        let json = serde_json::to_string(&running).unwrap();
        assert!(json.contains("\"status\":\"running\""));
        assert!(json.contains("\"started_at_unix\":1706123456"));
        let parsed: JobStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, running);

        // Test Completed
        let completed = JobStatus::Completed {
            exit_code: Some(0),
            stdout: "hello".to_string(),
            stderr: "warning".to_string(),
            duration_secs: 2.5,
        };
        let json = serde_json::to_string(&completed).unwrap();
        assert!(json.contains("\"status\":\"completed\""));
        let parsed: JobStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, completed);

        // Test Failed
        let failed = JobStatus::Failed {
            error: "command not found".to_string(),
            duration_secs: 0.01,
        };
        let json = serde_json::to_string(&failed).unwrap();
        assert!(json.contains("\"status\":\"failed\""));
        let parsed: JobStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, failed);

        // Test Cancelled
        let cancelled = JobStatus::Cancelled { duration_secs: 5.5 };
        let json = serde_json::to_string(&cancelled).unwrap();
        assert!(json.contains("\"status\":\"cancelled\""));
        let parsed: JobStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, cancelled);
    }

    #[test]
    fn test_job_status_completed_fields() {
        let completed = JobStatus::Completed {
            exit_code: Some(1),
            stdout: "some output".to_string(),
            stderr: "some error".to_string(),
            duration_secs: 10.25,
        };

        let json = serde_json::to_string(&completed).unwrap();
        let json_val: serde_json::Value = serde_json::from_str(&json).unwrap();
        let obj = json_val
            .as_object()
            .expect("JobStatus should serialize to JSON object");

        assert_eq!(
            obj.get("status").and_then(|v| v.as_str()),
            Some("completed")
        );
        assert!(obj.contains_key("exit_code"));
        assert!(obj.contains_key("stdout"));
        assert!(obj.contains_key("stderr"));
        assert!(obj.contains_key("duration_secs"));

        // Test with None exit_code (process killed)
        let completed_no_exit = JobStatus::Completed {
            exit_code: None,
            stdout: "".to_string(),
            stderr: "".to_string(),
            duration_secs: 0.0,
        };

        let json = serde_json::to_string(&completed_no_exit).unwrap();
        let json_val: serde_json::Value = serde_json::from_str(&json).unwrap();
        let obj = json_val
            .as_object()
            .expect("JobStatus should serialize to JSON object");

        assert_eq!(
            obj.get("status").and_then(|v| v.as_str()),
            Some("completed")
        );
        assert!(matches!(obj.get("exit_code"), Some(v) if v.is_null()));
        assert!(obj.contains_key("stdout"));
        assert!(obj.contains_key("stderr"));
        assert!(obj.contains_key("duration_secs"));
    }

    // ==================== BackgroundJob Tests ====================

    #[test]
    fn test_background_job_struct() {
        let job = BackgroundJob {
            id: JobId::from_string("job_01hx7z8k9m2n3p4q5r6s7t8u9v"),
            command: "cargo build".to_string(),
            working_dir: Some("/project".to_string()),
            placement: None,
            timeout_secs: 300,
            started_at_unix: 1706123456,
            status: JobStatus::Running {
                started_at_unix: 1706123456,
            },
        };

        assert_eq!(job.id.0, "job_01hx7z8k9m2n3p4q5r6s7t8u9v");
        assert_eq!(job.command, "cargo build");
        assert_eq!(job.working_dir, Some("/project".to_string()));
        assert_eq!(job.timeout_secs, 300);
        assert_eq!(job.started_at_unix, 1706123456);
        assert!(matches!(job.status, JobStatus::Running { .. }));
    }

    #[test]
    fn test_background_job_serde_roundtrip() {
        let job = BackgroundJob {
            id: JobId::from_string("job_01hx7z8k9m2n3p4q5r6s7t8u9v"),
            command: "cargo test".to_string(),
            working_dir: None,
            placement: None,
            timeout_secs: 60,
            started_at_unix: 1706123400,
            status: JobStatus::Completed {
                exit_code: Some(0),
                stdout: "All tests passed".to_string(),
                stderr: "".to_string(),
                duration_secs: 15.3,
            },
        };

        let json = serde_json::to_string_pretty(&job).unwrap();
        let parsed: BackgroundJob = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.id, job.id);
        assert_eq!(parsed.command, job.command);
        assert_eq!(parsed.working_dir, job.working_dir);
        assert_eq!(parsed.placement, None);
        assert_eq!(parsed.timeout_secs, job.timeout_secs);
        assert_eq!(parsed.started_at_unix, job.started_at_unix);

        // Verify status
        if let JobStatus::Completed {
            exit_code,
            stdout,
            stderr,
            duration_secs,
        } = &parsed.status
        {
            assert_eq!(*exit_code, Some(0));
            assert_eq!(stdout, "All tests passed");
            assert_eq!(stderr, "");
            assert!((*duration_secs - 15.3).abs() < f64::EPSILON);
        } else {
            unreachable!("Expected Completed status");
        }
    }

    // ==================== JobSummary Tests ====================

    #[test]
    fn test_job_summary_struct() {
        let summary = JobSummary {
            id: JobId::from_string("job_01hx7z8k9m2n3p4q5r6s7t8u9v"),
            command: "npm test".to_string(),
            status: JobSummaryStatus::Running,
            started_at_unix: 1706123500,
        };

        assert_eq!(summary.id.0, "job_01hx7z8k9m2n3p4q5r6s7t8u9v");
        assert_eq!(summary.command, "npm test");
        assert_eq!(summary.status, JobSummaryStatus::Running);
        assert_eq!(summary.started_at_unix, 1706123500);
    }

    #[test]
    fn test_job_summary_serde_roundtrip() {
        let summary = JobSummary {
            id: JobId::from_string("job_01hx7z9abcdefghijklmnopqr"),
            command: "make build".to_string(),
            status: JobSummaryStatus::Completed,
            started_at_unix: 1706123456,
        };

        let json = serde_json::to_string(&summary).unwrap();
        let parsed: JobSummary = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.id, summary.id);
        assert_eq!(parsed.command, summary.command);
        assert_eq!(parsed.status, summary.status);
        assert_eq!(parsed.started_at_unix, summary.started_at_unix);
    }

    #[test]
    fn test_job_summary_status_values() {
        let statuses = [
            (JobSummaryStatus::Running, "running"),
            (JobSummaryStatus::Completed, "completed"),
            (JobSummaryStatus::Failed, "failed"),
            (JobSummaryStatus::Cancelled, "cancelled"),
        ];

        for (status, wire_status) in statuses {
            let summary = JobSummary {
                id: JobId::from_string("job_test"),
                command: "test".to_string(),
                status,
                started_at_unix: 0,
            };
            assert_eq!(summary.status, status);
            let value = serde_json::to_value(&summary).unwrap();
            assert_eq!(
                value.get("status").and_then(serde_json::Value::as_str),
                Some(wire_status)
            );
        }
    }
}
