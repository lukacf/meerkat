//! Custody-aware spawning shared by every shell spawner (foreground calls,
//! background jobs, monitors).
//!
//! With durable custody bound, the process is reserved before spawn, runs
//! behind the spawn gate until its leader is recorded, and its process-group
//! guard exists before the gate opens. Without custody (unsupported
//! platform, or no realm runtime root) the group is still registered as live
//! so a custody recovery in this process never mistakes it for an earlier
//! incarnation's tool.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

use meerkat_core::auth::ShellSecretSlotRefusal;
use meerkat_sandbox::{CompiledConfinement, ConfinementRefusal, ProcessChild};
use tokio::process::Command;

use super::config::{ShellConfig, ShellConfinement};

use super::custody_types::ToolProcessSpawner;
use super::process_lifecycle::OwnedProcessGroup;

/// Compiled once from the manager's immutable host configuration.
#[derive(Debug, Clone)]
pub(super) enum ConfinementBinding {
    TrustedHost,
    Required(Result<Arc<CompiledConfinement>, ConfinementRefusal>),
}

impl ConfinementBinding {
    pub(super) fn new(config: &ShellConfinement) -> Self {
        match config {
            ShellConfinement::TrustedHost => Self::TrustedHost,
            ShellConfinement::Required { requirement } => {
                Self::Required(CompiledConfinement::compile(requirement).map(Arc::new))
            }
        }
    }
}

/// Durable custody available to a spawner, if any.
#[derive(Debug, Clone, Default)]
pub(super) struct CustodyBinding {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    custody: Option<Arc<super::custody::ProcessCustody>>,
}

impl CustodyBinding {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn new(custody: Option<Arc<super::custody::ProcessCustody>>) -> Self {
        Self { custody }
    }
}

/// Custody held for one spawned process group.
#[derive(Debug, Default)]
pub(super) struct CustodyHold {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    guard: Option<super::custody::CustodyGuard>,
}

impl CustodyHold {
    /// Keep the record until kernel exit notification proves the group exited.
    /// An accepted kill is an execution fence, not an observed exit.
    pub(super) fn retain(self) {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(guard) = self.guard {
            guard.settle_when_exited();
        }
    }
}

/// What a custody record says about the process it guards.
pub(super) struct SpawnIdentity<'a> {
    pub(super) spawner: ToolProcessSpawner,
    pub(super) tool_call_id: Option<&'a str>,
    pub(super) run_id: Option<&'a meerkat_core::RunId>,
}

/// A process spawned in custody, with its group guard.
pub(super) struct SpawnedInCustody {
    pub(super) child: ProcessChild,
    pub(super) process_group: OwnedProcessGroup,
    pub(super) hold: CustodyHold,
    /// The write of the call's standard-input text, when it gave one. The
    /// owner keeps it for as long as it waits for the process.
    pub(super) stdin_feed: StdinFeed,
}

/// The write of a call's standard-input text into its process.
///
/// The text is written while the command runs and the pipe is closed after
/// it, so the command reads the text and then end of input. A command that
/// exits, or closes its input, before it read all of it ends the write with
/// a broken pipe: that is the command's choice, not a failure of the call.
/// Dropping the feed stops a write nothing reads any more.
///
/// The write goes into a pipe whose reader may be gone. A Rust binary ignores
/// SIGPIPE, so the write ends with an error; a host that embeds the library
/// with SIGPIPE at its default action gets that signal, as it does from the
/// other stdio transports.
#[derive(Debug, Default)]
pub(super) struct StdinFeed {
    writer: Option<tokio::task::JoinHandle<()>>,
}

impl StdinFeed {
    fn start(pipe: Option<tokio::process::ChildStdin>, text: Option<&[u8]>) -> Self {
        let (Some(mut pipe), Some(text)) = (pipe, text) else {
            return Self::default();
        };
        let text = text.to_vec();
        Self {
            writer: Some(tokio::spawn(async move {
                use tokio::io::AsyncWriteExt as _;
                if pipe.write_all(&text).await.is_ok() {
                    let _ = pipe.shutdown().await;
                }
            })),
        }
    }
}

