//! Shell tool configuration
//!
//! This module defines [`ShellConfig`] which controls shell tool behavior,
//! and [`ShellError`] for shell-related errors.

use super::security::SecurityEngine;
use meerkat_core::auth::{ShellSecretSlotCustody, ShellSecretSlotName};
use meerkat_core::types::SecurityMode;
use meerkat_core::{ExecutionPlacement, ShellDefaults};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;

/// Errors that can occur during shell operations
#[derive(Debug, Error)]
pub enum ShellError {
    /// Shell executable not found on system
    #[error("Shell not installed: {0}. Install from https://nushell.sh")]
    ShellNotInstalled(String),

    /// Command matches a blocked pattern or violates policy
    #[error("Security policy violation: {0}")]
    BlockedCommand(String),

    /// Working directory escapes project root
    #[error("Working directory '{0}' is outside project root")]
    WorkingDirEscape(String),

    /// Working directory does not exist
    #[error("Working directory not found: {0}")]
    WorkingDirNotFound(String),

    /// Job not found in job manager
    #[error("Job not found: {0}")]
    JobNotFound(String),

    /// A pre-upgrade submission might already own this resumed call.
    #[error(
        "No new job submitted. Job {job_id} has the same call id but no round identity. Check its status before retrying."
    )]
    AmbiguousResumedJob {
        tool_name: String,
        job_id: meerkat_jobs::JobId,
    },

    /// Job is not in running state
    #[error("Job is not running")]
    JobNotRunning,

    /// Background execution not configured
    #[error("Background execution not configured")]
    BackgroundNotConfigured,

    /// Execution placement metadata could not be represented safely
    #[error("Invalid placement metadata: {0}")]
    InvalidPlacement(String),

    /// IO error during shell operations
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

impl From<ShellError> for crate::builtin::BuiltinToolError {
    fn from(error: ShellError) -> Self {
        if let ShellError::AmbiguousResumedJob { tool_name, .. } = &error {
            // This entry was refused, but the earlier call may have run.
            return Self::EntryRefused(Box::new(meerkat_core::ToolError::outcome_uncertain(
                tool_name.as_str(),
                error.to_string(),
            )));
        }
        if let ShellError::Io(io_error) = &error
            && let Some(refusal) = io_error.get_ref().and_then(|source| {
                source.downcast_ref::<meerkat_core::confinement::ConfinementRefusal>()
            })
        {
            return (*refusal).into();
        }
        if let ShellError::Io(io_error) = &error
            && let Some(refusal) = io_error.get_ref().and_then(|source| {
                source.downcast_ref::<super::custody_spawn::ReviewedEntryRefused>()
            })
        {
            return Self::EntryRefused(Box::new(refusal.0.clone()));
        }
        // A secret-slot refusal comes before the launch: the call's effect
        // did not run, and the agent reads which slot has no value.
        if let ShellError::Io(io_error) = &error
            && let Some(refused) = io_error.get_ref().and_then(|source| {
                source.downcast_ref::<super::custody_spawn::SecretSlotsRefused>()
            })
        {
            return Self::EntryRefused(Box::new(refused.tool_error()));
        }
        // A capacity refusal is no IO failure: the model reads its own text.
        if let Some(refusal) = ShellCapacityRefusal::of(&error) {
            return Self::execution_failed(refusal.to_string());
        }
        Self::execution_failed(error.to_string())
    }
}

/// Why the shell refused a call for want of a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShellCapacityRefusalCause {
    /// The limit had no room and this call does not wait: a foreground call,
    /// a monitor, or a background command where nothing waits.
    NoRoom,
    /// The session's queue of waiting jobs is full.
    QueueFull,
    /// A mob's or the realm's limit is configured and the host's job store
    /// cannot judge one, so no background command can be held to it.
    StoreJudgesNoLimit,
}

/// The shell refused a call because a limit on running processes had no room
/// and the call could not wait.
///
/// It is carried as the source of [`ShellError::Io`], so the released error
/// enums keep their variants: a Rust caller reads it with
/// [`ShellCapacityRefusal::of`], and the model gets its text. A background
/// job is refused this way only where it cannot wait: the session's queue is
/// full, or nothing may wait (`max_queued_jobs` is 0, or the job store cannot
/// judge a limit). A foreground call and a monitor never wait.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ShellCapacityRefusal {
    /// Why the call was refused.
    pub cause: ShellCapacityRefusalCause,
    /// The scope whose limit refused the call.
    pub scope: super::types::JobQueueScope,
    /// That scope's limit on shell processes that run at once.
    pub limit: u64,
    /// How many were counted against it when the call was judged; 0 where
    /// the store could not count.
    pub running: u64,
    /// The session's background jobs that were waiting for a slot.
    pub queued: u64,
    /// The most that may wait (`max_queued_jobs`); 0 where nothing may wait.
    pub queue_bound: u64,
}

impl ShellCapacityRefusal {
    /// The refusal a shell error carries, if it is one.
    pub fn of(error: &ShellError) -> Option<&Self> {
        match error {
            ShellError::Io(io_error) => io_error
                .get_ref()
                .and_then(|source| source.downcast_ref::<Self>()),
            _ => None,
        }
    }

    pub(super) fn into_error(self) -> ShellError {
        ShellError::Io(std::io::Error::other(self))
    }
}

impl fmt::Display for ShellCapacityRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scope = match self.scope {
            super::types::JobQueueScope::Session => "session",
            super::types::JobQueueScope::Mob => "mob",
            super::types::JobQueueScope::Realm => "realm",
        };
        match self.cause {
            ShellCapacityRefusalCause::QueueFull => write!(
                f,
                "the session's queue of waiting shell jobs is full ({} of {}); {} of {} shell \
                 processes are running in this {scope}. Wait for one to end, or cancel a \
                 waiting job.",
                self.queued, self.queue_bound, self.running, self.limit
            ),
            ShellCapacityRefusalCause::NoRoom => write!(
                f,
                "shell process limit reached: {} of {} running in this {scope}, and this call \
                 does not wait for a slot.",
                self.running, self.limit
            ),
            ShellCapacityRefusalCause::StoreJudgesNoLimit => write!(
                f,
                "a limit of {} shell processes per {scope} is configured, but this host's job \
                 store cannot judge one; the background job is refused and nothing is stored.",
                self.limit
            ),
        }
    }
}

impl std::error::Error for ShellCapacityRefusal {}

/// Trusted host configuration for mechanical process confinement.
///
/// This is never selected by shell arguments or persisted job metadata. Recovery
/// uses the currently installed host configuration. A required backend must
/// enforce the entire requirement or refuse the individual launch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum ShellConfinement {
    /// Compatibility for hosts that explicitly trust native shell execution.
    #[default]
    TrustedHost,
    /// The complete requirement is enforced by the platform backend or refused.
    Required {
        requirement: meerkat_core::confinement::ExecutionConfinement,
    },
}

