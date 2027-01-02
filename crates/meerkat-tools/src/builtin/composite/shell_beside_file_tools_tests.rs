//! The shell beside the file tools, through the dispatcher an agent calls.
//!
//! A script given as the call's standard input runs, foreground and as a
//! background job, and the shell and the file tools name the same file by
//! the same relative path.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::builtin::MemoryTaskStore;
use crate::builtin::shell::{JobCall, SecurityMode, ShellJobDeliveryProjector};
use serde_json::json;
use std::time::Duration;

/// Three lines with quotes, a variable and arithmetic: the text a caller
/// would otherwise have to quote into one `-c` argument.
const SCRIPT: &str = "printf 'first %s\\n' line\nvalue=$((6 * 7))\necho \"second $value\"\n";
/// The script's output as the model reads it: the text after the status
/// line, without the last line's end.
const SCRIPT_OUTPUT: &str = "first line\nsecond 42";
/// The most text a call can give on `stdin`.
const STDIN_CAP: usize = 1024 * 1024;

pub(super) fn sh_config(root: &std::path::Path) -> ShellConfig {
    ShellConfig {
        enabled: true,
        default_timeout_secs: 30,
        shell: "sh".to_string(),
        shell_path: Some(PathBuf::from("/bin/sh")),
        project_root: root.to_path_buf(),
        security_mode: SecurityMode::Unrestricted,
        ..ShellConfig::default()
    }
}

pub(super) fn enabling(names: &[&str]) -> BuiltinToolConfig {
    let mut config = BuiltinToolConfig::default();
    for name in names {
        config.policy.enable.insert((*name).to_string());
    }
    config
}

/// A project root with the composite as the factory builds it without an
/// explicit root: the file tools take the shell's.
pub(super) struct Project {
    _temp: tempfile::TempDir,
    pub(super) root: PathBuf,
    pub(super) dispatcher: CompositeDispatcher,
}

fn project() -> Project {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let dispatcher = CompositeDispatcher::new(
        Arc::new(MemoryTaskStore::new()),
        &enabling(&["shell"]),
        None,
        Some(sh_config(&root)),
        None,
        Some(SessionId::new().to_string()),
    )
    .expect("composite dispatcher");
    Project {
        _temp: temp,
        root,
        dispatcher,
    }
}

pub(super) struct NoProjection;

#[async_trait]
impl ShellJobDeliveryProjector for NoProjection {
    async fn project_job(&self, _job_id: &str) -> Result<(), String> {
        Ok(())
    }
}

/// The same composite over a durable job runtime, so `background` is served.
pub(super) fn project_with_background_jobs(configure: impl FnOnce(&mut ShellConfig)) -> Project {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("work");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let session = SessionId::new();
    let jobs: Arc<dyn meerkat_jobs::DetachedJobStore> =
        Arc::new(meerkat_jobs::SqliteDetachedJobStore::open(temp.path().join("jobs.db")).unwrap());
    let blobs: Arc<dyn BlobStore> =
        Arc::new(meerkat_store::FsBlobStore::new(temp.path().join("blobs")));
    let runtime = DurableShellJobRuntime::new(
        "plain-realm",
        session.clone(),
        jobs,
        blobs,
        Arc::new(NoProjection),
    )
    .unwrap();
    let mut config = sh_config(&root);
    configure(&mut config);
    let dispatcher = CompositeDispatcher::new_with_ops_lifecycle_and_durable_shell(
        Arc::new(MemoryTaskStore::new()),
        &enabling(&["shell", "shell_job_status", "monitor_start"]),
        None,
        Some(config),
        None,
        Some(session.to_string()),
        Some(Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new())),
        Some(runtime),
    )
    .expect("composite dispatcher");
    Project {
        _temp: temp,
        root,
        dispatcher,
    }
}

/// One call through the dispatcher under the provider call id `id`; the
/// text the model gets back, or the refusal.
pub(super) async fn try_call_as(
    dispatcher: &dyn AgentToolDispatcher,
    id: &str,
    name: &str,
    args: Value,
) -> Result<String, ToolError> {
    let raw = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
    dispatcher
        .dispatch(ToolCallView {
            id,
            name,
            args: &raw,
        })
        .await
        .map(|outcome| outcome.result.text_content())
}

