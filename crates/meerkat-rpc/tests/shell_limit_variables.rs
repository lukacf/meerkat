//! The four operational variables that set a host's limits on its sessions'
//! shell processes, on the rkat-rpc binary.
//!
//! The observables are the real binary's. A variable that is set to
//! something the host cannot take refuses the start by name: it is never
//! ignored and never replaced by the default. A host that starts logs the
//! limits its agent factory holds, one line: the values its variables state,
//! and for a variable that is not set the default the released build had.

#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    clippy::disallowed_methods
)]

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tempfile::TempDir;

const INITIALIZE_REQUEST: &str =
    "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";

const VARIABLES: [&str; 4] = [
    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES",
    "RKAT_SHELL_MAX_QUEUED_JOBS",
    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB",
    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM",
];

/// Last-resort bound for a server that neither exits nor answers, as in
/// `confinement_startup.rs`.
const EXIT_DEADLINE: Duration = Duration::from_secs(200);

/// The crate's own binary, from the runtime environment only: Cargo, nextest
/// and the generated Bazel targets set it there. A test without it fails
/// rather than passing without having run.
fn rkat_rpc_binary() -> PathBuf {
    let advertised = std::env::var_os("CARGO_BIN_EXE_rkat-rpc")
        .map(PathBuf::from)
        .expect("CARGO_BIN_EXE_rkat-rpc is set at runtime by cargo, nextest and the generated Bazel targets");
    assert!(
        advertised.exists(),
        "the rkat-rpc binary {} does not exist",
        advertised.display()
    );
    advertised
}

struct Run {
    /// Whether the server answered `initialize`.
    answered: bool,
    status: ExitStatus,
    stderr: String,
}

/// Run `rkat-rpc` on a memory realm under a directory of its own with
/// exactly `variables` of the four set, hand it one `initialize` request and
/// close its stdin once it answers, so a booted server shuts down on EOF. A
/// server that refuses to start exits without answering.
fn run_rkat_rpc(variables: &[(&str, &str)]) -> Run {
    let temp = TempDir::new().expect("temp dir");
    let state_root = temp.path().join("state");
    let user_root = temp.path().join("user");
    let mut command = Command::new(rkat_rpc_binary());
    command
        .current_dir(temp.path())
        .args(["--realm", "shell-limits", "--realm-backend", "memory"])
        .arg("--state-root")
        .arg(&state_root)
        .arg("--user-config-root")
        .arg(&user_root)
        .env("HOME", temp.path())
        .env_remove("RUST_LOG");
    for variable in VARIABLES {
        command.env_remove(variable);
    }
    for (variable, value) in variables {
        command.env(variable, value);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("rkat-rpc should spawn");

    // A refusal may already have closed the pipe; that write failure is the
    // expected shape, not a test defect.
    let mut stdin = child.stdin.take();
    if let Some(pipe) = stdin.as_mut() {
        let _ = pipe.write_all(INITIALIZE_REQUEST.as_bytes());
        let _ = pipe.flush();
    }
    let mut stderr_pipe = child.stderr.take().expect("stderr pipe");
    let stderr_reader = std::thread::spawn(move || {
        let mut buffer = String::new();
        let _ = stderr_pipe.read_to_string(&mut buffer);
        buffer
    });
    let stdout_pipe = child.stdout.take().expect("stdout pipe");
    let (answer_tx, answer_rx) = mpsc::channel::<()>();
    let stdout_reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout_pipe).lines() {
            let Ok(line) = line else { break };
            let answers_initialize = serde_json::from_str::<serde_json::Value>(&line)
                .ok()
                .and_then(|message| message.get("id").and_then(serde_json::Value::as_u64))
                == Some(1);
            if answers_initialize && answer_tx.send(()).is_err() {
                break;
            }
        }
    });

    let deadline = Instant::now() + EXIT_DEADLINE;
    let mut answered = false;
    let status = loop {
        if !answered && answer_rx.try_recv().is_ok() {
            answered = true;
            // EOF on stdin shuts the booted server down.
            drop(stdin.take());
        }
        if let Some(status) = child.try_wait().expect("try_wait should succeed") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let stderr = stderr_reader
                .join()
                .expect("stderr reader thread should finish");
            panic!(
                "rkat-rpc neither exited nor shut down after answering within \
                 {EXIT_DEADLINE:?} (answered: {answered}). stderr:\n{stderr}"
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let stderr = stderr_reader
        .join()
        .expect("stderr reader thread should finish");
    stdout_reader
        .join()
        .expect("stdout reader thread should finish");
    // An answer that arrived just before the exit was observed still counts.
    answered = answered || answer_rx.try_recv().is_ok();
    Run {
        answered,
        status,
        stderr,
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

#[test]
fn a_limit_variable_rkat_rpc_cannot_read_refuses_its_start() {
    let run = run_rkat_rpc(&[("RKAT_SHELL_MAX_QUEUED_JOBS", "many")]);
    assert!(
        !run.answered,
        "a host with a limit it cannot read must not serve. stderr:\n{}",
        run.stderr
    );
    assert_eq!(run.status.code(), Some(1), "stderr:\n{}", run.stderr);
    assert!(
        run.stderr.contains(
            "rkat-rpc: RKAT_SHELL_MAX_QUEUED_JOBS is set to \"many\": that is not a whole number"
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

#[test]
fn rkat_rpc_starts_with_the_limits_its_variables_state() {
    let run = run_rkat_rpc(&[
        ("RKAT_SHELL_MAX_CONCURRENT_PROCESSES", "3"),
        ("RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM", "4"),
    ]);
    assert!(run.answered, "stderr:\n{}", run.stderr);
    assert!(
        run.stderr.contains(&limits_line(3, 100, 0, 4)),
        "the host's factory holds what the two variables state and the defaults of the other \
         two. stderr:\n{}",
        run.stderr
    );
}

#[test]
fn rkat_rpc_without_the_variables_starts_with_the_released_defaults() {
    let run = run_rkat_rpc(&[]);
    assert!(run.answered, "stderr:\n{}", run.stderr);
    assert!(
        run.stderr.contains(&limits_line(10, 100, 0, 0)),
        "with no variable set: 10 operations of one session at once, as the released build, \
         the queue's bound of 100, no mob limit, no realm limit. stderr:\n{}",
        run.stderr
    );
}