/// The named secret slots of a session's shell commands.
///
/// It holds names, never a value. A session with slots launches
/// every command from an empty environment: the launch sets the working
/// directory, the configured per-agent variables, the host variables named
/// in `inherit` and each declared slot's value, which `custody` (the host's
/// own, over a secret store the host already has) answers again at every
/// launch. No slot value comes from the caller or from the host's
/// environment, and a declared slot the custody has no value for refuses the
/// launch before a process exists. A session that declares none launches as
/// before.
///
/// Slot values are replaced in the command's output by exact text.
///
/// Built from `Default` and assigned: the struct is non-exhaustive, so a
/// later member is not a source break. It is not configuration: a job
/// manager holds it ([`super::JobManager::with_secret_slots`]), never a
/// [`ShellConfig`], and it is never serialized.
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct ShellSecretSlots {
    /// The slots the session's commands receive, by name.
    pub declared: BTreeSet<ShellSecretSlotName>,

    /// Host environment variables a launch that starts from an empty
    /// environment still takes from the host, by name (`PATH`, for one). A
    /// name the host does not set is left unset. Not read for a session that
    /// declares no slot, and never for a confined launch, which takes
    /// nothing from the host's environment.
    pub inherit: BTreeSet<String>,

    /// What reads the declared slots' values at each launch. The host
    /// installs it. Without it a session that declares slots launches
    /// nothing.
    pub custody: Option<Arc<dyn ShellSecretSlotCustody>>,
}

impl fmt::Debug for ShellSecretSlots {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShellSecretSlots")
            .field("declared", &self.declared)
            .field("inherit", &self.inherit)
            .field("custody", &self.custody.is_some())
            .finish()
    }
}

/// Configuration for the shell tool
///
/// Controls shell execution behavior including timeouts, working directory
/// restrictions, and which shell to use.
#[derive(Clone, Serialize, Deserialize)]
pub struct ShellConfig {
    /// Whether shell tool is enabled (default: false)
    pub enabled: bool,

    /// Default timeout in seconds (default: 30)
    pub default_timeout_secs: u64,

    /// Restrict working_dir to project root (default: true)
    pub restrict_to_project: bool,

    /// Shell executable name (default: "nu")
    pub shell: String,

    /// Explicit shell path (overrides detection)
    ///
    /// If set and the path exists, this will be used directly without
    /// falling back to PATH lookup or other detection methods.
    #[serde(default)]
    pub shell_path: Option<PathBuf>,

    /// Project root directory
    pub project_root: PathBuf,

    /// Legacy completed-job count setting (default: 100).
    ///
    /// Retained for configuration compatibility. The durable job runtime does
    /// not currently use this field as retention authority.
    #[serde(default = "default_max_completed_jobs")]
    pub max_completed_jobs: usize,

    /// Legacy completed-job TTL setting in seconds (default: 300).
    ///
    /// Retained for configuration compatibility. The durable job runtime does
    /// not currently expire records from this field.
    #[serde(default = "default_completed_job_ttl_secs")]
    pub completed_job_ttl_secs: u64,

    /// Maximum number of concurrent running processes of one session
    /// (default: 10). Set to 0 for unlimited.
    ///
    /// A foreground call over the limit is refused. A background job over it
    /// waits in the session's queue (see [`ShellJobLimits::max_queued_jobs`])
    /// and starts when a slot is free; where nothing may wait it is refused.
    #[serde(default = "default_max_concurrent_processes")]
    pub max_concurrent_processes: usize,

    /// Security mode: unrestricted, allow_list, deny_list
    #[serde(default)]
    pub security_mode: SecurityMode,

    /// Patterns for allow/deny lists (glob format)
    #[serde(default)]
    pub security_patterns: Vec<String>,

    /// Per-agent environment variables injected into shell subprocesses.
    /// Redacted from Debug output to avoid leaking secrets.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub env_vars: HashMap<String, String>,

    /// Host-owned launch requirements. Old trusted-host configuration remains
    /// readable; governed composition must explicitly install `Required`.
    #[serde(default)]
    pub confinement: ShellConfinement,

    /// Cap, in characters, on stdout returned to the model by foreground
    /// calls and background jobs (stderr gets half of it). Longer output
    /// keeps its head and tail around a marker naming the omitted lines.
    #[serde(default = "default_max_output_chars")]
    pub max_output_chars: usize,
}

/// The limits that a durable job runtime holds for the session's background
/// jobs: the bound of its queue, and the limits of its mob and of the realm
/// that the job store judges. They act only where a durable job runtime is
/// bound, since only there a background job exists and a store can judge a
/// limit, so they are set on that runtime
/// ([`DurableShellJobRuntime::with_job_limits`](super::DurableShellJobRuntime::with_job_limits)),
/// not on [`ShellConfig`]. The session's own limit is
/// [`ShellConfig::max_concurrent_processes`]. A host sets all four at once
/// with [`ShellHostLimits`].
///
/// Non-exhaustive: start from [`Default`] and assign.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ShellJobLimits {
    /// The most background jobs of one session that wait for a slot
    /// (default: 100). Set to 0 and nothing waits: a job that cannot start
    /// at once is refused. A job over the bound is refused and stores
    /// nothing. A waiting job stores its specification, up to 1 MiB of
    /// standard-input text, so the bound also bounds what a queue can hold.
    pub max_queued_jobs: usize,

    /// The most shell processes of one mob's members that run at once
    /// (default: 0, unlimited). The mob is read from the member address the
    /// host records on each job, never from a call's arguments.
    pub max_concurrent_processes_per_mob: usize,

    /// The most shell processes of the realm that run at once (default: 0,
    /// unlimited). Counted over the whole job store the host binds.
    pub max_concurrent_processes_per_realm: usize,
}

impl Default for ShellJobLimits {
    fn default() -> Self {
        Self {
            max_queued_jobs: DEFAULT_MAX_QUEUED_JOBS,
            max_concurrent_processes_per_mob: 0,
            max_concurrent_processes_per_realm: 0,
        }
    }
}

/// The limits a host sets on the shell processes of the sessions it serves:
/// the session's own limit and the three a durable job runtime holds.
///
/// They are facts of the host process, not of a realm's configuration
/// document: no document key states them, a child realm inherits none, and a
/// configuration read does not show them. A Rust host gives them to its
/// agent factory; the stock hosts read them once at launch from four
/// operational variables ([`Self::from_host_environment`]). Two host
/// processes that share one job store each judge by their own values, so
/// they are given the same ones.
///
/// Non-exhaustive: start from [`Default`] and assign.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ShellHostLimits {
    /// The most operations of one session that run at once (default: 10; 0
    /// is no limit). The factory writes it into each session's
    /// [`ShellConfig::max_concurrent_processes`], where a job manager reads
    /// it.
    pub max_concurrent_processes: usize,

    /// What each session's durable job runtime holds.
    pub jobs: ShellJobLimits,
}

impl Default for ShellHostLimits {
    fn default() -> Self {
        Self {
            max_concurrent_processes: default_max_concurrent_processes(),
            jobs: ShellJobLimits::default(),
        }
    }
}

impl ShellHostLimits {
    /// The variable of [`Self::max_concurrent_processes`].
    pub const MAX_CONCURRENT_PROCESSES_VARIABLE: &'static str =
        "RKAT_SHELL_MAX_CONCURRENT_PROCESSES";
    /// The variable of [`ShellJobLimits::max_queued_jobs`].
    pub const MAX_QUEUED_JOBS_VARIABLE: &'static str = "RKAT_SHELL_MAX_QUEUED_JOBS";
    /// The variable of [`ShellJobLimits::max_concurrent_processes_per_mob`].
    pub const MAX_CONCURRENT_PROCESSES_PER_MOB_VARIABLE: &'static str =
        "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB";
    /// The variable of
    /// [`ShellJobLimits::max_concurrent_processes_per_realm`].
    pub const MAX_CONCURRENT_PROCESSES_PER_REALM_VARIABLE: &'static str =
        "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM";
    /// The most a variable may state.
    pub const MAX_VARIABLE_VALUE: u64 = 1_000_000;