impl Drop for StdinFeed {
    fn drop(&mut self) {
        if let Some(writer) = self.writer.take() {
            writer.abort();
        }
    }
}

/// The pipe a launch that was given standard-input text must have. Both
/// piped modes give one, so a launch without it is at fault and is refused
/// before anything is written. Behind the custody gate that is before the
/// gate's release, so the command never runs. An ungated launch has already
/// started by then: it is ended with its handle, which kills the direct
/// child, without the group termination a refused gated entry gets.
fn stdin_pipe(
    child: &mut ProcessChild,
    wanted: bool,
) -> std::io::Result<Option<tokio::process::ChildStdin>> {
    if !wanted {
        return Ok(None);
    }
    child.take_stdin().map(Some).ok_or_else(|| {
        std::io::Error::other(
            "the launch was given standard-input text but has no pipe to write it to",
        )
    })
}

/// The shell program's name as a launch kind: its file name without an
/// extension.
fn program_name(program: &Path) -> Option<&str> {
    program.file_stem().and_then(OsStr::to_str)
}

/// Whether a call's text on standard input is given to this shell program.
/// sh, bash and zsh hand their standard input to the command they run;
/// Nushell does with the flag [`shell_arguments`] adds. Any other program is
/// not known to, so a call that gives text is refused for it instead of
/// running without the text.
pub(super) fn takes_stdin(program: &Path) -> bool {
    matches!(program_name(program), Some("sh" | "bash" | "zsh" | "nu"))
}

/// What a caller is told when [`takes_stdin`] refuses its text.
pub(super) fn stdin_not_taken(program: &Path) -> String {
    format!(
        "stdin is not taken with the shell program `{}`: the text is given only to sh, \
         bash, zsh and Nushell. Write the text to a file and have the command read that \
         file.",
        program
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default()
    )
}

/// The arguments one command is launched with: `-c <command>`.
///
/// Nushell launched with `-c` hands its standard input to an external
/// command but gives its own commands no input; with `--stdin` the text is
/// also the command's `$in`. The flag is added only when the call gave text,
/// so a launch without text is what it was.
pub(super) fn shell_arguments(program: &Path, command: &str, stdin_given: bool) -> Vec<OsString> {
    let mut arguments = Vec::with_capacity(3);
    if stdin_given && program_name(program) == Some("nu") {
        arguments.push(OsString::from("--stdin"));
    }
    arguments.push(OsString::from("-c"));
    arguments.push(OsString::from(command));
    arguments
}

/// The environment of one launch.
pub(super) struct LaunchEnvironment {
    /// Every variable the launch sets.
    pub(super) variables: BTreeMap<OsString, OsString>,
    /// The launch starts from an empty environment: its session declares
    /// secret slots.
    pub(super) clear_host_environment: bool,
    /// The slot values this launch injected, longest first, and each value
    /// that ends with line ends once more without them. Its output and its
    /// records never show them: each is replaced before the output is
    /// bounded (`CapturedStream::bounded_text_redacted`), and in each line of
    /// a stream that is read by line (`redact_line`). Exact text only.
    pub(super) slot_values: Vec<String>,
}

/// A secret-slot refusal carried through the io error channel so the shell
/// tool surface can recover the typed refusal. Nothing was launched.
#[derive(Debug)]
pub(crate) struct SecretSlotsRefused(pub(crate) ShellSecretSlotRefusal);

impl SecretSlotsRefused {
    /// The refusal as the tool result an agent reads: its kind and, where it
    /// names one, the slot. Never a value.
    pub(crate) fn tool_error(&self) -> meerkat_core::ToolError {
        let mut data = serde_json::json!({
            "kind": "shell_secret_slot_refused",
            "refusal": self.0.kind(),
        });
        if let Some(slot) = self.0.slot() {
            data["slot"] = serde_json::Value::from(slot.as_str());
        }
        meerkat_core::ToolError::ExecutionFailedWithData {
            message: self.0.to_string(),
            data,
        }
    }
}

