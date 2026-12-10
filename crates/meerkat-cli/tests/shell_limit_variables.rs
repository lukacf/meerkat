//! The four operational variables that set a host's limits on its sessions'
//! shell processes, on the `rkat` binary.
//!
//! The observables are the real binary's. A variable that is set to
//! something the host cannot take refuses the command by name: it is never
//! ignored and never replaced by the default. Where a variable changed a
//! limit the command reports the limits its agent factory holds, one line
//! on stderr, once; with no variable set it reports nothing there and its
//! log carries the defaults the released build had.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::disallowed_methods)]

use std::path::PathBuf;
use std::process::{Command, Output};

const VARIABLES: [&str; 4] = [
    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES",
    "RKAT_SHELL_MAX_QUEUED_JOBS",
    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB",
    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM",
];

fn rkat_binary() -> PathBuf {
    if let Some(path) = std::env::var_os("CARGO_BIN_EXE_rkat") {
        return path.into();
    }
    let mut path = std::env::current_exe().expect("current test executable");
    path.pop();
    if path.ends_with("deps") {
        path.pop();
    }
    path.push(if cfg!(windows) { "rkat.exe" } else { "rkat" });
    path
}

/// `rkat session list` in a scope of its own with exactly `variables` of the
/// four set. `rust_log` is the process's `RUST_LOG`; `None` removes it, so
/// the default (no log) is measured.
fn rkat_session_list(variables: &[(&str, &str)], rust_log: Option<&str>) -> Output {
    let temp = tempfile::TempDir::new().unwrap();
    let project = temp.path().join("project");
    let state = temp.path().join("state");
    let user = temp.path().join("user");
    for dir in [&project, &state, &user] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let mut command = Command::new(rkat_binary());
    command
        .current_dir(&project)
        .env("HOME", temp.path())
        .env_remove("RUST_LOG")
        .arg("--context-root")
        .arg(&project)
        .arg("--state-root")
        .arg(&state)
        .arg("--user-config-root")
        .arg(&user)
        .args(["--realm", "shell-limits", "session", "list"]);
    for variable in VARIABLES {
        command.env_remove(variable);
    }
    for (variable, value) in variables {
        command.env(variable, value);
    }
    if let Some(rust_log) = rust_log {
        command.env("RUST_LOG", rust_log);
    }
    command.output().expect("run rkat")
}

/// The line a host reports, for the four values.
fn limits_line(session: u32, queued: u32, mob: u32, realm: u32) -> String {
    format!(
        "shell limits in force for this host process: \
         RKAT_SHELL_MAX_CONCURRENT_PROCESSES={session} RKAT_SHELL_MAX_QUEUED_JOBS={queued} \
         RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB={mob} \
         RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM={realm}"
    )
}

#[test]
fn a_limit_variable_rkat_cannot_read_refuses_the_command() {
    let output = rkat_session_list(
        &[("RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM", "1000001")],
        None,
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "a host with a limit it cannot read must not run. stderr:\n{stderr}"
    );
    assert!(
        stderr.contains(
            "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM is set to \"1000001\": that is above \
             the most it may be"
        ),
        "the refusal names the variable and what it holds. stderr:\n{stderr}"
    );
    assert!(
        !stderr.contains("shell limits in force"),
        "no limits are in force for a command that did not run. stderr:\n{stderr}"
    );
}

#[test]
fn rkat_reports_the_limits_its_variables_state_once() {
    let output = rkat_session_list(
        &[
            ("RKAT_SHELL_MAX_CONCURRENT_PROCESSES", "4"),
            ("RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB", "8"),
        ],
        None,
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr:\n{stderr}");
    assert!(
        stderr.contains(&limits_line(4, 100, 8, 0)),
        "the host's factory holds what the two variables state and the defaults of the other \
         two. stderr:\n{stderr}"
    );
    assert_eq!(
        stderr.matches("shell limits in force").count(),
        1,
        "the report is printed once; stderr:\n{stderr}"
    );
}

#[test]
fn rkat_without_the_variables_runs_with_the_released_defaults() {
    let quiet = rkat_session_list(&[], None);
    let stderr = String::from_utf8_lossy(&quiet.stderr);
    assert!(quiet.status.success(), "stderr:\n{stderr}");
    assert!(
        !stderr.contains("shell limits in force"),
        "with the defaults nothing is reported on stderr. stderr:\n{stderr}"
    );

    let logged = rkat_session_list(&[], Some("info"));
    let stderr = String::from_utf8_lossy(&logged.stderr);
    assert!(logged.status.success(), "stderr:\n{stderr}");
    assert!(
        stderr.contains(&limits_line(10, 100, 0, 0)),
        "with no variable set: 10 operations of one session at once, as the released build, \
         the queue's bound of 100, no mob limit, no realm limit. stderr:\n{stderr}"
    );
}
