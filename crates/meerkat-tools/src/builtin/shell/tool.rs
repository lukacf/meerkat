//! Shell tool implementation
//!
//! This module provides the [`ShellTool`] which executes shell commands
//! using Nushell as the backend.

use async_trait::async_trait;
use meerkat_core::types::{ToolProvenance, ToolSourceKind};
use meerkat_core::{ExecutionPlacement, ToolCallView, ToolDef};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use tracing::{debug, info, instrument, warn};

use super::JobCall;
use super::config::{ShellConfig, ShellError};
use super::output::{
    CapturedStream, OutputCaps, capture_bytes_for_chars, exit_status_phrase, push_streams,
    read_stream_head_tail,
};
use super::process_lifecycle::{OwnedProcessGroup, join_output_bounded};
use super::types::JobId;
use crate::builtin::{BuiltinTool, BuiltinToolError, ToolOutput};

#[cfg(all(test, unix))]
#[derive(Clone)]
struct ForegroundProcessGroupTestConfig {
    control: Arc<dyn super::process_lifecycle::ProcessGroupControl>,
    term_grace: Duration,
    kill_settle_timeout: Duration,
}

#[cfg(all(test, unix))]
impl std::fmt::Debug for ForegroundProcessGroupTestConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForegroundProcessGroupTestConfig")
            .field("term_grace", &self.term_grace)
            .field("kill_settle_timeout", &self.kill_settle_timeout)
            .finish_non_exhaustive()
    }
}

const DETACHED_SUBMISSION_TIMEOUT: Duration = Duration::from_secs(30);

/// The most text one call can give a command on its standard input. More is
/// refused before anything runs; a longer text belongs in a file.
const MAX_STDIN_BYTES: usize = 1024 * 1024;

/// Shell tool for executing shell commands
///
/// This tool executes commands using a configured shell (default: Nushell).
/// It is disabled by default for security and must be explicitly enabled.
#[derive(Debug, Clone)]
pub struct ShellTool {
    /// Configuration for shell execution
    pub config: ShellConfig,
    resolved_shell_path: Arc<Mutex<Option<PathBuf>>>,
    /// Job manager for background execution and concurrency tracking
    pub job_manager: Arc<super::job_manager::JobManager>,
    /// Foreground processes whose first containment proof failed. Each task
    /// owns both the child handle and armed process-group guard until absence
    /// is proven. Dropping a handle detaches rather than cancels the owner; a
    /// runtime shutdown drops the armed guard and synchronously KILL-fences it.
    foreground_containment_tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
    #[cfg(all(test, unix))]
    foreground_process_group_test_config: Option<ForegroundProcessGroupTestConfig>,
}

/// The failure bound on a foreground call's one-time setup (shell path
/// resolution, working directory, placement and the custodied spawn) on top
/// of the command's own timeout. The command's timeout starts when its
/// process is spawned, so setup never consumes a model-chosen timeout; this
/// bound only stops a setup that hangs.
pub const SHELL_SETUP_FAILURE_BOUND: Duration = Duration::from_secs(30);

impl ShellTool {
    /// Resolve the shell path when the tool is built (a PATH lookup), so the
    /// first call does not pay for it. A shell that cannot be found here is
    /// resolved, and reported, on first use as before.
    fn pre_resolved_shell_path(config: &ShellConfig) -> Option<PathBuf> {
        config.resolve_shell_path_auto().ok()
    }

    /// Create a new ShellTool with the given configuration
    pub fn new(config: ShellConfig) -> Self {
        let job_manager = Arc::new(super::job_manager::JobManager::new(config.clone()));
        Self {
            resolved_shell_path: Arc::new(Mutex::new(Self::pre_resolved_shell_path(&config))),
            config,
            job_manager,
            foreground_containment_tasks: Arc::new(Mutex::new(Vec::new())),
            #[cfg(all(test, unix))]
            foreground_process_group_test_config: None,
        }
    }

    /// Create a new ShellTool with a shared job manager
    pub fn with_job_manager(
        config: ShellConfig,
        job_manager: Arc<super::job_manager::JobManager>,
    ) -> Self {
        // The manager's queue of waiting jobs reaches the manager through
        // its shared handle when a slot may be free.
        job_manager.bind_shared_handle();
        Self {
            resolved_shell_path: Arc::new(Mutex::new(Self::pre_resolved_shell_path(&config))),
            config,
            job_manager,
            foreground_containment_tasks: Arc::new(Mutex::new(Vec::new())),
            #[cfg(all(test, unix))]
            foreground_process_group_test_config: None,
        }
    }

    #[cfg(all(test, unix))]
    fn with_foreground_process_control_for_test(
        mut self,
        control: Arc<dyn super::process_lifecycle::ProcessGroupControl>,
        term_grace: Duration,
        kill_settle_timeout: Duration,
    ) -> Self {
        self.foreground_process_group_test_config = Some(ForegroundProcessGroupTestConfig {
            control,
            term_grace,
            kill_settle_timeout,
        });
        self
    }

    fn foreground_process_group(&self, child: &meerkat_sandbox::ProcessChild) -> OwnedProcessGroup {
        #[cfg(all(test, unix))]
        if let Some(config) = self.foreground_process_group_test_config.as_ref() {
            return OwnedProcessGroup::with_control(
                child,
                Arc::clone(&config.control),
                config.term_grace,
                config.kill_settle_timeout,
            );
        }
        OwnedProcessGroup::new(child)
    }