    /// The limits four operational variables state, each read through
    /// `read`. A variable that is not set leaves its default: 10, 100, no
    /// mob limit, no realm limit.
    ///
    /// # Errors
    ///
    /// A variable that is set to anything but a whole number from 0 to
    /// [`Self::MAX_VARIABLE_VALUE`] is refused by name. It is never ignored
    /// and never replaced by the default: a host that cannot read a limit
    /// its operator set does not start.
    pub fn from_variables(
        read: impl Fn(&str) -> Option<OsString>,
    ) -> Result<Self, ShellLimitVariableRefusal> {
        let mut limits = Self::default();
        if let Some(value) = limit_variable(&read, Self::MAX_CONCURRENT_PROCESSES_VARIABLE)? {
            limits.max_concurrent_processes = value;
        }
        if let Some(value) = limit_variable(&read, Self::MAX_QUEUED_JOBS_VARIABLE)? {
            limits.jobs.max_queued_jobs = value;
        }
        if let Some(value) = limit_variable(&read, Self::MAX_CONCURRENT_PROCESSES_PER_MOB_VARIABLE)?
        {
            limits.jobs.max_concurrent_processes_per_mob = value;
        }
        if let Some(value) =
            limit_variable(&read, Self::MAX_CONCURRENT_PROCESSES_PER_REALM_VARIABLE)?
        {
            limits.jobs.max_concurrent_processes_per_realm = value;
        }
        Ok(limits)
    }

    /// [`Self::from_variables`] over this process's environment: what a
    /// stock host reads once at launch.
    ///
    /// # Errors
    ///
    /// As [`Self::from_variables`].
    pub fn from_host_environment() -> Result<Self, ShellLimitVariableRefusal> {
        Self::from_variables(|variable| std::env::var_os(variable))
    }
}

/// One line that states the limits in force, by the variable that sets each:
/// what a host writes to its log when it starts.
impl fmt::Display for ShellHostLimits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "shell limits in force for this host process: {}={} {}={} {}={} {}={} (0: no limit; \
             for the queue, nothing waits)",
            Self::MAX_CONCURRENT_PROCESSES_VARIABLE,
            self.max_concurrent_processes,
            Self::MAX_QUEUED_JOBS_VARIABLE,
            self.jobs.max_queued_jobs,
            Self::MAX_CONCURRENT_PROCESSES_PER_MOB_VARIABLE,
            self.jobs.max_concurrent_processes_per_mob,
            Self::MAX_CONCURRENT_PROCESSES_PER_REALM_VARIABLE,
            self.jobs.max_concurrent_processes_per_realm,
        )
    }
}

/// The value of one limit variable, `None` when it is not set.
fn limit_variable(
    read: &impl Fn(&str) -> Option<OsString>,
    variable: &'static str,
) -> Result<Option<usize>, ShellLimitVariableRefusal> {
    let Some(raw) = read(variable) else {
        return Ok(None);
    };
    let refuse = |reason| ShellLimitVariableRefusal {
        variable,
        value: raw.to_string_lossy().into_owned(),
        reason,
    };
    let stated = raw
        .to_str()
        .and_then(|text| text.parse::<u64>().ok())
        .ok_or_else(|| refuse(ShellLimitVariableRefusalReason::NotAWholeNumber))?;
    if stated > ShellHostLimits::MAX_VARIABLE_VALUE {
        return Err(refuse(ShellLimitVariableRefusalReason::AboveTheMost));
    }
    usize::try_from(stated)
        .map(Some)
        .map_err(|_| refuse(ShellLimitVariableRefusalReason::AboveTheMost))
}

/// Why a limit variable was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShellLimitVariableRefusalReason {
    /// The value is not a whole number of 0 or more: empty, with a minus
    /// sign, with a unit or a space, or not text at all. (A leading plus
    /// sign is read as the number.)
    NotAWholeNumber,
    /// The value is above [`ShellHostLimits::MAX_VARIABLE_VALUE`].
    AboveTheMost,
}

/// A limit variable that is set to a value the host cannot take. The host
/// that read it does not start.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ShellLimitVariableRefusal {
    /// The variable.
    pub variable: &'static str,
    /// What it is set to, as text.
    pub value: String,
    /// Why that is refused.
    pub reason: ShellLimitVariableRefusalReason,
}

impl fmt::Display for ShellLimitVariableRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = match self.reason {
            ShellLimitVariableRefusalReason::NotAWholeNumber => "that is not a whole number",
            ShellLimitVariableRefusalReason::AboveTheMost => "that is above the most it may be",
        };
        write!(
            f,
            "{} is set to {:?}: {reason}. It takes a whole number from 0 to {} (0: no limit; for \
             {}, nothing waits). Unset it for the default. The host does not start with a limit \
             it cannot read.",
            self.variable,
            self.value,
            ShellHostLimits::MAX_VARIABLE_VALUE,
            ShellHostLimits::MAX_QUEUED_JOBS_VARIABLE,
        )
    }
}

impl std::error::Error for ShellLimitVariableRefusal {}

impl fmt::Debug for ShellConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShellConfig")
            .field("enabled", &self.enabled)
            .field("default_timeout_secs", &self.default_timeout_secs)
            .field("restrict_to_project", &self.restrict_to_project)
            .field("shell", &self.shell)
            .field("shell_path", &self.shell_path)
            .field("project_root", &self.project_root)
            .field("max_completed_jobs", &self.max_completed_jobs)
            .field("completed_job_ttl_secs", &self.completed_job_ttl_secs)
            .field("max_concurrent_processes", &self.max_concurrent_processes)
            .field("security_mode", &self.security_mode)
            .field("security_patterns", &self.security_patterns)
            .field("confinement", &self.confinement)
            .field("env_vars", &format_args!("<{} vars>", self.env_vars.len()))
            .field("max_output_chars", &self.max_output_chars)
            .finish()
    }
}

fn default_max_completed_jobs() -> usize {
    100
}

fn default_max_output_chars() -> usize {
    meerkat_core::config::DEFAULT_SHELL_MAX_OUTPUT_CHARS
}

fn default_completed_job_ttl_secs() -> u64 {
    300 // 5 minutes
}

fn default_max_concurrent_processes() -> usize {
    10
}

/// The most background jobs of one session that wait for a slot, where a
/// host states no other bound.
const DEFAULT_MAX_QUEUED_JOBS: usize = 100;

impl Default for ShellConfig {
    fn default() -> Self {
        let defaults = ShellDefaults::default();
        Self {
            enabled: false,
            // Read the default timeout from the single typed owner
            // (`ToolTimeoutPolicy`) so the shell tool and the dispatcher
            // enforcement seam cannot diverge on the default value.
            default_timeout_secs: crate::timeout::ToolTimeoutPolicy::default()
                .default_timeout_secs(),
            restrict_to_project: true,
            shell: defaults.program,
            shell_path: None,
            project_root: PathBuf::new(),
            max_completed_jobs: default_max_completed_jobs(),
            completed_job_ttl_secs: default_completed_job_ttl_secs(),
            max_concurrent_processes: default_max_concurrent_processes(),
            security_mode: defaults.security_mode,
            security_patterns: defaults.security_patterns,
            env_vars: HashMap::new(),
            confinement: ShellConfinement::TrustedHost,
            max_output_chars: defaults.max_output_chars,
        }
    }
}

