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
//! Each row launches `rpc_gateway --persistent` processes with a mob of one
//! roster member that has the shell tools. The model is a loopback
//! chat-completions server run by this test, which records every request:
//! no provider is called. The member is told to run a command that appends
//! one line to a file and then sleeps. Once the line is there the gateway is
//! killed with SIGKILL, and another gateway is launched over the same state
//! directory. A row then counts the lines (each is one execution of the
//! command) and reads from the model's request log what the member's model
//! was told about the call. The last row runs no command: it reads only
//! whether the directory of the process records is there.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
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
/// How long a command sleeps that a row needs alive across a whole launch.
const LONG_COMMAND_SLEEP_SECS: u32 = 300;
/// How long the row watches for a second line after the model was told of
/// the call.
const WATCH: Duration = Duration::from_secs(3);
/// The directory of the process records under a state directory.
const CUSTODY_DIR: &str = "tool_process_custody";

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

/// A command that appends its own process id to `file` and then sleeps for
/// a long time.
fn a_command_that_leaves_its_pid_and_sleeps(file: &Path) -> String {
    format!(
        "sh -c 'echo $$ >> \"{}\"; sleep {LONG_COMMAND_SLEEP_SECS}'",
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

/// Whether the process `pid` is alive: the null signal reaches it.
fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Every file and directory below the process custody directory of the
/// state directory `state`, by its path below it: a file with its bytes, a
/// directory with none. Nothing when the state directory holds no such
/// directory.
fn custody_tree(state: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn walk(root: &Path, directory: &Path, found: &mut BTreeMap<String, Option<Vec<u8>>>) {
        let Ok(entries) = std::fs::read_dir(directory) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let below = path
                .strip_prefix(root)
                .expect("an entry below the custody directory")
                .display()
                .to_string();
            if path.is_dir() {
                found.insert(format!("{below}/"), None);
                walk(root, &path, found);
            } else {
                found.insert(below, Some(std::fs::read(&path).unwrap_or_default()));
            }
        }
    }
    let root = state.join(CUSTODY_DIR);
    let mut found = BTreeMap::new();
    walk(&root, &root, &mut found);
    found
}

/// The paths of a custody tree, for a row's printed line.
fn paths(tree: &BTreeMap<String, Option<Vec<u8>>>) -> Vec<&String> {
    tree.keys().collect()
}

/// The paths at which two custody trees differ: a path only one of them
/// holds, or a file whose bytes are not the same in both.
fn differences(
    before: &BTreeMap<String, Option<Vec<u8>>>,
    after: &BTreeMap<String, Option<Vec<u8>>>,
) -> Vec<String> {
    before
        .keys()
        .chain(after.keys())
        .filter(|path| before.get(*path) != after.get(*path))
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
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

/// What the launches of one row share: the state directory, the host
/// configuration that names the loopback model, the model's log, and a
/// directory for the command's file.
struct Row {
    state: tempfile::TempDir,
    xdg_state: tempfile::TempDir,
    work: tempfile::TempDir,
    host_config: PathBuf,
    log: ModelLog,
    _config_dir: tempfile::TempDir,
}

impl Row {
    fn new() -> Self {
        let config_dir = tempfile::tempdir().expect("config dir");
        let log: ModelLog = Arc::new(Mutex::new(Vec::new()));
        let base_url = start_model(Arc::clone(&log));
        let host_config = config_dir.path().join("config.toml");
        std::fs::write(&host_config, host_config_text(&base_url, MOB, MODEL))
            .expect("write host config");
        Self {
            state: tempfile::tempdir().expect("state dir"),
            xdg_state: tempfile::tempdir().expect("XDG state dir"),
            work: tempfile::tempdir().expect("work dir"),
            host_config,
            log,
            _config_dir: config_dir,
        }
    }

    /// One gateway over the row's state directory with the roster member:
    /// the production launch, or a candidate launch.
    fn launch(&self, label: &'static str, candidate: bool) -> Gateway {
        self.launch_with_roster(label, candidate, vec![roster_spec(MEMBER, "worker")])
    }

    /// One gateway over the row's state directory whose roster callback
    /// answers `roster`.
    fn launch_with_roster(
        &self,
        label: &'static str,
        candidate: bool,
        roster: Vec<serde_json::Value>,
    ) -> Gateway {
        Gateway::boot(Launch {
            label,
            state: self.state.path(),
            host_config: &self.host_config,
            xdg_state: self.xdg_state.path(),
            mob_config: mob_config(),
            roster,
            auth_config: None,
            candidate,
            runtime_options: None,
            host_tools: None,
        })
    }

    /// Tell the member to run `command` in the foreground.
    fn send_command(&self, gateway: &mut Gateway, command: String) {
        let arguments = json!({ "command": command, "timeout_secs": 600 });
        gateway.call(
            "meta/send",
            json!({
                "identity": MEMBER,
                "content": format!("{MARKER} {CALL_TOOL}shell {arguments}"),
            }),
        );
    }
}

/// A member's foreground shell command that was in flight when the gateway
/// was killed is not run a second time by the next start: the command's file
/// holds one line, and the member's model is told that the call was
/// interrupted and that its outcome is uncertain.
#[test]
fn a_shell_command_in_flight_at_a_kill_is_not_run_again_by_the_next_start() {
    let row = Row::new();
    let file = row.work.path().join("executions");

    // The first gateway: the member is told to run the command, and the
    // command leaves its line.
    let mut first = row.launch("first", false);
    row.send_command(&mut first, a_command_that_leaves_a_line_and_sleeps(&file));
    let started = first.eventually(SETTLE_TIMEOUT, || executions(&file) == 1);
    assert!(
        started,
        "the member's shell command runs and leaves its line ({} line(s))\n{}",
        executions(&file),
        first.stderr_tail()
    );
    assert!(
        tool_answers(&row.log).is_empty(),
        "the command is still in flight: the model has no answer for it yet"
    );

    // The gateway is killed in the middle of the command (dropping the
    // harness's gateway sends SIGKILL and reaps it).
    drop(first);
    let records = custody_tree(row.state.path());

    // The second gateway, over the same state directory. The member's run
    // is open; its round asked for the command.
    let mut second = row.launch("second", false);
    let log_seen = Arc::clone(&row.log);
    let told = second.eventually(SETTLE_TIMEOUT, || !tool_answers(&log_seen).is_empty());
    let answers = tool_answers(&row.log);
    let ran_when_told = executions(&file);
    // A second execution would leave its line at its start: a short watch
    // after the model was told is enough to see one.
    second.eventually(WATCH, || executions(&file) > ran_when_told);
    let ran = executions(&file);
    eprintln!(
        "ROW interrupted shell call: the command ran {ran} time(s); the model was told: \
         {answers:?}; the killed gateway left these process records: {:?}",
        paths(&records)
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

/// A candidate launch acts nowhere. Over a state directory whose gateway
/// was killed in the middle of a member's shell command it keeps no process
/// records of its own and settles none: the command the killed gateway left
/// is still running when the candidate has become ready and has been shut
/// down, the records are what they were (the same files, each byte for
/// byte), and no model was asked anything.
/// The production launch after it then settles the call: it stops the
/// command, does not run it again, and tells the model that the call's
/// outcome is uncertain.
#[test]
fn a_candidate_launch_settles_no_process_and_leaves_the_process_records_as_they_were() {
    let row = Row::new();
    let file = row.work.path().join("pids");

    let mut first = row.launch("first", false);
    row.send_command(&mut first, a_command_that_leaves_its_pid_and_sleeps(&file));
    let started = first.eventually(SETTLE_TIMEOUT, || executions(&file) == 1);
    assert!(
        started,
        "the member's shell command runs and leaves its process id\n{}",
        first.stderr_tail()
    );
    let pid = std::fs::read_to_string(&file)
        .expect("the command's file")
        .trim()
        .to_string();
    drop(first);
    assert!(
        alive(&pid),
        "the command the killed gateway started is still running (process {pid})"
    );
    let records = custody_tree(row.state.path());
    assert!(
        records.keys().any(|path| path.ends_with(".json")),
        "the killed gateway left a record of the command's process under its state directory: \
         {:?}",
        paths(&records)
    );

    let mut candidate = row.launch("candidate", true);
    candidate.shutdown_and_reap();
    assert!(
        alive(&pid),
        "a candidate launch stops no process: the command is still running (process {pid})"
    );
    let after_candidate = custody_tree(row.state.path());
    assert!(
        differences(&records, &after_candidate).is_empty(),
        "a candidate launch leaves the process records as it found them, each file byte for \
         byte; these differ: {:?}",
        differences(&records, &after_candidate)
    );
    assert!(
        tool_answers(&row.log).is_empty(),
        "a candidate launch asks no model about the interrupted call"
    );

    let mut second = row.launch("second", false);
    let log_seen = Arc::clone(&row.log);
    let told = second.eventually(SETTLE_TIMEOUT, || !tool_answers(&log_seen).is_empty());
    let stopped = second.eventually(SETTLE_TIMEOUT, || !alive(&pid));
    let answers = tool_answers(&row.log);
    let settled = custody_tree(row.state.path());
    eprintln!(
        "ROW candidate launch over a killed gateway's state: the killed gateway left these \
         process records: {:?}; the candidate left them as they were, byte for byte, and \
         process {pid} alive; the production launch stopped the process: {stopped}, the command \
         ran {} time(s), the model was told: {answers:?}, and the records are now: {:?}",
        paths(&records),
        executions(&file),
        paths(&settled)
    );
    assert!(
        told,
        "the production launch gives the member's model an answer for the interrupted call\n{}",
        second.stderr_tail()
    );
    assert!(
        stopped,
        "the production launch stops the command the killed gateway left (process {pid})"
    );
    assert_eq!(
        executions(&file),
        1,
        "the command is not run a second time; the model was told: {answers:?}"
    );
    assert!(
        answers
            .iter()
            .all(|answer| answer.to_lowercase().contains("uncertain")),
        "the model is told that the call's outcome is uncertain: {answers:?}"
    );
    second.shutdown_and_reap();
}

/// A candidate launch creates no directory for process records. Over a
/// state directory that holds none (a production launch that built no
/// member left it) the candidate, told of the mob's member, becomes ready
/// and is shut down, and the directory is still not there. The production
/// launch with that member then creates it: a member's agent is built with
/// its process records.
#[test]
fn a_candidate_launch_creates_no_directory_for_process_records() {
    let row = Row::new();
    let custody = row.state.path().join(CUSTODY_DIR);

    let mut first = row.launch_with_roster("first", false, Vec::new());
    first.shutdown_and_reap();
    assert!(
        !custody.exists(),
        "a production launch that builds no member keeps no process records: {:?}",
        paths(&custody_tree(row.state.path()))
    );

    let mut candidate = row.launch("candidate", true);
    candidate.shutdown_and_reap();
    assert!(
        !custody.exists(),
        "a candidate launch creates no directory for process records: {:?}",
        paths(&custody_tree(row.state.path()))
    );

    let mut second = row.launch("second", false);
    second.call(
        "meta/send",
        json!({ "identity": MEMBER, "content": format!("{MARKER} answer in one word") }),
    );
    let kept = second.eventually(SETTLE_TIMEOUT, || custody.is_dir());
    let records = custody_tree(row.state.path());
    eprintln!(
        "ROW candidate launch over a state with no process records: the candidate created \
         none; the production launch with the member keeps: {:?}",
        paths(&records)
    );
    assert!(
        kept,
        "the production launch with the member keeps process records under its state \
         directory\n{}",
        second.stderr_tail()
    );
    second.shutdown_and_reap();
}