    async fn retain_foreground_containment_retry(
        &self,
        mut child: meerkat_sandbox::ProcessChild,
        mut process_group: OwnedProcessGroup,
    ) {
        let handle = tokio::spawn(async move {
            loop {
                match process_group.terminate(&mut child).await {
                    Ok(()) => break,
                    Err(error) => {
                        warn!(
                            error = %error,
                            "foreground shell containment remains unproven; managed owner will retry"
                        );
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        });
        let mut tasks = self.foreground_containment_tasks.lock().await;
        tasks.retain(|task| !task.is_finished());
        tasks.push(handle);
    }

    #[cfg(test)]
    async fn pending_foreground_containment_count_for_test(&self) -> usize {
        let mut tasks = self.foreground_containment_tasks.lock().await;
        tasks.retain(|task| !task.is_finished());
        tasks.len()
    }

    /// The argument schema advertised to the model. `background` is offered
    /// only when this tool can actually submit durable background jobs, so
    /// the model is never shown a mode that the execution plan then rejects.
    fn input_schema(&self) -> Value {
        let mut schema = crate::schema::schema_for::<ShellInput>();
        if !self.job_manager.exports_canonical_async_ops()
            && let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut)
        {
            properties.remove("background");
        }
        schema
    }

    fn validated_timeout_secs(&self, input: &ShellInput) -> Result<u64, String> {
        let timeout_secs = input
            .timeout_secs
            .unwrap_or(self.config.default_timeout_secs);
        if timeout_secs == 0 {
            return Err("timeout_secs must be greater than zero".to_string());
        }
        Ok(timeout_secs)
    }

    /// The text a call gave for the command's standard input, within the cap.
    fn validated_stdin(input: &ShellInput) -> Result<Option<&str>, String> {
        match input.stdin.as_deref() {
            Some(text) if text.len() > MAX_STDIN_BYTES => Err(format!(
                "stdin holds {} bytes; a call can give at most {MAX_STDIN_BYTES}. \
                 Write the text to a file and have the command read that file.",
                text.len()
            )),
            text => Ok(text),
        }
    }

    /// Find the shell executable path.
    ///
    /// Tries the following in order:
    /// 1. Explicit shell_path from config (if set)
    /// 2. Configured shell name via `which`
    ///
    /// # Errors
    ///
    /// Returns [`ShellError::ShellNotInstalled`] if no shell can be found.
    pub fn find_shell(&self) -> Result<std::path::PathBuf, ShellError> {
        self.config.resolve_shell_path_auto()
    }

    async fn resolved_shell_path(&self) -> Result<PathBuf, ShellError> {
        {
            let guard = self.resolved_shell_path.lock().await;
            if let Some(path) = guard.as_ref() {
                return Ok(path.clone());
            }
        }

        let path = self.config.resolve_shell_path_auto_async().await?;
        if self.config.shell == "nu"
            && path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|name| name != "nu")
        {
            debug!(
                configured_shell = %self.config.shell,
                fallback_shell = %path.display(),
                "Configured shell unavailable; using fallback shell"
            );
        }
        let mut guard = self.resolved_shell_path.lock().await;
        *guard = Some(path.clone());
        Ok(path)
    }

    /// Execute a command synchronously and return the result
    #[cfg_attr(not(test), allow(dead_code))]
    async fn execute_command(
        &self,
        command: &str,
        working_dir: Option<&Path>,
        timeout_secs: u64,
    ) -> Result<ShellOutput, ShellError> {
        self.execute_command_for_call(command, working_dir, timeout_secs, None, None, None)
            .await
    }

    /// Execute a command synchronously for one provider tool call.
    ///
    /// When durable process custody is bound, the process is spawned behind a
    /// spawn gate that is released only after its identity is durably
    /// recorded, and the record is settled only after group exit is observed.
    ///
    /// `stdin` is the text the call gave for the command's standard input:
    /// the command reads it and then end of input. Without it the command
    /// reads end of input at once.
    async fn execute_command_for_call(
        &self,
        command: &str,
        working_dir: Option<&Path>,
        timeout_secs: u64,
        call: Option<&JobCall<'_>>,
        stdin: Option<&str>,
        entry: super::custody_spawn::EntryHook<'_>,
    ) -> Result<ShellOutput, ShellError> {
        // Enforce concurrency limit via job manager
        let _guard = self.job_manager.acquire_sync_slot().await?;

        let shell_path = self.resolved_shell_path().await?;

        let start = Instant::now();

        // Set working directory and capture it as placement metadata. The path
        // is mechanical context only; it is not operation identity.
        let effective_dir = if let Some(dir) = working_dir {
            dir.to_path_buf()
        } else {
            self.config.default_working_dir_async().await?
        };
        let placement = self
            .config
            .execution_placement_for_working_dir_async(&effective_dir)
            .await?;

        // Spawn in a fresh process group under durable custody when bound:
        // the command runs only after its leader is recorded, and the group
        // guard exists before it may run.
        let timeout_duration = Duration::from_secs(timeout_secs);
        let confinement = self
            .job_manager
            .confinement_binding(&self.config.confinement)
            .map_err(std::io::Error::other)?;
        // A declared secret slot with no value refuses the call here, before
        // anything is spawned.
        let environment = super::custody_spawn::environment(
            &self.config,
            self.job_manager.secret_slots(),
            &effective_dir,
            confinement,
        )
        .await?;
        let spawned = super::custody_spawn::spawn_in_custody(
            &self.job_manager.custody_binding(),
            super::custody_spawn::SpawnIdentity {
                spawner: super::ToolProcessSpawner::ShellCall,
                tool_call_id: call.map(JobCall::id),
                run_id: call.and_then(JobCall::run_id),
                tool_round: call.and_then(JobCall::tool_round),
            },
            confinement,
            super::custody_spawn::ShellLaunch {
                program: shell_path.as_os_str(),
                args: &super::custody_spawn::shell_arguments(&shell_path, command, stdin.is_some()),
                directory: &effective_dir,
                environment: &environment.variables,
                clear_host_environment: environment.clear_host_environment,
                stdin: stdin.map(str::as_bytes),
            },
            entry,
            |child| self.foreground_process_group(child),
        )
        .await
        .map_err(ShellError::Io)?;
        let super::custody_spawn::SpawnedInCustody {
            mut child,
            mut process_group,
            hold: custody,
            stdin_feed,
        } = spawned;

        let stdout = child.take_stdout();
        let stderr = child.take_stderr();

        let caps = OutputCaps::from_max_output_chars(self.config.max_output_chars);
        let stdout_side_bytes = capture_bytes_for_chars(caps.stdout_chars);
        let stderr_side_bytes = capture_bytes_for_chars(caps.stderr_chars);
        let stdout_handle = tokio::spawn(async move {
            if let Some(out) = stdout {
                read_stream_head_tail(out, stdout_side_bytes).await
            } else {
                Ok(CapturedStream::default())
            }
        });

        let stderr_handle = tokio::spawn(async move {
            if let Some(err) = stderr {
                read_stream_head_tail(err, stderr_side_bytes).await
            } else {
                Ok(CapturedStream::default())
            }
        });

        let wait_result = timeout(timeout_duration, child.wait()).await;
        let duration_secs = start.elapsed().as_secs_f64();
        // The wait is over: nothing reads the call's standard-input text any
        // more, so a write still under way stops here.
        drop(stdin_feed);

        let mut wait_error: Option<std::io::Error> = None;
        let (exit_code, timed_out, containment_result) = match wait_result {
            Ok(Ok(status)) => {
                let containment = process_group.terminate(&mut child).await;
                (status.code(), false, containment)
            }
            Ok(Err(e)) => {
                let containment = process_group.terminate(&mut child).await;
                wait_error = Some(e);
                (None, false, containment)
            }
            Err(_) => {
                let containment = process_group.terminate(&mut child).await;
                (None, true, containment)
            }
        };

        let containment_error = containment_result.err();
        // Who ended the streams. A call that timed out was stopped by the
        // launch. A command whose shell exited can have left a process that
        // still held them: the termination then signalled a group with a
        // member left, and that member did not end its writing itself. Read
        // here, before the guard can move into the retry owner.
        let ended_by_launch = timed_out || process_group.signalled_live_group();
        // A dispatched kill fences execution but does not observe every
        // descendant's exit. The existing watcher retains durable custody
        // until the whole group is observed exited, including on errors.
        custody.retain();
        if containment_error.is_some() {
            // Returning an error must not drop the only ownership proof for a
            // still-live process group. Move the armed guard and child handle
            // into a runtime-managed retry owner before any return path.
            self.retain_foreground_containment_retry(child, process_group)
                .await;
        }

        let (stdout_bytes, stderr_bytes) = tokio::join!(
            join_output_bounded(stdout_handle, "stdout"),
            join_output_bounded(stderr_handle, "stderr")
        );

        if let Some(containment_error) = containment_error {
            let wait_context = wait_error
                .as_ref()
                .map(|error| format!("; process wait also failed: {error}"))
                .unwrap_or_default();
            return Err(ShellError::Io(std::io::Error::new(
                containment_error.kind(),
                format!(
                    "foreground shell containment remains unproven; managed retry ownership retained: {containment_error}{wait_context}"
                ),
            )));
        }
        if let Some(err) = wait_error {
            return Err(ShellError::Io(err));
        }

        // A secret slot's value never reaches the result: the launch's own
        // list holds the values it injected. Streams the launch ended did
        // not end where the command would have ended them.
        Ok(ShellOutput {
            exit_code,
            stdout: stdout_bytes.bounded_text_redacted(
                caps.stdout_chars,
                &environment.slot_values,
                ended_by_launch,
            ),
            stderr: stderr_bytes.bounded_text_redacted(
                caps.stderr_chars,
                &environment.slot_values,
                ended_by_launch,
            ),
            timed_out,
            duration_secs,
            stdout_lossy: stdout_bytes.lossy(),
            stderr_lossy: stderr_bytes.lossy(),
            placement: Some(placement),
        })
    }

    pub(super) async fn call_with_tool_call_id(
        &self,
        args: Value,
        tool_call_id: Option<&str>,
        run_id: Option<&meerkat_core::RunId>,
    ) -> Result<ToolOutput, BuiltinToolError> {
        self.call_with_entry(args, tool_call_id, run_id, None, None)
            .await
    }

    /// One shell call whose single native entry step runs inside the shared
    /// custody spawner, after all launch preparation and immediately before
    /// the process spawn (foreground or background).
    pub(super) async fn call_with_entry(
        &self,
        args: Value,
        tool_call_id: Option<&str>,
        run_id: Option<&meerkat_core::RunId>,
        entry: super::custody_spawn::EntryHook<'_>,
        starter_work: Option<&meerkat_core::retained_work::RetainedWorkIdentity>,
    ) -> Result<ToolOutput, BuiltinToolError> {
        self.call_with_identity(
            args,
            tool_call_id.map(|id| JobCall::OutsideRound(id, run_id)),
            entry,
            starter_work,
        )
        .await
    }

    async fn call_with_identity(
        &self,
        args: Value,
        call: Option<JobCall<'_>>,
        entry: super::custody_spawn::EntryHook<'_>,
        starter_work: Option<&meerkat_core::retained_work::RetainedWorkIdentity>,
    ) -> Result<ToolOutput, BuiltinToolError> {
        let tool_call_id = call.as_ref().map(JobCall::id);
        let input: ShellInput = serde_json::from_value(args)
            .map_err(|error| BuiltinToolError::invalid_args(error.to_string()))?;
        let timeout_secs = self
            .validated_timeout_secs(&input)
            .map_err(BuiltinToolError::invalid_args)?;
        let stdin = Self::validated_stdin(&input).map_err(BuiltinToolError::invalid_args)?;
        if stdin.is_some() {
            // The text is passed on only by the shell programs shown to do
            // so; any other program refuses it and runs nothing.
            let shell_path = self
                .resolved_shell_path()
                .await
                .map_err(BuiltinToolError::from)?;
            if !super::custody_spawn::takes_stdin(&shell_path) {
                return Err(BuiltinToolError::invalid_args(
                    super::custody_spawn::stdin_not_taken(&shell_path),
                ));
            }
        }

        info!(
            tool_call_id = tool_call_id.unwrap_or_default(),
            background = input.background,
            timeout_secs,
            has_working_dir = input.working_dir.is_some(),
            has_stdin = stdin.is_some(),
            "Executing shell command"
        );
        let _invocation = self
            .config
            .check_allowlist(&input.command)
            .map_err(BuiltinToolError::from)?;
        let working_dir = if let Some(ref dir) = input.working_dir {
            let resolved = self
                .config
                .validate_working_dir_async(std::path::Path::new(dir))
                .await
                .map_err(BuiltinToolError::from)?;
            Some(resolved)
        } else {
            None
        };

        self.job_manager
            .confinement_binding(&self.config.confinement)
            .map_err(BuiltinToolError::from)?;
        if input.background {
            if !self.job_manager.exports_canonical_async_ops() {
                return Err(BuiltinToolError::execution_failed(
                    "background shell execution requires canonical session, operation, and durable storage binding",
                ));
            }
            // The session's own tool call (it has a provider call id) is the
            // one start whose job's end gives the agent a turn; it carries
            // the run, the entry step and the retained work. A direct caller
            // without a provider call id takes the host's route with a key of
            // its own, as `JobManager::spawn_job` gives one: no run, no entry
            // step, and its job's end starts no turn. Both carry the text
            // given on `stdin`.
            let job_id = match call {
                Some(call) => {
                    self.job_manager
                        .spawn_job_for_call_in_run_entering(
                            &input.command,
                            working_dir.as_deref(),
                            timeout_secs,
                            call,
                            stdin,
                            entry,
                            starter_work,
                        )
                        .await
                }
                None => {
                    let own_call_key = meerkat_core::time_compat::new_uuid_v7().to_string();
                    self.job_manager
                        .spawn_job_for_call_in_run(
                            &input.command,
                            working_dir.as_deref(),
                            timeout_secs,
                            &own_call_key,
                            None,
                            stdin,
                        )
                        .await
                }
            }
            .map_err(BuiltinToolError::from)?;

            // A job that a limit on running processes holds back says so in
            // its receipt: which limit, and where the job stands.
            let waits = self.job_manager.job_queue(&job_id).await.ok().flatten();
            let mut receipt = serde_json::json!({
                "job_id": job_id.to_string(),
                "status": "queued",
                "restart_class": "non_resumable",
                "awaitable": true,
                "message": format!("Durable shell job submitted with ID: {job_id}")
            });
            if let Some(waits) = waits {
                receipt["message"] = serde_json::Value::String(format!(
                    "Durable shell job submitted with ID: {job_id}. It has not started: {}",
                    waits.render_for_model()
                ));
                receipt["queue"] = serde_json::to_value(&waits)
                    .map_err(|error| BuiltinToolError::execution_failed(error.to_string()))?;
            }
            return Ok(ToolOutput::Json(receipt));
        }

        let executed = self
            .execute_command_for_call(
                &input.command,
                working_dir.as_deref(),
                timeout_secs,
                call.as_ref(),
                stdin,
                entry,
            )
            .await;
        // The call's slot is free again, whatever the call's outcome: a
        // background job of this session that waited for it starts.
        self.job_manager.foreground_slot_released().await;
        let output = executed.map_err(|error| {
            warn!(%error, "Command execution failed");
            BuiltinToolError::from(error)
        })?;
        // Completion metadata only (never the command or its output): with
        // the start line it attributes a slow tool round to its call.
        tracing::debug!(
            tool_call_id = tool_call_id.unwrap_or_default(),
            exit_code = ?output.exit_code,
            timed_out = output.timed_out,
            duration_ms = (output.duration_secs * 1000.0) as u64,
            stdout_bytes = output.stdout.len(),
            stderr_bytes = output.stderr.len(),
            "Shell command finished"
        );
        let text = output.render_for_model();
        let value = serde_json::to_value(output)
            .map_err(|error| BuiltinToolError::execution_failed(error.to_string()))?;
        Ok(ToolOutput::JsonRenderedAsText { value, text })
    }
}

/// Output from a shell command execution
///
/// Note: stdout and stderr are converted from raw bytes using lossy UTF-8 conversion.
/// Invalid UTF-8 sequences are replaced with the Unicode replacement character (U+FFFD).
/// The `stdout_lossy` and `stderr_lossy` fields indicate if any replacement occurred.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellOutput {
    /// Exit code from the process (None if process was killed or timed out)
    pub exit_code: Option<i32>,
    /// Standard output (lossy UTF-8 converted)
    pub stdout: String,
    /// Standard error (lossy UTF-8 converted)
    pub stderr: String,
    /// Whether the command timed out
    pub timed_out: bool,
    /// Duration of execution in seconds
    pub duration_secs: f64,
    /// True if stdout contained invalid UTF-8 bytes that were replaced
    #[serde(default)]
    pub stdout_lossy: bool,
    /// True if stderr contained invalid UTF-8 bytes that were replaced
    #[serde(default)]
    pub stderr_lossy: bool,
    /// Execution placement metadata for this shell command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<ExecutionPlacement>,
}

