//! A member whose own grant gate names an identity tool, over the real
//! gateway process: what a start after a kill makes of it, and what its gate
//! still refuses.
//!
//! The gateway offers a member the eight identity tools only while the
//! member's session is attached to the host's identity surface. A start that
//! follows a kill finds the stored mob running, so the mob's own start
//! restores a member that was in a run before the gateway has attached that
//! surface: the member's build carries no identity tool, and the gateway
//! publishes them to the member afterwards. A grant gate is checked at the
//! build. A name of the member's own gate that the build does not mount, and
//! that no pending tool source could provide, refuses the build, and the
//! start lists the member as broken.
//!
//! The rows:
//!
//! - a gated member with a shell command in flight at a kill is whole at the
//!   next start: its run resumes, the command is not run again, and a call
//!   of the gated identity tool is held exactly as it was before the kill;
//! - the same for a member killed while its model answers, alone and with an
//!   input queued behind the run, and for a member killed in a run twice;
//! - a gate that names a tool nothing provides still refuses the member's
//!   first build, on a launch that offers the identity tools and on one that
//!   does not;
//! - the start after a kill still refuses a member whose gate names, beside
//!   an identity tool, a tool nothing provides: it names that tool, and
//!   writes one warning for the member it leaves broken;
//! - a start that leaves nine members broken writes such a warning, with the
//!   reason, for each of the eight its ready warning names, and that warning
//!   counts nine;
//! - a gate of an identity tool on a launch that offers none builds the
//!   member, and the entry gates nothing the member has;
//! - a profile that denies an identity tool and gates it builds the member,
//!   and the deny wins.
//!
//! Each row launches `rpc_gateway --persistent` processes with a mob of one
//! roster member (nine in the row of the nine). The model is a loopback
//! chat-completions server run by this test, which records every request: no
//! provider is called.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

// The harness holds more than this target uses (the Console's door, the
// candidate launch).
#[allow(dead_code)]
#[path = "support/gateway_process.rs"]
mod gateway_process;
#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

use gateway_process::{
    CALL_TOOL, Gateway, Launch, ModelLog, RPC_TIMEOUT, SETTLE_TIMEOUT, SLOW_ANSWER,
    host_config_text, last_message, message_text, requests_where, roster_spec, start_model,
};

const MOB: &str = "gated-identity-tools-gateway";
const MODEL: &str = "gated-identity-tools-test";
/// The one roster member, of the profile `worker`.
const MEMBER: &str = "worker";
/// The identity tool the rows gate.
const GATED: &str = "identity_archive";
/// An identity tool no row gates.
const UNGATED: &str = "identity_get";
/// A name no tool source provides, one letter from [`GATED`].
const MISSPELT: &str = "identity_archived";
/// The code of the gate's refusal of a call no grant covers.
const HELD: &str = "tool_grant_required";

/// A grant gate that names [`GATED`].
const GATE: &str = r#"grant_gated = { tools = ["identity_archive"] }"#;
/// A grant gate that names [`MISSPELT`] only.
const MISSPELT_GATE: &str = r#"grant_gated = { tools = ["identity_archived"] }"#;
/// A grant gate that names [`GATED`] and [`MISSPELT`].
const GATE_WITH_A_MISSPELT_NAME: &str =
    r#"grant_gated = { tools = ["identity_archive", "identity_archived"] }"#;
/// A deny of [`GATED`] beside a grant gate that names it.
const DENIED_AND_GATED: &str = r#"deny = ["identity_archive"]
grant_gated = { tools = ["identity_archive"] }"#;

/// A mob with one turn-driven member on the loopback model. Its profile has
/// the shell and the mob tools, and `tools` after them: the lines of the
/// profile's tool table a row adds.
fn mob_config(tools: &str) -> String {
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
mob = true
{tools}
"#
    )
}

/// The launch option that has the gateway serve changes of its long-term
/// agents. The gateway then offers a member the identity tools.
fn identity_tools_offered() -> Value {
    json!({
        "identity_creation": {
            "enabled": true,
            "approval": { "rules": [{ "change": ["create"], "outcome": { "kind": "allow" } }] }
        }
    })
}

