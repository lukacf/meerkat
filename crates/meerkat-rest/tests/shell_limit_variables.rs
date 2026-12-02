//! The four operational variables that set a host's limits on its sessions'
//! shell processes, on the rkat-rest binary.
//!
//! The observables are the real binary's. A variable that is set to
//! something the host cannot take refuses the start by name: it is never
//! ignored and never replaced by the default. A host that starts logs the
//! limits its agent factory holds, one line, in its default log: the values
//! its variables state, and for a variable that is not set the default the
//! released build had.

#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    clippy::disallowed_methods
)]

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tempfile::TempDir;

const VARIABLES: [&str; 4] = [
    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES",
    "RKAT_SHELL_MAX_QUEUED_JOBS",
    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB",
    "RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_REALM",
];

/// Last-resort bound for a server that neither listens nor exits, as in
/// `confinement_startup.rs`.
const STARTUP_DEADLINE: Duration = Duration::from_secs(200);

/// The crate's own binary, from the runtime environment only: Cargo, nextest
/// and the generated Bazel targets set it there. A test without it fails
/// rather than passing without having run.
fn rkat_rest_binary() -> PathBuf {
    let advertised = std::env::var_os("CARGO_BIN_EXE_rkat-rest")
        .map(PathBuf::from)
        .expect("CARGO_BIN_EXE_rkat-rest is set at runtime by cargo, nextest and the generated Bazel targets");
    assert!(
        advertised.exists(),
        "the rkat-rest binary {} does not exist",
        advertised.display()
    );
    advertised
}

struct Startup {
    /// Whether the server accepted a connection on its port.
    listening: bool,
    /// The exit code of a server that exited by itself.
    exit_code: Option<i32>,
    /// Everything it wrote on stdout and stderr until then.
    output: String,
}

/// Run `rkat-rest` on a memory realm under a directory of its own, listening
/// on a free local port, with exactly `variables` of the four set, until it
/// accepts a connection or exits; then stop it. The default log filter is
/// measured: `RUST_LOG` is removed.
fn start_rkat_rest(variables: &[(&str, &str)]) -> Startup {
    let temp = TempDir::new().expect("temp dir");
    let state_root = temp.path().join("state");
    let realm_doc = state_root.join("shell-limits").join("config.toml");
    std::fs::create_dir_all(realm_doc.parent().expect("realm dir")).expect("realm dir");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind an ephemeral port")
        .local_addr()
        .expect("local addr")
        .port();
    std::fs::write(
        &realm_doc,
        format!("[rest]\nhost = \"127.0.0.1\"\nport = {port}\n"),
    )
    .expect("realm document");
    let user_root = temp.path().join("user");
    std::fs::create_dir_all(&user_root).expect("user root");

    let mut command = Command::new(rkat_rest_binary());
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
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("rkat-rest should spawn");
    let (lines_tx, lines_rx) = mpsc::channel::<String>();
    let readers = [
        Box::new(child.stdout.take().expect("stdout pipe")) as Box<dyn std::io::Read + Send>,
        Box::new(child.stderr.take().expect("stderr pipe")),
    ]
    .map(|pipe| {
        let lines_tx = lines_tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines() {
                let Ok(line) = line else { break };
                if lines_tx.send(line).is_err() {
                    break;
                }
            }
        })
    });
    drop(lines_tx);

    let deadline = Instant::now() + STARTUP_DEADLINE;
    let mut output = String::new();
    let mut listening = false;
    let mut exit_code = None;
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    loop {
        while let Ok(line) = lines_rx.try_recv() {
            output.push_str(&line);
            output.push('\n');
        }
        if std::net::TcpStream::connect_timeout(&address, Duration::from_millis(100)).is_ok() {
            listening = true;
            break;
        }
        if let Some(status) = child.try_wait().expect("try_wait should succeed") {
            exit_code = status.code();
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "rkat-rest neither listened nor exited within {STARTUP_DEADLINE:?}. output:\n{output}"
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    for reader in readers {
        reader.join().expect("output reader thread should finish");
    }
    while let Ok(line) = lines_rx.try_recv() {
        output.push_str(&line);
        output.push('\n');
    }
    Startup {
        listening,
        exit_code,
        output,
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
fn a_limit_variable_rkat_rest_cannot_read_refuses_its_start() {
    let startup = start_rkat_rest(&[("RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB", "-1")]);
    assert!(
        !startup.listening,
        "a host with a limit it cannot read must not serve. output:\n{}",
        startup.output
    );
    assert_eq!(startup.exit_code, Some(1), "output:\n{}", startup.output);
    assert!(
        startup.output.contains(
            "rkat-rest: RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB is set to \"-1\": that is \
             not a whole number"
        ),
        "the refusal names the variable and what it holds. output:\n{}",
        startup.output
    );
    assert!(
        !startup.output.contains("shell limits in force"),
        "no limits are in force for a host that did not start. output:\n{}",
        startup.output
    );
}

#[test]
fn rkat_rest_starts_with_the_limits_its_variables_state() {
    let startup = start_rkat_rest(&[
        ("RKAT_SHELL_MAX_QUEUED_JOBS", "0"),
        ("RKAT_SHELL_MAX_CONCURRENT_PROCESSES_PER_MOB", "6"),
    ]);
    assert!(startup.listening, "output:\n{}", startup.output);
    assert!(
        startup.output.contains(&limits_line(10, 0, 6, 0)),
        "the host's factory holds what the two variables state and the defaults of the other \
         two, and says so in its default log. output:\n{}",
        startup.output
    );
}

#[test]
fn rkat_rest_without_the_variables_starts_with_the_released_defaults() {
    let startup = start_rkat_rest(&[]);
    assert!(startup.listening, "output:\n{}", startup.output);
    assert!(
        startup.output.contains(&limits_line(10, 100, 0, 0)),
        "with no variable set: 10 operations of one session at once, as the released build, \
         the queue's bound of 100, no mob limit, no realm limit. output:\n{}",
        startup.output
    );
}