impl ShellOutput {
    /// The compact text the model sees for this result.
    ///
    /// One status line (exit code or timeout, and wall time), then stdout as
    /// is, then stderr under a `[stderr]` line only when it is non-empty.
    /// Flags appear only when set. The JSON envelope with escaped streams and
    /// absolute placement paths costs the model tokens on every later request
    /// without telling it more; this keeps the same facts.
    pub fn render_for_model(&self) -> String {
        let mut text = if self.timed_out {
            format!(
                "timed out after {:.1}s; the process was terminated",
                self.duration_secs
            )
        } else {
            exit_status_phrase(self.exit_code, self.duration_secs)
        };
        push_streams(&mut text, &self.stdout, &self.stderr);
        if self.stdout_lossy {
            text.push_str("\n[stdout had invalid UTF-8, shown as U+FFFD]");
        }
        if self.stderr_lossy {
            text.push_str("\n[stderr had invalid UTF-8, shown as U+FFFD]");
        }
        text
    }
}

/// Input arguments for the shell tool
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
struct ShellInput {
    /// The command to execute
    #[schemars(description = "The command to execute (POSIX-style parsing for policy checks)")]
    command: String,
    /// Text for the command's standard input (optional)
    #[schemars(
        description = "Text written to the command's standard input, which is then closed: a script for `sh -s` or `python3 -`, or data for a filter. Without it the command reads end of input at once. At most 1 MiB. Under Nushell the text is also the command's `$in`."
    )]
    stdin: Option<String>,
    /// Working directory (optional)
    #[schemars(
        description = "Working directory, relative to the project root. A relative path in the command is resolved from it. Without it the command runs in the project root, where a relative path names the same file as for the file tools."
    )]
    working_dir: Option<String>,
    /// Timeout in seconds (optional, uses config default)
    #[schemars(
        description = "Timeout in seconds, at least 1 (uses config default if not specified)",
        range(min = 1)
    )]
    timeout_secs: Option<u64>,
    /// Run in background (optional, default false)
    #[serde(default)]
    #[schemars(
        description = "If true, durably submit a non-resumable shell job and return its job receipt immediately"
    )]
    background: bool,
}