pub(super) async fn call_as(
    dispatcher: &dyn AgentToolDispatcher,
    id: &str,
    name: &str,
    args: Value,
) -> String {
    try_call_as(dispatcher, id, name, args)
        .await
        .unwrap_or_else(|error| panic!("{name} was refused: {error}"))
}

pub(super) async fn call(dispatcher: &dyn AgentToolDispatcher, name: &str, args: Value) -> String {
    call_as(dispatcher, "shell-beside-file-tools", name, args).await
}

fn patch(body: &str) -> Value {
    json!({ "patch": format!("*** Begin Patch\n{body}\n*** End Patch") })
}

/// What a command printed, as the model reads it: everything after the
/// status line of a shell result or of a job's status.
pub(super) fn printed(text: &str) -> &str {
    text.split_once('\n')
        .map_or("", |(_status, printed)| printed)
}

/// The job a background call's receipt names.
pub(super) fn job_of(receipt: &str) -> String {
    let receipt: Value =
        serde_json::from_str(receipt).expect("a background call answers its receipt as JSON");
    receipt["job_id"]
        .as_str()
        .expect("the receipt names the job")
        .to_string()
}

/// The status text of `job_id` once the job has ended.
pub(super) async fn ended(dispatcher: &dyn AgentToolDispatcher, job_id: &str) -> String {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let status = call(dispatcher, "shell_job_status", json!({ "job_id": job_id })).await;
            let state = status.lines().next().unwrap_or_default();
            if !state.contains(" running (")
                && !state.ends_with(" queued")
                && !state.contains(" queued: ")
            {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the job ends")
}

#[tokio::test]
async fn a_script_on_stdin_runs_and_its_output_comes_back() {
    let project = project();

    let text = call(
        &project.dispatcher,
        "shell",
        json!({ "command": "sh -s", "stdin": SCRIPT }),
    )
    .await;

    assert_eq!(
        printed(&text),
        SCRIPT_OUTPUT,
        "the script given on stdin ran and its output came back: {text}"
    );
}

/// More than a pipe holds at once: the text is written while the command
/// reads it, and all of it arrives.
#[tokio::test]
async fn a_script_longer_than_a_pipe_buffer_arrives_whole() {
    let project = project();
    let lines = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde\n".repeat(4_096);
    assert_eq!(lines.len(), 262_144);

    let text = call(
        &project.dispatcher,
        "shell",
        json!({ "command": "wc -c | tr -d ' '", "stdin": lines }),
    )
    .await;

    assert_eq!(
        printed(&text),
        "262144",
        "every byte given on stdin reached the command: {text}"
    );
}

/// A command that never reads its standard input ends as it would without
/// one: the unread text holds nothing back.
#[tokio::test]
async fn a_command_that_ignores_its_stdin_still_ends() {
    let project = project();
    let unread = "never read\n".repeat(40_000);

    let text = tokio::time::timeout(
        Duration::from_secs(20),
        call(
            &project.dispatcher,
            "shell",
            json!({ "command": "echo ended without reading", "stdin": unread }),
        ),
    )
    .await
    .expect("the call returns");

    assert_eq!(printed(&text), "ended without reading", "{text}");
    assert!(!text.contains("timed out"), "{text}");
}

/// A call without `stdin` still reads end of input at once.
#[tokio::test]
async fn a_call_without_stdin_reads_end_of_input() {
    let project = project();

    let text = call(
        &project.dispatcher,
        "shell",
        json!({ "command": "wc -c | tr -d ' '" }),
    )
    .await;

    assert_eq!(printed(&text), "0", "{text}");
    assert!(!text.contains("timed out"), "{text}");
}

/// Text over the cap is refused as invalid arguments and nothing runs; text
/// of exactly the cap is taken whole.
#[tokio::test]
async fn text_over_the_cap_is_refused_before_anything_runs() {
    let project = project();

    let refusal = try_call_as(
        &project.dispatcher,
        "over-the-cap",
        "shell",
        json!({ "command": "touch ran", "stdin": "x".repeat(STDIN_CAP + 1) }),
    )
    .await;
    assert!(
        matches!(
            &refusal,
            Err(ToolError::InvalidArguments { name, reason })
                if name == "shell" && reason.contains("stdin holds 1048577 bytes")
        ),
        "expected the typed refusal, got {refusal:?}"
    );
    assert!(
        !project.root.join("ran").exists(),
        "the refused call ran nothing"
    );

    let at_the_cap = call(
        &project.dispatcher,
        "shell",
        json!({ "command": "wc -c | tr -d ' '", "stdin": "x".repeat(STDIN_CAP) }),
    )
    .await;
    assert_eq!(printed(&at_the_cap), "1048576", "{at_the_cap}");
}

#[tokio::test]
async fn the_shell_and_the_file_tool_name_a_file_by_the_same_relative_path() {
    let project = project();

    // The file tool writes; the shell reads at the same relative path.
    call(
        &project.dispatcher,
        "apply_patch",
        patch("*** Add File: notes/from-file-tool.txt\n+written by the file tool"),
    )
    .await;
    let read = call(
        &project.dispatcher,
        "shell",
        json!({ "command": "cat notes/from-file-tool.txt" }),
    )
    .await;
    assert_eq!(
        printed(&read),
        "written by the file tool",
        "the shell reads the file tool's file at the same relative path: {read}"
    );

    // The shell writes; the file tool changes it at the same relative path.
    call(
        &project.dispatcher,
        "shell",
        json!({ "command": "mkdir -p out && printf 'written by the shell\\n' > out/from-shell.txt" }),
    )
    .await;
    call(
        &project.dispatcher,
        "apply_patch",
        patch("*** Update File: out/from-shell.txt\n@@\n-written by the shell\n+changed by the file tool"),
    )
    .await;
    assert_eq!(
        std::fs::read_to_string(project.root.join("out/from-shell.txt")).unwrap(),
        "changed by the file tool\n",
        "the file tool changed the shell's file at the same relative path"
    );
}

#[tokio::test]
async fn a_background_job_runs_the_script_given_on_stdin() {
    let project = project_with_background_jobs(|_| {});

    let job_id = job_of(
        &call(
            &project.dispatcher,
            "shell",
            json!({ "command": "sh -s", "stdin": SCRIPT, "background": true }),
        )
        .await,
    );
    let status = ended(&project.dispatcher, &job_id).await;

    assert_eq!(
        printed(&status),
        SCRIPT_OUTPUT,
        "the background job ran the script given on stdin: {status}"
    );
}

/// The text is part of what a background job runs: the same call again
/// joins its job, and the same call with other text is refused, as it is
/// with another command.
#[tokio::test]
async fn a_replayed_background_call_with_other_text_is_refused() {
    let project = project_with_background_jobs(|_| {});
    let submit = |stdin: &'static str| {
        try_call_as(
            &project.dispatcher,
            "one-provider-call",
            "shell",
            json!({ "command": "sh -s", "stdin": stdin, "background": true }),
        )
    };

    let job_id = job_of(&submit(SCRIPT).await.expect("the call submits its job"));
    let again = job_of(&submit(SCRIPT).await.expect("the same call joins its job"));
    assert_eq!(again, job_id, "the same call names the same job");

    let other = submit("echo other text\n").await;
    let refusal = other.expect_err("the same call with other text is not the admitted job");
    assert!(
        refusal
            .to_string()
            .contains("already belongs to a different specification"),
        "the refusal is the changed-submission refusal: {refusal}"
    );
    let status = ended(&project.dispatcher, &job_id).await;
    assert_eq!(
        printed(&status),
        SCRIPT_OUTPUT,
        "the admitted job ran the text it was submitted with: {status}"
    );
}