impl std::fmt::Display for SecretSlotsRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

impl std::error::Error for SecretSlotsRefused {}

impl From<ShellSecretSlotRefusal> for super::config::ShellError {
    fn from(refusal: ShellSecretSlotRefusal) -> Self {
        Self::Io(std::io::Error::other(SecretSlotsRefused(refusal)))
    }
}

/// A custody's refusal as the launch takes it. A slot it names must be one
/// the launch asked for: any other name is a text the custody chose, so the
/// refusal is taken by kind alone and that name goes no further. The slot is
/// the only text a refusal carries today; a refusal variant that ever
/// carries another text of a custody's needs its own place here.
fn refusal_about_asked_slots(
    refusal: ShellSecretSlotRefusal,
    asked: &std::collections::BTreeSet<meerkat_core::auth::ShellSecretSlotName>,
) -> ShellSecretSlotRefusal {
    let names_another = refusal.slot().is_some_and(|slot| !asked.contains(slot));
    if names_another {
        ShellSecretSlotRefusal::Unavailable
    } else {
        refusal
    }
}

/// Resolve one launch's environment: the working directory, the configured
/// per-agent variables and, for a session that declares secret slots, each
/// slot's value read from custody now and the host variables its host allows
/// by name. Such a launch starts from an empty environment; a declared slot
/// with no value refuses it before anything is spawned, and a slot's value
/// is never a configured or a host value of the same name.
///
/// No confined launch reads an ambient value here, whatever its session
/// declares: `confinement` is the launch's own, and under a required one the
/// host variables are not read. A session that declares no slot reads no
/// ambient value either: its trusted launch inherits the host's environment
/// as before.
pub(super) async fn environment(
    config: &ShellConfig,
    slots: &super::config::ShellSecretSlots,
    directory: &Path,
    confinement: &ConfinementBinding,
) -> Result<LaunchEnvironment, ShellSecretSlotRefusal> {
    let mut variables = BTreeMap::from([(OsString::from("PWD"), directory.as_os_str().to_owned())]);
    let clear_host_environment = !slots.declared.is_empty();
    let confined = matches!(confinement, ConfinementBinding::Required(_));
    let mut slot_values = Vec::new();
    let resolved = if clear_host_environment {
        let custody = slots
            .custody
            .as_ref()
            .ok_or(ShellSecretSlotRefusal::NoCustody)?;
        let resolved = custody
            .resolve(&slots.declared)
            .await
            .map_err(|refusal| refusal_about_asked_slots(refusal, &slots.declared))?;
        if !confined {
            for name in &slots.inherit {
                if let Some(value) = std::env::var_os(name) {
                    variables.insert(OsString::from(name.as_str()), value);
                }
            }
        }
        Some(resolved)
    } else {
        None
    };
    variables.extend(
        config
            .env_vars
            .iter()
            .map(|(key, value)| (OsString::from(key.as_str()), OsString::from(value.as_str()))),
    );
    if let Some(resolved) = resolved {
        let values: BTreeMap<&str, &str> = resolved.expose().collect();
        // Exactly the declared slots are injected, each with a value: a
        // custody answer that lacks one does not launch.
        for slot in &slots.declared {
            match values.get(slot.as_str()) {
                Some(value) if !value.is_empty() => {
                    variables.insert(OsString::from(slot.as_str()), OsString::from(*value));
                    slot_values.push((*value).to_owned());
                    if let Some(kept) = super::output::without_trailing_line_ends(value) {
                        slot_values.push(kept.to_owned());
                    }
                }
                _ => return Err(ShellSecretSlotRefusal::NotStored { slot: slot.clone() }),
            }
        }
    }
    slot_values.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    slot_values.dedup();
    Ok(LaunchEnvironment {
        variables,
        clear_host_environment,
        slot_values,
    })
}

