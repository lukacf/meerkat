//! A member whose own grant gate names a tool its host gives it, over the
//! real gateway process: what a start makes of the member after a stop in a
//! run, and what its gate still refuses.
//!
//! A host gives a member its own tools through one of two doors. Its session
//! builder (`callback/build_agent`) puts them in the member's build. Its
//! agent customizer (`callback/agent_customizer/customize_build`) puts them
//! on the member's session after the build. A grant gate is checked at the
//! build: a name of the member's own gate that the build does not mount, and
//! that no pending tool source could provide, refuses the build.
//!
//! A start that follows a stop in a run finds the stored mob running, so the
//! mob's own start restores the member before the gateway has asked the
//! customizer: the member's build carries no tool of the customizer.
//!
//! The rows:
//!
//! - a gate that names a tool of the agent customizer holds a call of it
//!   from the member's first build, and without the gate the call reaches
//!   the host;
//! - a member with such a gate that is in a run when the gateway is killed,
//!   or stopped normally, is whole at the next start: the start names no
//!   member broken, the run resumes, and the gate holds as before;
//! - the same member under a gate of a tool the session builder gives is
//!   whole at the start after a kill;
//! - a gate that names a tool the customizer does not give refuses the
//!   member at its first build, for that name;
//! - the start after a kill refuses a member whose gate names, beside the
//!   customizer's tool, a name nothing provides: for that name, not for the
//!   customizer's tool.
//!
//! Each row launches `rpc_gateway --persistent` processes with a mob of one
//! roster member. The row plays the host: it answers the gateway's callbacks
//! and keeps every call of a host tool. The model is a loopback
//! chat-completions server run by this test, which records every request: no
//! provider is called.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::path::PathBuf;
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
    CALL_TOOL, Gateway, HostTools, HostToolsDoor, Launch, ModelLog, RPC_TIMEOUT, SETTLE_TIMEOUT,
    SLOW_ANSWER, host_config_text, last_message, message_text, requests_where, roster_spec,
    start_model,
};

const MOB: &str = "gated-host-tool-gateway";
const MODEL: &str = "gated-host-tool-test";
/// The one roster member, of the profile `worker`.
const MEMBER: &str = "worker";
/// The tool the row's host gives the member.
const HOST_TOOL: &str = "notes_lookup";
/// What the host answers a call of [`HOST_TOOL`].
const HOST_ANSWER: &str = "THE-HOST-ANSWERED-THE-LOOKUP";
/// A name no tool source provides. It sorts after [`HOST_TOOL`], so a gate
/// that names both is judged for [`HOST_TOOL`] first.
const MISSPELT: &str = "notes_lookups";
/// The code of the gate's refusal of a call no grant covers.
const HELD: &str = "tool_grant_required";

/// A grant gate that names [`HOST_TOOL`].
const GATE: &str = r#"grant_gated = { tools = ["notes_lookup"] }"#;
/// A grant gate that names [`MISSPELT`] only.
const MISSPELT_GATE: &str = r#"grant_gated = { tools = ["notes_lookups"] }"#;
/// A grant gate that names [`HOST_TOOL`] and [`MISSPELT`].
const GATE_WITH_A_MISSPELT_NAME: &str =
    r#"grant_gated = { tools = ["notes_lookup", "notes_lookups"] }"#;

/// A mob with one turn-driven member on the loopback model. Its profile has
/// the mob tools, and `tools` after them: the lines of the profile's tool
/// table a row adds.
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
mob = true
{tools}
"#
    )
}

/// The host's tool, as either door carries it.
fn host_tool_spec() -> Value {
    json!({
        "name": HOST_TOOL,
        "description": "Look a note up on the host.",
        "input_schema": { "type": "object", "properties": {} }
    })
}

/// A host that gives [`HOST_TOOL`] through `door`.
fn a_host_giving_the_tool(door: HostToolsDoor) -> HostTools {
    HostTools {
        door,
        tools: vec![host_tool_spec()],
        answer: HOST_ANSWER.to_string(),
    }
}