/// A background job's text is stored with its specification, so a text that
/// holds the resolved value of one of the shell's environment variables is
/// refused, as a command that holds one is. Naming the variable is fine.
#[tokio::test]
async fn background_text_holding_a_resolved_environment_value_is_refused() {
    const RESOLVED: &str = "resolved-value-0123456789";
    let project = project_with_background_jobs(|config| {
        config
            .env_vars
            .insert("SERVICE_TOKEN".to_string(), RESOLVED.to_string());
    });

    let refusal = try_call_as(
        &project.dispatcher,
        "holds-the-value",
        "shell",
        json!({
            "command": "sh -s",
            "stdin": format!("echo {RESOLVED}\n"),
            "background": true,
        }),
    )
    .await;
    let refusal = refusal.expect_err("text holding the resolved value is refused");
    assert!(
        refusal.to_string().contains("resolved environment value"),
        "{refusal}"
    );

    let job_id = job_of(
        &call_as(
            &project.dispatcher,
            "names-the-variable",
            "shell",
            json!({
                "command": "sh -s",
                "stdin": "printf '%s\\n' \"${SERVICE_TOKEN:+the variable is set}\"\n",
                "background": true,
            }),
        )
        .await,
    );
    let status = ended(&project.dispatcher, &job_id).await;
    assert_eq!(printed(&status), "the variable is set", "{status}");
}