/// The single native entry step for a reviewed shell call, run after every
/// local launch preparation step (confinement binding, custody reservation)
/// and immediately before the process spawn. `None` for spawns that are not
/// a new tool-call effect (recovery, host-only helpers).
pub(crate) type EntryHook<'a> =
    Option<&'a (dyn Fn() -> Result<(), meerkat_core::ToolError> + Send + Sync)>;

/// A native entry refusal carried through the io error channel so the shell
/// tool surface can recover the exact typed tool error.
#[derive(Debug)]
pub(crate) struct ReviewedEntryRefused(pub(crate) meerkat_core::ToolError);

impl std::fmt::Display for ReviewedEntryRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

impl std::error::Error for ReviewedEntryRefused {}

pub(super) fn enter_physical(entry: EntryHook<'_>) -> std::io::Result<()> {
    if let Some(enter) = entry {
        enter().map_err(|refusal| std::io::Error::other(ReviewedEntryRefused(refusal)))?;
    }
    Ok(())
}

/// Exact launch data assembled from the host configuration and this invocation.
pub(super) struct ShellLaunch<'a> {
    pub(super) program: &'a OsStr,
    pub(super) args: &'a [OsString],
    pub(super) directory: &'a Path,
    pub(super) environment: &'a BTreeMap<OsString, OsString>,
    /// The launch starts from an empty environment: only `environment`
    /// reaches the process. A confined launch never inherits and ignores it.
    pub(super) clear_host_environment: bool,
    /// Text the call gave for the command's standard input, if any.
    pub(super) stdin: Option<&'a [u8]>,
}

/// Spawn one exact shell launch and establish its group before releasing custody.
/// Required confinement never passes through a mutable command builder.
///
/// A tool's child never shares the host's stdin, which in a stdio JSON-RPC
/// host is the protocol transport. Without text from its call the child's
/// stdin is `/dev/null`: trusted launches set null stdin below; confined
/// launches use null stdin through `SpawnIo::default`, including their
/// custody-gated prologue. With text, stdin is a pipe of the launch's own
/// that holds exactly that text and is then closed. The custody gate reads
/// its own descriptor, never stdin, so the text reaches the command whole.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    allow(unused_variables)
)]
pub(super) async fn spawn_in_custody(
    binding: &CustodyBinding,
    identity: SpawnIdentity<'_>,
    confinement: &ConfinementBinding,
    launch: ShellLaunch<'_>,
    entry: EntryHook<'_>,
    make_group: impl FnOnce(&ProcessChild) -> OwnedProcessGroup,
) -> std::io::Result<SpawnedInCustody> {
    let ShellLaunch {
        program,
        args,
        directory,
        environment,
        clear_host_environment,
        stdin,
    } = launch;
    let piped_stdin = stdin.is_some();
    match confinement {
        ConfinementBinding::Required(compiled) => {
            let compiled = compiled
                .as_ref()
                .map_err(|error| std::io::Error::other(*error))?;
            let launch = meerkat_sandbox::ProcessLaunchSpec::new(
                program.into(),
                args.to_vec(),
                directory.to_owned(),
                environment.clone(),
            )
            .map_err(std::io::Error::other)?;
            let prepared = compiled
                .bind_launch(launch)
                .map_err(std::io::Error::other)?;
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                let streams = meerkat_sandbox::SpawnIo {
                    stdin: if piped_stdin {
                        meerkat_sandbox::StdioMode::Piped
                    } else {
                        meerkat_sandbox::StdioMode::Null
                    },
                    ..meerkat_sandbox::SpawnIo::default()
                };
                if let Some(custody) = binding.custody.as_ref() {
                    let gate = custody
                        .prepare_gated_spawn(
                            identity.spawner,
                            identity.tool_call_id,
                            identity.run_id,
                        )
                        .await
                        .map_err(std::io::Error::other)?;
                    let mut child = gate.spawn_confined_with_io(prepared, streams)?;
                    let pipe = stdin_pipe(&mut child, piped_stdin)?;
                    let spawned = finish_gated_spawn(gate, child, entry, make_group).await?;
                    return Ok(spawned.feeding(pipe, stdin));
                }
                enter_physical(entry)?;
                let mut child: ProcessChild = prepared.spawn_with_io(streams)?.into();
                let pipe = stdin_pipe(&mut child, piped_stdin)?;
                Ok(finish_ungated_spawn(child, make_group).feeding(pipe, stdin))
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            {
                let _ = (prepared, binding, identity, entry, make_group);
                Err(std::io::Error::other(
                    meerkat_core::confinement::ConfinementRefusal::UnsupportedRequirement,
                ))
            }
        }
        ConfinementBinding::TrustedHost => {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if let Some(custody) = binding.custody.as_ref() {
                let (gate, mut command) = custody
                    .prepare_spawn(
                        identity.spawner,
                        identity.tool_call_id,
                        identity.run_id,
                        program,
                        args,
                    )
                    .await
                    .map_err(std::io::Error::other)?;
                configure_trusted(
                    &mut command,
                    directory,
                    environment,
                    clear_host_environment,
                    piped_stdin,
                );
                let mut child: ProcessChild = command.spawn()?.into();
                let pipe = stdin_pipe(&mut child, piped_stdin)?;
                let spawned = finish_gated_spawn(gate, child, entry, make_group).await?;
                return Ok(spawned.feeding(pipe, stdin));
            }
            // A launch site: the shell's trusted-host branch.
            #[allow(clippy::disallowed_methods)]
            let mut command = Command::new(program);
            command.args(args);
            configure_trusted(
                &mut command,
                directory,
                environment,
                clear_host_environment,
                piped_stdin,
            );
            enter_physical(entry)?;
            let mut child: ProcessChild = command.spawn()?.into();
            let pipe = stdin_pipe(&mut child, piped_stdin)?;
            Ok(finish_ungated_spawn(child, make_group).feeding(pipe, stdin))
        }
    }
}

