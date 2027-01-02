//! Shell tool module for command execution
//!
//! This module provides shell command execution capabilities for Meerkat agents
//! using Nushell as the backend. It supports both synchronous and asynchronous
//! (background) execution.
//!
//! ## Types
//!
//! - [`JobId`] - Unique identifier for background jobs
//! - [`JobStatus`] - Status of a background job
//! - [`BackgroundJob`] - Full job information
//! - [`JobSummary`] - Lightweight job info for listing
//! - [`ShellConfig`] - Shell tool configuration
//! - [`ShellError`] - Shell-related errors
//! - [`ShellTool`] - Built-in tool for shell command execution
//! - [`ShellOutput`] - Output from shell command execution
//! - [`JobManager`] - Manager for background job execution
//! - [`CancelJobDisposition`] - Request versus terminal cancellation acknowledgement
//! - [`ShellJobStatusTool`] - Tool to check background job status
//! - [`ShellJobsListTool`] - Tool to list all background jobs
//! - [`ShellJobCancelTool`] - Tool to cancel a background job
//! - [`ShellToolSet`] - Bundle of all shell tools with shared job manager

mod config;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod custody;
mod custody_spawn;
mod custody_types;
mod job_cancel_tool;
mod job_manager;
mod job_status_tool;
mod jobs_list_tool;
mod monitor_protocol;
mod monitor_tool;
mod output;
mod process_lifecycle;
mod security;
mod tool;
mod tool_set;
mod types;

pub use config::{
    ShellCapacityRefusal, ShellCapacityRefusalCause, ShellConfig, ShellConfinement, ShellError,
    ShellHostLimits, ShellJobLimits, ShellLimitVariableRefusal, ShellLimitVariableRefusalReason,
    ShellSecretSlots,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use custody::{
    CustodyGuard, PROCESS_CUSTODY_DIR, PreparedCustodySpawn, ProcessCustody, ProcessCustodyScope,
    ProcessIdentity, ProcessStartStamp, sweep_process_custody_once, track_owned_process_group,
};
pub use custody_types::{
    ForeignProcfsView, ProcessCustodyError, ProcessCustodyRecoveryReport,
    ProcessCustodySweepReport, RecoveredToolProcess, ScopeSweep, ToolProcessCessation,
    ToolProcessSpawner,
};
pub use job_cancel_tool::ShellJobCancelTool;
pub(crate) use job_manager::JobCall;
pub use job_manager::{
    CancelJobDisposition, DurableShellJobRuntime, JobManager, MonitorRerunAdmission,
    MonitorRerunAnswer, MonitorStartOptions, SessionShellJobsEnd, ShellJobDeliveryProjector,
    end_session_shell_jobs, session_shell_jobs_not_ended,
};
pub use job_status_tool::ShellJobStatusTool;
pub use jobs_list_tool::ShellJobsListTool;
pub use monitor_protocol::{
    MonitorAction, MonitorLineOutcome, MonitorOutputProtocol, MonitorProtocolDecoder,
    MonitorProtocolError, MonitorProtocolHealth, MonitorProtocolLimits, MonitorSuppressionReason,
};
pub use monitor_tool::MonitorStartTool;
pub use security::{CommandInvocation, SecurityEngine, SecurityMode};
pub use tool::{ShellOutput, ShellTool};
pub use tool_set::ShellToolSet;
pub use types::{
    BackgroundJob, JobId, JobQueueFacts, JobQueueScope, JobStatus, JobSummary, JobSummaryStatus,
};

#[cfg(all(test, unix))]
mod confinement_tests;
#[cfg(all(test, unix))]
mod output_replacement_tests;
#[cfg(all(test, unix))]
mod own_jobs_tests;
#[cfg(all(test, feature = "integration-real-tests"))]
mod real_shell_job_fixture;
#[cfg(all(test, unix))]
mod secret_slot_tests;