/// `monitor_start` takes no standard-input text. A call that names `stdin`
/// is refused as invalid arguments and starts nothing; before, the argument
/// was dropped without a word and the monitor started.
#[tokio::test]
async fn monitor_start_given_stdin_is_refused_and_starts_nothing() {
    let project = project_with_background_jobs(|_| {});

    let refusal = try_call_as(
        &project.dispatcher,
        "monitor-with-stdin",
        "monitor_start",
        json!({
            "command": "printf ran > monitor-ran; printf '%s\\n' '{\"type\":\"complete\"}'",
            "stdin": "text for a monitor\n",
            "protocol": "framed_jsonl",
            "delivery": "record",
            "timeout_secs": 5,
        }),
    )
    .await;

    // If the call was accepted after all, give its monitor the time to run
    // before the marker is read, so a late launch cannot hide behind the read.
    if refusal.is_ok() {
        let _ = tokio::time::timeout(Duration::from_secs(5), async {
            while !project.root.join("monitor-ran").exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
    }
    assert!(
        matches!(
            &refusal,
            Err(ToolError::InvalidArguments { name, reason })
                if name == "monitor_start" && reason.contains("stdin")
        ),
        "expected the typed refusal, got {refusal:?}"
    );
    assert!(
        !project.root.join("monitor-ran").exists(),
        "the refused call started no monitor"
    );
}

/// The text is given to sh, bash, zsh and Nushell. With any other shell
/// program a call that gives `stdin` is refused as invalid
/// arguments and runs nothing; the same command without `stdin` runs as
/// before.
#[tokio::test]
async fn stdin_is_refused_with_a_shell_program_not_shown_to_take_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("work");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    // A program named `fish`: the refusal is decided before anything is
    // launched, and the call without `stdin` needs something to run.
    let bin = temp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fish = bin.join("fish");
    std::os::unix::fs::symlink("/bin/sh", &fish).unwrap();
    let dispatcher = CompositeDispatcher::new(
        Arc::new(MemoryTaskStore::new()),
        &enabling(&["shell"]),
        None,
        Some(ShellConfig {
            shell: "fish".to_string(),
            shell_path: Some(fish),
            ..sh_config(&root)
        }),
        None,
        Some(SessionId::new().to_string()),
    )
    .expect("composite dispatcher");

    let refusal = try_call_as(
        &dispatcher,
        "other-program-with-stdin",
        "shell",
        json!({ "command": "printf ran > with-stdin", "stdin": "text\n" }),
    )
    .await;
    assert!(
        matches!(
            &refusal,
            Err(ToolError::InvalidArguments { name, reason })
                if name == "shell" && reason.contains("`fish`")
        ),
        "expected the typed refusal, got {refusal:?}"
    );
    assert!(
        !root.join("with-stdin").exists(),
        "the refused call ran nothing"
    );

    call(
        &dispatcher,
        "shell",
        json!({ "command": "printf ran > without-stdin" }),
    )
    .await;
    assert_eq!(
        std::fs::read(root.join("without-stdin")).unwrap(),
        b"ran",
        "the same shell runs a call without stdin"
    );
}

/// A project whose shell program is `program` at `path`, with background
/// jobs served.
fn project_with_shell(program: &str, path: PathBuf) -> Project {
    let program = program.to_string();
    project_with_background_jobs(move |config| {
        config.shell = program;
        config.shell_path = Some(path);
    })
}

/// Text for a command that reads its standard input, and what the model
/// reads back when the command prints it.
const TEXT: &str = "first line of the text\nsecond line of the text\n";
const TEXT_PRINTED: &str = "first line of the text\nsecond line of the text";

/// What the three POSIX shell programs are shown to do with the text: a
/// command that reads its input gets it whole, and an interpreter runs it.
async fn posix_shell_passes_the_text_on(project: &Project) {
    let read = call(
        &project.dispatcher,
        "shell",
        json!({ "command": "cat", "stdin": TEXT }),
    )
    .await;
    assert_eq!(printed(&read), TEXT_PRINTED, "{read}");

    let ran = call(
        &project.dispatcher,
        "shell",
        json!({ "command": "sh -s", "stdin": SCRIPT }),
    )
    .await;
    assert_eq!(printed(&ran), SCRIPT_OUTPUT, "{ran}");
}

/// bash, a fallback where Nushell is not installed (after the host's own
/// `SHELL`, before zsh and sh), is launched as sh is and passes the text on.
#[tokio::test]
async fn a_bash_launch_passes_the_text_on_to_the_command() {
    let bash = PathBuf::from("/bin/bash");
    assert!(bash.exists(), "this row launches /bin/bash");
    posix_shell_passes_the_text_on(&project_with_shell("bash", bash)).await;
}

/// A program these rows launch, found on PATH. A run that selected such a
/// row without the program fails; it does not pass.
#[cfg(feature = "integration-real-tests")]
fn program_on_path(name: &str) -> PathBuf {
    which::which(name)
        .unwrap_or_else(|_| panic!("this row launches `{name}`: put it on PATH for the run"))
}

/// zsh, the fallback where a host's own shell is zsh, passes the text on.
#[tokio::test]
#[cfg(feature = "integration-real-tests")]
#[ignore = "integration-real: launches zsh, which must be on PATH"]
async fn a_zsh_launch_passes_the_text_on_to_the_command() {
    posix_shell_passes_the_text_on(&project_with_shell("zsh", program_on_path("zsh"))).await;
}

/// Nushell, the default shell program, passes the text on: an external
/// command reads it, an interpreter runs it, and Nushell's own commands get
/// it as their input, in a foreground call and in a background job.
#[tokio::test]
#[cfg(feature = "integration-real-tests")]
#[ignore = "integration-real: launches Nushell, which must be on PATH"]
async fn a_nushell_launch_passes_the_text_on_to_the_command() {
    let project = project_with_shell("nu", program_on_path("nu"));
    posix_shell_passes_the_text_on(&project).await;

    let counted = call(
        &project.dispatcher,
        "shell",
        json!({ "command": "$in | lines | length", "stdin": "one\ntwo\nthree\n" }),
    )
    .await;
    assert_eq!(
        printed(&counted),
        "3",
        "Nushell's own commands read the text as their input: {counted}"
    );

    // A call that gives empty text still gives the command an input: an
    // empty string, where a call without `stdin` gives none.
    let empty = call(
        &project.dispatcher,
        "shell",
        json!({ "command": "$in | describe", "stdin": "" }),
    )
    .await;
    assert_eq!(printed(&empty), "string", "{empty}");

    // More than a pipe holds at once reaches Nushell's own commands and an
    // external command whole.
    let lines = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde\n".repeat(4_096);
    let measured = call(
        &project.dispatcher,
        "shell",
        json!({ "command": "$in | str length --utf-8-bytes", "stdin": lines }),
    )
    .await;
    assert_eq!(printed(&measured), "262144", "{measured}");
    let counted_outside = call(
        &project.dispatcher,
        "shell",
        json!({ "command": "wc -c", "stdin": lines }),
    )
    .await;
    assert_eq!(printed(&counted_outside), "262144", "{counted_outside}");

    let job_id = job_of(
        &call_as(
            &project.dispatcher,
            "nushell-background",
            "shell",
            json!({
                "command": "$in | lines | length",
                "stdin": "one\ntwo\nthree\n",
                "background": true,
            }),
        )
        .await,
    );
    let status = ended(&project.dispatcher, &job_id).await;
    assert_eq!(
        printed(&status),
        "3",
        "a background job under Nushell reads the text as its input: {status}"
    );
}

/// Without `stdin` a Nushell launch is what it was: the command has no
/// input.
#[tokio::test]
#[cfg(feature = "integration-real-tests")]
#[ignore = "integration-real: launches Nushell, which must be on PATH"]
async fn a_nushell_launch_without_stdin_has_no_input() {
    let project = project_with_shell("nu", program_on_path("nu"));

    let described = call(
        &project.dispatcher,
        "shell",
        json!({ "command": "$in | describe" }),
    )
    .await;

    assert_eq!(printed(&described), "nothing", "{described}");
}

/// The job manager judges the program it launches itself. A tool can be
/// paired with a manager of another configuration, so a manager whose shell
/// program is not shown to take the text refuses it at the submit, before
/// anything is stored or run, whatever the calling tool judged. The same
/// submit without text runs.
#[tokio::test]
async fn a_job_manager_refuses_stdin_for_a_program_not_shown_to_take_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("work");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let bin = temp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fish = bin.join("fish");
    std::os::unix::fs::symlink("/bin/sh", &fish).unwrap();
    let session = SessionId::new();
    let jobs: Arc<dyn meerkat_jobs::DetachedJobStore> =
        Arc::new(meerkat_jobs::SqliteDetachedJobStore::open(temp.path().join("jobs.db")).unwrap());
    let blobs: Arc<dyn BlobStore> =
        Arc::new(meerkat_store::FsBlobStore::new(temp.path().join("blobs")));
    let runtime = DurableShellJobRuntime::new(
        "plain-realm",
        session.clone(),
        jobs,
        blobs,
        Arc::new(NoProjection),
    )
    .unwrap();
    let manager = JobManager::new(ShellConfig {
        shell: "fish".to_string(),
        shell_path: Some(fish),
        ..sh_config(&root)
    })
    .bind_canonical_async_ops(
        session,
        Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new()),
    )
    .with_durable_job_runtime(runtime);

    let refusal = manager
        .spawn_job_for_call_in_run_entering(
            "printf ran > with-stdin",
            None,
            5,
            JobCall::OutsideRound("manager-with-stdin", None),
            Some("text\n"),
            None,
            None,
        )
        .await;
    // If the submit was accepted after all, give its job the time to run
    // before the marker is read.
    if refusal.is_ok() {
        let _ = tokio::time::timeout(Duration::from_secs(5), async {
            while !root.join("with-stdin").exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
    }
    let refusal = match refusal {
        Err(refusal) => refusal,
        Ok(job_id) => panic!("expected the refusal, got the job {job_id}"),
    };
    assert!(refusal.to_string().contains("`fish`"), "{refusal}");
    assert!(
        !root.join("with-stdin").exists(),
        "the refused submit ran nothing"
    );
    assert!(
        manager.list_jobs().await.unwrap().is_empty(),
        "the refused submit stored no job"
    );

    manager
        .spawn_job_for_call_in_run_entering(
            "printf ran > without-stdin",
            None,
            5,
            JobCall::OutsideRound("manager-without-stdin", None),
            None,
            None,
            None,
        )
        .await
        .expect("the same manager runs a submit without text");
    tokio::time::timeout(Duration::from_secs(15), async {
        while std::fs::read(root.join("without-stdin")).ok().as_deref() != Some(b"ran".as_slice()) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the job without text ran");
}