#[async_trait]
impl BuiltinTool for ShellTool {
    fn name(&self) -> &'static str {
        "shell"
    }

    fn def(&self) -> ToolDef {
        ToolDef {
            audience: Default::default(),
            name: "shell".into(),
            description:
                "Execute a shell command (POSIX-style parsing for policy checks; runs via Nushell or fallback shell). Do not use shell scripts or drawing libraries to satisfy image-generation requests when generate_image is available; use generate_image and blob_save_file instead."
                    .into(),
            input_schema: self.input_schema(),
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

    /// No in-tree classifier can prove a command line only reads, so there is no read-only shell.
    fn mutation_class(&self) -> meerkat_core::ToolMutationClass {
        meerkat_core::ToolMutationClass::Mutating
    }

    fn execution_contract(&self) -> meerkat_core::ToolExecutionContract {
        if !self.job_manager.exports_canonical_async_ops() {
            return meerkat_core::ToolExecutionContract::default();
        }
        let Ok(runner) = meerkat_core::RunnerIdentity::new("meerkat.shell", "v1") else {
            return meerkat_core::ToolExecutionContract::default();
        };
        let Ok(detached) = meerkat_core::DetachedToolExecutionPolicy::new(
            runner,
            meerkat_core::RestartClass::NonResumable,
            meerkat_core::IdempotencyScope::ToolCall,
            DETACHED_SUBMISSION_TIMEOUT,
        ) else {
            return meerkat_core::ToolExecutionContract::default();
        };
        meerkat_core::ToolExecutionContract::new(
            BTreeSet::from([
                meerkat_core::ToolExecutionMode::Fast,
                meerkat_core::ToolExecutionMode::Detached,
            ]),
            meerkat_core::ToolExecutionMode::Fast,
            None,
            Some(detached),
        )
        .unwrap_or_default()
    }

    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        let input: ShellInput = serde_json::from_str(call.args.get()).map_err(|error| {
            meerkat_core::ToolExecutionResolutionError::InvalidArguments {
                tool_name: call.name.to_string(),
                reason: error.to_string(),
            }
        })?;
        let timeout_secs = self.validated_timeout_secs(&input).map_err(|reason| {
            meerkat_core::ToolExecutionResolutionError::InvalidArguments {
                tool_name: call.name.to_string(),
                reason,
            }
        })?;
        let resolved_context = if input.background {
            resolution_context.clone()
        } else {
            // The command's timeout runs from its spawn (see
            // `execute_command_for_call`); the dispatch deadline adds the
            // setup failure bound so setup never eats a short timeout.
            resolution_context.with_deadline(meerkat_core::ToolDeadlineContributor::finite(
                meerkat_core::ToolDeadlineOwner::ToolInternal,
                Duration::from_secs(timeout_secs).saturating_add(SHELL_SETUP_FAILURE_BOUND),
            ))?
        };
        let mode = if input.background {
            meerkat_core::ToolExecutionMode::Detached
        } else {
            meerkat_core::ToolExecutionMode::Fast
        };
        self.execution_contract()
            .resolve(mode, resolved_context.deadlines().clone())
            .map_err(Into::into)
    }

    #[instrument(skip(self, args), fields(tool = "shell"))]
    async fn call(&self, args: Value) -> Result<ToolOutput, BuiltinToolError> {
        self.call_with_tool_call_id(args, None, None).await
    }

    async fn call_with_context(
        &self,
        call: ToolCallView<'_>,
        args: Value,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<ToolOutput, BuiltinToolError> {
        // The single consuming entry step, run by the custody spawner after
        // all launch preparation and immediately before the process spawn.
        let enter: &(dyn Fn() -> Result<(), meerkat_core::ToolError> + Send + Sync) =
            &|| context.enter_reviewed_effect(call, None).map(drop);
        // The retained work of the staged run this dispatch belongs to, when
        // its native owner recorded one (a governed run): a background job
        // started here keeps it, so its end can be asked as a resume of
        // exactly that work.
        self.call_with_identity(
            args,
            Some(JobCall::dispatched(call, context)?),
            Some(enter),
            context.retained_work(),
        )
        .await
    }

    fn review_entry_support(&self) -> meerkat_core::approval::review::ReviewEntrySupport {
        meerkat_core::approval::review::ReviewEntrySupport::ConsumesAtEntry
    }

    fn async_ops_for_output(&self, output: &ToolOutput) -> Vec<meerkat_core::ops::AsyncOpRef> {
        match output {
            ToolOutput::Json(value) => value
                .get("job_id")
                .and_then(Value::as_str)
                .map(JobId::from_string)
                .and_then(|job_id| self.job_manager.canonical_operation_for_job(&job_id))
                .into_iter()
                // Shell background jobs are detached — they run independently
                // and do not block the turn boundary.
                .map(meerkat_core::ops::AsyncOpRef::detached)
                .collect(),
            ToolOutput::Blocks(_)
            | ToolOutput::JsonWithEffects { .. }
            | ToolOutput::JsonRenderedAsText { .. } => Vec::new(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::builtin::shell::security::SecurityMode;
    use serde_json::json;
    use std::path::PathBuf;
    use tempfile::TempDir;

    #[cfg(unix)]
    fn process_can_execute(pid: i32) -> bool {
        use nix::errno::Errno;
        use nix::sys::signal::kill;
        use nix::unistd::Pid;

        match kill(Pid::from_raw(pid), None) {
            Err(Errno::ESRCH) => false,
            Err(_) => true,
            Ok(()) => {
                let output = std::process::Command::new("/bin/ps")
                    .args(["-o", "state=", "-p", &pid.to_string()])
                    .output();
                !output
                    .ok()
                    .filter(|output| output.status.success())
                    .and_then(|output| String::from_utf8(output.stdout).ok())
                    .is_some_and(|state| state.trim_start().starts_with('Z'))
            }
        }
    }

    /// What a row that needs Nushell does on this host.
    #[derive(Debug, PartialEq, Eq)]
    enum NushellPrerequisite {
        /// `nu` was found: the row runs.
        Run,
        /// `nu` is absent and the run did not ask for Nushell: the row says
        /// that it skips, and passes.
        Skip,
        /// `nu` is absent and the run asked for Nushell: the row fails.
        Fail,
    }

    /// A run that asked for the Nushell rows sets this variable to `1`
    /// (`scripts/ci-nightly-nushell-rows.sh` does, for the pinned release it
    /// fetches). A row that then finds no `nu` fails instead of skipping.
    const REQUIRE_NUSHELL: &str = "MEERKAT_REQUIRE_NUSHELL";

    /// Whether the variable's value asks for Nushell: `1` does; unset, empty
    /// and `0` do not. Any other value is an error, so that a misspelt
    /// request is never read as no request.
    fn nushell_required(value: Option<&str>) -> Result<bool, String> {
        match value {
            None | Some("" | "0") => Ok(false),
            Some("1") => Ok(true),
            Some(other) => Err(format!("{REQUIRE_NUSHELL} must be 1 or 0, not {other:?}")),
        }
    }

    fn nushell_prerequisite(found: bool, required: bool) -> NushellPrerequisite {
        match (found, required) {
            (true, _) => NushellPrerequisite::Run,
            (false, false) => NushellPrerequisite::Skip,
            (false, true) => NushellPrerequisite::Fail,
        }
    }

    #[cfg(feature = "integration-real-tests")]
    fn nu_available() -> bool {
        which::which("nu").is_ok()
    }

    /// The decision for this process: `nu` by name on PATH, as the shell
    /// tool itself finds it, and the variable as the run set it.
    #[cfg(feature = "integration-real-tests")]
    fn nushell_prerequisite_here() -> NushellPrerequisite {
        let value =
            std::env::var_os(REQUIRE_NUSHELL).map(|value| value.to_string_lossy().into_owned());
        let required = nushell_required(value.as_deref()).expect("a request for Nushell is 1 or 0");
        let decision = nushell_prerequisite(nu_available(), required);
        assert_ne!(
            decision,
            NushellPrerequisite::Fail,
            "{REQUIRE_NUSHELL}=1 asks for the Nushell rows and no `nu` is on PATH; \
             the rows script named where {REQUIRE_NUSHELL} is defined fetches the pinned \
             release and runs them"
        );
        decision
    }

    #[cfg(feature = "integration-real-tests")]
    fn skip_if_no_nu() -> bool {
        if nushell_prerequisite_here() == NushellPrerequisite::Run {
            return false;
        }

        eprintln!("Skipping: Nushell not installed (install `nu` to run this test)");
        true
    }

    // ==================== Nushell prerequisite ====================

    #[test]
    fn a_run_that_asked_for_nushell_fails_where_it_is_absent() {
        assert_eq!(
            nushell_prerequisite(false, true),
            NushellPrerequisite::Fail,
            "absent and asked for: the row must fail, not skip"
        );
        assert_eq!(
            nushell_prerequisite(false, false),
            NushellPrerequisite::Skip,
            "absent and not asked for: a developer's host keeps the printed skip"
        );
        assert_eq!(nushell_prerequisite(true, true), NushellPrerequisite::Run);
        assert_eq!(nushell_prerequisite(true, false), NushellPrerequisite::Run);
    }

    #[test]
    fn a_request_for_nushell_is_one_or_zero_and_nothing_else() {
        assert_eq!(nushell_required(None), Ok(false));
        assert_eq!(nushell_required(Some("")), Ok(false));
        assert_eq!(nushell_required(Some("0")), Ok(false));
        assert_eq!(nushell_required(Some("1")), Ok(true));
        for misspelt in ["true", "yes", "TRUE", " 1", "1 ", "01", "2"] {
            let refused =
                nushell_required(Some(misspelt)).expect_err("a misspelt request is refused");
            assert!(
                refused.contains(REQUIRE_NUSHELL) && refused.contains(misspelt),
                "{refused}"
            );
        }
    }

    // ==================== ShellTool Struct Tests ====================

    #[test]
    fn test_shell_tool_struct() {
        let config = ShellConfig::default();
        let tool = ShellTool::new(config);

        assert_eq!(tool.config.shell, "nu");
        assert!(!tool.config.enabled);
    }

    #[test]
    fn test_shell_tool_schema_mentions_posix_parsing() {
        let schema = crate::schema::schema_for::<ShellInput>();
        let description = schema["properties"]["command"]["description"]
            .as_str()
            .unwrap_or_default();
        assert!(
            description.contains("POSIX"),
            "expected command description to mention POSIX parsing, got: {description}"
        );
    }

    // ==================== ShellTool::new Tests ====================

    #[test]
    fn test_shell_tool_new() {
        let config = ShellConfig {
            enabled: true,
            default_timeout_secs: 60,
            restrict_to_project: false,
            shell: "bash".to_string(),
            project_root: PathBuf::from("/tmp"),
            security_mode: SecurityMode::Unrestricted,
            security_patterns: Vec::new(),
            ..Default::default()
        };

        let tool = ShellTool::new(config.clone());

        assert_eq!(tool.config.enabled, config.enabled);
        assert_eq!(
            tool.config.default_timeout_secs,
            config.default_timeout_secs
        );
        assert_eq!(tool.config.shell, config.shell);
    }

    // ==================== BuiltinTool Trait Tests ====================

    #[test]
    fn test_shell_tool_implements_builtin() {
        // Verify ShellTool implements BuiltinTool trait
        fn assert_builtin_tool<T: BuiltinTool>() {}
        assert_builtin_tool::<ShellTool>();
    }

    #[test]
    fn test_shell_tool_name() {
        let config = ShellConfig::default();
        let tool = ShellTool::new(config);

        assert_eq!(tool.name(), "shell");
    }

    #[test]
    fn test_shell_tool_default_enabled() {
        let config = ShellConfig::default();
        let tool = ShellTool::new(config);

        // Shell tool should be disabled by default for security
        assert!(!tool.default_enabled());
    }

    #[test]
    fn test_shell_tool_schema() {
        let config = ShellConfig::default();
        let tool = ShellTool::new(config);

        let def = tool.def();

        assert_eq!(def.name, "shell");
        assert!(def.description.contains("shell"));

        // Verify schema structure
        let schema = &def.input_schema;
        assert_eq!(schema["type"], "object");

        // Check properties exist
        let props = &schema["properties"];
        assert!(props.get("command").is_some());
        assert!(props.get("working_dir").is_some());
        assert!(props.get("timeout_secs").is_some());
        assert_eq!(props["timeout_secs"]["minimum"], 1);
        // Without a durable job binding the tool cannot run background jobs,
        // so it must not offer the model a mode the execution plan rejects.
        assert!(props.get("background").is_none());

        // Check required fields
        let required = schema["required"].as_array().unwrap();
        assert!(required.contains(&json!("command")));
    }

    #[test]
    fn shell_tool_source_does_not_trace_raw_command_content() {
        let source = include_str!("tool.rs");
        let raw_command_field = ["info!(command", " ="].concat();
        assert!(
            !source.contains(&raw_command_field),
            "shell tracing must record only safe metadata, never raw command content"
        );
    }

    #[test]
    fn foreground_argument_timeout_contributes_tool_internal_deadline() {
        let tool = ShellTool::new(ShellConfig::default());
        let args = serde_json::value::RawValue::from_string(
            r#"{"command":"echo test","timeout_secs":7}"#.to_string(),
        )
        .unwrap();
        let call = meerkat_core::ToolCallView {
            id: "foreground",
            name: "shell",
            args: &args,
        };
        let deadlines = meerkat_core::ToolDeadlineChain::new(vec![
            meerkat_core::ToolDeadlineContributor::finite(
                meerkat_core::ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_mins(10),
            ),
        ])
        .unwrap();

        let plan = tool
            .resolve_execution_plan(
                call,
                &meerkat_core::ToolExecutionResolutionContext::new(deadlines),
            )
            .unwrap();

        let declared = Duration::from_secs(7) + SHELL_SETUP_FAILURE_BOUND;
        assert_eq!(plan.deadlines().effective_timeout(), Some(declared));
        assert!(plan.deadlines().contributors().iter().any(|contributor| {
            contributor.owner() == meerkat_core::ToolDeadlineOwner::ToolInternal
                && contributor.timeout() == Some(declared)
        }));
    }

    /// One-time setup never consumes a model-chosen timeout: the shell path
    /// is resolved when the tool is built (here through the nu-to-bash
    /// fallback), and a 1 s call's dispatch deadline is its timeout plus the
    /// setup failure bound, while the command itself still gets 1 s from
    /// its spawn.
    /// The single native entry step runs inside the custody spawner right
    /// before the process spawn: a refusal spawns nothing and keeps its exact
    /// typed tool error; the paired allowed entry runs the command.
    #[cfg(unix)]
    #[tokio::test]
    async fn refused_native_entry_spawns_nothing_and_keeps_its_typed_error() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let temp = TempDir::new().unwrap();
        let marker = temp.path().join("entered");
        let config = ShellConfig {
            enabled: true,
            shell: "sh".to_string(),
            ..ShellConfig::with_project_root(temp.path().to_path_buf())
        };
        let tool = ShellTool::new(config);
        let command = json!({"command": format!("touch {}", marker.display())});
        let refusal = meerkat_core::ToolError::ReviewUnavailable {
            kind: meerkat_core::ReviewUnavailableKind::DeadlineExpired,
        };
        let entries = AtomicUsize::new(0);
        let refuse: &(dyn Fn() -> Result<(), meerkat_core::ToolError> + Send + Sync) = &|| {
            entries.fetch_add(1, Ordering::SeqCst);
            Err(refusal.clone())
        };
        let result = tool
            .call_with_entry(
                command.clone(),
                Some("refused-entry"),
                None,
                Some(refuse),
                None,
            )
            .await;
        let refused = result.as_ref().err();
        assert!(
            matches!(refused, Some(BuiltinToolError::EntryRefused(error)) if **error == refusal),
            "a refused entry must not run: expected the typed entry refusal, got {refused:?}"
        );
        assert_eq!(entries.load(Ordering::SeqCst), 1, "entered exactly once");
        assert!(!marker.exists(), "nothing spawned after a refused entry");

        let allow: &(dyn Fn() -> Result<(), meerkat_core::ToolError> + Send + Sync) = &|| Ok(());
        tool.call_with_entry(command, Some("allowed-entry"), None, Some(allow), None)
            .await
            .expect("an allowed entry runs the command");
        assert!(marker.exists(), "the paired control spawned the command");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_one_second_timeout_is_not_consumed_by_setup() {
        let config = ShellConfig {
            enabled: true,
            shell: "nu".to_string(),
            ..ShellConfig::default()
        };
        let tool = ShellTool::new(config);
        assert!(
            tool.resolved_shell_path.lock().await.is_some(),
            "the shell path is resolved when the tool is built"
        );
        let args = serde_json::value::RawValue::from_string(
            r#"{"command":"echo ok","timeout_secs":1}"#.to_string(),
        )
        .unwrap();
        let plan = tool
            .resolve_execution_plan(
                meerkat_core::ToolCallView {
                    id: "one-second",
                    name: "shell",
                    args: &args,
                },
                &meerkat_core::ToolExecutionResolutionContext::new(
                    meerkat_core::ToolDeadlineChain::new(vec![
                        meerkat_core::ToolDeadlineContributor::finite(
                            meerkat_core::ToolDeadlineOwner::CoreToolDispatch,
                            Duration::from_mins(10),
                        ),
                    ])
                    .unwrap(),
                ),
            )
            .unwrap();
        assert_eq!(
            plan.deadlines().effective_timeout(),
            Some(Duration::from_secs(1) + SHELL_SETUP_FAILURE_BOUND)
        );
        let output = tool.execute_command("echo ok", None, 1).await.unwrap();
        assert_eq!(output.exit_code, Some(0));
        assert!(!output.timed_out);
        // The command's own 1 s still binds it from its spawn.
        let slow = tool.execute_command("sleep 3", None, 1).await.unwrap();
        assert!(
            slow.timed_out,
            "the command is still killed at its own timeout"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancelling_foreground_shell_future_leaves_no_process_group_alive() {
        use nix::sys::signal::{Signal, killpg};
        use nix::unistd::Pid;

        let temp_dir = TempDir::new().unwrap();
        let leader_pid_file = temp_dir.path().join("foreground-shell.pid");
        let child_pid_file = temp_dir.path().join("foreground-child.pid");
        let config = ShellConfig {
            enabled: true,
            default_timeout_secs: 30,
            restrict_to_project: false,
            shell: "sh".to_string(),
            shell_path: Some(PathBuf::from("/bin/sh")),
            project_root: temp_dir.path().to_path_buf(),
            security_mode: SecurityMode::Unrestricted,
            ..Default::default()
        };
        let tool = ShellTool::new(config);
        let command = format!(
            "echo $$ > '{}'; sleep 30 & echo $! > '{}'",
            leader_pid_file.display(),
            child_pid_file.display()
        );

        let task = tokio::spawn(async move {
            tool.call(json!({
                "command": command,
                "timeout_secs": 30
            }))
            .await
        });

        async fn wait_for_pid(path: &Path) -> Option<i32> {
            for _ in 0..500 {
                if let Ok(contents) = std::fs::read_to_string(path)
                    && let Ok(pid) = contents.trim().parse()
                {
                    return Some(pid);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            None
        }
        let leader_pid = wait_for_pid(&leader_pid_file).await;
        assert!(
            leader_pid.is_some(),
            "shell must publish a parseable process-group leader before cancellation"
        );
        let leader_pid = leader_pid.unwrap_or_default();
        let child_pid = wait_for_pid(&child_pid_file).await;
        assert!(
            child_pid.is_some(),
            "shell must publish a parseable child pid before cancellation"
        );
        let child_pid = child_pid.unwrap_or_default();

        task.abort();
        let _ = task.await;

        let mut survived_cancellation = false;
        for _ in 0..50 {
            survived_cancellation = process_can_execute(child_pid);
            if !survived_cancellation {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        if survived_cancellation {
            // A red regression must still clean up after itself.
            let _ = killpg(Pid::from_raw(leader_pid), Signal::SIGKILL);
        }
        assert!(
            !survived_cancellation,
            "dropping the foreground execution future must contain its process group"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn completed_foreground_shell_reaps_descendant_that_closed_output_pipes() {
        use nix::sys::signal::{Signal, kill, killpg};
        use nix::unistd::Pid;

        let temp_dir = TempDir::new().unwrap();
        let leader_pid_file = temp_dir.path().join("foreground-leader.pid");
        let child_pid_file = temp_dir.path().join("foreground-detached-child.pid");
        let config = ShellConfig {
            enabled: true,
            default_timeout_secs: 30,
            restrict_to_project: false,
            shell: "sh".to_string(),
            shell_path: Some(PathBuf::from("/bin/sh")),
            project_root: temp_dir.path().to_path_buf(),
            security_mode: SecurityMode::Unrestricted,
            ..Default::default()
        };
        let tool = ShellTool::new(config);
        let command = format!(
            "echo $$ > '{}'; (exec >/dev/null 2>&1; trap '' TERM; while :; do sleep 1; done) & echo $! > '{}'; exit 0",
            leader_pid_file.display(),
            child_pid_file.display()
        );

        let call_result = tokio::time::timeout(
            Duration::from_secs(4),
            tool.call(json!({"command": command, "timeout_secs": 30})),
        )
        .await
        .expect("foreground waiter must finish");
        let leader_pid: i32 = std::fs::read_to_string(&leader_pid_file)
            .expect("shell must publish its process-group leader")
            .trim()
            .parse()
            .unwrap();
        let child_pid: i32 = std::fs::read_to_string(&child_pid_file)
            .expect("shell must publish its child pid")
            .trim()
            .parse()
            .unwrap();
        let mut descendant_survived = true;
        for _ in 0..100 {
            descendant_survived = process_can_execute(child_pid);
            if !descendant_survived {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        match call_result {
            Ok(result) => {
                let output: ShellOutput =
                    serde_json::from_value(result.into_json().expect("shell JSON output")).unwrap();
                assert_eq!(output.exit_code, Some(0));
                assert!(!output.timed_out);
                assert!(
                    !descendant_survived,
                    "successful foreground completion requires proven descendant containment"
                );
            }
            Err(error) => {
                assert!(
                    error.to_string().contains("containment"),
                    "unproven containment must surface explicitly: {error}"
                );
                assert_eq!(
                    tool.pending_foreground_containment_count_for_test().await,
                    1,
                    "an error may return only after managed containment ownership is retained"
                );
            }
        }

        if descendant_survived {
            let _ = kill(Pid::from_raw(child_pid), Some(Signal::SIGKILL));
            let _ = killpg(Pid::from_raw(leader_pid), Signal::SIGKILL);
            for _ in 0..100 {
                descendant_survived = process_can_execute(child_pid);
                if !descendant_survived {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        assert!(!descendant_survived, "test cleanup must contain descendant");
        let mut containment_owner_retired = false;
        for _ in 0..100 {
            if tool.pending_foreground_containment_count_for_test().await == 0 {
                containment_owner_retired = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            containment_owner_retired,
            "managed foreground containment owner did not retire after cleanup"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn foreground_containment_failure_hands_armed_group_to_managed_retry_owner() {
        use crate::builtin::shell::process_lifecycle::{ProcessGroupControl, ProcessGroupSignal};
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        struct RefusingKillControl {
            live: AtomicBool,
            signal_count: AtomicUsize,
        }

        impl ProcessGroupControl for RefusingKillControl {
            fn signal(&self, _pgid: i32, signal: ProcessGroupSignal) -> std::io::Result<bool> {
                self.signal_count.fetch_add(1, Ordering::SeqCst);
                match signal {
                    ProcessGroupSignal::Term => Ok(self.live.load(Ordering::SeqCst)),
                    ProcessGroupSignal::Kill => Err(std::io::Error::other(
                        "injected process-group KILL dispatch failure",
                    )),
                }
            }

            fn exists(&self, _pgid: i32) -> std::io::Result<bool> {
                Ok(self.live.load(Ordering::SeqCst))
            }
        }

        let temp_dir = TempDir::new().unwrap();
        let control = Arc::new(RefusingKillControl {
            live: AtomicBool::new(true),
            signal_count: AtomicUsize::new(0),
        });
        let config = ShellConfig {
            enabled: true,
            default_timeout_secs: 30,
            restrict_to_project: false,
            shell: "sh".to_string(),
            shell_path: Some(PathBuf::from("/bin/sh")),
            project_root: temp_dir.path().to_path_buf(),
            security_mode: SecurityMode::Unrestricted,
            ..Default::default()
        };
        let tool = ShellTool::new(config).with_foreground_process_control_for_test(
            control.clone(),
            Duration::ZERO,
            Duration::ZERO,
        );

        let error = tokio::time::timeout(
            Duration::from_secs(2),
            tool.execute_command("exit 0", None, 30),
        )
        .await
        .expect("foreground containment refusal must not hang the caller")
        .expect_err("unproven containment must not return successful output");

        assert!(
            error.to_string().contains("containment"),
            "the caller should receive an explicit containment failure: {error}"
        );
        assert_eq!(
            tool.pending_foreground_containment_count_for_test().await,
            1,
            "return is allowed only after a managed retry owner retains child and armed group"
        );
        assert!(
            control.signal_count.load(Ordering::SeqCst) >= 2,
            "foreground containment must attempt TERM and KILL before quarantine handoff"
        );

        control.live.store(false, Ordering::SeqCst);
        let mut containment_owner_retired = false;
        for _ in 0..100 {
            if tool.pending_foreground_containment_count_for_test().await == 0 {
                containment_owner_retired = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            containment_owner_retired,
            "managed containment retry owner did not retire after absence proof"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn accepted_kill_fence_retains_custody_until_descendant_exit_is_observed() {
        use crate::builtin::shell::process_lifecycle::{ProcessGroupControl, ProcessGroupSignal};
        use crate::builtin::shell::{ProcessCustody, ProcessCustodyScope};
        use nix::sys::signal::{Signal, kill, killpg};
        use nix::unistd::{Pid, getpgid};
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct AcceptedKillWithoutExitNotification {
            signals: AtomicUsize,
        }

        impl ProcessGroupControl for AcceptedKillWithoutExitNotification {
            fn signal(&self, _pgid: i32, _signal: ProcessGroupSignal) -> std::io::Result<bool> {
                // Model successful dispatch before cessation becomes observable.
                // The real fixture descendant is kept alive until the test releases it.
                self.signals.fetch_add(1, Ordering::SeqCst);
                Ok(true)
            }

            fn exists(&self, pgid: i32) -> std::io::Result<bool> {
                match kill(Pid::from_raw(-pgid), None) {
                    Ok(()) => Ok(true),
                    Err(nix::errno::Errno::ESRCH) => Ok(false),
                    Err(error) => Err(std::io::Error::from(error)),
                }
            }
        }

        struct FixtureCleanup {
            readiness: PathBuf,
            armed: bool,
        }

        impl Drop for FixtureCleanup {
            fn drop(&mut self) {
                if !self.armed {
                    return;
                }
                let Ok(readiness) = std::fs::read_to_string(&self.readiness) else {
                    return;
                };
                let mut fields = readiness
                    .split_whitespace()
                    .filter_map(|s| s.parse::<i32>().ok());
                let (Some(leader), Some(descendant)) = (fields.next(), fields.next()) else {
                    return;
                };
                if process_can_execute(descendant)
                    && getpgid(Some(Pid::from_raw(descendant))) == Ok(Pid::from_raw(leader))
                {
                    let _ = killpg(Pid::from_raw(leader), Signal::SIGKILL);
                }
            }
        }

        let temp = TempDir::new().expect("tempdir");
        let readiness = temp.path().join("readiness");
        let mut cleanup = FixtureCleanup {
            readiness: readiness.clone(),
            armed: true,
        };
        let config = ShellConfig {
            enabled: true,
            restrict_to_project: false,
            shell: "sh".to_string(),
            shell_path: Some(PathBuf::from("/bin/sh")),
            project_root: temp.path().to_path_buf(),
            security_mode: SecurityMode::Unrestricted,
            ..Default::default()
        };
        let control = Arc::new(AcceptedKillWithoutExitNotification {
            signals: AtomicUsize::new(0),
        });
        let tool = ShellTool::new(config).with_foreground_process_control_for_test(
            control.clone(),
            Duration::ZERO,
            Duration::ZERO,
        );
        let session_id = meerkat_core::SessionId::new();
        let root = temp.path().join("custody");
        let (custody, _) =
            ProcessCustody::recover_and_open(&root, ProcessCustodyScope::session(&session_id))
                .await
                .expect("open custody");
        tool.job_manager
            .bind_process_custody(custody)
            .expect("bind custody");
        let scope = root.join(session_id.to_string());
        let records = || {
            std::fs::read_dir(&scope)
                .expect("custody directory")
                .filter_map(Result::ok)
                .filter(|entry| entry.path().extension().and_then(|s| s.to_str()) == Some("json"))
                .count()
        };
        let command = format!(
            "/bin/sleep 300 </dev/null >/dev/null 2>&1 & descendant=$!; printf '%s %s\\n' \"$$\" \"$descendant\" > '{}'; exit 0",
            readiness.display(),
        );

        let output = tokio::time::timeout(
            Duration::from_secs(2),
            tool.execute_command(&command, None, 30),
        )
        .await
        .expect("accepted execution fence must not block the call")
        .expect("accepted execution fence preserves the local call result");
        assert_eq!(output.exit_code, Some(0));
        assert!(!output.timed_out);
        assert!(control.signals.load(Ordering::SeqCst) >= 2);
        let ready = std::fs::read_to_string(&readiness).expect("real child readiness");
        let pids = ready
            .split_whitespace()
            .map(|s| s.parse::<i32>().expect("pid"))
            .collect::<Vec<_>>();
        assert_eq!(pids.len(), 2);
        let (leader, descendant) = (pids[0], pids[1]);
        assert_eq!(
            kill(Pid::from_raw(leader), None),
            Err(nix::errno::Errno::ESRCH)
        );
        assert!(
            process_can_execute(descendant),
            "a real descendant must still be alive"
        );
        assert_eq!(
            getpgid(Some(Pid::from_raw(descendant))),
            Ok(Pid::from_raw(leader))
        );
        assert_eq!(
            records(),
            1,
            "kill dispatch must not release durable custody before observed exit"
        );

        killpg(Pid::from_raw(leader), Signal::SIGKILL).expect("release fixture descendant");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if !process_can_execute(descendant) && records() == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("existing exit watcher must release custody after real cessation");
        cleanup.armed = false;
    }

    #[test]
    fn ephemeral_shell_does_not_advertise_detached_execution() {
        let tool = ShellTool::new(ShellConfig::default());
        let args = serde_json::value::RawValue::from_string(
            r#"{"command":"echo test","timeout_secs":7,"background":true}"#.to_string(),
        )
        .unwrap();
        let call = meerkat_core::ToolCallView {
            id: "background",
            name: "shell",
            args: &args,
        };
        let deadlines = meerkat_core::ToolDeadlineChain::new(vec![
            meerkat_core::ToolDeadlineContributor::finite(
                meerkat_core::ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_mins(10),
            ),
        ])
        .unwrap();

        let error = tool
            .resolve_execution_plan(
                call,
                &meerkat_core::ToolExecutionResolutionContext::new(deadlines),
            )
            .expect_err("ephemeral shell must reject detached execution");

        assert!(matches!(
            error,
            meerkat_core::ToolExecutionResolutionError::Contract(
                meerkat_core::ToolExecutionContractError::RequestedModeUnsupported {
                    requested_mode: meerkat_core::ToolExecutionMode::Detached
                }
            )
        ));
    }

    #[tokio::test]
    async fn zero_shell_timeout_is_rejected_as_invalid_arguments() {
        let tool = ShellTool::new(ShellConfig::default());
        let args = serde_json::value::RawValue::from_string(
            r#"{"command":"echo test","timeout_secs":0}"#.to_string(),
        )
        .unwrap();
        let call = meerkat_core::ToolCallView {
            id: "zero",
            name: "shell",
            args: &args,
        };
        let deadlines = meerkat_core::ToolDeadlineChain::new(vec![
            meerkat_core::ToolDeadlineContributor::finite(
                meerkat_core::ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_mins(10),
            ),
        ])
        .unwrap();

        assert!(matches!(
            tool.resolve_execution_plan(
                call,
                &meerkat_core::ToolExecutionResolutionContext::new(deadlines),
            ),
            Err(meerkat_core::ToolExecutionResolutionError::InvalidArguments { .. })
        ));
        assert!(matches!(
            tool.call(json!({"command": "echo test", "timeout_secs": 0}))
                .await,
            Err(BuiltinToolError::InvalidArgs(_))
        ));
    }

    // ==================== Shell Detection Tests ====================

    #[test]
    fn test_shell_tool_detect_nu() {
        let config = ShellConfig::default();
        let tool = ShellTool::new(config);

        // If nu is installed, it should be found. Otherwise fall back or return ShellNotInstalled.
        match tool.find_shell() {
            Ok(path) => {
                assert!(path.exists(), "Resolved shell path should exist");
            }
            Err(ShellError::ShellNotInstalled(details)) => {
                assert!(details.contains("nu"));
            }
            Err(e) => unreachable!("Unexpected error: {}", e),
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_shell_tool_falls_back_when_nu_missing() {
        let temp_dir = TempDir::new().unwrap();
        let fake_shell = temp_dir.path().join("fallback_shell");
        std::fs::write(&fake_shell, "#!/bin/sh\necho test").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake_shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let shell_value = fake_shell.to_string_lossy().to_string();
        let config = ShellConfig::default();
        let result = config
            .resolve_shell_path_auto_in(Some(std::ffi::OsStr::new("")), Some(shell_value.as_str()))
            .expect("fallback shell should resolve");
        assert_eq!(result, fake_shell);
    }

    #[test]
    fn test_shell_tool_explicit_path_takes_priority() {
        let temp_dir = TempDir::new().unwrap();
        // Create a fake shell script
        let fake_shell = temp_dir.path().join("my_shell");
        std::fs::write(&fake_shell, "#!/bin/sh\necho test").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake_shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let config = ShellConfig {
            shell_path: Some(fake_shell.clone()),
            ..Default::default()
        };

        let tool = ShellTool::new(config);
        let result = tool.find_shell();

        assert!(result.is_ok());
        assert_eq!(result.unwrap(), fake_shell);
    }

    #[test]
    fn test_shell_tool_find_shell_custom() {
        let config = ShellConfig {
            shell: "definitely_not_a_real_shell_xyz123".to_string(),
            ..Default::default()
        };
        let result =
            config.resolve_shell_path_auto_in(Some(std::ffi::OsStr::new("")), Some("/bin/sh"));
        match result {
            Err(ShellError::ShellNotInstalled(details)) => {
                assert!(details.contains("definitely_not_a_real_shell_xyz123"));
            }
            Ok(path) => unreachable!("Expected ShellNotInstalled, got Ok({:?})", path),
            Err(e) => unreachable!("Unexpected error: {}", e),
        }
    }

    #[test]
    fn test_shell_tool_not_installed_error() {
        let config = ShellConfig {
            shell: "definitely_not_a_real_shell_xyz123".to_string(),
            shell_path: Some(PathBuf::from("/nonexistent/path/to/shell")),
            ..Default::default()
        };
        let tool = ShellTool::new(config);
        let result = tool
            .config
            .resolve_shell_path_with_fallbacks_in(&[], Some(std::ffi::OsStr::new("")));
        match result {
            Err(ShellError::ShellNotInstalled(details)) => {
                assert!(details.contains("definitely_not_a_real_shell_xyz123"));
            }
            Ok(path) => unreachable!("Expected ShellNotInstalled, got Ok({:?})", path),
            Err(other) => unreachable!("Unexpected error: {}", other),
        }
    }

    // ==================== Synchronous Execution Tests ====================

    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: executes shell commands"]
    async fn integration_real_shell_tool_sync_execute() {
        if skip_if_no_nu() {
            return;
        }

        let temp_dir = TempDir::new().unwrap();
        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());

        let tool = ShellTool::new(config);

        // Simple echo command
        let output = tool.execute_command("echo hello", None, 30).await.unwrap();

        assert!(!output.timed_out);
        assert_eq!(output.exit_code, Some(0));
        assert!(output.stdout.trim().contains("hello"));
        assert!(output.duration_secs >= 0.0);
    }

    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: executes shell commands"]
    async fn integration_real_shell_tool_timeout() {
        if skip_if_no_nu() {
            return;
        }

        let temp_dir = TempDir::new().unwrap();
        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());

        let tool = ShellTool::new(config);

        // Sleep longer than timeout
        let output = tool.execute_command("sleep 10sec", None, 1).await.unwrap();

        assert!(output.timed_out);
        assert!(output.exit_code.is_none());
        assert!(output.duration_secs >= 1.0);
    }

    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: executes shell commands"]
    async fn integration_real_shell_tool_output_format() {
        if skip_if_no_nu() {
            return;
        }

        let temp_dir = TempDir::new().unwrap();
        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());

        let tool = ShellTool::new(config);

        // Command that writes to both stdout and stderr
        let output = tool
            .execute_command("print hello; print -e error", None, 30)
            .await
            .unwrap();

        assert!(!output.timed_out);
        assert!(output.stdout.contains("hello"));
        assert!(output.stderr.contains("error"));
    }

    // ==================== Environment Tests ====================

    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: executes shell commands"]
    async fn integration_real_shell_tool_env_inheritance() {
        if skip_if_no_nu() {
            return;
        }

        let temp_dir = TempDir::new().unwrap();
        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());

        let tool = ShellTool::new(config);

        // Check that HOME is inherited (common env var)
        let output = tool.execute_command("$env.HOME", None, 30).await.unwrap();

        assert!(!output.timed_out);
        assert_eq!(output.exit_code, Some(0));
        // HOME should be set to something
        assert!(!output.stdout.trim().is_empty());
    }

    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: executes shell commands"]
    async fn integration_real_shell_tool_pwd_override() {
        if skip_if_no_nu() {
            return;
        }

        let temp_dir = TempDir::new().unwrap();
        let subdir = temp_dir.path().join("subdir");
        std::fs::create_dir(&subdir).unwrap();

        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        let tool = ShellTool::new(config);

        // Check PWD is set to working_dir
        let output = tool
            .execute_command("$env.PWD", Some(&subdir), 30)
            .await
            .unwrap();

        assert!(!output.timed_out);
        let pwd = output.stdout.trim();
        assert!(
            pwd.contains("subdir"),
            "PWD should contain 'subdir', got: {pwd}"
        );
    }

    // ==================== Tool Call Tests ====================

    #[tokio::test]
    async fn test_shell_tool_call_invalid_args() {
        let temp_dir = TempDir::new().unwrap();
        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        let tool = ShellTool::new(config);

        // Missing required 'command' field
        let result = tool.call(json!({})).await;
        assert!(matches!(result, Err(BuiltinToolError::InvalidArgs(_))));
    }

    /// A delivery projection that accepts every job: the background row below
    /// needs a durable job runtime, not a session to deliver into.
    #[cfg(feature = "integration-real-tests")]
    struct AcceptingDeliveryProjection;

    #[cfg(feature = "integration-real-tests")]
    #[async_trait::async_trait]
    impl crate::builtin::shell::ShellJobDeliveryProjector for AcceptingDeliveryProjection {
        async fn project_job(&self, _job_id: &str) -> Result<(), String> {
            Ok(())
        }
    }

    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: executes shell commands"]
    async fn integration_real_shell_tool_call_background_success() {
        use crate::builtin::shell::types::JobStatus;
        use crate::builtin::shell::{DurableShellJobRuntime, JobId, JobManager};

        // The default shell is Nushell, and the tool falls back to another
        // shell where `nu` is absent. Without a request for Nushell this row
        // runs on whichever shell is found, as before; a run that asked for
        // Nushell must not pass on the fallback, so it fails here.
        let _ = nushell_prerequisite_here();

        // A background launch needs a canonical session, an operation
        // registry and durable stores; without the stores the tool refuses
        // it (`operation_binding_without_durable_storage_rejects_background_shell`).
        let temp_dir = TempDir::new().unwrap();
        let work = temp_dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let config = ShellConfig::with_project_root(work.canonicalize().unwrap());
        let session_id = meerkat_core::types::SessionId::new();
        let job_store: Arc<dyn meerkat_jobs::DetachedJobStore> = Arc::new(
            meerkat_jobs::SqliteDetachedJobStore::open(temp_dir.path().join("jobs.db")).unwrap(),
        );
        let blob_store: Arc<dyn meerkat_core::BlobStore> = Arc::new(
            meerkat_store::FsBlobStore::new(temp_dir.path().join("blobs")),
        );
        let durable = DurableShellJobRuntime::new(
            "test-realm",
            session_id.clone(),
            job_store,
            blob_store,
            Arc::new(AcceptingDeliveryProjection),
        )
        .unwrap();
        let registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let manager = Arc::new(
            JobManager::new(config.clone())
                .bind_canonical_async_ops(session_id, registry)
                .with_durable_job_runtime(durable),
        );
        let tool = ShellTool::with_job_manager(config, Arc::clone(&manager));

        // Try background execution
        let result = tool
            .call(json!({
                "command": "echo test",
                "background": true
            }))
            .await;

        assert!(result.is_ok());
        let val = result.unwrap().into_json().unwrap();
        assert!(val["job_id"].is_string());
        // A durable submission answers before a worker claims the job.
        assert_eq!(val["status"], "queued");

        // The job then runs to its end on the shell the tool resolved: Nushell
        // where it is found (a run that asked for it has it, by the guard
        // above), the fallback shell otherwise.
        let job_id = JobId(val["job_id"].as_str().unwrap().to_string());
        let finished = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let job = manager.get_status(&job_id).await.unwrap().unwrap();
                match job.status {
                    JobStatus::Queued | JobStatus::Running { .. } => {}
                    terminal => break terminal,
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the background job reaches a terminal status");
        assert!(
            matches!(
                &finished,
                JobStatus::Completed { exit_code: Some(0), stdout, .. } if stdout.trim() == "test"
            ),
            "the job ran `echo test` to its end on the shell the tool resolved: {finished:?}"
        );
    }

    #[tokio::test]
    async fn unbound_background_shell_execution_fails_fast() {
        let temp_dir = TempDir::new().unwrap();
        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        let tool = ShellTool::new(config);

        let err = tool
            .call(json!({
                "command": "sleep 60",
                "background": true
            }))
            .await
            .expect_err("unbound background shell must fail");
        assert!(matches!(err, BuiltinToolError::ExecutionFailed(_)));
    }

    #[tokio::test]
    async fn operation_binding_without_durable_storage_rejects_background_shell() {
        let temp_dir = TempDir::new().unwrap();
        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        let registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let manager = Arc::new(
            crate::builtin::shell::job_manager::JobManager::new(config.clone())
                .with_owner_bridge_session_id(meerkat_core::types::SessionId::new())
                .with_ops_registry(Arc::clone(&registry)),
        );
        let tool = ShellTool::with_job_manager(config, manager);

        let error = tool
            .call(json!({
                "command": "sleep 60",
                "background": true
            }))
            .await
            .expect_err("background shell without durable stores must fail closed");
        assert!(error.to_string().contains("durable storage binding"));
    }

    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: executes shell commands"]
    async fn integration_real_shell_tool_call_success() {
        if skip_if_no_nu() {
            return;
        }

        let temp_dir = TempDir::new().unwrap();
        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        let tool = ShellTool::new(config);

        let result = tool
            .call(json!({
                "command": "echo hello"
            }))
            .await
            .unwrap();

        // Parse the output
        let output: ShellOutput = serde_json::from_value(result.into_json().unwrap()).unwrap();
        assert!(!output.timed_out);
        assert_eq!(output.exit_code, Some(0));
        assert!(output.stdout.contains("hello"));
    }

    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: executes shell commands"]
    async fn integration_real_shell_tool_call_with_working_dir() {
        if skip_if_no_nu() {
            return;
        }

        let temp_dir = TempDir::new().unwrap();
        let subdir = temp_dir.path().join("mydir");
        std::fs::create_dir(&subdir).unwrap();

        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        let tool = ShellTool::new(config);

        let result = tool
            .call(json!({
                "command": "pwd",
                "working_dir": "mydir"
            }))
            .await
            .unwrap();

        let output: ShellOutput = serde_json::from_value(result.into_json().unwrap()).unwrap();
        assert!(output.stdout.contains("mydir"));
    }

    #[tokio::test]
    async fn test_shell_tool_call_working_dir_escape() {
        let temp_dir = TempDir::new().unwrap();
        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        let tool = ShellTool::new(config);

        // Try to escape project root
        let result = tool
            .call(json!({
                "command": "echo test",
                "working_dir": "../../../etc"
            }))
            .await;

        assert!(matches!(result, Err(BuiltinToolError::ExecutionFailed(_))));
    }

    // ==================== ShellOutput Tests ====================

    #[test]
    fn test_shell_output_serde_roundtrip() {
        let output = ShellOutput {
            exit_code: Some(0),
            stdout: "hello world".to_string(),
            stderr: "".to_string(),
            timed_out: false,
            duration_secs: 1.234,
            stdout_lossy: false,
            stderr_lossy: false,
            placement: None,
        };

        let json = serde_json::to_string(&output).unwrap();
        let parsed: ShellOutput = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.exit_code, output.exit_code);
        assert_eq!(parsed.stdout, output.stdout);
        assert_eq!(parsed.stderr, output.stderr);
        assert_eq!(parsed.timed_out, output.timed_out);
        assert!((parsed.duration_secs - output.duration_secs).abs() < f64::EPSILON);
        assert_eq!(parsed.stdout_lossy, output.stdout_lossy);
        assert_eq!(parsed.stderr_lossy, output.stderr_lossy);
        assert_eq!(parsed.placement, None);
    }

    #[test]
    fn test_shell_output_timeout_format() {
        let output = ShellOutput {
            exit_code: None,
            stdout: "partial output".to_string(),
            stderr: "".to_string(),
            timed_out: true,
            duration_secs: 30.0,
            stdout_lossy: false,
            stderr_lossy: false,
            placement: None,
        };

        let json_value = serde_json::to_value(&output).unwrap();

        assert!(json_value["timed_out"].as_bool().unwrap());
        assert!(json_value["exit_code"].is_null());
    }

    // ==================== Regression Tests ====================

    /// Regression test: timeout should be enforced for sync execution
    ///
    /// Commands that run longer than the specified timeout should be
    /// terminated and return timed_out: true in the output.
    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: executes shell commands"]
    async fn integration_real_timeout_enforced_sync() {
        if skip_if_no_nu() {
            return;
        }

        let temp_dir = TempDir::new().unwrap();
        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());

        let tool = ShellTool::new(config);

        // Execute a command that sleeps longer than timeout
        let result = tool
            .call(json!({
                "command": "sleep 10sec",
                "timeout_secs": 1
            }))
            .await;

        assert!(
            result.is_ok(),
            "Timeout should return Ok with timed_out flag"
        );

        let output: ShellOutput =
            serde_json::from_value(result.unwrap().into_json().unwrap()).unwrap();

        assert!(output.timed_out, "Command should have timed out");
        assert!(
            output.exit_code.is_none(),
            "Exit code should be None for timed out command"
        );
        assert!(
            output.duration_secs >= 1.0,
            "Duration should be at least 1 second, got {}",
            output.duration_secs
        );
    }

    /// Regression test: non-UTF-8 output should be handled gracefully
    ///
    /// Commands that produce non-UTF-8 bytes should not crash and should
    /// use lossy UTF-8 conversion.
    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: executes shell commands"]
    async fn integration_real_non_utf8_output() {
        let temp_dir = TempDir::new().unwrap();
        let mut config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        config.shell = "sh".to_string();

        let tool = ShellTool::new(config);

        // Using printf to output raw bytes that are invalid UTF-8
        // \xff\xfe are invalid UTF-8 sequences
        let result = tool
            .call(json!({
                "command": r"printf '\xff\xfe'"
            }))
            .await;

        // Should not panic or error - lossy conversion should handle it
        assert!(
            result.is_ok(),
            "Non-UTF-8 output should be handled gracefully: {result:?}"
        );

        let output: ShellOutput =
            serde_json::from_value(result.unwrap().into_json().unwrap()).unwrap();

        assert!(!output.timed_out, "Should not timeout");
        assert_eq!(output.exit_code, Some(0), "Exit code should be 0");
    }

    /// Regression test: long output should be captured completely
    ///
    /// Commands with large output should capture all of it (within reason).
    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: executes shell commands"]
    async fn integration_real_long_output_captured() {
        if skip_if_no_nu() {
            return;
        }

        let temp_dir = TempDir::new().unwrap();
        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());

        let tool = ShellTool::new(config);

        // Generate a lot of output (1000 lines)
        let result = tool
            .call(json!({
                "command": "1..1000 | each { |i| $'Line ($i)' } | str join (char newline)"
            }))
            .await;

        assert!(result.is_ok(), "Long output command should succeed");

        let output: ShellOutput =
            serde_json::from_value(result.unwrap().into_json().unwrap()).unwrap();

        assert!(!output.timed_out, "Should not timeout");
        assert_eq!(output.exit_code, Some(0), "Exit code should be 0");

        // Verify we captured many lines (at least the end)
        assert!(
            output.stdout.contains("Line 1000"),
            "Should contain the last line: {}...",
            &output.stdout[output.stdout.len().saturating_sub(100)..]
        );
    }

    /// Regression test: multiple parallel sync executions don't block each other
    ///
    /// Multiple sync tool calls should be able to run concurrently via tokio.
    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: executes shell commands"]
    async fn integration_real_sync_parallel_execution() {
        use std::time::Instant;

        let temp_dir = TempDir::new().unwrap();
        let mut config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        config.shell = "sh".to_string();

        let tool = ShellTool::new(config);

        let start = Instant::now();

        // Run 3 commands that each sleep for 1 second concurrently
        let (r1, r2, r3) = tokio::join!(
            tool.call(json!({"command": "sleep 1 && echo done1"})),
            tool.call(json!({"command": "sleep 1 && echo done2"})),
            tool.call(json!({"command": "sleep 1 && echo done3"})),
        );

        let elapsed = start.elapsed();

        // All should succeed
        assert!(r1.is_ok(), "First command should succeed");
        assert!(r2.is_ok(), "Second command should succeed");
        assert!(r3.is_ok(), "Third command should succeed");

        // If truly parallel, should complete in ~1 second, not ~3 seconds
        // Allow some slack for overhead
        assert!(
            elapsed.as_secs() < 3,
            "Parallel execution should complete faster than sequential: {elapsed:?}"
        );
    }

    // ==================== Truncation Tests ====================
    // Capture and bounding are unit-tested in `super::super::output`; these
    // run real commands through the tool.

    #[cfg(unix)]
    fn sh_tool_with_cap(project_root: &Path, max_output_chars: usize) -> ShellTool {
        ShellTool::new(ShellConfig {
            enabled: true,
            default_timeout_secs: 30,
            restrict_to_project: false,
            shell: "sh".to_string(),
            shell_path: Some(PathBuf::from("/bin/sh")),
            project_root: project_root.to_path_buf(),
            security_mode: SecurityMode::Unrestricted,
            max_output_chars,
            ..Default::default()
        })
    }

    /// A tool's child never reads the host's stdin: in a stdio JSON-RPC host
    /// (`rkat-rpc`) stdin is the protocol transport, and a command that reads
    /// it consumed protocol frames. With the host's stdin a pipe holding a
    /// frame, a command that reads stdin gets EOF at once and the frame is
    /// still there afterwards.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_shell_command_never_reads_the_host_stdin() {
        use std::io::{Read, Write};
        use std::os::fd::AsRawFd;
        const FRAME: &[u8] = b"{\"jsonrpc\":\"2.0\",\"id\":1}\n";

        let (mut reader, mut writer) = std::os::unix::net::UnixStream::pair().unwrap();
        writer.write_all(FRAME).unwrap();
        // Swap the process's stdin for the socket holding the frame, keeping
        // the original to restore. nextest runs each test in its own process.
        let saved = nix::unistd::dup(0).unwrap();
        nix::unistd::dup2(reader.as_raw_fd(), 0).unwrap();

        let temp_dir = TempDir::new().unwrap();
        let tool = sh_tool_with_cap(temp_dir.path(), 1_000);
        let output = tool
            .execute_command("head -c 1; echo exit=$?", None, 10)
            .await;

        nix::unistd::dup2(saved, 0).unwrap();
        nix::unistd::close(saved).unwrap();
        let output = output.unwrap();
        assert!(!output.timed_out, "reading stdin must not block");
        assert_eq!(
            output.stdout, "exit=0\n",
            "the command reads EOF from stdin, never the host's frame"
        );
        drop(writer);
        let mut left = Vec::new();
        reader.read_to_end(&mut left).unwrap();
        assert_eq!(left, FRAME, "the host's stdin frame was not consumed");
    }

    /// The number after `prefix` in `text`.
    #[cfg(unix)]
    fn number_after(text: &str, prefix: &str) -> usize {
        let start = text.find(prefix).expect("marker names the line") + prefix.len();
        text[start..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .unwrap()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn valid_utf8_output_longer_than_the_head_capture_is_not_flagged_lossy() {
        // Regression: the head capture is cut at 4 * max_output_chars bytes,
        // here inside a three-byte box-drawing character, and valid output
        // was reported as invalid UTF-8.
        let temp_dir = TempDir::new().unwrap();
        let file = temp_dir.path().join("tree.txt");
        std::fs::write(
            &file,
            "\u{251c}\u{2500}\u{2500} dep v1.0.0\n".repeat(20_000),
        )
        .unwrap();
        let tool = sh_tool_with_cap(temp_dir.path(), 40_000);
        let output = tool
            .execute_command("cat tree.txt", None, 30)
            .await
            .unwrap();
        assert_eq!(output.exit_code, Some(0));
        assert!(
            !output.stdout_lossy,
            "valid UTF-8 must not be flagged lossy"
        );
        assert!(!output.stdout.contains('\u{FFFD}'));
        assert!(!output.render_for_model().contains("invalid UTF-8"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn truncation_marker_line_numbers_page_the_omitted_middle() {
        let temp_dir = TempDir::new().unwrap();
        let tool = sh_tool_with_cap(temp_dir.path(), 1_000);
        // Line N of the output is the number N.
        let command = "i=1; while [ $i -le 5000 ]; do echo $i; i=$((i+1)); done";
        let output = tool.execute_command(command, None, 30).await.unwrap();
        let stdout = output.stdout;
        let marker_at = stdout.find("\n[... ").unwrap();
        let head_lines: Vec<&str> = stdout[..marker_at].lines().collect();
        let after_marker = &stdout[marker_at + 1..];
        let tail_lines: Vec<&str> = after_marker[after_marker.find("...]\n").unwrap() + 5..]
            .lines()
            .collect();

        // The example marker in docs/reference/builtin-tools.mdx.
        assert!(
            stdout.contains(
                "[... lines 153-4900 of 5000 omitted (4748 lines, 22893 of 23893 characters); \
                 the head ends at line 152 and the tail starts at line 4901. \
                 To see them, re-run the command piped through `sed -n '153,4900p'`, \
                 or narrow it with `grep -n`. ...]"
            ),
            "{stdout}"
        );
        let head_end = number_after(&stdout, "the head ends at line ");
        let tail_start = number_after(&stdout, "the tail starts at line ");
        assert_eq!(head_lines.first(), Some(&"1"));
        assert_eq!(head_lines.last(), Some(&head_end.to_string().as_str()));
        assert_eq!(tail_lines.first(), Some(&tail_start.to_string().as_str()));
        assert_eq!(tail_lines.last(), Some(&"5000"));
        assert!(stdout.contains(&format!(
            "[... lines {}-{} of 5000 omitted ({} lines,",
            head_end + 1,
            tail_start - 1,
            tail_start - head_end - 1
        )));

        // The suggested command pages exactly the omitted lines.
        let from = number_after(&stdout, "sed -n '");
        let to = number_after(&stdout, &format!("sed -n '{from},"));
        assert_eq!((from, to), (head_end + 1, tail_start - 1));
        let paged = tool
            .execute_command(&format!("{command} | sed -n '{from},{to}p'"), None, 30)
            .await
            .unwrap()
            .stdout;
        assert!(paged.starts_with(&format!("{from}\n")), "{paged}");
        assert!(paged.ends_with(&format!("\n{to}\n")), "{paged}");
    }

    fn rendered(exit_code: Option<i32>, stdout: &str, stderr: &str, timed_out: bool) -> String {
        ShellOutput {
            exit_code,
            stdout: stdout.to_string(),
            stderr: stderr.to_string(),
            timed_out,
            duration_secs: 0.25,
            stdout_lossy: false,
            stderr_lossy: false,
            placement: None,
        }
        .render_for_model()
    }

    #[test]
    fn render_for_model_is_compact_text() {
        assert_eq!(
            rendered(Some(0), "a \"quoted\" line\n", "", false),
            "exit code 0 (0.2s)\na \"quoted\" line"
        );
        assert_eq!(
            rendered(Some(0), "", "", false),
            "exit code 0 (0.2s)\n(no output)"
        );
        assert_eq!(
            rendered(Some(127), "", "sh: 1: rg: not found\n", false),
            "exit code 127 (0.2s)\n[stderr]\nsh: 1: rg: not found"
        );
        assert_eq!(
            rendered(None, "partial\n", "", true),
            "timed out after 0.2s; the process was terminated\npartial"
        );
        let text = rendered(Some(1), "out", "err", false);
        assert!(!text.contains("placement"));
        assert!(!text.contains("duration_secs"));
    }

    // ==================== Regression Tests for Task #11: Shell Detection ====================

    /// Regression test for Task #11: Shell detection with explicit shell_path
    ///
    /// Verifies that when shell_path is explicitly set in config and the path exists,
    /// it is used directly without falling back to other detection methods.
    #[test]
    fn test_shell_detection_explicit_path() {
        let temp_dir = TempDir::new().unwrap();

        // Create a fake shell executable
        let fake_shell = temp_dir.path().join("my_shell");
        std::fs::write(&fake_shell, "#!/bin/sh\necho fake").unwrap();

        let mut config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        config.shell_path = Some(fake_shell.clone());

        let tool = ShellTool::new(config);
        let result = tool.find_shell();

        assert!(result.is_ok());
        assert_eq!(result.unwrap(), fake_shell);
    }

    /// Regression test for Task #11: Shell detection does not fall back to env var
    ///
    /// Verifies that when configured shell is not found, the SHELL env var is ignored.
    #[test]
    fn test_shell_detection_env_fallback() {
        let config = ShellConfig {
            shell: "definitely_not_a_real_shell_xyz123".to_string(),
            ..Default::default()
        };
        let result =
            config.resolve_shell_path_auto_in(Some(std::ffi::OsStr::new("")), Some("/bin/sh"));
        match result {
            Err(ShellError::ShellNotInstalled(details)) => {
                assert!(details.contains("definitely_not_a_real_shell_xyz123"));
            }
            Ok(path) => unreachable!("Expected ShellNotInstalled, got Ok({:?})", path),
            Err(e) => unreachable!("Unexpected error: {:?}", e),
        }
    }

    /// Regression test for Task #11: Shell detection does not use platform fallbacks
    ///
    /// Verifies that platform-specific fallback shells are not used when configured
    /// shell is not found.
    #[test]
    fn test_shell_detection_platform_fallbacks() {
        // Use a shell that definitely doesn't exist
        let config = ShellConfig {
            shell: "nonexistent_shell_xyz123".to_string(),
            ..Default::default()
        };

        let tool = ShellTool::new(config);
        let result = tool.find_shell();

        match result {
            Err(ShellError::ShellNotInstalled(details)) => {
                assert!(details.contains("nonexistent_shell_xyz123"));
            }
            Ok(path) => unreachable!("Expected ShellNotInstalled, got Ok({:?})", path),
            Err(e) => unreachable!("Unexpected error: {:?}", e),
        }
    }

    /// Regression test for Task #11: ShellNotInstalled error includes details
    ///
    /// Verifies that when no shell is found, the error includes all paths that were tried.
    #[test]
    fn test_shell_detection_error_includes_tried() {
        // Configure with nonexistent explicit path and nonexistent shell name
        let config = ShellConfig {
            shell: "completely_fake_shell_abc".to_string(),
            shell_path: Some(PathBuf::from("/nonexistent/path/to/shell")),
            ..Default::default()
        };

        let tool = ShellTool::new(config);
        let result = tool.find_shell();

        match result {
            Err(ShellError::ShellNotInstalled(details)) => {
                assert!(
                    details.contains("completely_fake_shell_abc"),
                    "Should include requested shell in details: {details:?}"
                );
                assert!(
                    details.contains("nonexistent"),
                    "Should include explicit path in details: {details:?}"
                );
            }
            Ok(path) => unreachable!("Expected ShellNotInstalled, got Ok({:?})", path),
            Err(e) => unreachable!("Unexpected error type: {:?}", e),
        }
    }

    // ==================== Security Validation Integration Tests ====================

    /// Test that commands are blocked when not in allowlist
    #[tokio::test]
    async fn test_shell_tool_blocks_unauthorized() {
        let temp_dir = TempDir::new().unwrap();
        let mut config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        config.security_mode = SecurityMode::AllowList;
        config.security_patterns = vec!["ls".to_string()];
        let tool = ShellTool::new(config);

        let result = tool
            .call(json!({
                "command": "rm -rf /"
            }))
            .await;

        assert!(result.is_err(), "Unauthorized command should be blocked");
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("Security policy violation"),
            "Error should mention policy violation: {err}"
        );
    }

    /// Test that authorized commands pass validation
    #[test]
    fn test_shell_tool_allows_authorized() {
        let temp_dir = TempDir::new().unwrap();
        let mut config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        config.security_mode = SecurityMode::AllowList;
        config.security_patterns = vec!["echo *".to_string()];

        let result = config.check_allowlist("echo hello");
        assert!(result.is_ok(), "Authorized command should be allowed");
    }

    // ==================== P2 Regression Tests: Nushell Pipeline Support ====================

    /// Regression test for P2: Nushell pipelines must work correctly
    ///
    /// Commands with pipes like `echo hello | cat` should execute as pipelines,
    /// not have the `|` become a literal argument to echo.
    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: executes shell commands"]
    async fn integration_real_nushell_pipeline_works() {
        if skip_if_no_nu() {
            return;
        }

        let temp_dir = TempDir::new().unwrap();
        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        let tool = ShellTool::new(config);

        // A simple pipeline: echo produces output, cat passes it through
        let result = tool
            .call(json!({
                "command": "echo hello | cat"
            }))
            .await;

        assert!(
            result.is_ok(),
            "Pipeline command should succeed: {result:?}"
        );

        let output: ShellOutput =
            serde_json::from_value(result.unwrap().into_json().unwrap()).unwrap();
        assert!(!output.timed_out, "Should not timeout");
        assert_eq!(output.exit_code, Some(0), "Exit code should be 0");

        // The key assertion: output should contain "hello"
        // If the pipe is broken (treated as literal arg), we'd get "hello | cat" or similar
        assert!(
            output.stdout.trim() == "hello",
            "Pipeline should work correctly. Expected 'hello', got: '{}'",
            output.stdout.trim()
        );
    }

    /// Regression test for P2: Nushell redirections must work correctly
    ///
    /// Commands with redirections like `echo hello | save file.txt` should write to files,
    /// not have the `|` become a literal argument.
    #[tokio::test]
    #[cfg(feature = "integration-real-tests")]
    #[ignore = "integration-real: executes shell commands"]
    async fn integration_real_nushell_redirection_works() {
        if skip_if_no_nu() {
            return;
        }

        let temp_dir = TempDir::new().unwrap();
        let config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        let tool = ShellTool::new(config);

        let output_file = temp_dir.path().join("output.txt");

        // Use Nushell's save command for redirection (more portable than >)
        let result = tool
            .call(json!({
                "command": format!("'hello from nushell' | save {}", output_file.display())
            }))
            .await;

        assert!(
            result.is_ok(),
            "Redirection command should succeed: {result:?}"
        );

        let output: ShellOutput =
            serde_json::from_value(result.unwrap().into_json().unwrap()).unwrap();
        assert_eq!(output.exit_code, Some(0), "Exit code should be 0");

        // Verify the file was actually created with the content
        let content = std::fs::read_to_string(&output_file).expect("Output file should exist");
        assert!(
            content.trim() == "hello from nushell",
            "File should contain the expected content, got: '{}'",
            content.trim()
        );
    }
}