/// The launch options of a start that declares an update of the stored mob
/// definition at `revision`, on a launch that offers the identity tools.
fn a_declared_update_of(revision: u64) -> Value {
    let mut options = identity_tools_offered();
    options["mob_composition"] = json!({ "authority": "authoritative" });
    options["declare_spec_update"] = json!({ "expected_revision": revision });
    options
}

/// A command that appends one line to `file` and then sleeps. It names `sh`
/// itself, so it means the same whichever shell the tool starts.
fn a_command_that_leaves_a_line_and_sleeps(file: &Path) -> String {
    format!(
        "sh -c 'echo ran >> \"{}\"; sleep 20; echo finished'",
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

/// The user messages that started the turn a model request belongs to: the
/// user messages the request ends on, or, where it ends on a tool's answer,
/// the user messages before the model's call. A turn can start with more
/// than the message a row sent. A start after a kill builds the member
/// before the gateway publishes the identity tools to it, so the member's
/// next turn boundary finds its tools changed, and Core adds a line of its
/// own after the message that says so.
fn turn_start(request: &Value) -> Vec<String> {
    let Some(messages) = request["messages"].as_array() else {
        return Vec::new();
    };
    let mut before = messages.len();
    if messages.last().is_some_and(|last| last["role"] == "tool") {
        while before > 0 && messages[before - 1]["role"] == "tool" {
            before -= 1;
        }
        if before > 0 && messages[before - 1]["role"] == "assistant" {
            before -= 1;
        }
    }
    let mut texts: Vec<String> = messages[..before]
        .iter()
        .rev()
        .take_while(|message| message["role"] == "user")
        .map(message_text)
        .collect();
    texts.reverse();
    texts
}

/// Whether the turn a model request belongs to started with a message
/// holding `marker`.
fn turn_started_with(request: &Value, marker: &str) -> bool {
    turn_start(request).iter().any(|text| text.contains(marker))
}

/// The requests the model got that ask for the turn a message holding
/// `marker` started: each ends on the user messages that started it.
fn requests_ending_on(log: &ModelLog, marker: &str) -> Vec<Value> {
    requests_where(log, |request| {
        last_message(request).0 == "user" && turn_started_with(request, marker)
    })
}

/// What the model was told of the tool call it made in the turn a message
/// holding `marker` started: the tool's answer in each request that still
/// waits on it ([`pending_answer`]).
fn answers_for(log: &ModelLog, marker: &str) -> Vec<String> {
    requests_where(log, |_| true)
        .iter()
        .filter_map(|request| pending_answer(request, marker))
        .collect()
}

/// The tool's answer a model request still waits on, when the turn it
/// belongs to started with a message holding `marker`: the request's last
/// tool message, with no assistant message after it. Core can add lines of
/// its own after the answer, so the answer need not be the request's last
/// message. A start after a kill builds the member before the gateway
/// publishes the identity tools to it; when they reach the member before
/// its resumed run asks the model, that run's boundary finds the member's
/// tools changed and says so in the same request, after the answer.
fn pending_answer(request: &Value, marker: &str) -> Option<String> {
    let messages = request["messages"].as_array()?;
    let mut end = messages.len();
    while end > 0 && messages[end - 1]["role"] == "user" {
        end -= 1;
    }
    if end == 0 || messages[end - 1]["role"] != "tool" {
        return None;
    }
    let answer = message_text(&messages[end - 1]);
    let mut before = end;
    while before > 0 && messages[before - 1]["role"] == "tool" {
        before -= 1;
    }
    if before > 0 && messages[before - 1]["role"] == "assistant" {
        before -= 1;
    }
    messages[..before]
        .iter()
        .rev()
        .take_while(|message| message["role"] == "user")
        .any(|message| message_text(message).contains(marker))
        .then_some(answer)
}

/// What the model was asked so far, for the message of a failed row: the
/// role and the first words of the last messages of each request.
fn asked_so_far(log: &ModelLog) -> String {
    requests_where(log, |_| true)
        .iter()
        .enumerate()
        .map(|(number, request)| {
            let messages = request["messages"].as_array().cloned().unwrap_or_default();
            let tail: Vec<String> = messages
                .iter()
                .skip(messages.len().saturating_sub(4))
                .map(|message| {
                    format!(
                        "{}: {:.80}",
                        message["role"].as_str().unwrap_or_default(),
                        message_text(message)
                    )
                })
                .collect();
            format!("request {}: {tail:?}", number + 1)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The names of the tools a model request offers.
fn offered(request: &Value) -> BTreeSet<String> {
    request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| tool.pointer("/function/name").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// The members the start of `gateway` named broken in its `meta/init`
/// result.
fn left_broken(gateway: &Gateway) -> Vec<Value> {
    gateway.init_result()["broken_members"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// What the launches of one row share: the state directory, the host
/// configuration that names the loopback model, the model's log, and a
/// directory for a command's file.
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

    /// One gateway over the row's state directory whose member's profile
    /// adds `tools` to its tool table: a launch that offers the identity
    /// tools, or one that does not.
    fn launch(&self, label: &'static str, tools: &str, identity_tools: bool) -> Gateway {
        self.launch_with(label, tools, identity_tools.then(identity_tools_offered))
    }

    /// One gateway over the row's state directory under `runtime_options`.
    fn launch_with(
        &self,
        label: &'static str,
        tools: &str,
        runtime_options: Option<Value>,
    ) -> Gateway {
        self.launch_roster(
            label,
            tools,
            vec![roster_spec(MEMBER, "worker")],
            runtime_options,
        )
    }

    /// One gateway over the row's state directory whose roster callback
    /// answers `roster`, under `runtime_options`.
    fn launch_roster(
        &self,
        label: &'static str,
        tools: &str,
        roster: Vec<Value>,
        runtime_options: Option<Value>,
    ) -> Gateway {
        Gateway::boot(Launch {
            label,
            state: self.state.path(),
            host_config: &self.host_config,
            xdg_state: self.xdg_state.path(),
            mob_config: mob_config(tools),
            roster,
            auth_config: None,
            candidate: false,
            runtime_options,
            host_tools: None,
        })
    }

    /// One message to the member over the stdio host: the whole answer.
    fn send(&self, gateway: &mut Gateway, content: &str) -> Value {
        gateway.request(
            "meta/send",
            json!({ "identity": MEMBER, "content": content }),
            RPC_TIMEOUT,
        )
    }

    /// One message to the member that the gateway must take.
    fn sent(&self, gateway: &mut Gateway, content: &str) {
        gateway.call(
            "meta/send",
            json!({ "identity": MEMBER, "content": content }),
        );
    }

    /// Have the member call `tool` in a turn of its own, started by a
    /// message that holds `marker`: what its model was told of the call.
    fn member_calls(&self, gateway: &mut Gateway, marker: &str, tool: &str) -> String {
        let arguments = json!({ "identity": "nobody" });
        self.sent(gateway, &format!("{marker} {CALL_TOOL}{tool} {arguments}"));
        let log = Arc::clone(&self.log);
        let told = gateway.eventually(SETTLE_TIMEOUT, || !answers_for(&log, marker).is_empty());
        assert!(
            told,
            "the member's model is told of its call of `{tool}` ({marker})\n{}\n{}",
            asked_so_far(&self.log),
            gateway.stderr_tail()
        );
        answers_for(&self.log, marker).remove(0)
    }

    /// The first request the model got for the turn the message holding
    /// `marker` started.
    fn request_for(&self, gateway: &mut Gateway, marker: &str) -> Value {
        let log = Arc::clone(&self.log);
        let asked = gateway.eventually(SETTLE_TIMEOUT, || {
            !requests_ending_on(&log, marker).is_empty()
        });
        assert!(
            asked,
            "the member's model is asked for the turn of {marker}\n{}\n{}",
            asked_so_far(&self.log),
            gateway.stderr_tail()
        );
        requests_ending_on(&self.log, marker).remove(0)
    }

    /// Start a foreground shell command of the member that leaves one line
    /// in `file` and sleeps, and wait for the line.
    fn a_command_in_flight(&self, gateway: &mut Gateway, marker: &str, file: &Path) {
        let arguments = json!({
            "command": a_command_that_leaves_a_line_and_sleeps(file),
            "timeout_secs": 600,
        });
        self.sent(gateway, &format!("{marker} {CALL_TOOL}shell {arguments}"));
        let started = gateway.eventually(SETTLE_TIMEOUT, || executions(file) == 1);
        assert!(
            started,
            "the member's shell command runs and leaves its line ({} line(s))\n{}",
            executions(file),
            gateway.stderr_tail()
        );
        assert!(
            answers_for(&self.log, marker).is_empty(),
            "the command is still in flight: the model has no answer for it yet"
        );
    }
}

/// The start after a kill leaves no member broken.
fn assert_no_member_is_left_broken(gateway: &Gateway) {
    let broken = left_broken(gateway);
    assert!(
        broken.is_empty(),
        "the start after the kill leaves no member broken, and it names: {broken:?}\n{}",
        gateway.stderr_tail()
    );
}

/// A gated member with a shell command in flight at a kill is whole at the
/// next start. The start names no member broken and resumes the member's
/// run: the command is not run a second time, and the member's model is told
/// that the call's outcome is uncertain. The identity tools are published to
/// the member the start built, the gated one is still not offered, and a
/// call of it is held exactly as it was before the kill.
#[test]
fn a_gated_member_with_a_command_in_flight_at_a_kill_is_whole_at_the_next_start() {
    const BEFORE: &str = "HELD-BEFORE-THE-KILL";
    const COMMAND: &str = "COMMAND-IN-FLIGHT";
    const AFTER: &str = "HELD-AFTER-THE-KILL";
    let row = Row::new();
    let file = row.work.path().join("executions");

    let mut first = row.launch("first", GATE, true);
    let held_before = row.member_calls(&mut first, BEFORE, GATED);
    assert!(
        held_before.contains(HELD),
        "before the kill the gate holds the member's call of `{GATED}`: {held_before}"
    );
    row.a_command_in_flight(&mut first, COMMAND, &file);
    // The gateway is killed in the middle of the command (dropping the
    // harness's gateway sends SIGKILL and reaps it).
    drop(first);

    let mut second = row.launch("second", GATE, true);
    assert_no_member_is_left_broken(&second);
    let state = second.call("meta/status_identity", json!({ "identity": MEMBER }))["state"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_ne!(state, "broken", "the member's state after the start");

    // The run the kill interrupted is resumed by the start itself.
    let log = Arc::clone(&row.log);
    let told = second.eventually(SETTLE_TIMEOUT, || !answers_for(&log, COMMAND).is_empty());
    let answers = answers_for(&row.log, COMMAND);
    let ran = executions(&file);
    eprintln!(
        "ROW gated member, command in flight at a kill: the member's state is {state}; the \
         command ran {ran} time(s); the model was told: {answers:?}"
    );
    assert!(
        told,
        "the start resumes the member's run: its model is given an answer for the interrupted \
         call (the command ran {ran} time(s))\n{}",
        second.stderr_tail()
    );
    assert_eq!(
        ran, 1,
        "the command that was in flight at the kill is not run a second time; the model was \
         told: {answers:?}"
    );
    assert!(
        answers[0].to_lowercase().contains("uncertain"),
        "the model is told that the call's outcome is uncertain: {answers:?}"
    );

    // The gate holds the same call after the start, with the same words.
    let held_after = row.member_calls(&mut second, AFTER, GATED);
    eprintln!(
        "ROW gated member, command in flight at a kill: the call after the start: {held_after}"
    );
    assert_eq!(
        held_after, held_before,
        "after the start the gate holds the member's call of `{GATED}` exactly as before the kill"
    );
    // The identity tools reached the member the start built: one the gate
    // does not name is offered, and the gated one is not, in any request.
    let asked = row.request_for(&mut second, AFTER);
    assert!(
        offered(&asked).contains(UNGATED),
        "the identity tools are published to the member the start built: {:?}",
        offered(&asked)
    );
    let offering_the_gated_tool =
        requests_where(&row.log, |request| offered(request).contains(GATED));
    assert!(
        offering_the_gated_tool.is_empty(),
        "no request offers the gated tool `{GATED}` ({} do)",
        offering_the_gated_tool.len()
    );
    eprintln!(
        "ROW gated member, command in flight at a kill: the model was asked:\n{}",
        asked_so_far(&row.log)
    );
    second.shutdown_and_reap();
}

/// A gated member is killed while its model answers the first request of a
/// run: no round of the run is committed and no tool call is in flight. With
/// `queued`, a second input waits behind the run. The next start names no
/// member broken and asks the model for the turn again; the input that
/// waited is put to the model after it; and the gate holds.
fn a_kill_while_the_model_answers(queued: bool) {
    const TURN: &str = "TURN-AT-THE-KILL";
    const QUEUED: &str = "QUEUED-BEHIND-IT";
    const AFTER: &str = "HELD-AFTER-THE-KILL";
    let row = Row::new();

    let mut first = row.launch("first", GATE, true);
    row.sent(
        &mut first,
        &format!("{TURN} {SLOW_ANSWER} answer in one word"),
    );
    row.request_for(&mut first, TURN);
    if queued {
        row.sent(&mut first, &format!("{QUEUED} answer in one word"));
    }
    drop(first);

    let mut second = row.launch("second", GATE, true);
    assert_no_member_is_left_broken(&second);
    let log = Arc::clone(&row.log);
    let asked_again =
        second.eventually(SETTLE_TIMEOUT, || requests_ending_on(&log, TURN).len() >= 2);
    assert!(
        asked_again,
        "the start resumes the member's run: its model is asked for the turn again ({} \
         request(s) for it)\n{}",
        requests_ending_on(&row.log, TURN).len(),
        second.stderr_tail()
    );
    if queued {
        row.request_for(&mut second, QUEUED);
    }
    let held = row.member_calls(&mut second, AFTER, GATED);
    eprintln!(
        "ROW gated member killed while its model answers (queued: {queued}): {held}; the model \
         was asked:\n{}",
        asked_so_far(&row.log)
    );
    assert!(
        held.contains(HELD),
        "after the start the gate holds the member's call of `{GATED}`: {held}"
    );
    second.shutdown_and_reap();
}

#[test]
fn a_gated_member_killed_while_its_model_answers_is_whole_at_the_next_start() {
    a_kill_while_the_model_answers(false);
}

#[test]
fn a_gated_member_killed_with_an_input_queued_is_whole_at_the_next_start() {
    a_kill_while_the_model_answers(true);
}

/// A second kill does not break the member either. The member is killed in
/// a run, built by the next start, and killed in a run again: the start
/// after that builds the member the first start after a kill built, whose
/// session now records the gate that start resolved. It names no member
/// broken, asks the model for the second turn again, and the gate holds.
#[test]
fn a_gated_member_killed_in_a_run_twice_is_whole_at_each_start() {
    const FIRST: &str = "TURN-AT-THE-FIRST-KILL";
    const SECOND: &str = "TURN-AT-THE-SECOND-KILL";
    const AFTER: &str = "HELD-AFTER-BOTH";
    let row = Row::new();

    let mut first = row.launch("first", GATE, true);
    row.sent(
        &mut first,
        &format!("{FIRST} {SLOW_ANSWER} answer in one word"),
    );
    row.request_for(&mut first, FIRST);
    drop(first);

    let mut second = row.launch("second", GATE, true);
    assert_no_member_is_left_broken(&second);
    let log = Arc::clone(&row.log);
    let asked_again = second.eventually(SETTLE_TIMEOUT, || {
        requests_ending_on(&log, FIRST).len() >= 2
    });
    assert!(
        asked_again,
        "the first start after a kill asks the model for the turn again\n{}",
        second.stderr_tail()
    );
    row.sent(
        &mut second,
        &format!("{SECOND} {SLOW_ANSWER} answer in one word"),
    );
    row.request_for(&mut second, SECOND);
    drop(second);

    let mut third = row.launch("third", GATE, true);
    assert_no_member_is_left_broken(&third);
    let log = Arc::clone(&row.log);
    let asked_again = third.eventually(SETTLE_TIMEOUT, || {
        requests_ending_on(&log, SECOND).len() >= 2
    });
    assert!(
        asked_again,
        "the start after the second kill asks the model for the second turn again\n{}",
        third.stderr_tail()
    );
    let held = row.member_calls(&mut third, AFTER, GATED);
    eprintln!(
        "ROW gated member killed in a run twice: {held}; the model was asked:\n{}",
        asked_so_far(&row.log)
    );
    assert!(
        held.contains(HELD),
        "after both kills the gate holds the member's call of `{GATED}`: {held}"
    );
    third.shutdown_and_reap();
}

/// A gate that names a tool nothing provides still refuses the member's
/// first build: on a launch that offers the identity tools, and on one that
/// does not, where the build carries no identity tool, as the build of a
/// start after a kill does. The refusal names the tool, and the model is
/// asked nothing.
#[test]
fn a_gate_that_names_a_tool_nothing_provides_refuses_the_members_first_build() {
    for identity_tools in [true, false] {
        let row = Row::new();
        let mut gateway = row.launch("first", MISSPELT_GATE, identity_tools);
        let refused = row.send(&mut gateway, "WAKE answer in one word");
        let message = refused["error"]["message"].as_str().unwrap_or_default();
        eprintln!(
            "ROW misspelt gate at the first build (identity tools offered: {identity_tools}): \
             {message}"
        );
        assert!(
            message.contains(&format!(
                "'{MISSPELT}' is grant-gated, but no tool source of this build provides it"
            )),
            "the member's first build is refused for the name nothing provides (identity tools \
             offered: {identity_tools}): {refused}"
        );
        assert!(
            requests_where(&row.log, |_| true).is_empty(),
            "the model is asked nothing"
        );
        gateway.shutdown_and_reap();
    }
}

/// The start after a kill still refuses a member whose gate names a tool
/// nothing provides. The member is killed in a run under a gate of an
/// identity tool; the host then declares a definition whose gate names that
/// tool and a name nothing provides. The start that carries the declaration
/// leaves the member broken for that name, not for the identity tool, and
/// writes one warning for the member, with its name and the reason.
#[test]
fn a_start_after_a_kill_still_refuses_a_gate_that_names_a_tool_nothing_provides() {
    const COMMAND: &str = "COMMAND-IN-FLIGHT";
    let row = Row::new();
    let file = row.work.path().join("executions");

    let mut first = row.launch("first", GATE, true);
    row.a_command_in_flight(&mut first, COMMAND, &file);
    drop(first);

    let mut second = row.launch_with(
        "second",
        GATE_WITH_A_MISSPELT_NAME,
        Some(a_declared_update_of(1)),
    );
    let broken = left_broken(&second);
    eprintln!("ROW misspelt gate at the start after a kill: broken_members = {broken:?}");
    assert_eq!(
        broken.len(),
        1,
        "the start leaves the one member broken: {broken:?}\n{}",
        second.stderr_tail()
    );
    assert_eq!(broken[0]["member_id"], MEMBER, "{broken:?}");
    let error = broken[0]["error"].as_str().unwrap_or_default();
    assert!(
        error.contains(&format!("'{MISSPELT}' is grant-gated")),
        "the start refuses the member for the name nothing provides, not for the identity tool: \
         {error}"
    );

    // The warning was written before the init was answered and arrives on
    // another pipe: the row waits for it before it reads it.
    let warnings = second.stderr_lines_with_at_least("left this member broken", 1, SETTLE_TIMEOUT);
    eprintln!("ROW misspelt gate at the start after a kill: the start's warnings: {warnings:?}");
    assert_eq!(
        warnings.len(),
        1,
        "the start writes one warning for the member it leaves broken: {warnings:?}\n{}",
        second.stderr_tail()
    );
    assert!(
        warnings[0].contains("WARN")
            && warnings[0].contains(MEMBER)
            && warnings[0].contains("code=none")
            && warnings[0].contains(&format!("'{MISSPELT}' is grant-gated")),
        "the warning names the member, says that Core recorded no code, and gives the reason: \
         {warnings:?}"
    );
    second.shutdown_and_reap();
    // The process has ended, so its whole standard error is read: the count
    // is of everything it wrote.
    assert_eq!(
        second
            .whole_stderr_lines_with("left this member broken", SETTLE_TIMEOUT)
            .len(),
        1,
        "the gateway wrote one such line in all"
    );
}

/// The start writes a line of its own, with the reason, for each of the
/// first eight members it leaves broken, and counts the rest in its ready
/// warning: the bound of the names in that warning. Nine members are killed
/// in a run; the host then declares a gate that names a tool nothing
/// provides, and the start that carries the declaration leaves all nine
/// broken.
#[test]
fn the_start_writes_a_warning_for_each_of_the_first_eight_members_it_leaves_broken() {
    let row = Row::new();
    let members: Vec<String> = (1..=9).map(|number| format!("worker-{number}")).collect();
    let roster: Vec<Value> = members
        .iter()
        .map(|member| roster_spec(member, "worker"))
        .collect();
    let turn_of = |member: &str| format!("TURN-OF-{member} ");

    let mut first = row.launch_roster(
        "first",
        GATE,
        roster.clone(),
        Some(identity_tools_offered()),
    );
    for member in &members {
        first.call(
            "meta/send",
            json!({
                "identity": member,
                "content": format!("{}{SLOW_ANSWER} answer in one word", turn_of(member)),
            }),
        );
    }
    let log = Arc::clone(&row.log);
    let all_in_a_run = first.eventually(SETTLE_TIMEOUT, || {
        members
            .iter()
            .all(|member| !requests_ending_on(&log, &turn_of(member)).is_empty())
    });
    assert!(
        all_in_a_run,
        "each of the nine members is in a run, waiting for its model\n{}",
        first.stderr_tail()
    );
    drop(first);

    let mut second = row.launch_roster(
        "second",
        GATE_WITH_A_MISSPELT_NAME,
        roster,
        Some(a_declared_update_of(1)),
    );
    let broken = left_broken(&second);
    assert_eq!(
        broken.len(),
        members.len(),
        "the start leaves all nine members broken: {broken:?}\n{}",
        second.stderr_tail()
    );
    // The gateway writes its warnings before it answers the init, but they
    // arrive here on another pipe, read by a thread of its own: the row
    // waits for them before it reads them.
    let ready = second.stderr_lines_with_at_least("left members broken", 1, SETTLE_TIMEOUT);
    let warnings = second.stderr_lines_with_at_least("left this member broken", 8, SETTLE_TIMEOUT);
    eprintln!(
        "ROW nine members left broken: the ready warning: {ready:?}; {} line(s) of a member's \
         own",
        warnings.len()
    );
    assert_eq!(
        ready.len(),
        1,
        "the start writes its one ready warning: {ready:?}"
    );
    assert!(
        ready[0].contains("broken_member_count=9") && ready[0].contains("and 1 more"),
        "the ready warning counts nine and names eight: {ready:?}"
    );
    assert_eq!(
        warnings.len(),
        8,
        "the start writes a line of its own for each of the eight members its ready warning \
         names: {warnings:?}"
    );
    // The lines stand in the order of the init result's broken members, one
    // for each of its first eight.
    let named: Vec<&str> = broken
        .iter()
        .take(8)
        .filter_map(|entry| entry["member_id"].as_str())
        .collect();
    assert_eq!(
        named.len(),
        8,
        "the init result names each broken member: {broken:?}"
    );
    for (warning, member) in warnings.iter().zip(&named) {
        assert!(
            warning.contains("WARN")
                && warning.contains(&format!("member={member} "))
                && warning.contains("code=none")
                && warning.contains(&format!("'{MISSPELT}' is grant-gated")),
            "each line names its member, in the init result's order ({member} here), and \
             gives the reason: {warning}"
        );
    }
    second.shutdown_and_reap();
    // The process has ended, so its whole standard error is read: the two
    // counts are of everything it wrote.
    assert_eq!(
        second
            .whole_stderr_lines_with("left this member broken", SETTLE_TIMEOUT)
            .len(),
        8,
        "the gateway wrote eight such lines in all"
    );
    assert_eq!(
        second
            .whole_stderr_lines_with("left members broken", SETTLE_TIMEOUT)
            .len(),
        1,
        "the gateway wrote one ready warning in all"
    );
}

/// A gate of an identity tool on a launch that offers no identity tool
/// builds the member: the entry gates nothing the member has. No identity
/// tool is offered, and a call of the gated name finds no tool.
#[test]
fn a_gate_of_an_identity_tool_is_inert_where_no_identity_tool_is_offered() {
    const WAKE: &str = "WAKE";
    const ASKS: &str = "ASKS-FOR-IT";
    let row = Row::new();
    let mut gateway = row.launch("first", GATE, false);
    let woken = row.send(&mut gateway, &format!("{WAKE} answer in one word"));
    assert!(
        woken.get("error").is_none(),
        "the member is built on a launch that offers no identity tool: {woken}\n{}",
        gateway.stderr_tail()
    );
    let asked = row.request_for(&mut gateway, WAKE);
    let identity_tools: Vec<String> = offered(&asked)
        .into_iter()
        .filter(|name| name.starts_with("identity_"))
        .collect();
    assert!(
        identity_tools.is_empty(),
        "the launch offers the member no identity tool: {identity_tools:?}"
    );
    let answer = row.member_calls(&mut gateway, ASKS, GATED);
    eprintln!("ROW gate of an identity tool where none is offered: the call is answered: {answer}");
    assert!(
        answer.contains("tool_not_found") && !answer.contains(HELD),
        "a call of the gated name finds no tool, and is not held for a grant: {answer}"
    );
    let broken = gateway.call("meta/status", json!({}))["broken_members"].clone();
    assert!(
        broken.is_null(),
        "the gateway holds no member broken: {broken}"
    );
    gateway.shutdown_and_reap();
}

/// A profile that denies an identity tool and gates it builds the member,
/// and the deny wins: the tool is not offered, and a call of it is refused
/// as denied, not held for a grant.
#[test]
fn a_deny_of_a_gated_identity_tool_wins() {
    const WAKE: &str = "WAKE";
    const ASKS: &str = "ASKS-FOR-IT";
    let row = Row::new();
    let mut gateway = row.launch("first", DENIED_AND_GATED, true);
    let woken = row.send(&mut gateway, &format!("{WAKE} answer in one word"));
    assert!(
        woken.get("error").is_none(),
        "the member whose profile denies and gates `{GATED}` is built: {woken}\n{}",
        gateway.stderr_tail()
    );
    let asked = row.request_for(&mut gateway, WAKE);
    assert!(
        offered(&asked).contains(UNGATED) && !offered(&asked).contains(GATED),
        "the identity tools are offered without the denied one: {:?}",
        offered(&asked)
    );
    let answer = row.member_calls(&mut gateway, ASKS, GATED);
    eprintln!("ROW deny of a gated identity tool: the call is answered: {answer}");
    assert!(
        answer.contains("access_denied") && !answer.contains(HELD),
        "the call of the denied tool is refused as denied, not held for a grant: {answer}"
    );
    gateway.shutdown_and_reap();
}