impl SpawnedInCustody {
    /// Start writing the call's standard-input text, once the process is in
    /// custody and may run.
    fn feeding(mut self, pipe: Option<tokio::process::ChildStdin>, text: Option<&[u8]>) -> Self {
        self.stdin_feed = StdinFeed::start(pipe, text);
        self
    }
}

fn configure_trusted(
    command: &mut Command,
    directory: &Path,
    environment: &BTreeMap<OsString, OsString>,
    clear_host_environment: bool,
    piped_stdin: bool,
) {
    if clear_host_environment {
        command.env_clear();
    }
    command
        .current_dir(directory)
        .envs(environment)
        .stdin(if piped_stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn finish_gated_spawn(
    prepared: super::custody::PreparedCustodySpawn,
    mut child: ProcessChild,
    entry: EntryHook<'_>,
    make_group: impl FnOnce(&ProcessChild) -> OwnedProcessGroup,
) -> std::io::Result<SpawnedInCustody> {
    let mut process_group = make_group(&child);
    // The native entry runs after custody recorded the spawned leader and
    // immediately before the gate release that lets the command run.
    match prepared
        .spawned_pid_entering(child.id(), || enter_physical(entry))
        .await
    {
        Ok(guard) => Ok(SpawnedInCustody {
            child,
            process_group,
            hold: CustodyHold { guard: Some(guard) },
            stdin_feed: StdinFeed::default(),
        }),
        Err(failure) => {
            // The gate stayed closed; reap the prologue without running the command.
            let _ = process_group.terminate(&mut child).await;
            Err(match failure {
                super::custody::GatedSpawnFailure::Custody(error) => std::io::Error::other(error),
                super::custody::GatedSpawnFailure::Entry(error) => error,
            })
        }
    }
}

fn finish_ungated_spawn(
    child: ProcessChild,
    make_group: impl FnOnce(&ProcessChild) -> OwnedProcessGroup,
) -> SpawnedInCustody {
    let process_group = make_group(&child);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Some(pid) = child.id().and_then(|pid| i32::try_from(pid).ok()) {
        super::custody::track_owned_process_group(pid);
    }
    SpawnedInCustody {
        child,
        process_group,
        hold: CustodyHold::default(),
        stdin_feed: StdinFeed::default(),
    }
}