/// The launch options of a start that declares an update of the stored mob
/// definition at `revision`.
fn a_declared_update_of(revision: u64) -> Value {
    json!({
        "mob_composition": { "authority": "authoritative" },
        "declare_spec_update": { "expected_revision": revision }
    })
}

/// The user messages that started the turn a model request belongs to: the
/// user messages the request ends on, or, where it ends on a tool's answer,
/// the user messages before the model's call. A turn can start with more
/// than the message a row sent: a member built before its host's tools were
/// put on its session finds its tools changed at its next turn boundary, and
/// Core adds a line of its own after the message that says so.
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
/// message. A start after a kill builds the member before its host's
/// customizer has given its tools; when they reach the member before its
/// resumed run asks the model, that run's boundary finds the member's tools
/// changed and says so in the same request, after the answer.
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

/// The members the start of `gateway` named broken in its `meta/init`
/// result.
fn left_broken(gateway: &Gateway) -> Vec<Value> {
    gateway.init_result()["broken_members"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The start after a stop in a run leaves no member broken.
fn assert_no_member_is_left_broken(gateway: &Gateway) {
    let broken = left_broken(gateway);
    assert!(
        broken.is_empty(),
        "the start after the stop leaves no member broken, and it names: {broken:?}\nthe \
         callbacks the start asked of its host: {:?}\n{}",
        gateway.callbacks(),
        gateway.stderr_tail()
    );
}

/// What the launches of one row share: the state directory, the host
/// configuration that names the loopback model, the model's log, and the
/// door the row's host gives its tool through.
struct Row {
    state: tempfile::TempDir,
    xdg_state: tempfile::TempDir,
    host_config: PathBuf,
    log: ModelLog,
    door: HostToolsDoor,
    _config_dir: tempfile::TempDir,
}

impl Row {
    fn new(door: HostToolsDoor) -> Self {
        let config_dir = tempfile::tempdir().expect("config dir");
        let log: ModelLog = Arc::new(Mutex::new(Vec::new()));
        let base_url = start_model(Arc::clone(&log));
        let host_config = config_dir.path().join("config.toml");
        std::fs::write(&host_config, host_config_text(&base_url, MOB, MODEL))
            .expect("write host config");
        Self {
            state: tempfile::tempdir().expect("state dir"),
            xdg_state: tempfile::tempdir().expect("XDG state dir"),
            host_config,
            log,
            door,
            _config_dir: config_dir,
        }
    }

    /// One gateway over the row's state directory whose member's profile
    /// adds `tools` to its tool table, with a host that gives [`HOST_TOOL`]
    /// through the row's door.
    fn launch(&self, label: &'static str, tools: &str) -> Gateway {
        self.launch_with(label, tools, None)
    }

    /// The same under `runtime_options`.
    fn launch_with(
        &self,
        label: &'static str,
        tools: &str,
        runtime_options: Option<Value>,
    ) -> Gateway {
        self.launch_through(label, tools, runtime_options, self.door)
    }

    /// The same with a host that gives its tool through `door`.
    fn launch_through(
        &self,
        label: &'static str,
        tools: &str,
        runtime_options: Option<Value>,
        door: HostToolsDoor,
    ) -> Gateway {
        Gateway::boot(Launch {
            label,
            state: self.state.path(),
            host_config: &self.host_config,
            xdg_state: self.xdg_state.path(),
            mob_config: mob_config(tools),
            roster: vec![roster_spec(MEMBER, "worker")],
            auth_config: None,
            candidate: false,
            runtime_options,
            host_tools: Some(a_host_giving_the_tool(door)),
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

    /// Have the member call [`HOST_TOOL`] in a turn of its own, started by a
    /// message that holds `marker`: what its model was told of the call.
    fn member_calls_the_host_tool(&self, gateway: &mut Gateway, marker: &str) -> String {
        let arguments = json!({});
        self.sent(
            gateway,
            &format!("{marker} {CALL_TOOL}{HOST_TOOL} {arguments}"),
        );
        let log = Arc::clone(&self.log);
        let told = gateway.eventually(SETTLE_TIMEOUT, || !answers_for(&log, marker).is_empty());
        assert!(
            told,
            "the member's model is told of its call of `{HOST_TOOL}` ({marker})\n{}\n{}",
            asked_so_far(&self.log),
            gateway.stderr_tail()
        );
        answers_for(&self.log, marker).remove(0)
    }

    /// Start a turn of the member whose model does not answer, and wait
    /// until the model was asked for it: the member is in a run.
    fn a_run_in_flight(&self, gateway: &mut Gateway, marker: &str) {
        self.sent(
            gateway,
            &format!("{marker} {SLOW_ANSWER} answer in one word"),
        );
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
    }
}

/// How a row ends the gateway that holds the member in a run.
#[derive(Clone, Copy, Debug)]
enum Ending {
    /// SIGKILL.
    Killed,
    /// `meta/shutdown`, answered complete.
    Stopped,
}

/// End `gateway` the way `ending` says.
fn end(mut gateway: Gateway, ending: Ending) {
    match ending {
        // Dropping the harness's gateway sends SIGKILL and reaps it.
        Ending::Killed => drop(gateway),
        Ending::Stopped => gateway.shutdown_and_reap(),
    }
}

/// A gate that names a tool of the host's agent customizer holds a call of
/// it from the member's first build: the start names no member broken, the
/// call is refused for want of a grant and does not reach the host. Without
/// the gate the same call reaches the host, and the model is given the
/// host's answer: the name is a tool of the customizer, and the gate is what
/// holds it.
#[test]
fn a_gate_of_a_customizer_tool_holds_from_the_members_first_build() {
    const CALL: &str = "CALL-OF-THE-HOST-TOOL";

    let gated = Row::new(HostToolsDoor::AgentCustomizer);
    let mut gateway = gated.launch("gated", GATE);
    assert!(
        left_broken(&gateway).is_empty(),
        "the first start under the gate leaves no member broken: {:?}\n{}",
        left_broken(&gateway),
        gateway.stderr_tail()
    );
    let held = gated.member_calls_the_host_tool(&mut gateway, CALL);
    eprintln!("ROW gate of a customizer tool, first build: {held}");
    assert!(
        held.contains(HELD),
        "the gate holds the member's call of `{HOST_TOOL}`: {held}"
    );
    assert!(
        gateway.host_tool_calls().is_empty(),
        "the held call does not reach the host: {:?}",
        gateway.host_tool_calls()
    );
    gateway.shutdown_and_reap();

    let ungated = Row::new(HostToolsDoor::AgentCustomizer);
    let mut gateway = ungated.launch("ungated", "");
    let answered = ungated.member_calls_the_host_tool(&mut gateway, CALL);
    eprintln!("ROW no gate, first build: {answered}");
    assert!(
        answered.contains(HOST_ANSWER),
        "without the gate the model is given the host's answer: {answered}"
    );
    assert_eq!(
        gateway.host_tool_calls().len(),
        1,
        "without the gate the call reaches the host once: {:?}",
        gateway.host_tool_calls()
    );
    gateway.shutdown_and_reap();
}

/// A member whose gate names the host's tool is in a run when its gateway
/// ends. The next start names no member broken and asks the model for the
/// turn again, and the gate holds a call of the tool as it did before: the
/// call is refused for want of a grant and does not reach the host.
fn a_gated_member_in_a_run_is_whole_at_the_next_start(door: HostToolsDoor, ending: Ending) {
    const BEFORE: &str = "HELD-BEFORE-THE-STOP";
    const TURN: &str = "TURN-AT-THE-STOP";
    const AFTER: &str = "HELD-AFTER-THE-STOP";
    let row = Row::new(door);

    let mut first = row.launch("first", GATE);
    let held_before = row.member_calls_the_host_tool(&mut first, BEFORE);
    assert!(
        held_before.contains(HELD),
        "before the stop the gate holds the member's call of `{HOST_TOOL}`: {held_before}"
    );
    row.a_run_in_flight(&mut first, TURN);
    end(first, ending);

    let mut second = row.launch("second", GATE);
    eprintln!(
        "ROW gated {door:?} tool, {ending:?} in a run: the start names broken {:?}; it asked its \
         host: {:?}",
        left_broken(&second),
        second.callbacks()
    );
    assert_no_member_is_left_broken(&second);
    let state = second.call("meta/status_identity", json!({ "identity": MEMBER }))["state"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_ne!(state, "broken", "the member's state after the start");

    // The run the stop interrupted is resumed by the start itself.
    let log = Arc::clone(&row.log);
    let asked_again =
        second.eventually(SETTLE_TIMEOUT, || requests_ending_on(&log, TURN).len() >= 2);
    assert!(
        asked_again,
        "the start resumes the member's run: its model is asked for the turn again ({} \
         request(s) for it)\n{}\n{}",
        requests_ending_on(&row.log, TURN).len(),
        asked_so_far(&row.log),
        second.stderr_tail()
    );

    let held_after = row.member_calls_the_host_tool(&mut second, AFTER);
    eprintln!(
        "ROW gated {door:?} tool, {ending:?} in a run: the call after the start: {held_after}; \
         the model was asked:\n{}",
        asked_so_far(&row.log)
    );
    assert!(
        held_after.contains(HELD),
        "after the start the gate holds the member's call of `{HOST_TOOL}`: {held_after}"
    );
    assert!(
        second.host_tool_calls().is_empty(),
        "no call of the gated tool reaches the host after the start: {:?}",
        second.host_tool_calls()
    );
    second.shutdown_and_reap();
}

#[test]
fn a_member_with_a_gated_customizer_tool_killed_in_a_run_is_whole_at_the_next_start() {
    a_gated_member_in_a_run_is_whole_at_the_next_start(
        HostToolsDoor::AgentCustomizer,
        Ending::Killed,
    );
}

#[test]
fn a_member_with_a_gated_customizer_tool_stopped_in_a_run_is_whole_at_the_next_start() {
    a_gated_member_in_a_run_is_whole_at_the_next_start(
        HostToolsDoor::AgentCustomizer,
        Ending::Stopped,
    );
}

/// The control of the two rows above: the tool the session builder gives is
/// in the member's build, so a gate of it holds across a kill in a run.
#[test]
fn a_member_with_a_gated_session_builder_tool_killed_in_a_run_is_whole_at_the_next_start() {
    a_gated_member_in_a_run_is_whole_at_the_next_start(
        HostToolsDoor::SessionBuilder,
        Ending::Killed,
    );
}

/// A host that never publishes. A member whose gate names the host's tool
/// is in a run when its gateway is killed, and at the next start the host's
/// customizer answers every build with an error: the gateway publishes no
/// tool to the member and never releases its run starts. The member is held,
/// not broken: the start names no member broken, the gate is not judged, and
/// the run the kill interrupted does not resume, so the model is asked
/// nothing more for it.
#[test]
fn a_member_whose_host_never_publishes_its_gated_tool_is_held_and_not_broken() {
    const TURN: &str = "TURN-AT-THE-KILL";
    let row = Row::new(HostToolsDoor::AgentCustomizer);

    let mut first = row.launch("first", GATE);
    row.a_run_in_flight(&mut first, TURN);
    end(first, Ending::Killed);
    let asked_before = requests_ending_on(&row.log, TURN).len();

    let mut second =
        row.launch_through("second", GATE, None, HostToolsDoor::RefusingAgentCustomizer);
    eprintln!(
        "ROW host never publishes, start after a kill: the start names broken {:?}; it asked its \
         host: {:?}",
        left_broken(&second),
        second.callbacks()
    );
    assert_no_member_is_left_broken(&second);
    let state = second.call("meta/status_identity", json!({ "identity": MEMBER }))["state"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_ne!(state, "broken", "the member's state after the start");
    assert!(
        second
            .callbacks()
            .iter()
            .any(|method| method == "callback/agent_customizer/customize_build"),
        "the start asked the host's customizer for the member's tools, and was refused: {:?}",
        second.callbacks()
    );

    // Held: nothing was published, so the member's run starts are not
    // released and the run the kill interrupted does not resume.
    let log = Arc::clone(&row.log);
    let resumed = second.eventually(std::time::Duration::from_secs(5), || {
        requests_ending_on(&log, TURN).len() > asked_before
    });
    eprintln!(
        "ROW host never publishes, start after a kill: the member's state is {state}; the model \
         was asked for the turn {} time(s) before the kill and {} after",
        asked_before,
        requests_ending_on(&row.log, TURN).len()
    );
    assert!(
        !resumed,
        "a member its host has published no tools to starts no run: its model is not asked for \
         the interrupted turn again\n{}\n{}",
        asked_so_far(&row.log),
        second.stderr_tail()
    );
    second.shutdown_and_reap();
}

/// A gate that names a tool the customizer does not give refuses the member
/// at its first build, for that name, and the model is asked nothing: a
/// name an operator got wrong is not waved through because the host has a
/// customizer.
#[test]
fn a_gate_that_names_a_tool_the_customizer_does_not_give_refuses_the_members_first_build() {
    let row = Row::new(HostToolsDoor::AgentCustomizer);
    let mut gateway = row.launch("first", MISSPELT_GATE);
    let refused = row.send(&mut gateway, "WAKE answer in one word");
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    eprintln!(
        "ROW misspelt gate beside a customizer, first build: the start names broken {:?}; the \
         send answered: {message}",
        left_broken(&gateway)
    );
    assert!(
        message.contains(&format!(
            "'{MISSPELT}' is grant-gated, but no tool source of this build provides it"
        )),
        "the member's first build is refused for the name nothing provides: {refused}\n{}",
        gateway.stderr_tail()
    );
    assert!(
        requests_where(&row.log, |_| true).is_empty(),
        "the model is asked nothing"
    );
    gateway.shutdown_and_reap();
}

/// The start after a kill still refuses a member whose gate names a tool
/// nothing provides. The member is killed in a run under a gate of the
/// customizer's tool; the host then declares a definition whose gate names
/// that tool and a name nothing provides. The start that carries the
/// declaration leaves the member broken for that name, not for the
/// customizer's tool. The member is then broken and not waiting: its status
/// says broken and names no unpublished tools, and a message to it is
/// refused for that name.
#[test]
fn a_start_after_a_kill_refuses_a_gate_that_names_a_tool_the_customizer_does_not_give() {
    const TURN: &str = "TURN-AT-THE-KILL";
    let row = Row::new(HostToolsDoor::AgentCustomizer);

    let mut first = row.launch("first", GATE);
    row.a_run_in_flight(&mut first, TURN);
    end(first, Ending::Killed);

    let mut second = row.launch_with(
        "second",
        GATE_WITH_A_MISSPELT_NAME,
        Some(a_declared_update_of(1)),
    );
    let broken = left_broken(&second);
    eprintln!(
        "ROW misspelt gate beside a customizer, start after a kill: broken_members = {broken:?}; \
         the start asked its host: {:?}",
        second.callbacks()
    );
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
        "the start refuses the member for the name nothing provides, not for the customizer's \
         tool: {error}"
    );

    // Broken, not waiting: the member's status names no unpublished tools
    // beside its state, and a message to it is refused with the gate's
    // reason, not held for a later publication.
    let status = second.call("meta/status_identity", json!({ "identity": MEMBER }));
    let refused = row.send(&mut second, "WAKE answer in one word");
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    eprintln!(
        "ROW misspelt gate beside a customizer, start after a kill: the member's status says \
         state {} and customizer_tools_pending {}; a message to it answered: {message}",
        status["state"], status["customizer_tools_pending"]
    );
    assert_eq!(status["state"], "broken", "the member's state: {status}");
    assert!(
        status["customizer_tools_pending"].is_null(),
        "a member broken for its gate waits for no publication: {status}"
    );
    assert!(
        message.contains(&format!("'{MISSPELT}' is grant-gated")),
        "a message to the member is refused for the name nothing provides: {refused}\n{}",
        second.stderr_tail()
    );
    second.shutdown_and_reap();
}
