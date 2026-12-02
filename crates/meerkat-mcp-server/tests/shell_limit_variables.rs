//! The four operational variables that set a host's limits on its sessions'
//! shell processes, on the rkat-mcp binary.
//!
//! The observables are the real binary's. A variable that is set to
//! something the host cannot take refuses the start by name: it is never
//! ignored and never replaced by the default. A host that starts logs the
//! limits its agent factory holds, one line on stderr: the values its
//! variables state, and for a variable that is not set the default the
//! released build had.

#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    clippy::disallowed_methods
)]

use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::{Duration, timeout};

const VARIABLES: [&str; 4] = [
    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES",
    "RKAT_SHELL_MAX_QUEUED_JOBS",
    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB",
    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM",
];

/// The crate's own binary, as `binary_tracing_stderr.rs` finds it: an unset
/// variable is a harness fault and fails loudly, so a green run always means
/// the binary was exercised.
fn rkat_mcp_binary() -> PathBuf {
    let path = PathBuf::from(
        std::env::var_os("CARGO_BIN_EXE_rkat-mcp")
            .expect("CARGO_BIN_EXE_rkat-mcp is set by cargo and by the generated Bazel targets"),
    );
    path.canonicalize()
        .unwrap_or_else(|err| panic!("rkat-mcp binary {} is not reachable: {err}", path.display()))
}

struct ServerRun {
    status: std::process::ExitStatus,
    /// Whether the server answered `initialize` on stdout.
    answered: bool,
    stderr: String,
}

/// Start the binary against a private state root with exactly `variables` of
/// the four set, send one `initialize` request, close stdin so the server
/// exits on its own, and collect both streams. The default log filter is
/// measured: `RUST_LOG` is removed.
async fn run_initialize(variables: &[(&str, &str)]) -> ServerRun {
    let home = TempDir::new().unwrap();
    let state_root = home.path().join("state");
    let project = home.path().join("project");
    tokio::fs::create_dir_all(&state_root).await.unwrap();
    tokio::fs::create_dir_all(&project).await.unwrap();

    let mut command = Command::new(rkat_mcp_binary());
    command
        .current_dir(&project)
        .env("HOME", home.path())
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env_remove("RUST_LOG")
        .args(["--realm", "shell-limits", "--realm-backend", "memory"])
        .arg("--state-root")
        .arg(&state_root)
        .arg("--context-root")
        .arg(&project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for variable in VARIABLES {
        command.env_remove(variable);
    }
    for (variable, value) in variables {
        command.env(variable, value);
    }
    let mut child = command.spawn().expect("spawn rkat-mcp");

    let mut stdin = child.stdin.take().expect("child stdin");
    let mut line = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {}
    }))
    .unwrap();
    line.push('\n');
    // A host that refused to start may already have closed the pipe.
    let _ = stdin.write_all(line.as_bytes()).await;
    let _ = stdin.shutdown().await;
    drop(stdin);

    let output = timeout(Duration::from_mins(3), child.wait_with_output())
        .await
        .expect("rkat-mcp exits once stdin closes")
        .expect("rkat-mcp wait");
    let answered = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .any(|message| message.get("id") == Some(&json!(1)));
    ServerRun {
        status: output.status,
        answered,
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// The line a started host logs, for the four values.
fn limits_line(session: u32, queued: u32, mob: u32, realm: u32) -> String {
    format!(
        "shell limits in force for this host process: \
         RKAT_SHELL_MAX_CONCURRENT_PROCESSES={session} RKAT_SHELL_MAX_QUEUED_JOBS={queued} \
         RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB={mob} \
         RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM={realm}"
    )
}

#[tokio::test]
async fn a_limit_variable_rkat_mcp_cannot_read_refuses_its_start() {
    let run = run_initialize(&[("RKAT_SHELL_MAX_CONCURRENT_PROCESSES", "ten")]).await;
    assert!(
        !run.answered,
        "a host with a limit it cannot read must not serve. stderr:\n{}",
        run.stderr
    );
    assert_eq!(run.status.code(), Some(1), "stderr:\n{}", run.stderr);
    assert!(
        run.stderr.contains(
            "rkat-mcp: RKAT_SHELL_MAX_CONCURRENT_PROCESSES is set to \"ten\": that is not a \
             whole number"
        ),
        "the refusal names the variable and what it holds. stderr:\n{}",
        run.stderr
    );
    assert!(
        !run.stderr.contains("shell limits in force"),
        "no limits are in force for a host that did not start. stderr:\n{}",
        run.stderr
    );
}

#[tokio::test]
async fn rkat_mcp_starts_with_the_limits_its_variables_state() {
    let run = run_initialize(&[
        ("RKAT_SHELL_MAX_CONCURRENT_PROCESSES", "2"),
        ("RKAT_SHELL_MAX_QUEUED_JOBS", "7"),
    ])
    .await;
    assert!(run.answered, "stderr:\n{}", run.stderr);
    assert!(run.status.success(), "stderr:\n{}", run.stderr);
    assert!(
        run.stderr.contains(&limits_line(2, 7, 0, 0)),
        "the host's factory holds what the two variables state and the defaults of the other \
         two. stderr:\n{}",
        run.stderr
    );
}

#[tokio::test]
async fn rkat_mcp_without_the_variables_starts_with_the_released_defaults() {
    let run = run_initialize(&[]).await;
    assert!(run.answered, "stderr:\n{}", run.stderr);
    assert!(
        run.stderr.contains(&limits_line(10, 100, 0, 0)),
        "with no variable set: 10 operations of one session at once, as the released build, \
         the queue's bound of 100, no mob limit, no realm limit. stderr:\n{}",
        run.stderr
    );
}