impl ShellConfig {
    /// Returns a compiled security engine based on the current configuration.
    pub fn security_engine(&self) -> Result<SecurityEngine, ShellError> {
        SecurityEngine::new(self.security_mode, &self.security_patterns)
    }

    fn fallback_shell_candidates_in(&self, shell_env: Option<&str>) -> Vec<String> {
        if self.shell != "nu" {
            return Vec::new();
        }

        let mut candidates = Vec::new();

        if let Some(shell_env) = shell_env {
            let trimmed = shell_env.trim();
            if !trimmed.is_empty() && trimmed != self.shell {
                candidates.push(trimmed.to_string());
            }
        }

        for candidate in ["bash", "zsh", "sh"] {
            if candidate != self.shell && !candidates.iter().any(|c| c == candidate) {
                candidates.push(candidate.to_string());
            }
        }

        candidates
    }
    fn resolve_working_dir_candidate(&self, dir: &Path) -> PathBuf {
        if dir.is_absolute() {
            dir.to_path_buf()
        } else {
            self.project_root.join(dir)
        }
    }

    /// Create a new ShellConfig with the given project root
    ///
    /// All other fields use default values.
    pub fn with_project_root(path: PathBuf) -> Self {
        Self {
            enabled: true,
            project_root: path,
            ..Default::default()
        }
    }

    /// Project the config-layer shell vocabulary into a tool config.
    ///
    /// This is the single seam through which a loaded `[shell]` section
    /// (program, timeout, security mode, security patterns, output cap)
    /// reaches the shell tool; [`ShellConfig::default`] only sees the
    /// embedded template defaults. The limits on running and waiting shell
    /// processes are no part of the section: a host sets them
    /// ([`ShellHostLimits`]). The default command timeout is read through
    /// `ToolTimeoutPolicy`, its one owner, never copied from `timeout_secs`
    /// directly.
    pub fn from_defaults(defaults: &ShellDefaults, project_root: PathBuf) -> Self {
        Self {
            enabled: true,
            default_timeout_secs: crate::timeout::ToolTimeoutPolicy::from_shell_defaults(defaults)
                .default_timeout_secs(),
            shell: defaults.program.clone(),
            security_mode: defaults.security_mode,
            security_patterns: defaults.security_patterns.clone(),
            max_output_chars: defaults.max_output_chars,
            project_root,
            ..Default::default()
        }
    }

    /// Check if a command is allowed by the security policy.
    ///
    /// Returns `Ok(CommandInvocation)` if the command is allowed, or `Err(ShellError::BlockedCommand)`
    /// if it violates the policy.
    pub fn check_allowlist(
        &self,
        command: &str,
    ) -> Result<super::security::CommandInvocation, ShellError> {
        let engine = self.security_engine()?;
        let invocation = super::security::CommandInvocation::parse(command)?;
        engine.check_invocation(&invocation)?;
        Ok(invocation)
    }

    /// Validate and resolve a working directory
    ///
    /// If `dir` is relative, it is joined with `project_root`.
    /// If `restrict_to_project` is true, verifies the resolved path is within project_root.
    ///
    /// # Errors
    ///
    /// - [`ShellError::WorkingDirNotFound`] if the path does not exist
    /// - [`ShellError::WorkingDirEscape`] if the path escapes project root (when restricted)
    pub fn validate_working_dir(&self, dir: &Path) -> Result<PathBuf, ShellError> {
        // Resolve the path: if relative, join with project_root
        let resolved = self.resolve_working_dir_candidate(dir);

        // Canonicalize to resolve symlinks and .. components
        let canonical = resolved
            .canonicalize()
            .map_err(|_| ShellError::WorkingDirNotFound(resolved.display().to_string()))?;

        // Check if path is within project root when restricted.
        // If project_root is empty, fall back to cwd for the restriction check.
        if self.restrict_to_project {
            let effective_root = if self.project_root.as_os_str().is_empty() {
                std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
            } else {
                self.project_root.clone()
            };
            let canonical_root = effective_root.canonicalize().map_err(|_| {
                ShellError::WorkingDirNotFound(effective_root.display().to_string())
            })?;

            if !canonical.starts_with(&canonical_root) {
                return Err(ShellError::WorkingDirEscape(dir.display().to_string()));
            }
        }

        Ok(canonical)
    }

    /// Async variant of [`ShellConfig::validate_working_dir`] that avoids blocking the tokio
    /// executor by using async filesystem operations.
    pub async fn validate_working_dir_async(&self, dir: &Path) -> Result<PathBuf, ShellError> {
        let resolved = self.resolve_working_dir_candidate(dir);

        let canonical = tokio::fs::canonicalize(&resolved)
            .await
            .map_err(|_| ShellError::WorkingDirNotFound(resolved.display().to_string()))?;

        if self.restrict_to_project {
            let canonical_root =
                tokio::fs::canonicalize(&self.project_root)
                    .await
                    .map_err(|_| {
                        ShellError::WorkingDirNotFound(self.project_root.display().to_string())
                    })?;

            if !canonical.starts_with(&canonical_root) {
                return Err(ShellError::WorkingDirEscape(dir.display().to_string()));
            }
        }

        Ok(canonical)
    }

    /// Resolve the default working root used when a shell call omits
    /// `working_dir`.
    pub async fn default_working_dir_async(&self) -> Result<PathBuf, ShellError> {
        let root = if self.project_root.as_os_str().is_empty() {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        } else {
            self.project_root.clone()
        };

        tokio::fs::canonicalize(&root)
            .await
            .map_err(|_| ShellError::WorkingDirNotFound(root.display().to_string()))
    }

    /// Build observable execution-placement metadata for an already resolved
    /// shell working root.
    ///
    /// This does not make placement authoritative. It records the mechanics
    /// established by shell validation so downstream surfaces do not have to
    /// infer execution context from transcript text.
    pub async fn execution_placement_for_working_dir_async(
        &self,
        working_root: &Path,
    ) -> Result<ExecutionPlacement, ShellError> {
        let mut allowed_roots = Vec::new();
        if self.restrict_to_project {
            allowed_roots.push(self.default_working_dir_async().await?);
        }

        ExecutionPlacement::new(
            None::<String>,
            Some(working_root.to_path_buf()),
            allowed_roots,
            None::<String>,
        )
        .map_err(|error| ShellError::InvalidPlacement(error.to_string()))
    }

    /// Resolve the shell executable path using config and environment (sync).
    ///
    /// Uses the explicit `shell_path` if present, then PATH lookup.
    pub fn resolve_shell_path(&self) -> Result<PathBuf, ShellError> {
        let path_list = std::env::var_os("PATH");
        self.resolve_shell_path_with_fallbacks_in(&[], path_list.as_deref())
    }

    pub(crate) fn resolve_shell_path_auto(&self) -> Result<PathBuf, ShellError> {
        let shell_env = std::env::var("SHELL").ok();
        let path_list = std::env::var_os("PATH");
        self.resolve_shell_path_auto_in(path_list.as_deref(), shell_env.as_deref())
    }

