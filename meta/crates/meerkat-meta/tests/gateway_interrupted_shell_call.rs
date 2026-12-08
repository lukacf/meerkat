//! What becomes of a member's foreground shell command when the gateway is
//! killed in the middle of it and started again, over the real gateway
//! process.
//!
//! A run commits its model response before any tool of the round runs, so a
//! gateway that is killed while a member's shell command is in flight finds,
//! at its next start, an open run whose round asked for that command. The
//! command may already have had its effect, and nothing can make a second
//! execution safe. Meerkat therefore keeps a record of the process a shell
//! call starts, and a start that finds such a record answers the call as
//! interrupted, with an uncertain outcome, in place of running it again.
//!
//! The row launches one `rpc_gateway --persistent` process with a mob of one
//! roster member that has the shell tools. The model is a loopback
//! chat-completions server run by this test, which records every request:
//! no provider is called. The member is told to run a command that appends
//! one line to a file and then sleeps. Once the line is there the gateway is
//! killed with SIGKILL, and a second gateway is launched over the same state
//! directory. The row then counts the lines (each is one execution of the
//! command) and reads from the model's request log what the member's model
//! was told about the call.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

// The harness holds more than this target uses (the Console's door, the
// readers of a request's roles).
#[allow(dead_code)]
#[path = "support/gateway_process.rs"]
mod gateway_process;
#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

use gateway_process::{
    CALL_TOOL, Gateway, Launch, ModelLog, SETTLE_TIMEOUT, carries, host_config_text, last_message,
    requests_where, roster_spec, start_model,
};

const MOB: &str = "interrupted-shell-call-gateway";
const MODEL: &str = "interrupted-shell-call-test";
/// The one roster member, of the profile `worker`.
const MEMBER: &str = "worker";
/// The words that mark the message asking for the command.
const MARKER: &str = "INTERRUPTED-CALL";
/// How long the command sleeps after its one line: long enough for the kill
/// to land in the middle of it, short enough for a second execution to end
/// within the row's wait.
const COMMAND_SLEEP_SECS: u32 = 20;
/// How long the row watches for a second line after the model was told of
/// the call.
const WATCH: Duration = Duration::from_secs(3);

/// A mob with one turn-driven member on the loopback model that has the
/// shell tools.
fn mob_config() -> String {
    format!(
        r#"
[mob]
id = "{MOB}"

[profiles.worker]
model = "{MODEL}"
provider = "self_hosted"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
shell = true
"#
    )
}

/// A command that appends one line to `file` and then sleeps. It names `sh`
/// itself, so it means the same whichever shell the tool starts.
fn a_command_that_leaves_a_line_and_sleeps(file: &Path) -> String {
    format!(
        "sh -c 'echo ran >> \"{}\"; sleep {COMMAND_SLEEP_SECS}; echo finished'",
        file.display()
    )
}

/// How many times the command ran: the lines of `file`; none while the file
/// is not there.
fn executions(file: &Path) -> usize {
    std::fs::read_to_string(file)
        .map(|text| text.lines().count())
        .unwrap_or(0)
}

/// The tool answers the model was given for the marked message: the text of
/// each request's last message, where that message is a tool's answer.
fn tool_answers(log: &ModelLog) -> Vec<String> {
    requests_where(log, |request| {
        carries(request, MARKER) && last_message(request).0 == "tool"
    })
    .iter()
    .map(|request| last_message(request).1)
    .collect()
}

/// A member's foreground shell command that was in flight when the gateway
/// was killed is not run a second time by the next start: the command's file
/// holds one line, and the member's model is told that the call was
/// interrupted and that its outcome is uncertain.
#[test]
fn a_shell_command_in_flight_at_a_kill_is_not_run_again_by_the_next_start() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let xdg_state = tempfile::tempdir().expect("XDG state dir");
    let work = tempfile::tempdir().expect("work dir");
    let file = work.path().join("executions");
    let log: ModelLog = Arc::new(Mutex::new(Vec::new()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url, MOB, MODEL))
        .expect("write host config");
    let launch = |label: &'static str| {
        Gateway::boot(Launch {
            label,
            state: state.path(),
            host_config: &host_config,
            xdg_state: xdg_state.path(),
            mob_config: mob_config(),
            roster: vec![roster_spec(MEMBER, "worker")],
            auth_config: None,
        })
    };

    // The first gateway: the member is told to run the command, and the
    // command leaves its line.
    let mut first = launch("first");
    let arguments = json!({
        "command": a_command_that_leaves_a_line_and_sleeps(&file),
        "timeout_secs": 300,
    });
    first.call(
        "meta/send",
        json!({
            "identity": MEMBER,
            "content": format!("{MARKER} {CALL_TOOL}shell {arguments}"),
        }),
    );
    let started = first.eventually(SETTLE_TIMEOUT, || executions(&file) == 1);
    assert!(
        started,
        "the member's shell command runs and leaves its line ({} line(s))\n{}",
        executions(&file),
        first.stderr_tail()
    );
    assert!(
        tool_answers(&log).is_empty(),
        "the command is still in flight: the model has no answer for it yet"
    );

    // The gateway is killed in the middle of the command (dropping the
    // harness's gateway sends SIGKILL and reaps it).
    drop(first);

    // The second gateway, over the same state directory. The member's run
    // is open; its round asked for the command.
    let mut second = launch("second");
    let log_seen = Arc::clone(&log);
    let told = second.eventually(SETTLE_TIMEOUT, || !tool_answers(&log_seen).is_empty());
    let answers = tool_answers(&log);
    let ran_when_told = executions(&file);
    // A second execution would leave its line at its start: a short watch
    // after the model was told is enough to see one.
    second.eventually(WATCH, || executions(&file) > ran_when_told);
    let ran = executions(&file);
    eprintln!(
        "ROW interrupted shell call: the command ran {ran} time(s); the model was told: {answers:?}"
    );

    assert!(
        told,
        "after the restart the member's model is given an answer for the interrupted call \
         (the command ran {ran} time(s))\n{}",
        second.stderr_tail()
    );
    assert_eq!(
        ran, 1,
        "the command that was in flight at the kill is not run a second time; the model was \
         told: {answers:?}"
    );
    assert_eq!(answers.len(), 1, "one answer for the one call: {answers:?}");
    assert!(
        answers[0].to_lowercase().contains("uncertain"),
        "the model is told that the call's outcome is uncertain: {answers:?}"
    );
    second.shutdown_and_reap();
}