    pub(crate) fn resolve_shell_path_auto_in(
        &self,
        path_list: Option<&OsStr>,
        shell_env: Option<&str>,
    ) -> Result<PathBuf, ShellError> {
        if self.shell != "nu" {
            return self.resolve_shell_path_with_fallbacks_in(&[], path_list);
        }

        match self.resolve_shell_path_with_fallbacks_in(&[], path_list) {
            Ok(path) => Ok(path),
            Err(err @ ShellError::ShellNotInstalled(_)) => {
                let fallbacks = self.fallback_shell_candidates_in(shell_env);
                if fallbacks.is_empty() {
                    return Err(err);
                }
                let fallback_refs: Vec<&str> = fallbacks.iter().map(String::as_str).collect();
                self.resolve_shell_path_with_fallbacks_in(&fallback_refs, path_list)
            }
            Err(other) => Err(other),
        }
    }

    pub(crate) fn resolve_shell_path_with_fallbacks_in(
        &self,
        fallbacks: &[&str],
        path_list: Option<&OsStr>,
    ) -> Result<PathBuf, ShellError> {
        let mut tried = Vec::new();
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));

        let try_candidate = |candidate: &str, tried: &mut Vec<String>| -> Option<PathBuf> {
            if candidate.is_empty() {
                return None;
            }

            let path = PathBuf::from(candidate);
            if path.is_absolute() {
                if path.exists() {
                    return Some(path);
                }
            } else if let Ok(found) = which::which_in(candidate, path_list, &cwd) {
                return Some(found);
            }

            if !tried.iter().any(|entry| entry == candidate) {
                tried.push(candidate.to_string());
            }
            None
        };

        // 1. Try explicit shell_path from config if set
        if let Some(ref path) = self.shell_path {
            if path.exists() {
                return Ok(path.clone());
            }
            tried.push(path.display().to_string());
        }

        // 2. Try configured shell name via which
        if let Ok(path) = which::which_in(&self.shell, path_list, &cwd) {
            return Ok(path);
        }
        if !tried.iter().any(|entry| entry == &self.shell) {
            tried.push(self.shell.clone());
        }

        // 3. Try configured fallbacks (if any)
        for shell in fallbacks {
            if let Some(path) = try_candidate(shell, &mut tried) {
                return Ok(path);
            }
        }

        let details = if tried.is_empty() {
            self.shell.clone()
        } else {
            format!("{} (tried: {})", self.shell, tried.join(", "))
        };
        Err(ShellError::ShellNotInstalled(details))
    }

    /// Async variant of [`ShellConfig::resolve_shell_path`] that avoids blocking
    /// the tokio executor by running in a blocking task.
    pub async fn resolve_shell_path_async(&self) -> Result<PathBuf, ShellError> {
        let config = self.clone();
        tokio::task::spawn_blocking(move || config.resolve_shell_path())
            .await
            .map_err(|err| {
                ShellError::Io(std::io::Error::other(format!(
                    "Shell path resolution task failed: {err}"
                )))
            })?
    }

    pub async fn resolve_shell_path_auto_async(&self) -> Result<PathBuf, ShellError> {
        let config = self.clone();
        tokio::task::spawn_blocking(move || config.resolve_shell_path_auto())
            .await
            .map_err(|err| {
                ShellError::Io(std::io::Error::other(format!(
                    "Shell path resolution task failed: {err}"
                )))
            })?
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::builtin::BuiltinToolError;
    use meerkat_core::confinement::ConfinementRefusal;
    use tempfile::TempDir;

    #[test]
    fn shell_error_projects_all_direct_confinement_causes_exactly() {
        for refusal in [
            ConfinementRefusal::InvalidRequirement,
            ConfinementRefusal::InvalidLaunch,
            ConfinementRefusal::UnsupportedRequirement,
            ConfinementRefusal::BackendUnavailable,
            ConfinementRefusal::PreparationFailed,
        ] {
            let error = ShellError::Io(std::io::Error::other(refusal));
            assert!(matches!(
                BuiltinToolError::from(error),
                BuiltinToolError::ConfinementRefused { refusal: actual } if actual == refusal
            ));
            assert!(matches!(
                BuiltinToolError::from(refusal),
                BuiltinToolError::ConfinementRefused { refusal: actual } if actual == refusal
            ));
        }
    }

    #[test]
    fn shell_error_does_not_interpret_io_messages_as_confinement_causes() {
        for refusal in [
            ConfinementRefusal::InvalidRequirement,
            ConfinementRefusal::InvalidLaunch,
            ConfinementRefusal::UnsupportedRequirement,
            ConfinementRefusal::BackendUnavailable,
            ConfinementRefusal::PreparationFailed,
        ] {
            let error = ShellError::Io(std::io::Error::other(refusal.to_string()));
            let expected = error.to_string();
            assert!(matches!(
                BuiltinToolError::from(error),
                BuiltinToolError::ExecutionFailed(message) if message == expected
            ));
        }
    }

    #[test]
    fn shell_error_keeps_ordinary_io_and_custody_failures_in_existing_class() {
        let errors = [
            ShellError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "ordinary permission failure",
            )),
            ShellError::Io(std::io::Error::other(
                super::super::ProcessCustodyError::Io {
                    context: "record process custody",
                    source: std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "custody denied",
                    ),
                },
            )),
            ShellError::Io(std::io::Error::other(
                super::super::ProcessCustodyError::InvalidScope("invalid scope".into()),
            )),
            ShellError::BlockedCommand("blocked command".into()),
            ShellError::JobNotFound("missing job".into()),
        ];
        for error in errors {
            let expected = error.to_string();
            assert!(matches!(
                BuiltinToolError::from(error),
                BuiltinToolError::ExecutionFailed(message) if message == expected
            ));
        }
    }

    #[test]
    fn shell_error_only_projects_the_direct_io_payload() {
        let errors = [
            ShellError::Io(std::io::Error::other(std::io::Error::other(
                ConfinementRefusal::InvalidLaunch,
            ))),
            ShellError::Io(std::io::Error::other(
                super::super::ProcessCustodyError::Io {
                    context: "record process custody",
                    source: std::io::Error::other(ConfinementRefusal::PreparationFailed),
                },
            )),
        ];
        for error in errors {
            let expected = error.to_string();
            assert!(matches!(
                BuiltinToolError::from(error),
                BuiltinToolError::ExecutionFailed(message) if message == expected
            ));
        }
    }

    // ==================== ShellConfig Struct Test ====================

    #[test]
    fn test_shell_config_struct() {
        // Test that ShellConfig can be constructed with all fields
        let config = ShellConfig {
            enabled: true,
            default_timeout_secs: 60,
            restrict_to_project: false,
            shell: "bash".to_string(),
            shell_path: Some(PathBuf::from("/usr/bin/bash")),
            project_root: PathBuf::from("/home/user/project"),
            max_completed_jobs: 50,
            completed_job_ttl_secs: 600,
            max_concurrent_processes: 5,
            security_mode: SecurityMode::AllowList,
            security_patterns: vec!["echo".to_string(), "cat".to_string()],
            env_vars: HashMap::new(),
            confinement: ShellConfinement::TrustedHost,
            max_output_chars: 40_000,
        };

        assert!(config.enabled);
        assert_eq!(config.default_timeout_secs, 60);
        assert!(!config.restrict_to_project);
        assert_eq!(config.shell, "bash");
        assert_eq!(config.shell_path, Some(PathBuf::from("/usr/bin/bash")));
        assert_eq!(config.project_root, PathBuf::from("/home/user/project"));
        assert_eq!(config.max_completed_jobs, 50);
        assert_eq!(config.completed_job_ttl_secs, 600);
        assert_eq!(config.max_concurrent_processes, 5);
        assert_eq!(
            config.security_patterns,
            vec!["echo".to_string(), "cat".to_string()]
        );
    }

    // ==================== Host limit variables ====================

    /// The four variables as a lookup, for a row's own environment.
    fn variables(set: &[(&'static str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let set: Vec<(&'static str, OsString)> = set
            .iter()
            .map(|(variable, value)| (*variable, OsString::from(value)))
            .collect();
        move |variable| {
            set.iter()
                .find(|(name, _)| *name == variable)
                .map(|(_, value)| value.clone())
        }
    }

    /// With no variable set a host's limits are the ones the released build
    /// had (10 operations of one session at once, no mob limit, no realm
    /// limit) and the queue's own default bound of 100.
    #[test]
    fn unset_limit_variables_leave_the_defaults() {
        let limits = ShellHostLimits::from_variables(variables(&[])).expect("nothing is set");
        assert_eq!(limits, ShellHostLimits::default());
        assert_eq!(
            (
                limits.max_concurrent_processes,
                limits.jobs.max_queued_jobs,
                limits.jobs.max_concurrent_processes_per_mob,
                limits.jobs.max_concurrent_processes_per_realm,
            ),
            (10, 100, 0, 0)
        );
        assert_eq!(
            ShellConfig::default().max_concurrent_processes,
            limits.max_concurrent_processes,
            "the session's default is the shell configuration's own"
        );
    }

    /// Each variable sets its own limit and no other; 0 is taken as stated.
    #[test]
    fn each_limit_variable_sets_its_own_limit() {
        let limits = ShellHostLimits::from_variables(variables(&[
            ("RKAT_SHELL_MAX_CONCURRENT_PROCESSES", "3"),
            ("RKAT_SHELL_MAX_QUEUED_JOBS", "0"),
            ("RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB", "5"),
            ("RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM", "1000000"),
        ]))
        .expect("four whole numbers");
        assert_eq!(
            (
                limits.max_concurrent_processes,
                limits.jobs.max_queued_jobs,
                limits.jobs.max_concurrent_processes_per_mob,
                limits.jobs.max_concurrent_processes_per_realm,
            ),
            (3, 0, 5, 1_000_000)
        );
        let only_mob = ShellHostLimits::from_variables(variables(&[(
            "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB",
            "2",
        )]))
        .expect("one whole number");
        let mut expected = ShellHostLimits::default();
        expected.jobs.max_concurrent_processes_per_mob = 2;
        assert_eq!(only_mob, expected);
        assert_eq!(
            limits.to_string(),
            "shell limits in force for this host process: \
             RKAT_SHELL_MAX_CONCURRENT_PROCESSES=3 RKAT_SHELL_MAX_QUEUED_JOBS=0 \
             RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB=5 \
             RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM=1000000 (0: no limit; for the \
             queue, nothing waits)"
        );
    }

    /// A variable that is set to something the host cannot take is refused
    /// by name with what it holds. It is never read as unset and never as
    /// the default.
    #[test]
    fn a_limit_variable_that_cannot_be_read_is_refused_by_name() {
        for value in ["", " 5", "5 ", "-1", "ten", "1.5", "5k", "0x10"] {
            let refusal = ShellHostLimits::from_variables(variables(&[(
                "RKAT_SHELL_MAX_QUEUED_JOBS",
                value,
            )]))
            .expect_err("no whole number");
            assert_eq!(
                (refusal.variable, refusal.value.as_str(), refusal.reason),
                (
                    "RKAT_SHELL_MAX_QUEUED_JOBS",
                    value,
                    ShellLimitVariableRefusalReason::NotAWholeNumber
                ),
                "{value:?}"
            );
        }
        for value in ["1000001", "18446744073709551615"] {
            let refusal = ShellHostLimits::from_variables(variables(&[(
                "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM",
                value,
            )]))
            .expect_err("above the most");
            assert_eq!(
                (refusal.variable, refusal.reason),
                (
                    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM",
                    ShellLimitVariableRefusalReason::AboveTheMost
                ),
                "{value:?}"
            );
        }
        // A number no integer holds is no whole number the host can take.
        let refusal = ShellHostLimits::from_variables(variables(&[(
            "RKAT_SHELL_MAX_CONCURRENT_PROCESSES",
            "99999999999999999999999",
        )]))
        .expect_err("too long for an integer");
        assert_eq!(
            refusal.to_string(),
            "RKAT_SHELL_MAX_CONCURRENT_PROCESSES is set to \"99999999999999999999999\": that \
             is not a whole number. It takes a whole number from 0 to 1000000 (0: no limit; \
             for RKAT_SHELL_MAX_QUEUED_JOBS, nothing waits). Unset it for the default. The \
             host does not start with a limit it cannot read."
        );
        // One refused variable refuses the whole read, the valid ones too.
        assert!(
            ShellHostLimits::from_variables(variables(&[
                ("RKAT_SHELL_MAX_CONCURRENT_PROCESSES", "3"),
                ("RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB", "many"),
            ]))
            .is_err()
        );
    }

    /// A value that is not text is refused, not skipped.
    #[cfg(unix)]
    #[test]
    fn a_limit_variable_that_is_not_text_is_refused() {
        use std::os::unix::ffi::OsStringExt;
        let refusal = ShellHostLimits::from_variables(|variable| {
            (variable == "RKAT_SHELL_MAX_QUEUED_JOBS").then(|| OsString::from_vec(vec![0x35, 0xff]))
        })
        .expect_err("bytes that are no text");
        assert_eq!(
            (refusal.variable, refusal.reason),
            (
                "RKAT_SHELL_MAX_QUEUED_JOBS",
                ShellLimitVariableRefusalReason::NotAWholeNumber
            )
        );
    }

    // ==================== from_defaults Projection Test ====================

    #[test]
    fn from_defaults_projects_config_shell_vocabulary() {
        let mut defaults = ShellDefaults {
            program: "sh".to_string(),
            timeout_secs: 999,
            security_mode: SecurityMode::AllowList,
            security_patterns: vec!["echo *".to_string()],
            max_output_chars: 1234,
        };

        let config = ShellConfig::from_defaults(&defaults, PathBuf::from("/tmp/project"));
        assert_eq!(
            config.max_output_chars, 1234,
            "output cap must be projected"
        );
        assert_eq!(
            config.max_concurrent_processes, 10,
            "the section states no limit on running processes: a host sets it"
        );

        assert!(config.enabled, "from_defaults must enable the shell tool");
        assert_eq!(config.shell, "sh", "configured program must be projected");
        assert_eq!(
            config.security_mode,
            SecurityMode::AllowList,
            "configured security mode must be projected"
        );
        assert_eq!(
            config.security_patterns,
            vec!["echo *".to_string()],
            "configured security patterns must be projected"
        );
        assert_eq!(config.project_root, PathBuf::from("/tmp/project"));
        assert_eq!(
            config.default_timeout_secs, 999,
            "configured timeout must reach the shell tool"
        );

        // A zero timeout would refuse every call that does not request one;
        // it keeps the template default.
        defaults.timeout_secs = 0;
        let config = ShellConfig::from_defaults(&defaults, PathBuf::from("/tmp/project"));
        assert_eq!(
            config.default_timeout_secs,
            ShellDefaults::default().timeout_secs,
            "a zero timeout keeps the template default"
        );
    }

    // ==================== Default Test ====================

    #[test]
    fn test_shell_config_defaults() {
        let config = ShellConfig::default();

        // Verify spec defaults
        assert!(!config.enabled, "enabled should default to false");
        assert_eq!(
            config.default_timeout_secs, 30,
            "default_timeout_secs should be 30"
        );
        assert!(
            config.restrict_to_project,
            "restrict_to_project should default to true"
        );
        assert_eq!(config.shell, "nu", "shell should default to 'nu'");
        assert_eq!(
            config.project_root,
            PathBuf::new(),
            "project_root should default to empty PathBuf"
        );
        assert_eq!(
            config.max_completed_jobs, 100,
            "max_completed_jobs should default to 100"
        );
        assert_eq!(
            config.completed_job_ttl_secs, 300,
            "completed_job_ttl_secs should default to 300"
        );
        assert_eq!(
            config.max_concurrent_processes, 10,
            "max_concurrent_processes should default to 10"
        );
        assert_eq!(config.security_mode, SecurityMode::Unrestricted);
        assert!(
            config.security_patterns.is_empty(),
            "security_patterns should default to empty"
        );
    }

    // ==================== Serde Roundtrip Test ====================

    #[test]
    fn test_shell_config_serde_roundtrip() {
        let config = ShellConfig {
            enabled: true,
            default_timeout_secs: 120,
            restrict_to_project: false,
            shell: "bash".to_string(),
            shell_path: Some(PathBuf::from("/usr/bin/bash")),
            project_root: PathBuf::from("/tmp/test"),
            max_completed_jobs: 200,
            completed_job_ttl_secs: 600,
            max_concurrent_processes: 15,
            security_mode: SecurityMode::AllowList,
            security_patterns: vec!["ls".to_string(), "cat".to_string()],
            env_vars: HashMap::new(),
            confinement: ShellConfinement::TrustedHost,
            max_output_chars: 40_000,
        };

        // Serialize to JSON
        let json = serde_json::to_string(&config).unwrap();

        // Verify JSON contains expected fields
        assert!(json.contains("\"enabled\":true"));
        assert!(json.contains("\"default_timeout_secs\":120"));
        assert!(json.contains("\"restrict_to_project\":false"));
        assert!(json.contains("\"shell\":\"bash\""));
        assert!(json.contains("\"shell_path\":\"/usr/bin/bash\""));
        assert!(json.contains("\"project_root\":\"/tmp/test\""));
        assert!(json.contains("\"max_concurrent_processes\":15"));
        assert!(json.contains("\"security_mode\":\"allow_list\""));
        assert!(json.contains("\"security_patterns\":[\"ls\",\"cat\"]"));

        // Deserialize back
        let parsed: ShellConfig = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.enabled, config.enabled);
        assert_eq!(parsed.default_timeout_secs, config.default_timeout_secs);
        assert_eq!(parsed.restrict_to_project, config.restrict_to_project);
        assert_eq!(parsed.shell, config.shell);
        assert_eq!(parsed.shell_path, config.shell_path);
        assert_eq!(parsed.project_root, config.project_root);
        assert_eq!(parsed.max_completed_jobs, config.max_completed_jobs);
        assert_eq!(parsed.completed_job_ttl_secs, config.completed_job_ttl_secs);
        assert_eq!(
            parsed.max_concurrent_processes,
            config.max_concurrent_processes
        );
        assert_eq!(parsed.security_mode, config.security_mode);
        assert_eq!(parsed.security_patterns, config.security_patterns);
    }

    #[test]
    fn test_shell_config_serde_defaults_roundtrip() {
        let config = ShellConfig::default();

        let json = serde_json::to_string(&config).unwrap();
        let parsed: ShellConfig = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.enabled, config.enabled);
        assert_eq!(parsed.default_timeout_secs, config.default_timeout_secs);
        assert_eq!(parsed.restrict_to_project, config.restrict_to_project);
        assert_eq!(parsed.shell, config.shell);
        assert_eq!(parsed.shell_path, config.shell_path);
        assert_eq!(parsed.project_root, config.project_root);
        assert_eq!(
            parsed.max_concurrent_processes,
            config.max_concurrent_processes
        );
        assert_eq!(parsed.security_mode, config.security_mode);
        assert_eq!(parsed.security_patterns, config.security_patterns);
    }

    // ==================== with_project_root Test ====================

    #[test]
    fn test_shell_config_with_project_root() {
        let path = PathBuf::from("/home/user/my-project");
        let config = ShellConfig::with_project_root(path.clone());

        // project_root should be set
        assert_eq!(config.project_root, path);

        // enabled should be true (intent of with_project_root is to create usable config)
        assert!(config.enabled);

        // Other fields should have defaults
        assert_eq!(config.default_timeout_secs, 30);
        assert!(config.restrict_to_project);
        assert_eq!(config.shell, "nu");
    }

    // ==================== validate_working_dir Tests ====================

    #[test]
    fn test_shell_config_validate_working_dir() {
        let temp_dir = TempDir::new().unwrap();
        let project_root = temp_dir.path().to_path_buf();

        // Create a subdirectory
        let subdir = project_root.join("src");
        std::fs::create_dir(&subdir).unwrap();

        let config = ShellConfig::with_project_root(project_root.clone());

        // Test absolute path within project
        let result = config.validate_working_dir(&subdir);
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), subdir.canonicalize().unwrap());

        // Test relative path
        let result = config.validate_working_dir(Path::new("src"));
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), subdir.canonicalize().unwrap());

        // Test project root itself
        let result = config.validate_working_dir(&project_root);
        assert!(result.is_ok());
    }

    #[test]
    fn test_shell_config_rejects_escape() {
        let temp_dir = TempDir::new().unwrap();
        let project_root = temp_dir.path().to_path_buf();

        let config = ShellConfig::with_project_root(project_root);

        // Test escape with ..
        let result = config.validate_working_dir(Path::new("../"));
        assert!(matches!(result, Err(ShellError::WorkingDirEscape(_))));

        // Test absolute path outside project
        let result = config.validate_working_dir(Path::new("/tmp"));
        assert!(matches!(result, Err(ShellError::WorkingDirEscape(_))));
    }

    #[test]
    fn test_shell_config_validate_nonexistent_dir() {
        let temp_dir = TempDir::new().unwrap();
        let project_root = temp_dir.path().to_path_buf();

        let config = ShellConfig::with_project_root(project_root);

        // Test nonexistent directory
        let result = config.validate_working_dir(Path::new("nonexistent"));
        assert!(matches!(result, Err(ShellError::WorkingDirNotFound(_))));
    }

    #[test]
    fn test_shell_config_validate_unrestricted() {
        let temp_dir = TempDir::new().unwrap();
        let project_root = temp_dir.path().to_path_buf();

        let mut config = ShellConfig::with_project_root(project_root);
        config.restrict_to_project = false;

        // When unrestricted, /tmp should be allowed
        let result = config.validate_working_dir(Path::new("/tmp"));
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_shell_config_execution_placement_records_bounded_root() {
        let temp_dir = TempDir::new().unwrap();
        let project_root = temp_dir.path().to_path_buf();
        let subdir = project_root.join("src");
        tokio::fs::create_dir(&subdir).await.unwrap();

        let config = ShellConfig::with_project_root(project_root.clone());
        let working_root = config
            .validate_working_dir_async(Path::new("src"))
            .await
            .unwrap();
        let placement = config
            .execution_placement_for_working_dir_async(&working_root)
            .await
            .unwrap();

        assert_eq!(
            placement.working_root.as_deref(),
            Some(working_root.as_path())
        );
        assert_eq!(
            placement.allowed_roots,
            vec![project_root.canonicalize().unwrap()]
        );
        assert_eq!(placement.identity().host_id, None);
        assert_eq!(placement.identity().worktree_id, None);
    }

    #[tokio::test]
    async fn test_shell_config_execution_placement_rejects_spoofed_relative_root() {
        let temp_dir = TempDir::new().unwrap();
        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        let result = config
            .execution_placement_for_working_dir_async(Path::new("relative"))
            .await;

        assert!(matches!(result, Err(ShellError::InvalidPlacement(_))));
    }

    #[tokio::test]
    async fn test_shell_config_unrestricted_placement_does_not_spoof_project_bound() {
        let temp_dir = TempDir::new().unwrap();
        let project_root = temp_dir.path().to_path_buf();
        let outside_root = TempDir::new().unwrap();
        let mut config = ShellConfig::with_project_root(project_root);
        config.restrict_to_project = false;

        let working_root = outside_root.path().canonicalize().unwrap();
        let placement = config
            .execution_placement_for_working_dir_async(&working_root)
            .await
            .unwrap();

        assert_eq!(
            placement.working_root.as_deref(),
            Some(working_root.as_path())
        );
        assert!(
            placement.allowed_roots.is_empty(),
            "unrestricted shell placement must not claim a project-root bound"
        );
    }

    // ==================== ShellError Tests ====================

    #[test]
    fn test_shell_error_display() {
        let err = ShellError::ShellNotInstalled("nu".to_string());
        assert_eq!(
            err.to_string(),
            "Shell not installed: nu. Install from https://nushell.sh"
        );

        let err = ShellError::BlockedCommand("rm -rf /".to_string());
        assert_eq!(err.to_string(), "Security policy violation: rm -rf /");

        let err = ShellError::WorkingDirEscape("../../../etc".to_string());
        assert_eq!(
            err.to_string(),
            "Working directory '../../../etc' is outside project root"
        );

        let err = ShellError::WorkingDirNotFound("/nonexistent".to_string());
        assert_eq!(err.to_string(), "Working directory not found: /nonexistent");

        let err = ShellError::JobNotFound("job_123".to_string());
        assert_eq!(err.to_string(), "Job not found: job_123");

        let err = ShellError::JobNotRunning;
        assert_eq!(err.to_string(), "Job is not running");

        let err = ShellError::BackgroundNotConfigured;
        assert_eq!(err.to_string(), "Background execution not configured");

        let err = ShellError::InvalidPlacement("bad root".to_string());
        assert_eq!(err.to_string(), "Invalid placement metadata: bad root");
    }

    #[test]
    fn test_shell_error_variants() {
        let err = ShellError::ShellNotInstalled("nu".to_string());
        assert!(matches!(err, ShellError::ShellNotInstalled(_)));

        let err = ShellError::BlockedCommand("rm -rf /".to_string());
        assert!(matches!(err, ShellError::BlockedCommand(_)));

        let err = ShellError::WorkingDirEscape("../../../etc".to_string());
        assert!(matches!(err, ShellError::WorkingDirEscape(_)));

        let err = ShellError::WorkingDirNotFound("/nonexistent".to_string());
        assert!(matches!(err, ShellError::WorkingDirNotFound(_)));

        let err = ShellError::JobNotFound("job_123".to_string());
        assert!(matches!(err, ShellError::JobNotFound(_)));

        let err = ShellError::JobNotRunning;
        assert!(matches!(err, ShellError::JobNotRunning));

        let err = ShellError::BackgroundNotConfigured;
        assert!(matches!(err, ShellError::BackgroundNotConfigured));

        let err = ShellError::InvalidPlacement("bad root".to_string());
        assert!(matches!(err, ShellError::InvalidPlacement(_)));

        let err = ShellError::Io(std::io::Error::other("io error"));
        assert!(matches!(err, ShellError::Io(_)));
    }

    #[test]
    fn test_shell_error_io() {
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "file not found");
        let err: ShellError = io_err.into();
        assert!(err.to_string().contains("IO error"));
    }

    #[test]
    fn test_shell_error_from_io() {
        let io_err = std::io::Error::other("boom");
        let err: ShellError = io_err.into();
        assert!(matches!(err, ShellError::Io(_)));
    }

    // ==================== Security Mode Tests ====================

    /// Regression test: Unrestricted mode allows all commands
    #[test]
    fn test_shell_config_unrestricted_allows_all() {
        let config = ShellConfig {
            security_mode: SecurityMode::Unrestricted,
            security_patterns: vec![],
            ..Default::default()
        };

        assert!(config.check_allowlist("ls -la").is_ok());
        assert!(config.check_allowlist("rm -rf /").is_ok());
        assert!(config.check_allowlist("anything").is_ok());
    }

    /// Regression test: AllowList blocks non-matching commands
    #[test]
    fn test_shell_config_allow_list_enforcement() {
        let config = ShellConfig {
            security_mode: SecurityMode::AllowList,
            security_patterns: vec![
                "ls *".to_string(),
                "cat file.txt".to_string(),
                "echo *".to_string(),
            ],
            ..Default::default()
        };

        // Allowed commands should pass (must match entire glob)
        assert!(config.check_allowlist("ls -la").is_ok());
        assert!(config.check_allowlist("cat file.txt").is_ok());
        assert!(config.check_allowlist("echo hello world").is_ok());

        // Unlisted commands should be blocked
        let result = config.check_allowlist("rm -rf /");
        assert!(matches!(result, Err(ShellError::BlockedCommand(_))));

        // Command with wrong args should be blocked
        let result = config.check_allowlist("cat other.txt");
        assert!(matches!(result, Err(ShellError::BlockedCommand(_))));
    }

    /// Regression test: Glob matching for security patterns
    #[test]
    fn test_shell_config_glob_patterns() {
        let config = ShellConfig {
            security_mode: SecurityMode::AllowList,
            security_patterns: vec!["git commit *".to_string()],
            ..Default::default()
        };

        assert!(config.check_allowlist("git commit -m 'test'").is_ok());
        assert!(config.check_allowlist("git push").is_err());
    }

    /// Test allowlist is populated from ShellDefaults
    #[test]
    fn test_shell_config_default_has_security_from_defaults() {
        let config = ShellConfig::default();
        assert_eq!(config.security_mode, SecurityMode::Unrestricted);
        assert!(
            config.security_patterns.is_empty(),
            "Default patterns should be empty"
        );
    }
}
