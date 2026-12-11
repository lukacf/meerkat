//! Idle WorkGraph pursuit in a real persistent gateway process, switched on
//! by the host's one switch, `[tools] workgraph_attention_ledger_enabled` in
//! the host configuration.
//!
//! Each boot is the `rpc_gateway` binary target of this package, spawned as a
//! child process over stdin: the stock gateway, built with no feature of its
//! own for these rows. A boot weighs committed writes and starts the turns
//! the attention ledger owes only when its host configuration states the
//! switch true; such a boot also names the directory of its continuity
//! witness (`[tools] workgraph_attention_continuity_witness_dir`), a
//! directory of the scene outside its state directory. No init parameter
//! states either. Where a row's words say "the launch key" or "the key",
//! they mean that switch. The rig (the child process, the scripted loopback
//! model, the read of the runtime store) is this target's own.
//!
//! The model is a loopback scripted endpoint run by this test; no provider.
//! Everything else is the product: the gateway process, its stores, the
//! WorkGraph service, the pursuit and the runtime. The host writes only
//! through the gateway's own `meta/workgraph/*` methods, and no input is
//! injected to stand for a wake: a turn the test did not prompt can only
//! come from a committed write.
//!
//! - Row 1, the wake: with the key true, a seated member that was never
//!   prompted takes one turn from the attention notice after the host
//!   creates a goal bound to it. Its control is the same binary on a second
//!   state directory without the key.
//! - Row 2, across a kill: a continuation that waits behind a running turn
//!   when the gateway process is killed takes one turn after a second boot
//!   on the same state directory, under the item as last revised, with no
//!   write and no prompt after the kill. That turn waits at the model while
//!   the claim, the binding and the session are read as the restart left
//!   them, and is then answered with one scripted call of the member's own
//!   `workgraph_add_evidence`, read back with the claim it landed under.
//!   One more revision then starts one more turn. The kill also leaves a run
//!   in flight, which is recovery work by itself, so this row does not show
//!   that a waiting input alone brings its member up.
//! - Rows 3 and 4, the key absent and the key false: the committed goal
//!   starts no turn, and a later prompt's request is the first the model
//!   sees. Row 3 reads the same against a gateway built before the key
//!   existed.
//! - Row 5, a refused launch: the pursuit's own launch key is gone. A
//!   launch that names `runtime_options.workgraph_pursuit`, true or false,
//!   is refused at init as naming a field this gateway does not know; a
//!   launch with the WorkGraph off still starts.
//! - Row 6: a member's write through its own WorkGraph tools starts a turn
//!   of another member, the one the item's goal is bound to.
//! - Row 7: a bound member's own write starts no turn of its own.
//! - Row 8: the key covers the bindings in the pursue mode only. With the
//!   key true a goal bound in the observe mode starts no turn, while a goal
//!   bound in the pursue mode in the same launch starts one.
//!
//! - Row 9, a limit: a goal bound to a member key that no member of the
//!   launch's mob holds wakes nobody on an accepted, serving launch; the
//!   gateway logs the hand-over it could not make and keeps nothing.
//! - Row 10, a finish-by across a kill: row 2's scene with a finish-by
//!   target set by the revision that makes the continuation wait. The
//!   target passes while no process runs. After the second boot the item's
//!   finish-by, status and claim read as before the kill, and the
//!   continuation takes its one turn and writes under that claim.
//! - Row 11, a write at the second boot: two members the host made on the
//!   mob under their own ids outlive a kill. The writer's prompted turn
//!   runs at the kill; the second boot's own resume takes it up again and
//!   its first act is one write to the item of the watcher's goal. The
//!   watcher takes exactly one turn from the notice, under the item as
//!   written, however early in the launch that write was made.
//! - Row 12, a candidate launch: a launch that states it does not speak for
//!   the mob's composition composes no pursuit, whatever the launch key
//!   says. On the state directory of a launch that pursued, it is accepted,
//!   attaches nothing, starts no turn, and leaves the stored attention
//!   bindings byte for byte as they were.
//! - Row 13, before the admission (kill row (a)): row 2's goal and claim
//!   with no turn running. This test takes the runtime store's write lock
//!   on a connection of its own, the host revises the claimed item, and the
//!   gateway process is killed while the lock is held: the write is
//!   committed, the ledger records the start, and the turn's input was
//!   never stored. The second boot's start-time pass hands that start over
//!   again: with no write and no prompt, one turn from the notice runs
//!   under the revision, with the claim, the binding and the session as
//!   before the kill.
//! - The kill rows (b) to (f), a kill of the gateway process at each
//!   further place of a started turn. (b) Admitted and not begun: one turn
//!   after the second boot. (c) and (c2) Its model request had left the
//!   process: no request of that turn is sent again and the start is
//!   recorded as ended incomplete; in (c) a write the ledger names, made
//!   after the restart, then gets exactly one turn on the claim made before
//!   the kill; in (c2) a later write nobody is named for starts nothing.
//!   (d) The run ended with its completion unrecorded:
//!   completed from the session's receipt, with no second run. (e) The
//!   member was reset while the turn ran: ended incomplete before the kill,
//!   and nothing is handed over again. (f) A turn owed with no start
//!   recorded: started once by the second boot's pass.
//! - The stop row, an ordinary stop inside a pursuit's turn: no request of
//!   that turn is sent again; once the second boot's mob runs, the start is
//!   recorded as ended incomplete; and a write the ledger names then gets
//!   exactly one turn on the claim made before the stop.
//! - In kill row (c) and in the stop row the claim is the one the host made
//!   through its door in the member's own key (a member that pursues an
//!   item has no claim tool): at the later action it is still in that key,
//!   as it was made, and its lease has not run out.
//! - A run that names the gateway binary (`WORKGRAPH_PURSUIT_ROWS_GATEWAY_BIN`)
//!   prints, before every spawn, one line that starts with
//!   `ROW-GATEWAY-EXECUTABLE rpc_gateway`: the file's absolute path and the
//!   sha256 and size the row read from it.
//! - Row 14, the start-time pass and a candidate launch: with the host's
//!   switch for starting attention turns on in the host configuration and
//!   no launch key, a launch that speaks for its composition makes the
//!   pass at its start, and the goal status read shows it; a candidate
//!   launch on the same state directory makes none, reads "not run: the
//!   host does not act", starts no turn and leaves the stored rows as they
//!   were; a third launch that speaks for its composition asks about the
//!   goal's binding in a pass of its own.
//!
//! Every goal of rows 1 to 7 is created without a mode, which binds it in
//! the pursue mode, and every binding of rows 1 to 8 names a member of the
//! launch's own mob: nothing here is claimed for a mob hosted beside it. A
//! row that expects no turn first reads that the launch was accepted and
//! serves, so a refused launch is never read as a missing wake. Every child
//! gateway has a state home and a configuration home of its own under its
//! scene's scratch directory.
//!
//! Each row prints every reading before it asserts on any, so a failed run
//! still shows what the processes, the stores and the model held.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "support/gateway_bin.rs"]
mod gateway_bin;

const MOB_ID: &str = "workgraph-pursuit-process";
const MODEL: &str = "workgraph-pursuit-test-model";
/// The identity's name when the test host names none: the conventional form
/// of an identity-first name, which Core encodes into another roster id.
const CONVENTIONAL_IDENTITY: &str = "agent:pursuer";
/// The second identity of the rows' roster: a member no goal is bound to.
const COLLEAGUE: &str = "agent:colleague";
/// The test host's choice of the identity's name for one run of the rows.
/// It names the scene: the gateway binary, the stores, the runtime
/// configuration and the model are the same for every name.
const IDENTITY_ENV: &str = "WORKGRAPH_PURSUIT_ROWS_IDENTITY";

static IDENTITY: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    std::env::var(IDENTITY_ENV).unwrap_or_else(|_| CONVENTIONAL_IDENTITY.to_string())
});

/// The name of the one identity of the rows' roster.
fn identity() -> &'static str {
    IDENTITY.as_str()
}

/// Print which scene this run is: the identity's name and the roster id
/// Core encodes it into.
fn say_scene(row: &str) {
    let roster_id = meerkat_mob::ids::member_id_for_name(identity());
    let same = roster_id == identity();
    say(
        row,
        format!(
            "scene: {}; identity name {:?}, roster member id by Core's encoding {:?}, spellings \
             identical: {same}",
            if same {
                "a name that encodes to itself"
            } else {
                "a conventional name, which Core encodes into another roster id"
            },
            identity(),
            roster_id,
        ),
    );
}

/// The host configuration key that is the host's one switch: its opt-in to
/// the attention ledger, under `[tools]`.
const SWITCH_KEY: &str = "workgraph_attention_ledger_enabled";
/// The host configuration key that names the directory of the host's
/// continuity witness, under `[tools]`. A host that opted in starts no turn
/// without it.
const WITNESS_KEY: &str = "workgraph_attention_continuity_witness_dir";
/// The launch key of the pursuit line, which is gone: a launch that names
/// it is refused.
const REMOVED_LAUNCH_KEY: &str = "workgraph_pursuit";
/// What the gateway's log lines about a pursuit it composed hold. Printed,
/// never asserted on: the rows read what the processes do.
const PURSUIT_LINE: &str = "workgraph pursuit";
/// What the pursuit's log line holds for a write to a pursued binding whose
/// target is no member on the roster: it asks for no turn, and says so, as
/// a warning the first time it meets the binding and at debug level after.
const REFUSED_HAND_OVER_LINE: &str = "target is no member on the roster";
/// Names another gateway binary for a run of the rows against it. Only
/// row 3 states nothing the launch key's own code decides.
const GATEWAY_BIN_ENV: &str = "WORKGRAPH_PURSUIT_ROWS_GATEWAY_BIN";

/// The gateway binary the rows spawn: the one the test host names for
/// these rows, else the one in the directory a run names for every process
/// row, else this package's own. A named file that is not there fails the
/// row, and what is spawned is printed once with its sha256
/// (`support/gateway_bin.rs`).
fn gateway_binary() -> PathBuf {
    match std::env::var_os(GATEWAY_BIN_ENV) {
        Some(named) => {
            gateway_bin::named_executable("rpc_gateway", PathBuf::from(named), GATEWAY_BIN_ENV)
        }
        None => gateway_bin::executable("rpc_gateway", env!("CARGO_BIN_EXE_rpc_gateway")),
    }
}

/// What starts the line a row prints for the file it is about to spawn as
/// the gateway, when the test host named that file.
const GATEWAY_EXECUTABLE_LINE: &str = "ROW-GATEWAY-EXECUTABLE rpc_gateway";

/// When the test host named the gateway binary, print which file this boot
/// is about to spawn: its absolute path, and the sha256 and size the row
/// reads from the file itself right before the spawn. The line stands alone,
/// with no row label before it, so that it reads the same in every row. A
/// run against this package's own binary prints nothing: nobody named a
/// file to hold it to.
fn say_named_gateway_executable(binary: &Path) {
    use sha2::Digest as _;
    use std::fmt::Write as _;

    if std::env::var_os(GATEWAY_BIN_ENV).is_none() {
        return;
    }
    let mut file = std::fs::File::open(binary).unwrap_or_else(|error| {
        panic!(
            "open the named gateway binary {}: {error}",
            binary.display()
        )
    });
    let mut hasher = sha2::Sha256::new();
    let size = std::io::copy(&mut file, &mut hasher).unwrap_or_else(|error| {
        panic!(
            "read the named gateway binary {}: {error}",
            binary.display()
        )
    });
    let mut sha256 = String::with_capacity(64);
    for byte in hasher.finalize() {
        write!(sha256, "{byte:02x}").expect("write to a string");
    }
    println!(
        "{GATEWAY_EXECUTABLE_LINE} path={} sha256={sha256} size={size}",
        binary.display()
    );
}

/// What a boot's host configuration states for the host's switch.
#[derive(Clone, Copy)]
enum Switch {
    Absent,
    Off,
    On,
}

impl Switch {
    fn value(self) -> Option<bool> {
        match self {
            Self::Absent => None,
            Self::Off => Some(false),
            Self::On => Some(true),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Off => "false",
            Self::On => "true",
        }
    }
}
/// The sentence an attention continuation's notice starts with.
const NOTICE_PHRASE: &str = "Continue from the WorkGraph attention projection.";
/// The log filter every boot of both arms runs under: the gateway's own
/// default, with the pursuit's module at debug so that a write it weighs and
/// starts no turn for says why on stderr, and the resume gate's module at
/// debug so that a run it lets resume says so. It changes what is logged
/// only.
const GATEWAY_LOG_FILTER: &str = "warn,meerkat_meta=info,rpc_gateway=info,\
     meerkat_mob::runtime::workgraph_pursuit=debug,meerkat_meta::workgraph_resume_gate=debug";
/// What every line of the resume gate's verdicts holds.
const RESUME_GATE_LINE: &str = "durable resume gate:";

const ORIGINAL: &str = "ORIGINAL-DESCRIPTION-7f3a91";
const REVISED: &str = "REVISED-DESCRIPTION-c41d08";
const LATER: &str = "LATER-DESCRIPTION-e95b22";
const HELD_PROMPT: &str = "HELD-PROMPT-2b6f40 answer when released";
const PROBE_PROMPT: &str = "PROBE-PROMPT-9d1735 say ok";
const WRITER_PROMPT: &str = "WRITER-PROMPT-5c8e17 revise the item";

const INIT_TIMEOUT: Duration = Duration::from_mins(3);
const RPC_TIMEOUT: Duration = Duration::from_mins(1);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_mins(2);
/// How long a row waits for a turn a committed write should start.
const WAKE_WAIT: Duration = Duration::from_mins(1);
/// How long a row waits for the turn of a continuation after a second boot.
const RECOVERY_WAIT: Duration = Duration::from_mins(2);
/// How long a row keeps reading after a turn, to count a second one.
const SETTLE: Duration = Duration::from_secs(8);
/// How long the control waits for a turn that must not start.
const CONTROL_QUIET: Duration = Duration::from_secs(15);
/// How long a row waits for a log line to reach this process once what the
/// line belongs to has happened. It is short on purpose: a row whose line
/// never comes must still end by its own assertion, inside the time a test
/// is given.
const LOG_LINE_WAIT: Duration = Duration::from_secs(30);

fn say(row: &str, text: impl AsRef<str>) {
    println!("[{row}] {}", text.as_ref());
}

fn verdict(pass: bool) -> &'static str {
    if pass { "pass" } else { "fail" }
}

fn head(text: &str, limit: usize) -> String {
    text.chars()
        .take(limit)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn mob_config() -> String {
    format!(
        r#"
[mob]
id = "{MOB_ID}"

[profiles.specialist]
model = "{MODEL}"
provider = "self_hosted"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.specialist.tools]
comms = true
workgraph = true
"#
    )
}

fn realm_binding(realm: &str) -> String {
    format!(
        r#"
[realm."{realm}"]
default_binding = "loop"

[realm."{realm}".backend.loop]
provider = "self_hosted"
backend_kind = "self_hosted"

[realm."{realm}".auth.loop]
provider = "self_hosted"
auth_method = "none"
source = {{ kind = "platform_default" }}

[realm."{realm}".binding.loop]
backend_profile = "loop"
auth_profile = "loop"
default_model = "{MODEL}"
provider_default = true
"#
    )
}

/// The host configuration of a boot. With the switch on it states the
/// opt-in and the directory of the continuity witness; with it off it
/// states the opt-in false; with it absent it has no `[tools]` table.
fn host_config_text(base_url: &str, switch: Switch, witness: &Path) -> String {
    let mut config = format!(
        r#"
[self_hosted]
default_model = "{MODEL}"

[self_hosted.servers.loop]
base_url = "{base_url}"

[self_hosted.models."{MODEL}"]
server = "loop"
remote_model = "{MODEL}"
display_name = "WorkGraph pursuit test model"
family = "{MODEL}"
"#
    );
    config.push_str(&realm_binding("global"));
    config.push_str(&realm_binding(&format!("mob.{MOB_ID}")));
    match switch.value() {
        None => {}
        Some(false) => config.push_str(&format!("\n[tools]\n{SWITCH_KEY} = false\n")),
        Some(true) => config.push_str(&format!(
            "\n[tools]\n{SWITCH_KEY} = true\n{WITNESS_KEY} = {}\n",
            toml_string(&witness.display().to_string())
        )),
    }
    config
}

/// A string as a TOML basic string.
fn toml_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn roster_spec(identity: &str) -> Value {
    json!({
        "identity": identity,
        "profile": "specialist",
        "addressability": "addressable",
        "display_name": null,
        "labels": {},
        "context": null,
        "additional_instructions": []
    })
}

// ---------------------------------------------------------------------------
// Loopback model: records every request, answers "ok", holds the requests
// that carry a marker until the test releases them, and answers one request
// a row scripts with one tool call
// ---------------------------------------------------------------------------

const REPLY: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n\
     data: {\"choices\":[{\"finish_reason\":\"stop\"}],\
     \"usage\":{\"prompt_tokens\":50,\"completion_tokens\":1}}\n\n\
     data: [DONE]\n\n";

/// The answer that makes one call of `tool` with `arguments` and ends there.
/// `number` tells the calls of one row apart.
fn tool_call_reply(number: usize, tool: &str, arguments: &Value) -> String {
    let call = json!({
        "choices": [{
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": format!("call-scripted-{number}"),
                    "type": "function",
                    "function": { "name": tool, "arguments": arguments.to_string() }
                }]
            }
        }]
    });
    let done = json!({
        "choices": [{ "finish_reason": "tool_calls" }],
        "usage": { "prompt_tokens": 50, "completion_tokens": 1 }
    });
    format!("data: {call}\n\ndata: {done}\n\ndata: [DONE]\n\n")
}

/// The tool calls a row scripts for one turn. The newest message of the
/// turn's first request, a notice or a prompt, carries `marker`; each later
/// request of it
/// carries a tool's result. Each of them takes the next call while one is
/// left, and waits at the model until the row names it.
struct Script {
    marker: String,
    calls: usize,
    taken: usize,
}

struct Model {
    base_url: String,
    requests: Arc<Mutex<Vec<Value>>>,
    hold: Arc<Mutex<Option<String>>>,
    hold_notice_turns: Arc<Mutex<Option<String>>>,
    release: tokio::sync::watch::Sender<bool>,
    script: Arc<Mutex<Option<Script>>>,
    scripted_replies: tokio::sync::watch::Sender<Vec<String>>,
}

#[derive(Clone)]
struct ModelState {
    requests: Arc<Mutex<Vec<Value>>>,
    hold: Arc<Mutex<Option<String>>>,
    hold_notice_turns: Arc<Mutex<Option<String>>>,
    released: tokio::sync::watch::Receiver<bool>,
    script: Arc<Mutex<Option<Script>>>,
    scripted_replies: tokio::sync::watch::Receiver<Vec<String>>,
}

fn message_text(message: &Value) -> String {
    match &message["content"] {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn messages(request: &Value) -> &[Value] {
    request["messages"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// Every message's text of one request, in order.
fn transcript(request: &Value) -> String {
    messages(request)
        .iter()
        .map(message_text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// How Core's notice of a changed tool configuration begins. A session
/// takes it at a boundary where the tools its dispatcher lists changed,
/// after the input the turn starts from. A restored session can meet one
/// in a second boot: the WorkGraph wait is listed only while its host's
/// timer is installed, and these rows have printed a restored session's
/// first request with 23 tools and a later one with 24. It is a runtime
/// notice, not an input of the turn.
const TOOL_CONFIGURATION_NOTICE: &str = "Tool configuration changed at turn boundary:";

/// The newest message of one request, a notice of a changed tool
/// configuration aside.
fn newest_message(request: &Value) -> Option<&Value> {
    messages(request)
        .iter()
        .rev()
        .find(|message| !message_text(message).starts_with(TOOL_CONFIGURATION_NOTICE))
}

/// The newest message of one request: what its turn starts from.
fn last_message(request: &Value) -> String {
    newest_message(request)
        .map(message_text)
        .unwrap_or_default()
}

/// Whether the request's newest message is an attention notice: the turn
/// was started by a continuation.
fn starts_from_notice(request: &Value) -> bool {
    last_message(request).contains(NOTICE_PHRASE)
}

fn tool_names(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Whether the request's newest message is a tool's result: the request a
/// turn makes after a tool call.
fn ends_with_tool_result(request: &Value) -> bool {
    newest_message(request).is_some_and(|last| last["role"] == "tool")
}

/// The first request from `from` on whose newest message is a tool's result,
/// with that result's text.
fn tool_result(requests: &[Value], from: usize) -> Option<(usize, String)> {
    requests
        .iter()
        .enumerate()
        .skip(from)
        .find(|(_, request)| ends_with_tool_result(request))
        .map(|(index, request)| (index, last_message(request)))
}

/// One line for a request: what it carries and what it starts from.
fn digest(index: usize, request: &Value) -> String {
    let text = transcript(request);
    let list = messages(request);
    let tail = list
        .iter()
        .rev()
        .take(4)
        .rev()
        .map(|message| {
            format!(
                "{}:{:?}",
                message["role"].as_str().unwrap_or("?"),
                head(&message_text(message), 48)
            )
        })
        .collect::<Vec<_>>()
        .join(" | ");
    let tools = tool_names(request);
    let workgraph_tools = tools
        .iter()
        .filter(|tool| tool.starts_with("workgraph_"))
        .map(|tool| tool.trim_start_matches("workgraph_"))
        .collect::<Vec<_>>();
    format!(
        "request #{index}: messages={} notices={} original={} revised={} later={} held_prompt={} \
         probe_prompt={} starts_from_notice={} tools={} workgraph_tools={} ({}) tail=[{tail}]",
        list.len(),
        text.matches(NOTICE_PHRASE).count(),
        text.matches(ORIGINAL).count(),
        text.matches(REVISED).count(),
        text.matches(LATER).count(),
        text.matches(HELD_PROMPT).count(),
        text.matches(PROBE_PROMPT).count(),
        starts_from_notice(request),
        tools.len(),
        workgraph_tools.len(),
        workgraph_tools.join(" "),
    )
}

async fn chat_completions(
    axum::extract::State(state): axum::extract::State<ModelState>,
    axum::Json(request): axum::Json<Value>,
) -> impl axum::response::IntoResponse {
    let held = state
        .hold
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|marker| transcript(&request).contains(marker.as_str()))
        || state
            .hold_notice_turns
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|marker| {
                starts_from_notice(&request) && last_message(&request).contains(marker.as_str())
            });
    // A scripted turn: this request takes the next of the row's calls when
    // it is that turn's next request and a call is left.
    let scripted = {
        let mut script = state.script.lock().unwrap();
        script.as_mut().and_then(|script| {
            let next = if script.taken == 0 {
                last_message(&request).contains(script.marker.as_str())
            } else {
                ends_with_tool_result(&request)
            };
            (next && script.taken < script.calls).then(|| {
                script.taken += 1;
                script.taken - 1
            })
        })
    };
    state.requests.lock().unwrap().push(request);
    if held {
        let mut released = state.released.clone();
        let _ = released.wait_for(|released| *released).await;
    }
    let body = match scripted {
        Some(call) => {
            let mut replies = state.scripted_replies.clone();
            replies
                .wait_for(|replies| replies.len() > call)
                .await
                .ok()
                .and_then(|replies| replies.get(call).cloned())
                .unwrap_or_else(|| REPLY.to_string())
        }
        None => REPLY.to_string(),
    };
    ([("content-type", "text/event-stream")], body)
}

async fn models() -> impl axum::response::IntoResponse {
    axum::Json(json!({ "data": [] }))
}

impl Model {
    fn start() -> Self {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let hold = Arc::new(Mutex::new(None));
        let hold_notice_turns = Arc::new(Mutex::new(None));
        let (release, released) = tokio::sync::watch::channel(false);
        let script = Arc::new(Mutex::new(None));
        let (scripted_replies, scripted_answers) = tokio::sync::watch::channel(Vec::new());
        let state = ModelState {
            requests: Arc::clone(&requests),
            hold: Arc::clone(&hold),
            hold_notice_turns: Arc::clone(&hold_notice_turns),
            released,
            script: Arc::clone(&script),
            scripted_replies: scripted_answers,
        };
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("model runtime");
            runtime.block_on(async move {
                let app = axum::Router::new()
                    .route(
                        "/v1/chat/completions",
                        axum::routing::post(chat_completions),
                    )
                    .route("/chat/completions", axum::routing::post(chat_completions))
                    .route("/v1/models", axum::routing::get(models))
                    .route("/models", axum::routing::get(models))
                    .with_state(state);
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("bind loopback model");
                tx.send(listener.local_addr().expect("model address"))
                    .expect("report model address");
                axum::serve(listener, app)
                    .await
                    .expect("serve loopback model");
            });
        });
        let address = rx
            .recv_timeout(Duration::from_secs(30))
            .expect("loopback model address");
        Self {
            base_url: format!("http://{address}"),
            requests,
            hold,
            hold_notice_turns,
            release,
            script,
            scripted_replies,
        }
    }

    /// Every request the model has seen, in arrival order.
    fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    fn seen(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    /// From now on a request that carries `marker` is answered only once
    /// the test releases the model.
    fn hold_requests_carrying(&self, marker: &str) {
        *self.hold.lock().unwrap() = Some(marker.to_string());
    }

    /// From now on a request that starts from an attention notice which
    /// carries `marker` is answered only once the test releases the model
    /// again. It ends an earlier hold and arms the release anew, so it can
    /// follow a release.
    fn hold_notice_turns_carrying(&self, marker: &str) {
        *self.hold.lock().unwrap() = None;
        *self.hold_notice_turns.lock().unwrap() = Some(marker.to_string());
        self.release.send(false).expect("arm the model's release");
    }

    fn release(&self) {
        self.release.send(true).expect("release the model");
    }

    /// From now on the turn whose first request's newest message carries
    /// `marker` (a notice's item text, or a prompt) makes `calls` tool calls, one per
    /// request, and each of those requests waits at the model until the test
    /// names its call. Every other request is answered as before.
    fn script_calls_on_turn_carrying(&self, marker: &str, calls: usize) {
        *self.script.lock().unwrap() = Some(Script {
            marker: marker.to_string(),
            calls,
            taken: 0,
        });
    }

    /// Name the next scripted call: the request that waits for it is
    /// answered with one call of `tool`.
    fn answer_scripted_call(&self, tool: &str, arguments: &Value) {
        self.scripted_replies.send_modify(|replies| {
            let reply = tool_call_reply(replies.len() + 1, tool, arguments);
            replies.push(reply);
        });
    }
}

// ---------------------------------------------------------------------------
// Child gateway process
// ---------------------------------------------------------------------------

struct Gateway {
    row: String,
    label: String,
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    stderr: Arc<Mutex<Vec<String>>>,
    stderr_printed: usize,
    next_id: u64,
}

impl Gateway {
    /// Spawn the gateway binary as the persistent gateway, with a state home
    /// and a configuration home of its own under `home`: a row writes
    /// nothing under the home of the user that runs it. The child carries
    /// nothing of this test's own environment that names a row's scene or
    /// binary.
    fn start(row: &str, label: &str, home: &Path) -> Self {
        let binary = std::path::absolute(gateway_binary()).expect("the gateway binary's path");
        say_named_gateway_executable(&binary);
        let mut command = Command::new(&binary);
        command
            .arg("--persistent")
            .env("XDG_STATE_HOME", home.join("xdg-state"))
            .env("XDG_CONFIG_HOME", home.join("xdg-config"))
            .env("RUST_LOG", GATEWAY_LOG_FILTER)
            .env_remove(IDENTITY_ENV)
            .env_remove(GATEWAY_BIN_ENV)
            .env_remove(gateway_bin::BIN_DIR_ENV)
            .env_remove(gateway_bin::SHA256_ENV)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in [
            "RKAT_ANTHROPIC_API_KEY",
            "ANTHROPIC_API_KEY",
            "RKAT_OPENAI_API_KEY",
            "OPENAI_API_KEY",
            "RKAT_GEMINI_API_KEY",
            "GEMINI_API_KEY",
            "RKAT_SELF_HOSTED_API_KEY",
        ] {
            command.env_remove(name);
        }
        let mut child = command.spawn().expect("spawn rpc_gateway --persistent");
        let stdin = child.stdin.take().expect("gateway stdin");
        let stdout = child.stdout.take().expect("gateway stdout");
        let child_stderr = child.stderr.take().expect("gateway stderr");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&stderr);
        thread::spawn(move || {
            for line in BufReader::new(child_stderr).lines() {
                let Ok(line) = line else { break };
                let Ok(mut sink) = sink.lock() else { break };
                if sink.len() < 8_000 {
                    sink.push(line);
                }
            }
        });
        say(
            row,
            format!(
                "[{label}] gateway process id {} (rpc_gateway --persistent)",
                child.id()
            ),
        );
        Self {
            row: row.to_string(),
            label: label.to_string(),
            child,
            stdin: Some(stdin),
            lines: rx,
            stderr,
            stderr_printed: 0,
            next_id: 0,
        }
    }

    /// Print every stderr line the gateway wrote since the last call.
    fn print_stderr(&mut self, when: &str) {
        let lines = self
            .stderr
            .lock()
            .map(|sink| sink[self.stderr_printed.min(sink.len())..].to_vec())
            .unwrap_or_default();
        self.stderr_printed += lines.len();
        self.say(format!(
            "{when}: gateway stderr lines since the last print: {}",
            lines.len()
        ));
        for line in &lines {
            self.say(format!("{when}: stderr: {}", head(line, 600)));
        }
    }

    /// How many writes this boot's log says the pursuit could ask nobody
    /// about.
    fn refused_hand_overs(&self) -> usize {
        self.stderr
            .lock()
            .map(|sink| {
                sink.iter()
                    .filter(|line| line.contains(REFUSED_HAND_OVER_LINE))
                    .count()
            })
            .unwrap_or_default()
    }

    /// Print every line of this boot's stderr in which the resume gate
    /// states a verdict.
    fn say_resume_gate_lines(&self, when: &str) {
        let lines = self
            .stderr
            .lock()
            .map(|sink| {
                sink.iter()
                    .filter(|line| line.contains(RESUME_GATE_LINE))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        self.say(format!(
            "{when}: resume gate verdict lines on this boot's stderr: {}",
            lines.len()
        ));
        for line in &lines {
            self.say(format!("{when}: resume gate: {}", head(line, 600)));
        }
    }

    fn say(&self, text: impl AsRef<str>) {
        say(&self.row, format!("[{}] {}", self.label, text.as_ref()));
    }

    fn send(&mut self, value: &Value) {
        let stdin = self.stdin.as_mut().expect("gateway stdin remains open");
        writeln!(stdin, "{}", serde_json::to_string(value).expect("encode"))
            .expect("write request");
        stdin.flush().expect("flush request");
    }

    fn stderr_tail(&self) -> String {
        let Ok(sink) = self.stderr.lock() else {
            return "[stderr unavailable]".to_string();
        };
        let start = sink.len().saturating_sub(60);
        format!(
            "--- [{}] gateway stderr (last {} lines) ---\n{}",
            self.label,
            sink.len() - start,
            sink[start..].join("\n")
        )
    }

    /// How often this boot's stderr says that a pursuit was attached to the
    /// launch's mob.
    fn pursuit_attach_lines(&self) -> usize {
        self.stderr
            .lock()
            .map(|sink| {
                sink.iter()
                    .filter(|line| line.contains(PURSUIT_ATTACHED_LINE))
                    .count()
            })
            .unwrap_or_default()
    }

    /// The stderr lines the gateway wrote about the pursuit it composed.
    fn pursuit_lines(&self) -> Vec<String> {
        self.stderr
            .lock()
            .map(|sink| {
                sink.iter()
                    .filter(|line| line.contains(PURSUIT_LINE))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// One request; `None` when no response came within `deadline`.
    fn try_request(&mut self, method: &str, params: Value, deadline: Duration) -> Option<Value> {
        self.next_id += 1;
        let id = format!("{}-{}", self.label, self.next_id);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let start = Instant::now();
        loop {
            let remaining = deadline.checked_sub(start.elapsed())?;
            let line = self.lines.recv_timeout(remaining).ok()?;
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if message.get("method").is_none()
                && message.get("id").and_then(Value::as_str) == Some(id.as_str())
            {
                return Some(message);
            }
            self.answer_callback(&message);
        }
    }

    fn request(&mut self, method: &str, params: Value, deadline: Duration) -> Value {
        self.try_request(method, params, deadline)
            .unwrap_or_else(|| {
                panic!(
                    "[{}] no response to {method} within {deadline:?}\n{}",
                    self.label,
                    self.stderr_tail()
                )
            })
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let response = self.request(method, params, RPC_TIMEOUT);
        assert!(
            response.get("error").is_none(),
            "[{}] {method} failed: {response}\n{}",
            self.label,
            self.stderr_tail()
        );
        response["result"].clone()
    }

    fn answer_callback(&mut self, message: &Value) {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return;
        };
        let Some(id) = message.get("id").cloned() else {
            return;
        };
        match method {
            "callback/roster_provider/roster" => {
                self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": [roster_spec(identity()), roster_spec(COLLEAGUE)] }));
            }
            other if other.starts_with("callback/") => panic!(
                "[{}] unexpected host callback {other}: this harness provides only a roster",
                self.label
            ),
            _ => {}
        }
    }

    fn pump(&mut self) {
        while let Ok(line) = self.lines.try_recv() {
            if let Ok(message) = serde_json::from_str::<Value>(line.trim()) {
                self.answer_callback(&message);
            }
        }
    }

    /// Poll `condition` while answering the gateway's callbacks; `false`
    /// when `deadline` passed first.
    fn eventually(&mut self, deadline: Duration, mut condition: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        loop {
            self.pump();
            if condition() {
                return true;
            }
            if start.elapsed() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Keep answering the gateway's callbacks for `window`.
    fn settle(&mut self, window: Duration) {
        let _ = self.eventually(window, || false);
    }

    /// Kill the process without a shutdown request and reap it.
    fn kill(&mut self) -> ExitStatus {
        self.child.kill().expect("kill the gateway process");
        self.child.wait().expect("reap the killed gateway process")
    }

    /// Ask for an orderly shutdown and print what came back. Not a reading
    /// of either row: nothing is asserted on it.
    fn shutdown_best_effort(&mut self) {
        let answer = self.try_request("meta/shutdown", json!({}), SHUTDOWN_TIMEOUT);
        let summary = answer.map_or_else(
            || "no answer".to_string(),
            |answer| head(&answer.to_string(), 200),
        );
        self.say(format!(
            "end of row: orderly shutdown asked, not asserted on: {summary}"
        ));
        drop(self.stdin.take());
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            self.pump();
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// The identity's status at the gateway, printed.
    fn read_status(&mut self, when: &str) -> Value {
        self.read_status_of(identity(), when)
    }

    /// `member`'s status at the gateway, printed.
    fn read_status_of(&mut self, member: &str, when: &str) -> Value {
        let status = self.call("meta/status_identity", json!({ "identity": member }));
        self.say(format!(
            "{when}: identity state={} session_id={} generation={} agent_runtime_id={} \
             member_id={} wake_refusal={}",
            status["state"],
            status["session_id"],
            status["generation"],
            status["agent_runtime_id"],
            status["member_id"],
            status.get("wake_refusal").map_or("absent", |_| "PRESENT"),
        ));
        status
    }

    /// The item as the WorkGraph store holds it, printed with its claim.
    fn read_item(&mut self, item_id: &str, when: &str) -> Value {
        let item = self.call("meta/workgraph/get", json!({ "id": item_id }))["item"].clone();
        let claim = &item["claim"];
        self.say(format!(
            "{when}: item id={} revision={} status={} description={} updated_at={}",
            item["id"],
            item["revision"],
            item["status"],
            head(item["description"].as_str().unwrap_or(""), 40),
            item["updated_at"],
        ));
        if claim.is_null() {
            self.say(format!("{when}: item claim: none"));
        } else {
            self.say(format!(
                "{when}: item claim owner={} claimed_at={} lease_expires_at={} \
                 expiry_observed_at={}",
                claim["owner"]["key"],
                claim["claimed_at"],
                claim["lease_expires_at"],
                claim["expiry_observed_at"],
            ));
        }
        item
    }

    /// Print how many claims `item` holds and whose, under `label`.
    fn say_claim(&self, label: &str, item: &Value) {
        let claim = &item["claim"];
        if claim.is_null() {
            self.say(format!("{label}: claims the item holds: 0"));
        } else {
            self.say(format!(
                "{label}: claims the item holds: 1; owner={} claimed_at={} lease_expires_at={} \
                 expiry_observed_at={}",
                claim["owner"]["key"],
                claim["claimed_at"],
                claim["lease_expires_at"],
                claim["expiry_observed_at"],
            ));
        }
    }

    /// Print the claim and release events of the WorkGraph ledger; the
    /// ledger's event kinds in order, or `None` when it was not read whole.
    fn say_claim_events(&mut self) -> Option<Vec<String>> {
        let Some(answer) = self.try_request("meta/workgraph/events", json!({}), RPC_TIMEOUT) else {
            self.say("WorkGraph ledger: NOT READ (no answer)");
            return None;
        };
        let events = answer["result"]["events"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let kinds = events
            .iter()
            .map(|event| event["kind"].as_str().unwrap_or("?").to_string())
            .collect::<Vec<_>>();
        self.say(format!(
            "WorkGraph ledger: {} events, of which claimed {} and released {} (kinds in order: \
             {}; truncated: {})",
            events.len(),
            kinds.iter().filter(|kind| *kind == "claimed").count(),
            kinds.iter().filter(|kind| *kind == "released").count(),
            kinds.join(" "),
            answer["result"]["truncated"],
        ));
        // A ledger that ended early cannot be counted.
        (answer["result"]["truncated"] == false).then_some(kinds)
    }

    /// Every attention binding the WorkGraph store lists, printed.
    fn read_bindings(&mut self, when: &str) -> Vec<Value> {
        let listed = self.call("meta/workgraph/attention/list", json!({}));
        let bindings = listed["attention"].as_array().cloned().unwrap_or_default();
        self.say(format!(
            "{when}: attention bindings listed: {}",
            bindings.len()
        ));
        for binding in &bindings {
            self.say(format!(
                "{when}: binding id={} status={} revision={} item={} target={} updated_at={}",
                binding["binding_id"],
                binding["status"],
                binding["machine_state"]["revision"],
                binding["work_ref"]["item_id"],
                binding["target"],
                binding["updated_at"],
            ));
        }
        bindings
    }

    /// One tracked turn; returns the state its wait ended in.
    fn turn(&mut self, text: &str) -> Value {
        let ticket = self.send_tracked(text);
        let waited = self.request(
            "meta/wait_for_turn",
            json!({ "identity": identity(), "ticket": ticket, "timeout_ms": 90_000 }),
            Duration::from_mins(2),
        );
        self.say(format!(
            "tracked turn {:?}: wait ended with {}",
            head(text, 24),
            head(&waited.to_string(), 200)
        ));
        waited["result"]["state"].clone()
    }

    /// Send one tracked prompt and return its ticket without waiting.
    fn send_tracked(&mut self, text: &str) -> String {
        self.send_tracked_as(identity(), text)
    }

    /// Send one tracked prompt to `member` and return its ticket without
    /// waiting.
    fn send_tracked_as(&mut self, member: &str, text: &str) -> String {
        let sent = self.call(
            "meta/send",
            json!({ "identity": member, "content": text, "track_turn": true }),
        );
        sent["turn"]["ticket"]
            .as_str()
            .unwrap_or_else(|| panic!("[{}] untracked turn: {sent}", self.label))
            .to_string()
    }

    /// Create a goal bound to the identity through the gateway's own method,
    /// naming no mode: the binding's mode is the default, which is pursue.
    fn create_goal(&mut self, description: &str) -> Goal {
        self.create_goal_as(identity(), description, None)
    }

    /// Create a goal bound to `member` through the gateway's own method, in
    /// `mode` when one is named and with no `mode` key otherwise.
    fn create_goal_as(&mut self, member: &str, description: &str, mode: Option<&str>) -> Goal {
        let mut params = json!({
            "title": "watch the queue",
            "description": description,
            "target": { "kind": "identity", "identity": member },
        });
        if let Some(mode) = mode {
            params["mode"] = json!(mode);
        }
        let result = self.call("meta/workgraph/goal/create", params);
        let goal = Goal {
            item_id: result["item"]["id"]
                .as_str()
                .unwrap_or_else(|| panic!("goal/create returned no item id: {result}"))
                .to_string(),
            binding_id: result["attention"]["binding_id"]
                .as_str()
                .unwrap_or_else(|| panic!("goal/create returned no binding id: {result}"))
                .to_string(),
            owner_key: result["attention"]["target"]["owner_key"].clone(),
        };
        self.say(format!(
            "host write meta/workgraph/goal/create: item={} revision={} binding={} mode={} \
             target={}",
            goal.item_id,
            result["item"]["revision"],
            goal.binding_id,
            result["attention"]["mode"],
            result["attention"]["target"],
        ));
        // The lowering of the name: the member id the roster seats it under
        // and the owner key the goal's binding was stored with. A turn is
        // started for the binding's member only where the key names that id.
        let status = self.call("meta/status_identity", json!({ "identity": member }));
        let member_id = status["member_id"].as_str().unwrap_or_default();
        let key_of_member = format!("mob/{MOB_ID}/agent/{member_id}");
        self.say(format!(
            "lowering of the name {:?}: the member id it is seated under (the gateway's status): \
             {:?}; the stored owner key of the goal's binding: {}; the key is that member's own \
             ({key_of_member}): {} (printed, not asserted)",
            member,
            member_id,
            goal.owner_key,
            !member_id.is_empty() && goal.owner_key["id"] == key_of_member.as_str()
        ));
        goal
    }

    /// Revise the item's description through the gateway's own method.
    fn revise(&mut self, item_id: &str, description: &str) {
        let revision =
            self.call("meta/workgraph/get", json!({ "id": item_id }))["item"]["revision"].clone();
        let result = self.call(
            "meta/workgraph/update",
            json!({ "id": item_id, "expected_revision": revision, "description": description }),
        );
        self.say(format!(
            "host write meta/workgraph/update: item={item_id} revision {revision} -> {} \
             description={}",
            result["item"]["revision"],
            head(description, 40),
        ));
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Goal {
    item_id: String,
    binding_id: String,
    owner_key: Value,
}

/// One state directory with its host configuration and its own model.
struct Scene {
    row: &'static str,
    model: Model,
    scratch: tempfile::TempDir,
    state: PathBuf,
    /// The directory of the scene's continuity witness: beside the state
    /// directory, never inside it. It exists from the scene's start.
    witness: PathBuf,
}

impl Scene {
    fn new(row: &'static str, label: &str) -> Self {
        let model = Model::start();
        let scratch = tempfile::tempdir().expect("scratch dir");
        let state = scratch.path().join("state");
        let witness = scratch.path().join("witness");
        std::fs::create_dir(&witness).expect("make the witness directory");
        say(
            row,
            format!(
                "[{label}] model: a loopback scripted endpoint run by the test; no provider \
                 ({})",
                model.base_url
            ),
        );
        say(
            row,
            format!("[{label}] state directory: {}", state.display()),
        );
        Self {
            row,
            model,
            scratch,
            state,
            witness,
        }
    }

    /// The host configuration file of a boot that states `switch`, written
    /// into the scene's scratch directory.
    fn host_config(&self, switch: Switch) -> PathBuf {
        let path = self
            .scratch
            .path()
            .join(format!("config-switch-{}.toml", switch.label()));
        std::fs::write(
            &path,
            host_config_text(&self.model.base_url, switch, &self.witness),
        )
        .expect("write host config");
        path
    }

    /// The init parameters of a boot on this scene's state directory. The
    /// host's switch is stated by the host configuration the boot names,
    /// and by no init parameter.
    fn init_params(&self, switch: Switch) -> Value {
        json!({
            "persistent_state": self.state,
            "mob_config": mob_config(),
            "has_roster_provider": true,
            "runtime_options": {
                "meerkat_config_path": self.host_config(switch),
                "identity_bootstrap_mode": { "mode": "eager_materialize" }
            }
        })
    }

    fn boot(&self, label: &str, switch: Switch) -> Gateway {
        self.boot_as(label, switch, false)
    }

    /// A boot on this scene's state directory. With `candidate`, the launch
    /// states that it does not speak for the mob's composition
    /// (`runtime_options.mob_composition.authority = "candidate"`).
    fn boot_as(&self, label: &str, switch: Switch, candidate: bool) -> Gateway {
        let mut gateway = Gateway::start(self.row, label, self.scratch.path());
        gateway.say(format!(
            "host switch [tools] {SWITCH_KEY}: {}; mob_composition.authority: {}",
            switch.label(),
            if candidate { "candidate" } else { "not stated" }
        ));
        let mut params = self.init_params(switch);
        if candidate {
            params["runtime_options"]["mob_composition"] = json!({ "authority": "candidate" });
        }
        let response = gateway.request("meta/init", params, INIT_TIMEOUT);
        assert!(
            response.get("error").is_none(),
            "[{label}] LAUNCH REJECTED at init with the host switch {} (the launch never \
             served; this is not a missing wake): {response}\n{}",
            switch.label(),
            gateway.stderr_tail()
        );
        gateway.say("launch accepted: init answered without an error");
        // The gateway's stderr is read by another thread: give its lines a
        // moment before they are printed. Nothing is asserted on them.
        gateway.settle(Duration::from_secs(2));
        let lines = gateway.pursuit_lines();
        gateway.say(format!(
            "init answered; pursuit lines on the gateway's stderr: {}",
            lines.len()
        ));
        for line in &lines {
            gateway.say(format!("stderr: {}", head(line, 160)));
        }
        gateway
    }

    /// One line: how many requests the model has seen at this stage, how
    /// many of them start from a notice and how many from the held prompt.
    fn say_turns(&self, label: &str, stage: &str) {
        let requests = self.model.requests();
        say(
            self.row,
            format!(
                "[{label}] TURNS {stage}: model requests seen {}, starting from a notice {}, \
                 starting from the held prompt {}",
                requests.len(),
                notice_starts(&requests, 0).len(),
                requests
                    .iter()
                    .filter(|request| last_message(request).contains(HELD_PROMPT))
                    .count()
            ),
        );
    }

    /// Print every request the model has seen from `from` on.
    fn print_requests(&self, label: &str, from: usize) -> Vec<Value> {
        let requests = self.model.requests();
        say(
            self.row,
            format!(
                "[{label}] model requests seen so far: {} (printing from #{from})",
                requests.len()
            ),
        );
        for (index, request) in requests.iter().enumerate().skip(from) {
            say(self.row, format!("[{label}] {}", digest(index, request)));
        }
        requests
    }
}

// ---------------------------------------------------------------------------
// The runtime store, read from the test process without writing
// ---------------------------------------------------------------------------

/// One stored input of the runtime store.
struct StoredInput {
    input_id: String,
    current_state: String,
    carries_notice: bool,
    carries_original: bool,
    carries_revised: bool,
    carries_later: bool,
    carries_held_prompt: bool,
    bytes: usize,
}

impl StoredInput {
    /// Whether the input still waits or runs: not consumed, superseded,
    /// coalesced or abandoned.
    fn is_open(&self) -> bool {
        !matches!(
            self.current_state.as_str(),
            "consumed" | "superseded" | "coalesced" | "abandoned"
        )
    }
}

fn find_file(root: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    let entries = std::fs::read_dir(root).ok()?;
    let mut directories = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            directories.push(path);
        } else if path.file_name().is_some_and(|file| file == name) {
            return Some(path);
        }
    }
    if depth == 0 {
        return None;
    }
    directories
        .into_iter()
        .find_map(|directory| find_file(&directory, name, depth - 1))
}

/// The runtime store's input rows and its count of runtime state rows, or
/// why they could not be read.
fn stored_inputs(state: &Path) -> Result<(Vec<StoredInput>, i64), String> {
    let path = find_file(state, "runtime.sqlite", 3)
        .ok_or_else(|| "no runtime.sqlite under the state directory".to_string())?;
    let connection =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|error| format!("open {}: {error}", path.display()))?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(|error| format!("busy timeout: {error}"))?;
    inputs_on(&connection)
}

/// The input rows and the count of runtime state rows that `connection`
/// reads from the runtime store.
fn inputs_on(connection: &rusqlite::Connection) -> Result<(Vec<StoredInput>, i64), String> {
    let mut statement = connection
        .prepare("SELECT input_id, state_json FROM runtime_input_states ORDER BY rowid")
        .map_err(|error| format!("prepare the input read: {error}"))?;
    let rows = statement
        .query_map([], |row| {
            let input_id: String = row.get(0)?;
            let bytes = row.get_ref(1)?.as_bytes().map(<[u8]>::to_vec);
            Ok((input_id, bytes.unwrap_or_default()))
        })
        .map_err(|error| format!("read the inputs: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("read an input row: {error}"))?;
    let inputs = rows
        .into_iter()
        .map(|(input_id, bytes)| {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let current_state = serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|value| value["current_state"].as_str().map(str::to_string))
                .unwrap_or_else(|| "UNREAD".to_string());
            StoredInput {
                input_id,
                current_state,
                carries_notice: text.contains(NOTICE_PHRASE),
                carries_original: text.contains(ORIGINAL),
                carries_revised: text.contains(REVISED),
                carries_later: text.contains(LATER),
                carries_held_prompt: text.contains(HELD_PROMPT),
                bytes: bytes.len(),
            }
        })
        .collect();
    let runtime_states = connection
        .query_row("SELECT COUNT(*) FROM runtime_states", [], |row| row.get(0))
        .map_err(|error| format!("count the runtime states: {error}"))?;
    Ok((inputs, runtime_states))
}

/// Print what the runtime store holds and return its input rows when the
/// store could be read.
fn read_store(row: &str, label: &str, state: &Path, when: &str) -> Option<Vec<StoredInput>> {
    match stored_inputs(state) {
        Ok((inputs, runtime_states)) => {
            say(
                row,
                format!(
                    "[{label}] {when}: runtime store holds {} input rows ({} open), {} runtime \
                     state rows",
                    inputs.len(),
                    inputs
                        .iter()
                        .filter(|input| StoredInput::is_open(input))
                        .count(),
                    runtime_states
                ),
            );
            for input in &inputs {
                say(
                    row,
                    format!(
                        "[{label}] {when}: input {} state={} bytes={} notice={} original={} \
                         revised={} later={} held_prompt={}",
                        input.input_id,
                        input.current_state,
                        input.bytes,
                        input.carries_notice,
                        input.carries_original,
                        input.carries_revised,
                        input.carries_later,
                        input.carries_held_prompt
                    ),
                );
            }
            Some(inputs)
        }
        Err(error) => {
            say(
                row,
                format!("[{label}] {when}: runtime store NOT READ: {error}"),
            );
            None
        }
    }
}

/// Whether the store holds an open input that carries the attention notice
/// under `token`: a continuation for that revision that waits or runs.
fn open_continuation_under(state: &Path, token: &str) -> bool {
    stored_inputs(state).is_ok_and(|(inputs, _)| {
        inputs.iter().any(|input| {
            input.is_open()
                && input.carries_notice
                && match token {
                    REVISED => input.carries_revised,
                    LATER => input.carries_later,
                    _ => input.carries_original,
                }
        })
    })
}

/// The ids of the store's open inputs; none when the store cannot be read.
fn open_input_ids(state: &Path) -> Vec<String> {
    stored_inputs(state)
        .map(|(inputs, _)| {
            inputs
                .into_iter()
                .filter(StoredInput::is_open)
                .map(|input| input.input_id)
                .collect()
        })
        .unwrap_or_default()
}

fn notice_starts(requests: &[Value], from: usize) -> Vec<usize> {
    requests
        .iter()
        .enumerate()
        .skip(from)
        .filter(|(_, request)| starts_from_notice(request))
        .map(|(index, _)| index)
        .collect()
}

// ---------------------------------------------------------------------------
// Row 1
// ---------------------------------------------------------------------------

/// Row 1. With pursuit composed, a goal the host creates for a seated member
/// that was never prompted starts exactly one turn, from the attention
/// notice, under WorkGraph tools. The same binary without the launch key
/// starts none for the same goal.
#[test]
fn a_host_goal_wakes_a_never_prompted_member_and_starts_no_turn_without_the_launch_key() {
    let row = "row1";
    say(
        row,
        format!("gateway binary: {}", gateway_binary().display()),
    );
    say_scene(row);

    // The wake: pursuit composed.
    let on = Scene::new(row, "on");
    let mut gateway = on.boot("on", Switch::On);
    let on_pursuit_lines = gateway.pursuit_lines();
    let on_status_before = gateway.read_status("before the host's write");
    let on_bindings_before = gateway.read_bindings("before the host's write");
    let on_requests_before = on.model.seen();
    gateway.say(format!(
        "before the host's write: model requests seen: {on_requests_before}"
    ));
    let on_store_before = read_store(row, "on", &on.state, "before the host's write");
    let goal = gateway.create_goal(ORIGINAL);
    let written = Instant::now();
    let on_woke = gateway.eventually(WAKE_WAIT, || on.model.seen() > 0);
    gateway.say(format!(
        "after the host's write: a model request arrived within the wait: {on_woke} (waited \
         {:?} of {WAKE_WAIT:?})",
        written.elapsed()
    ));
    gateway.settle(SETTLE);
    let on_requests = on.print_requests("on", 0);
    let on_status_after = gateway.read_status("after the wait");
    gateway.read_item(&goal.item_id, "after the wait");
    let on_bindings_after = gateway.read_bindings("after the wait");
    read_store(row, "on", &on.state, "after the wait");
    gateway.print_stderr("after the wait");
    gateway.say(format!(
        "session before={} after={}; binding={}; the test sent no prompt in this arm",
        on_status_before["session_id"], on_status_after["session_id"], goal.binding_id
    ));
    gateway.shutdown_best_effort();
    drop(gateway);

    // The control: the same binary, a second state directory, no launch key.
    let off = Scene::new(row, "off");
    let mut gateway = off.boot("off", Switch::Absent);
    let off_pursuit_lines = gateway.pursuit_lines();
    gateway.read_status("before the host's write");
    let off_requests_before = off.model.seen();
    gateway.say(format!(
        "before the host's write: model requests seen: {off_requests_before}"
    ));
    read_store(row, "off", &off.state, "before the host's write");
    let off_goal = gateway.create_goal(ORIGINAL);
    gateway.settle(CONTROL_QUIET);
    let off_requests_after_goal = off.model.seen();
    gateway.say(format!(
        "after the host's write and {CONTROL_QUIET:?}: model requests seen: \
         {off_requests_after_goal}"
    ));
    gateway.read_item(&off_goal.item_id, "after the quiet wait");
    gateway.read_bindings("after the quiet wait");
    read_store(row, "off", &off.state, "after the quiet wait");
    gateway.print_stderr("after the quiet wait");
    let off_turn = gateway.turn(PROBE_PROMPT);
    let off_requests = off.print_requests("off", 0);
    gateway.read_status("after the prompt");
    gateway.shutdown_best_effort();
    drop(gateway);

    // The row's two readings, each by itself, printed before any assertion.
    let never_prompted = on_status_before["state"] == json!("active")
        && on_bindings_before.is_empty()
        && on_requests_before == 0
        && on_store_before.as_ref().is_none_or(Vec::is_empty);
    let idle_wake = never_prompted
        && on_requests.len() == 1
        && on_requests.first().is_some_and(|wake| {
            starts_from_notice(wake)
                && last_message(wake).contains(ORIGINAL)
                && tool_names(wake)
                    .iter()
                    .any(|tool| tool.starts_with("workgraph_"))
        })
        && on_bindings_after.len() == 1
        && on_bindings_after
            .first()
            .is_some_and(|binding| binding["mode"] == json!("pursue"));
    let off_control = off_requests_before == 0
        && off_requests_after_goal == 0
        && off_turn == json!("completed")
        && off_requests
            .first()
            .is_some_and(|request| last_message(request).contains(PROBE_PROMPT))
        && notice_starts(&off_requests, 0).is_empty();
    say(
        row,
        format!(
            "READING (a) idle wake (a seated, never prompted member takes exactly one turn from \
             the notice after the host's committed goal): {}",
            verdict(idle_wake)
        ),
    );
    say(
        row,
        format!(
            "READING (b) the off control (the same binary without the key starts no turn for \
             the same goal; a later prompt's request is the model's first): {}",
            verdict(off_control)
        ),
    );

    // The gateway's own lines about a pursuit, printed only.
    say(
        row,
        format!(
            "pursuit lines on the gateways' stderr, printed only: on {}, off {}",
            on_pursuit_lines.len(),
            off_pursuit_lines.len()
        ),
    );

    // The member was seated and never prompted before the write.
    assert_eq!(
        on_status_before["state"],
        json!("active"),
        "the identity must be seated before the write: {on_status_before}"
    );
    assert!(
        on_bindings_before.is_empty(),
        "no binding exists before the write: {on_bindings_before:?}"
    );
    assert_eq!(
        on_requests_before, 0,
        "the model must have seen no request before the host's write"
    );
    if let Some(inputs) = on_store_before {
        assert!(
            inputs.is_empty(),
            "the runtime store must hold no input before the host's write"
        );
    }

    // The wake.
    assert_eq!(
        on_requests.len(),
        1,
        "the committed goal must start exactly one turn of the member that was never prompted \
         (the test sent no prompt); the model saw {} requests",
        on_requests.len()
    );
    let wake = &on_requests[0];
    assert!(
        starts_from_notice(wake),
        "the one turn must start from the attention notice: {}",
        digest(0, wake)
    );
    assert!(
        last_message(wake).contains(ORIGINAL),
        "the notice must carry the goal as created: {}",
        digest(0, wake)
    );
    assert!(
        tool_names(wake)
            .iter()
            .any(|tool| tool.starts_with("workgraph_")),
        "the wake turn must be offered WorkGraph tools: {:?}",
        tool_names(wake)
    );
    assert_eq!(
        on_bindings_after.len(),
        1,
        "the goal's binding is the store's only one: {on_bindings_after:?}"
    );
    assert_eq!(
        on_bindings_after[0]["mode"],
        json!("pursue"),
        "a goal created without a mode must be bound in the pursue mode: \
         {on_bindings_after:?}"
    );

    // The control.
    assert_eq!(
        off_requests_before, 0,
        "control: no request before the write"
    );
    assert_eq!(
        off_requests_after_goal, 0,
        "control: without the launch key the same committed goal must start no turn"
    );
    assert_eq!(
        off_turn,
        json!("completed"),
        "control: the later prompt's turn must complete"
    );
    assert!(
        off_requests
            .first()
            .is_some_and(|request| last_message(request).contains(PROBE_PROMPT)),
        "control: the later prompt's request must be the first the model sees"
    );
    assert!(
        notice_starts(&off_requests, 0).is_empty(),
        "control: no turn may start from an attention notice"
    );
}

// ---------------------------------------------------------------------------
// Row 2
// ---------------------------------------------------------------------------

/// Row 2. A continuation that waits behind a running turn when the gateway
/// process is killed takes exactly one turn after a second boot on the same
/// state directory, under the item as last revised, with no write and no
/// prompt after the kill. That turn then makes one write of its own, under
/// the claim the restart kept, which starts no further turn; one more
/// revision then starts exactly one more. The turn makes one write only: a
/// bound turn's second bound call is refused by the check that its
/// attention projection is current
/// (`crates/meerkat-workgraph/src/tool_surface.rs` 105-140), which the
/// turn's own first write ends.
#[test]
fn a_continuation_that_waits_at_a_kill_takes_one_turn_after_the_second_boot() {
    let row = "row2";
    say(
        row,
        format!("gateway binary: {}", gateway_binary().display()),
    );
    say_scene(row);
    let scene = Scene::new(row, "boot-1");
    let mut gateway = scene.boot("boot-1", Switch::On);
    let first_pursuit_lines = gateway.pursuit_lines();
    gateway.read_status("before any write");

    // Setup: the goal (its wake turn), then a claim in the member's own name.
    let goal = gateway.create_goal(ORIGINAL);
    let goal_woke = gateway.eventually(WAKE_WAIT, || {
        !notice_starts(&scene.model.requests(), 0).is_empty()
    });
    gateway.say(format!(
        "setup: the goal's wake turn reached the model: {goal_woke}"
    ));
    gateway.settle(Duration::from_secs(3));
    scene.say_turns("boot-1", "after the goal's own wake turn");
    let before_claim = scene.model.seen();
    let item = gateway.read_item(&goal.item_id, "setup, before the claim");
    let claimed = gateway.call(
        "meta/workgraph/claim",
        json!({
            "id": goal.item_id,
            "expected_revision": item["revision"],
            "owner": goal.owner_key,
            "lease_seconds": 3600
        }),
    );
    gateway.say(format!(
        "host write meta/workgraph/claim in the member's own owner key {} (written by the host \
         through the gateway's method, not made by the member): item revision -> {}",
        goal.owner_key, claimed["item"]["revision"]
    ));
    let claim_woke = gateway.eventually(Duration::from_secs(30), || {
        !notice_starts(&scene.model.requests(), before_claim).is_empty()
    });
    gateway.say(format!(
        "setup: the claim's own wake turn reached the model within 30 s: {claim_woke} (printed, \
         not asserted)"
    ));
    gateway.settle(Duration::from_secs(3));
    scene.say_turns("boot-1", "after the claim's own wake turn");

    // The scene: a prompt turn held at the model, one revision while it runs.
    scene.model.hold_requests_carrying(HELD_PROMPT);
    let before_prompt = scene.model.seen();
    let ticket = gateway.send_tracked(HELD_PROMPT);
    let prompt_held = gateway.eventually(WAKE_WAIT, || {
        scene.model.requests()[before_prompt..]
            .iter()
            .any(|request| last_message(request).contains(HELD_PROMPT))
    });
    gateway.say(format!(
        "the prompt turn (ticket {ticket}) reached the model and is held there: {prompt_held}"
    ));
    scene.say_turns("boot-1", "with the prompt turn held");
    let open_before_revision = open_input_ids(&scene.state);
    gateway.revise(&goal.item_id, REVISED);
    let continuation_waits = gateway.eventually(Duration::from_secs(45), || {
        open_input_ids(&scene.state)
            .iter()
            .any(|id| !open_before_revision.contains(id))
    });
    let continuation_under_revision = gateway.eventually(Duration::from_secs(15), || {
        open_continuation_under(&scene.state, REVISED)
    });
    gateway.say(format!(
        "an input admitted after the revision is open in the store while the prompt turn runs: \
         {continuation_waits}; an open input carries the notice and the revision: \
         {continuation_under_revision}"
    ));

    // Readings before the kill.
    let status_before = gateway.read_status("before the kill");
    let item_before = gateway.read_item(&goal.item_id, "before the kill");
    let bindings_before = gateway.read_bindings("before the kill");
    let store_before = read_store(row, "boot-1", &scene.state, "before the kill");
    let requests_at_kill = scene.print_requests("boot-1", 0).len();
    let notice_turn_at_kill = !notice_starts(&scene.model.requests(), before_prompt).is_empty();
    gateway.say(format!(
        "before the kill: a turn started from a notice since the prompt was sent: \
         {notice_turn_at_kill}"
    ));
    gateway.print_stderr("before the kill");
    scene.say_turns("boot-1", "before the kill");
    gateway.say_claim("ORIGINAL claim (before the kill)", &item_before);

    // The scene must be the one the row is about before the process is
    // killed: what the second boot does with a continuation that never
    // waited says nothing about one that does.
    let scene_faults = [
        (
            !goal_woke,
            "the goal's own wake turn never reached the model",
        ),
        (
            !prompt_held,
            "the prompt turn never reached the model, so nothing ran at the kill",
        ),
        (
            !continuation_waits,
            "the store held no open input admitted after the revision while the prompt turn ran",
        ),
        (
            !continuation_under_revision,
            "no open stored input held the notice's sentence and the revision's token while the \
             prompt turn ran",
        ),
        (
            notice_turn_at_kill,
            "a turn started from a notice while the prompt turn was held",
        ),
    ]
    .into_iter()
    .filter(|(fault, _)| *fault)
    .map(|(_, text)| text)
    .collect::<Vec<_>>();
    if !scene_faults.is_empty() {
        say(
            row,
            "READING (c) the same claim, binding and session after the restart with exactly one \
             continuation turn: not reached (the scene did not come about before the kill)",
        );
    }
    assert!(
        scene_faults.is_empty(),
        "scene: the row's scene did not come about before the kill, so the process was not \
         killed and nothing after it was read: {scene_faults:?}\n{}",
        gateway.stderr_tail()
    );

    // The kill: no shutdown request, the process is killed and reaped.
    let exit = gateway.kill();
    gateway.say(format!(
        "stop mode: kill of the gateway process (Child::kill, SIGKILL on this platform), no \
         shutdown request sent; exit: {exit}"
    ));
    drop(gateway);
    scene.model.release();
    // The continuation's turn after the second boot waits at the model, so
    // that the claim is read as the restart left it before that turn writes.
    scene.model.script_calls_on_turn_carrying(REVISED, 1);
    read_store(row, "between", &scene.state, "after the kill, no process");
    scene.say_turns("between", "after the kill, no process");

    // The second boot on the same state directory. From here the test makes
    // no write and sends no prompt until the continuation's turn is read.
    let mut gateway = scene.boot("boot-2", Switch::On);
    let second_pursuit_lines = gateway.pursuit_lines();
    let recovered = gateway.eventually(RECOVERY_WAIT, || {
        !notice_starts(&scene.model.requests(), requests_at_kill).is_empty()
    });
    gateway.say(format!(
        "after the second boot, with no write and no prompt: a turn started from a notice \
         within {RECOVERY_WAIT:?}: {recovered}"
    ));

    if !recovered {
        // Read on, so the failure says which fact it is.
        scene.print_requests("boot-2", requests_at_kill);
        let status = gateway.read_status("no continuation turn after the second boot");
        read_store(row, "boot-2", &scene.state, "no continuation turn");
        let before_probe = scene.model.seen();
        let probe = gateway.try_request(
            "meta/send",
            json!({ "identity": identity(), "content": PROBE_PROMPT, "track_turn": true }),
            RPC_TIMEOUT,
        );
        gateway.say(format!(
            "read on: one prompt sent; the gateway answered: {}",
            probe.map_or_else(
                || "no answer".to_string(),
                |answer| head(&answer.to_string(), 300)
            )
        ));
        let after_prompt = gateway.eventually(WAKE_WAIT, || {
            !notice_starts(&scene.model.requests(), before_probe).is_empty()
        });
        scene.print_requests("boot-2", requests_at_kill);
        gateway.read_status("after the read-on prompt");
        read_store(row, "boot-2", &scene.state, "after the read-on prompt");
        gateway.print_stderr("after the read-on prompt");
        scene.say_turns("boot-2", "after the read-on prompt");
        let item_after = gateway.read_item(&goal.item_id, "after the read-on prompt");
        gateway.say_claim("RECOVERED claim (after the second boot)", &item_after);
        gateway.read_bindings("after the read-on prompt");
        gateway.say_claim_events();
        say(
            row,
            "READING (c) the same claim, binding and session after the restart with exactly one \
             continuation turn: fail (no continuation turn after the second boot)",
        );
        let fact = if after_prompt {
            "the waiting input was kept and its member was not brought up at the start: the \
             continuation's turn ran only after a later prompt"
        } else {
            "the waiting input was not taken up: no continuation turn ran after the second \
             boot, nor after a later prompt"
        };
        panic!(
            "{fact}\nidentity status at the gateway: {status}\n{}",
            gateway.stderr_tail()
        );
    }

    // Readings after the second boot. The continuation's turn waits at the
    // model for its scripted answer, so they are taken before it writes.
    gateway.settle(SETTLE);
    gateway.say(
        "the readings after the second boot are taken while the continuation's turn waits at \
         the model for its answer: before that turn writes anything",
    );
    scene.say_turns("boot-2", "after the second boot settled");
    let after_restart = scene.print_requests("boot-2", requests_at_kill);
    let recovered_starts = notice_starts(&after_restart, requests_at_kill);
    let prompt_requests_after_restart = after_restart[requests_at_kill..]
        .iter()
        .filter(|request| last_message(request).contains(HELD_PROMPT))
        .count();
    let first_recovered = &after_restart[recovered_starts[0]];
    gateway.say(format!(
        "(a) requests after the second boot that start from a notice: {} (indexes \
         {recovered_starts:?})",
        recovered_starts.len()
    ));
    gateway.say(format!(
        "(b) the first of them carries the revision in its notice: {}; carries the earlier \
         description in its notice: {}",
        last_message(first_recovered).contains(REVISED),
        last_message(first_recovered).contains(ORIGINAL)
    ));
    gateway.say(format!(
        "(c) pinned as found, not asserted: requests after the second boot that start from the \
         held prompt: {prompt_requests_after_restart}; the notice's request also carries the \
         held prompt in its transcript: {}",
        transcript(first_recovered).contains(HELD_PROMPT)
    ));
    let status_after = gateway.read_status("after the second boot");
    let item_after = gateway.read_item(&goal.item_id, "after the second boot");
    let bindings_after = gateway.read_bindings("after the second boot");
    // While the continuation's turn waits at the model no other turn can
    // start, so the requests cannot show a second continuation the restart
    // queued behind it. The store can: such a one would be a second open
    // input that carries a notice.
    let store_at_hold = read_store(row, "boot-2", &scene.state, "after the second boot");
    let open_notices_at_hold = store_at_hold.as_ref().map(|inputs| {
        inputs
            .iter()
            .filter(|input| input.is_open() && input.carries_notice)
            .map(|input| input.carries_revised)
            .collect::<Vec<_>>()
    });
    let one_continuation_stored = open_notices_at_hold
        .as_ref()
        .is_some_and(|under_revision| under_revision.as_slice() == [true]);
    gateway.say(format!(
        "open stored inputs that carry a notice while the continuation's turn waits at the \
         model: {}; exactly one, under the revision: {one_continuation_stored}",
        open_notices_at_hold.as_ref().map_or_else(
            || "store not read".to_string(),
            |under_revision| format!(
                "{} (each under the revision: {under_revision:?})",
                under_revision.len()
            )
        )
    ));
    gateway.print_stderr("after the second boot");
    gateway.say_resume_gate_lines("after the second boot");
    gateway.say(format!(
        "session before the kill={} after the second boot={} unchanged={}",
        status_before["session_id"],
        status_after["session_id"],
        status_before["session_id"] == status_after["session_id"]
    ));
    gateway.say(format!(
        "binding ids before the kill={:?} after the second boot={:?}",
        bindings_before
            .iter()
            .map(|binding| binding["binding_id"].to_string())
            .collect::<Vec<_>>(),
        bindings_after
            .iter()
            .map(|binding| binding["binding_id"].to_string())
            .collect::<Vec<_>>()
    ));
    gateway.say(format!(
        "claim unchanged across the kill and the second boot (printed, not asserted): {}; item \
         revision before={} after={}",
        item_before["claim"] == item_after["claim"],
        item_before["revision"],
        item_after["revision"]
    ));
    gateway.say_claim("ORIGINAL claim (before the kill)", &item_before);
    gateway.say_claim("RECOVERED claim (after the second boot)", &item_after);
    gateway.say_claim_events();
    let claim_same = !item_before["claim"].is_null() && item_before["claim"] == item_after["claim"];
    let claim_valid = item_after["claim"]["expiry_observed_at"].is_null()
        && item_after["claim"]["lease_expires_at"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .is_some_and(|at| at > chrono::Utc::now());
    let binding_same = !bindings_before.is_empty()
        && bindings_before.len() == bindings_after.len()
        && bindings_before
            .iter()
            .zip(&bindings_after)
            .all(|(before, after)| {
                ["binding_id", "status", "target", "work_ref"]
                    .iter()
                    .all(|member| before[member] == after[member])
            });
    let session_same = !status_before["session_id"].is_null()
        && status_before["session_id"] == status_after["session_id"];
    let one_continuation = recovered_starts.len() == 1
        && last_message(first_recovered).contains(REVISED)
        && !last_message(first_recovered).contains(ORIGINAL);
    gateway.say(format!(
        "ORIGINAL against RECOVERED: claim the same (owner, claimed_at, lease times): \
         {claim_same}; the recovered claim's lease is live and no expiry was observed (read at \
         {}): {claim_valid}; bindings the same (id, status, target, item): {binding_same}; \
         session the same: {session_same}; exactly one turn from a notice after the restart, \
         under the revision: {one_continuation}; replays of the held prompt after the restart \
         (not counted as a continuation): {prompt_requests_after_restart}",
        chrono::Utc::now().to_rfc3339()
    ));
    say(
        row,
        format!(
            "READING (c) the same claim, binding and session after the restart with exactly one \
             continuation turn: {}",
            verdict(claim_same && claim_valid && binding_same && session_same && one_continuation)
        ),
    );

    // The continuation's write. Its turn has waited at the model since the
    // second boot; it is now answered with one call of the member's own
    // `workgraph_add_evidence` on the claimed item. It is the turn's one
    // write and the row makes none beside it, so the item, its claim and the
    // ledger read after it say what it landed under: the claim the restart
    // kept, with no release and no second claim before it.
    let before_first = scene.model.seen();
    let evidence = json!({
        "id": goal.item_id,
        "expected_revision": item_after["revision"],
        // The whole item, which the row reads: an agent's call that names
        // no answer gets a receipt.
        "answer": "full",
        "evidence": {
            "kind": "note",
            "id": "continuation-after-restart",
            "summary": "written by the continuation's turn after the second boot"
        }
    });
    scene
        .model
        .answer_scripted_call("workgraph_add_evidence", &evidence);
    gateway.say(format!(
        "the continuation's turn, which waited at the model since the second boot, is answered \
         with its one tool call: workgraph_add_evidence {evidence}"
    ));
    let first_answered = gateway.eventually(WAKE_WAIT, || {
        tool_result(&scene.model.requests(), before_first).is_some()
    });
    let after_first = scene.print_requests("boot-2", requests_at_kill);
    let first_result = tool_result(&after_first, before_first);
    gateway.say(format!(
        "the turn's next request carries the tool's answer as its newest message within \
         {WAKE_WAIT:?}: {first_answered}; {}",
        first_result.as_ref().map_or_else(
            || "no such request".to_string(),
            |(index, text)| format!("request #{index}, the answer: {}", head(text, 600))
        )
    ));
    let answered_item = first_result
        .as_ref()
        .and_then(|(_, text)| serde_json::from_str::<Value>(text).ok())
        .map_or(Value::Null, |answer| answer["item"].clone());
    let item_tied = gateway.read_item(&goal.item_id, "after the continuation's write");
    gateway.say_claim("claim after the continuation's write", &item_tied);
    let kinds_tied = gateway.say_claim_events().unwrap_or_default();
    let count = |kinds: &[String], kind: &str| kinds.iter().filter(|k| *k == kind).count();
    let holds_the_evidence = |item: &Value| {
        item["evidence_refs"].as_array().is_some_and(|refs| {
            refs.iter()
                .any(|evidence| evidence["id"] == "continuation-after-restart")
        })
    };
    let answer_tied = !item_before["claim"].is_null()
        && answered_item["id"] == goal.item_id.as_str()
        && answered_item["claim"] == item_before["claim"]
        && holds_the_evidence(&answered_item)
        && answered_item["revision"].as_u64()
            == item_after["revision"].as_u64().map(|revision| revision + 1);
    let store_tied = !item_before["claim"].is_null()
        && item_tied["claim"] == item_before["claim"]
        && holds_the_evidence(&item_tied)
        && item_tied["revision"] == answered_item["revision"];
    let ledger_tied = count(&kinds_tied, "claimed") == 1
        && count(&kinds_tied, "released") == 0
        && count(&kinds_tied, "evidence_added") == 1;
    gateway.say(format!(
        "THE TIE, the tool's own answer: item {} (the goal's item: {}); claim owner={} \
         claimed_at={} lease_expires_at={} expiry_observed_at={}; the claim equals the one read \
         before the kill: {}; item revision before the call={} in the answer={}; status={}; \
         the answer holds the evidence the call added: {} ({})",
        answered_item["id"],
        answered_item["id"] == goal.item_id.as_str(),
        answered_item["claim"]["owner"]["key"],
        answered_item["claim"]["claimed_at"],
        answered_item["claim"]["lease_expires_at"],
        answered_item["claim"]["expiry_observed_at"],
        !item_before["claim"].is_null() && answered_item["claim"] == item_before["claim"],
        item_after["revision"],
        answered_item["revision"],
        answered_item["status"],
        holds_the_evidence(&answered_item),
        head(&answered_item["evidence_refs"].to_string(), 300)
    ));
    gateway.say(format!(
        "THE TIE, the store after that write: the claim equals the one \
         read before the kill: {}; the item holds the evidence the call added: {}; item \
         revision={}; ledger events claimed={} released={} evidence_added={}",
        !item_before["claim"].is_null() && item_tied["claim"] == item_before["claim"],
        holds_the_evidence(&item_tied),
        item_tied["revision"],
        count(&kinds_tied, "claimed"),
        count(&kinds_tied, "released"),
        count(&kinds_tied, "evidence_added")
    ));
    say(
        row,
        format!(
            "READING (d) the continuation's write landed on the original item under the \
             claim the restart kept (same owner, claimed_at and lease), with no release and no \
             second claim in the ledger: {}",
            verdict(first_answered && answer_tied && store_tied && ledger_tied)
        ),
    );

    // The turn ends after that one write: its next request, the one that
    // carries the tool's answer, is answered "ok". Its own write must start
    // no further turn, and no stored input may be left open: a second
    // continuation that still waited for a turn would be one.
    gateway.settle(SETTLE);
    let after_write = scene.print_requests("boot-2", requests_at_kill);
    gateway.print_stderr("after the continuation's write");
    scene.say_turns("boot-2", "after the continuation's write");
    let starts_after_write = notice_starts(&after_write, requests_at_kill);
    gateway.say(format!(
        "requests after the second boot that start from a notice, counted after the \
         continuation's write and the end of its turn: {} (indexes {starts_after_write:?})",
        starts_after_write.len()
    ));
    let store_after_turn = read_store(row, "boot-2", &scene.state, "after the continuation's turn");
    let open_after_turn = store_after_turn
        .as_ref()
        .map(|inputs| inputs.iter().filter(|input| input.is_open()).count());
    gateway.say(format!(
        "stored inputs still open after the continuation's turn ended: {}",
        open_after_turn.map_or_else(|| "store not read".to_string(), |open| open.to_string())
    ));
    // An input that was abandoned or superseded is not open, so the count
    // above does not see a second continuation that was stored and then set
    // aside. The store's rows do: after the turn it must hold the very
    // inputs it held while the turn waited, and the continuation that
    // waited must have ended consumed, by taking its turn.
    let ids = |inputs: &Option<Vec<StoredInput>>| {
        inputs.as_ref().map(|inputs| {
            let mut ids = inputs
                .iter()
                .map(|input| input.input_id.clone())
                .collect::<Vec<_>>();
            ids.sort();
            ids
        })
    };
    let ids_at_hold = ids(&store_at_hold);
    let ids_after_turn = ids(&store_after_turn);
    let continuation_id = store_at_hold.as_ref().and_then(|inputs| {
        inputs
            .iter()
            .find(|input| input.is_open() && input.carries_notice)
            .map(|input| input.input_id.clone())
    });
    let continuation_end = store_after_turn.as_ref().and_then(|inputs| {
        inputs
            .iter()
            .find(|input| Some(&input.input_id) == continuation_id.as_ref())
            .map(|input| input.current_state.clone())
    });
    let no_other_input = ids_at_hold.is_some() && ids_at_hold == ids_after_turn;
    gateway.say(format!(
        "stored inputs while the turn waited: {}; after the turn ended: {}; the same inputs, \
         none added: {no_other_input}; the continuation that waited ({}) ended in state: {}",
        ids_at_hold
            .as_ref()
            .map_or_else(|| "store not read".to_string(), |ids| ids.len().to_string()),
        ids_after_turn
            .as_ref()
            .map_or_else(|| "store not read".to_string(), |ids| ids.len().to_string()),
        continuation_id.as_deref().unwrap_or("none found"),
        continuation_end.as_deref().unwrap_or("not found")
    ));

    // The tail: one more revision starts one more turn.
    let before_tail = scene.model.seen();
    gateway.revise(&goal.item_id, LATER);
    let tail_woke = gateway.eventually(WAKE_WAIT, || {
        !notice_starts(&scene.model.requests(), before_tail).is_empty()
    });
    gateway.say(format!(
        "tail: a turn started from a notice after one more revision: {tail_woke}"
    ));
    gateway.settle(SETTLE);
    let after_tail = scene.print_requests("boot-2", before_tail);
    let tail_starts = notice_starts(&after_tail, before_tail);
    gateway.say(format!(
        "tail: requests after the later revision that start from a notice: {} (indexes \
         {tail_starts:?})",
        tail_starts.len()
    ));
    gateway.read_item(&goal.item_id, "after the tail");
    read_store(row, "boot-2", &scene.state, "after the tail");
    gateway.print_stderr("after the tail");
    scene.say_turns("boot-2", "after the tail");
    gateway.shutdown_best_effort();
    drop(gateway);

    // The gateway's own lines about a pursuit, printed only.
    say(
        row,
        format!(
            "pursuit lines on the gateways' stderr, printed only: first boot {}, second boot {}",
            first_pursuit_lines.len(),
            second_pursuit_lines.len()
        ),
    );
    assert!(
        goal_woke,
        "scene: the goal's own wake turn never reached the model"
    );
    assert!(
        prompt_held,
        "scene: the prompt turn never reached the model, so nothing ran at the kill"
    );
    assert!(
        continuation_waits,
        "scene: the store held no open input admitted after the revision before the kill; the \
         printed store rows say whether it could be read: {}",
        store_before.map_or_else(
            || "store not read".to_string(),
            |inputs| format!("{} rows", inputs.len())
        )
    );
    assert!(
        continuation_under_revision,
        "scene: no open stored input held the notice's sentence and the revision's token before \
         the kill"
    );
    assert!(
        !notice_turn_at_kill,
        "scene: the continuation must wait at the kill, not have run before it"
    );

    // The row's assertions.
    assert_eq!(
        recovered_starts.len(),
        1,
        "(a) after the second boot, with no write and no prompt, exactly one turn must start \
         from the notice; the restart alone must start no other"
    );
    assert!(
        last_message(first_recovered).contains(REVISED)
            && !last_message(first_recovered).contains(ORIGINAL),
        "(b) that turn must run under the item as revised: {}",
        digest(recovered_starts[0], first_recovered)
    );
    assert!(
        first_answered,
        "(d) the continuation's turn must make its tool call and read the tool's answer"
    );
    assert!(
        answer_tied && store_tied && ledger_tied,
        "(d) the continuation's write must land on the original item under the claim the \
         restart kept, with no release and no second claim: the tool's answer {answer_tied}, \
         the store {store_tied}, the ledger {ledger_tied} ({kinds_tied:?}); claim before the \
         kill {}, in the answer {}, in the store {}",
        item_before["claim"],
        answered_item["claim"],
        item_tied["claim"]
    );
    assert_eq!(
        starts_after_write.len(),
        1,
        "(a) through the end of the continuation's turn and its own write, still exactly one \
         turn must have started from the notice after the second boot"
    );
    assert!(
        one_continuation_stored,
        "(a) while the continuation's turn waits at the model, the store must hold exactly one \
         open input that carries a notice, under the revision: {open_notices_at_hold:?}"
    );
    assert_eq!(
        open_after_turn,
        Some(0),
        "(a) after the continuation's turn ended, no stored input may be left open"
    );
    assert!(
        no_other_input,
        "(a) after the continuation's turn ended, the store must hold the inputs it held while \
         the turn waited and no other, in any state: {ids_at_hold:?} against {ids_after_turn:?}"
    );
    assert_eq!(
        continuation_end.as_deref(),
        Some("consumed"),
        "(a) the continuation that waited must have ended by taking its turn"
    );
    assert_eq!(
        tail_starts.len(),
        1,
        "tail: one more host revision must start exactly one more turn"
    );
    assert!(
        last_message(&after_tail[tail_starts[0]]).contains(LATER),
        "tail: that turn must run under the later revision: {}",
        digest(tail_starts[0], &after_tail[tail_starts[0]])
    );
}

// ---------------------------------------------------------------------------
// Row 10
// ---------------------------------------------------------------------------

/// How far ahead of the revision the finish-by target of row 10 lies.
const FINISH_BY_AHEAD: Duration = Duration::from_secs(30);

/// Row 10. Row 2's scene with a finish-by target on the claimed item. The
/// host revision that makes the continuation wait also sets the item's
/// `finish_by` to an instant shortly ahead. The gateway process is killed,
/// the test waits until that instant has passed while no process runs, and a
/// second boot follows on the same state directory. After it the item's
/// `finish_by` reads as before the kill, the claim is the one read before
/// the kill with its lease live, the item's status is the one read before
/// the kill, and the continuation takes exactly one turn, whose one write
/// lands under that claim: a finish-by gates no readiness, claim, order,
/// wake or close, also when it passes while the process is down.
#[test]
fn a_finish_by_that_passes_while_no_process_runs_keeps_its_value_its_claim_and_its_continuation() {
    let row = "row10";
    say(
        row,
        format!("gateway binary: {}", gateway_binary().display()),
    );
    say_scene(row);
    let scene = Scene::new(row, "boot-1");
    let mut gateway = scene.boot("boot-1", Switch::On);

    // Setup as in row 2: the goal (its wake turn), then a claim in the
    // member's own name.
    let goal = gateway.create_goal(ORIGINAL);
    let goal_woke = gateway.eventually(WAKE_WAIT, || {
        !notice_starts(&scene.model.requests(), 0).is_empty()
    });
    gateway.say(format!(
        "setup: the goal's wake turn reached the model: {goal_woke}"
    ));
    gateway.settle(Duration::from_secs(3));
    let before_claim = scene.model.seen();
    let item = gateway.read_item(&goal.item_id, "setup, before the claim");
    gateway.say(format!(
        "setup, before the claim: the item's finish_by: {}",
        item["finish_by"]
    ));
    let claimed = gateway.call(
        "meta/workgraph/claim",
        json!({
            "id": goal.item_id,
            "expected_revision": item["revision"],
            "owner": goal.owner_key,
            "lease_seconds": 3600
        }),
    );
    gateway.say(format!(
        "host write meta/workgraph/claim in the member's own owner key {}: item revision -> {}",
        goal.owner_key, claimed["item"]["revision"]
    ));
    let claim_woke = gateway.eventually(Duration::from_secs(30), || {
        !notice_starts(&scene.model.requests(), before_claim).is_empty()
    });
    gateway.say(format!(
        "setup: the claim's own wake turn reached the model within 30 s: {claim_woke} (printed, \
         not asserted)"
    ));
    gateway.settle(Duration::from_secs(3));

    // The scene: a prompt turn held at the model, then one host revision
    // while it runs. That revision also sets the finish-by target.
    scene.model.hold_requests_carrying(HELD_PROMPT);
    let before_prompt = scene.model.seen();
    let ticket = gateway.send_tracked(HELD_PROMPT);
    let prompt_held = gateway.eventually(WAKE_WAIT, || {
        scene.model.requests()[before_prompt..]
            .iter()
            .any(|request| last_message(request).contains(HELD_PROMPT))
    });
    gateway.say(format!(
        "the prompt turn (ticket {ticket}) reached the model and is held there: {prompt_held}"
    ));
    let open_before_revision = open_input_ids(&scene.state);
    let revision =
        gateway.call("meta/workgraph/get", json!({ "id": goal.item_id }))["item"]["revision"]
            .clone();
    let finish_by_sent =
        (chrono::Utc::now() + FINISH_BY_AHEAD).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let revised = gateway.call(
        "meta/workgraph/update",
        json!({
            "id": goal.item_id,
            "expected_revision": revision,
            "description": REVISED,
            "finish_by": { "op": "set", "value": finish_by_sent }
        }),
    );
    gateway.say(format!(
        "host write meta/workgraph/update: item={} revision {revision} -> {} description={} \
         finish_by sent={finish_by_sent} ({FINISH_BY_AHEAD:?} ahead) answered={}",
        goal.item_id,
        revised["item"]["revision"],
        head(REVISED, 40),
        revised["item"]["finish_by"]
    ));
    let continuation_waits = gateway.eventually(Duration::from_secs(45), || {
        open_input_ids(&scene.state)
            .iter()
            .any(|id| !open_before_revision.contains(id))
    });
    let continuation_under_revision = gateway.eventually(Duration::from_secs(15), || {
        open_continuation_under(&scene.state, REVISED)
    });
    gateway.say(format!(
        "an input admitted after the revision is open in the store while the prompt turn runs: \
         {continuation_waits}; an open input carries the notice and the revision: \
         {continuation_under_revision}"
    ));

    // Readings before the kill.
    let instant = |value: &Value| {
        value
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
    };
    let status_before = gateway.read_status("before the kill");
    let item_before = gateway.read_item(&goal.item_id, "before the kill");
    let bindings_before = gateway.read_bindings("before the kill");
    read_store(row, "boot-1", &scene.state, "before the kill");
    let requests_at_kill = scene.print_requests("boot-1", 0).len();
    let notice_turn_at_kill = !notice_starts(&scene.model.requests(), before_prompt).is_empty();
    let finish_by_before = instant(&item_before["finish_by"]);
    let finish_by_is_the_one_sent =
        finish_by_before.is_some() && finish_by_before == instant(&json!(finish_by_sent));
    let read_before_at = chrono::Utc::now();
    let finish_by_ahead_at_kill = finish_by_before.is_some_and(|at| at > read_before_at);
    gateway.say(format!(
        "before the kill: finish_by={} (the instant sent: {finish_by_is_the_one_sent}); read at \
         {}; it lies ahead: {finish_by_ahead_at_kill}; status={}",
        item_before["finish_by"],
        read_before_at.to_rfc3339(),
        item_before["status"]
    ));
    gateway.say_claim("ORIGINAL claim (before the kill)", &item_before);
    gateway.print_stderr("before the kill");

    // The scene must be the one the row is about before the process is
    // killed.
    let scene_faults = [
        (
            !goal_woke,
            "the goal's own wake turn never reached the model",
        ),
        (
            !prompt_held,
            "the prompt turn never reached the model, so nothing ran at the kill",
        ),
        (
            !continuation_waits,
            "the store held no open input admitted after the revision while the prompt turn ran",
        ),
        (
            !continuation_under_revision,
            "no open stored input held the notice's sentence and the revision's token while the \
             prompt turn ran",
        ),
        (
            notice_turn_at_kill,
            "a turn started from a notice while the prompt turn was held",
        ),
        (
            !finish_by_is_the_one_sent,
            "the item did not hold the finish-by the host revision sent",
        ),
        (
            !finish_by_ahead_at_kill,
            "the finish-by had already passed before the kill, so it could not pass while no \
             process ran",
        ),
        (
            item_before["claim"].is_null(),
            "the item held no claim before the kill",
        ),
    ]
    .into_iter()
    .filter(|(fault, _)| *fault)
    .map(|(_, text)| text)
    .collect::<Vec<_>>();
    assert!(
        scene_faults.is_empty(),
        "scene: the row's scene did not come about before the kill, so the process was not \
         killed and nothing after it was read: {scene_faults:?}\n{}",
        gateway.stderr_tail()
    );
    let Some(finish_by_at) = finish_by_before else {
        panic!("scene: the finish-by before the kill is no instant");
    };

    // The kill, then the wait: the finish-by passes while no process runs.
    let exit = gateway.kill();
    let killed_at = chrono::Utc::now();
    gateway.say(format!(
        "stop mode: kill of the gateway process, no shutdown request sent; exit: {exit}; killed \
         at {}; the finish-by lay ahead at the kill: {}",
        killed_at.to_rfc3339(),
        finish_by_at > killed_at
    ));
    drop(gateway);
    scene.model.release();
    scene.model.script_calls_on_turn_carrying(REVISED, 1);
    let finish_by_ahead_at_the_kill_itself = finish_by_at > killed_at;
    while chrono::Utc::now() <= finish_by_at + Duration::from_secs(2) {
        thread::sleep(Duration::from_millis(250));
    }
    let booted_at = chrono::Utc::now();
    say(
        row,
        format!(
            "[between] no process ran from {} to {}; the finish-by {} passed in between: {}",
            killed_at.to_rfc3339(),
            booted_at.to_rfc3339(),
            finish_by_at.to_rfc3339(),
            finish_by_ahead_at_the_kill_itself && finish_by_at < booted_at
        ),
    );
    read_store(row, "between", &scene.state, "after the kill, no process");

    // The second boot on the same state directory. From here the test makes
    // no write and sends no prompt until the continuation's turn is read.
    let mut gateway = scene.boot("boot-2", Switch::On);
    let recovered = gateway.eventually(RECOVERY_WAIT, || {
        !notice_starts(&scene.model.requests(), requests_at_kill).is_empty()
    });
    gateway.say(format!(
        "after the second boot, with no write and no prompt, the finish-by passed: a turn \
         started from a notice within {RECOVERY_WAIT:?}: {recovered}"
    ));
    gateway.settle(SETTLE);

    // Readings after the second boot, taken while the continuation's turn
    // (when there is one) waits at the model: before that turn writes.
    let after_restart = scene.print_requests("boot-2", requests_at_kill);
    let recovered_starts = notice_starts(&after_restart, requests_at_kill);
    let status_after = gateway.read_status("after the second boot");
    let item_after = gateway.read_item(&goal.item_id, "after the second boot");
    let bindings_after = gateway.read_bindings("after the second boot");
    let store_at_hold = read_store(row, "boot-2", &scene.state, "after the second boot");
    gateway.print_stderr("after the second boot");
    gateway.say_claim("ORIGINAL claim (before the kill)", &item_before);
    gateway.say_claim("RECOVERED claim (after the second boot)", &item_after);
    let kinds_after_restart = gateway.say_claim_events().unwrap_or_default();
    let count = |kinds: &[String], kind: &str| kinds.iter().filter(|k| *k == kind).count();
    let read_after_at = chrono::Utc::now();
    let finish_by_same =
        !item_before["finish_by"].is_null() && item_before["finish_by"] == item_after["finish_by"];
    let finish_by_passed = instant(&item_after["finish_by"]).is_some_and(|at| at < read_after_at);
    let status_same = item_before["status"] == item_after["status"];
    let claim_same = !item_before["claim"].is_null() && item_before["claim"] == item_after["claim"];
    let claim_valid = item_after["claim"]["expiry_observed_at"].is_null()
        && instant(&item_after["claim"]["lease_expires_at"]).is_some_and(|at| at > read_after_at);
    let binding_same = !bindings_before.is_empty()
        && bindings_before.len() == bindings_after.len()
        && bindings_before
            .iter()
            .zip(&bindings_after)
            .all(|(before, after)| {
                ["binding_id", "status", "target", "work_ref"]
                    .iter()
                    .all(|member| before[member] == after[member])
            });
    let session_same = !status_before["session_id"].is_null()
        && status_before["session_id"] == status_after["session_id"];
    let one_continuation = recovered_starts.len() == 1
        && last_message(&after_restart[recovered_starts[0]]).contains(REVISED)
        && !last_message(&after_restart[recovered_starts[0]]).contains(ORIGINAL);
    let open_notices_at_hold = store_at_hold.as_ref().map(|inputs| {
        inputs
            .iter()
            .filter(|input| input.is_open() && input.carries_notice)
            .map(|input| input.carries_revised)
            .collect::<Vec<_>>()
    });
    let one_continuation_stored = open_notices_at_hold
        .as_ref()
        .is_some_and(|under_revision| under_revision.as_slice() == [true]);
    let no_release_at_restart =
        count(&kinds_after_restart, "claimed") == 1 && count(&kinds_after_restart, "released") == 0;
    gateway.say(format!(
        "THE FINISH-BY, before the kill={} after the second boot={} the same: {finish_by_same}; \
         read at {}; it has passed: {finish_by_passed}",
        item_before["finish_by"],
        item_after["finish_by"],
        read_after_at.to_rfc3339()
    ));
    gateway.say(format!(
        "THE ITEM, status before the kill={} after the second boot={} the same: {status_same}; \
         revision before={} after={}",
        item_before["status"],
        item_after["status"],
        item_before["revision"],
        item_after["revision"]
    ));
    gateway.say(format!(
        "THE CLAIM, the same (owner, claimed_at, lease times): {claim_same}; its lease is live \
         and no expiry was observed: {claim_valid}; ledger claimed={} released={}; bindings the \
         same (id, status, target, item): {binding_same}; session the same: {session_same}",
        count(&kinds_after_restart, "claimed"),
        count(&kinds_after_restart, "released")
    ));
    gateway.say(format!(
        "THE CONTINUATION, turns from a notice after the second boot: {} (indexes \
         {recovered_starts:?}); exactly one, under the revision: {one_continuation}; open stored \
         inputs that carry a notice while it waits at the model: {open_notices_at_hold:?}; \
         exactly one, under the revision: {one_continuation_stored}",
        recovered_starts.len()
    ));
    if let Some(index) = recovered_starts.first() {
        gateway.say(format!(
            "printed, not asserted: the continuation's notice names the finish-by instant as \
             stored ({}): {}; names the word finish: {}",
            item_after["finish_by"],
            item_after["finish_by"]
                .as_str()
                .is_some_and(|at| last_message(&after_restart[*index]).contains(at)),
            last_message(&after_restart[*index])
                .to_lowercase()
                .contains("finish")
        ));
    }
    say(
        row,
        format!(
            "READING (e) after a kill and a second boot, with the finish-by passed while no \
             process ran: the same finish-by, the same live claim, the same status, binding and \
             session, exactly one continuation turn: {}",
            verdict(
                finish_by_same
                    && finish_by_passed
                    && status_same
                    && claim_same
                    && claim_valid
                    && no_release_at_restart
                    && binding_same
                    && session_same
                    && one_continuation
                    && one_continuation_stored
            )
        ),
    );

    // The continuation's write, when its turn waits at the model: one call
    // of the member's own `workgraph_add_evidence` on the claimed item.
    let before_first = scene.model.seen();
    let evidence = json!({
        "id": goal.item_id,
        "expected_revision": item_after["revision"],
        // The whole item, which the row reads: an agent's call that names
        // no answer gets a receipt.
        "answer": "full",
        "evidence": {
            "kind": "note",
            "id": "continuation-after-a-passed-finish-by",
            "summary": "written by the continuation's turn after the second boot"
        }
    });
    let mut first_answered = false;
    if recovered {
        scene
            .model
            .answer_scripted_call("workgraph_add_evidence", &evidence);
        gateway.say(format!(
            "the continuation's turn is answered with its one tool call: workgraph_add_evidence \
             {evidence}"
        ));
        first_answered = gateway.eventually(WAKE_WAIT, || {
            tool_result(&scene.model.requests(), before_first).is_some()
        });
    }
    let after_first = scene.print_requests("boot-2", requests_at_kill);
    let first_result = tool_result(&after_first, before_first);
    gateway.say(format!(
        "the turn's next request carries the tool's answer as its newest message within \
         {WAKE_WAIT:?}: {first_answered}; {}",
        first_result.as_ref().map_or_else(
            || "no such request".to_string(),
            |(index, text)| format!("request #{index}, the answer: {}", head(text, 600))
        )
    ));
    let answered_item = first_result
        .as_ref()
        .and_then(|(_, text)| serde_json::from_str::<Value>(text).ok())
        .map_or(Value::Null, |answer| answer["item"].clone());
    let item_tied = gateway.read_item(&goal.item_id, "after the continuation's write");
    gateway.say_claim("claim after the continuation's write", &item_tied);
    let kinds_tied = gateway.say_claim_events().unwrap_or_default();
    let holds_the_evidence = |item: &Value| {
        item["evidence_refs"].as_array().is_some_and(|refs| {
            refs.iter()
                .any(|evidence| evidence["id"] == "continuation-after-a-passed-finish-by")
        })
    };
    let answer_tied = !item_before["claim"].is_null()
        && answered_item["id"] == goal.item_id.as_str()
        && answered_item["claim"] == item_before["claim"]
        && answered_item["finish_by"] == item_before["finish_by"]
        && holds_the_evidence(&answered_item)
        && answered_item["revision"].as_u64()
            == item_after["revision"].as_u64().map(|revision| revision + 1);
    let store_tied = !item_before["claim"].is_null()
        && item_tied["claim"] == item_before["claim"]
        && item_tied["finish_by"] == item_before["finish_by"]
        && item_tied["status"] == item_before["status"]
        && holds_the_evidence(&item_tied)
        && item_tied["revision"] == answered_item["revision"];
    let ledger_tied = count(&kinds_tied, "claimed") == 1
        && count(&kinds_tied, "released") == 0
        && count(&kinds_tied, "evidence_added") == 1;
    gateway.say(format!(
        "THE WRITE AFTER THE PASSED FINISH-BY, the tool's own answer: item {} (the goal's item: \
         {}); its claim equals the one read before the kill: {}; its finish_by={} (the one read \
         before the kill: {}); revision before the call={} in the answer={}; holds the evidence: \
         {}",
        answered_item["id"],
        answered_item["id"] == goal.item_id.as_str(),
        !item_before["claim"].is_null() && answered_item["claim"] == item_before["claim"],
        answered_item["finish_by"],
        answered_item["finish_by"] == item_before["finish_by"],
        item_after["revision"],
        answered_item["revision"],
        holds_the_evidence(&answered_item)
    ));
    gateway.say(format!(
        "THE WRITE AFTER THE PASSED FINISH-BY, the store: claim the same: {}; finish_by={} the \
         same: {}; status={} the same: {}; holds the evidence: {}; ledger claimed={} released={} \
         evidence_added={}",
        !item_before["claim"].is_null() && item_tied["claim"] == item_before["claim"],
        item_tied["finish_by"],
        item_tied["finish_by"] == item_before["finish_by"],
        item_tied["status"],
        item_tied["status"] == item_before["status"],
        holds_the_evidence(&item_tied),
        count(&kinds_tied, "claimed"),
        count(&kinds_tied, "released"),
        count(&kinds_tied, "evidence_added")
    ));
    say(
        row,
        format!(
            "READING (f) the continuation's write landed on the original item under the claim \
             the restart kept, the finish-by and the status unchanged by it, with no release \
             and no second claim in the ledger: {}",
            verdict(first_answered && answer_tied && store_tied && ledger_tied)
        ),
    );

    // The turn ends after that one write; its own write starts no further
    // turn.
    gateway.settle(SETTLE);
    let after_write = scene.print_requests("boot-2", requests_at_kill);
    let starts_after_write = notice_starts(&after_write, requests_at_kill);
    gateway.say(format!(
        "requests after the second boot that start from a notice, counted after the \
         continuation's write and the end of its turn: {} (indexes {starts_after_write:?})",
        starts_after_write.len()
    ));
    gateway.print_stderr("after the continuation's write");
    gateway.shutdown_best_effort();
    drop(gateway);

    // The row's assertions.
    assert!(
        finish_by_same,
        "(e) the item's finish-by must read after the second boot as it read before the kill: \
         before {}, after {}",
        item_before["finish_by"], item_after["finish_by"]
    );
    assert!(
        finish_by_passed,
        "scene: the finish-by must have passed when the second boot was read: {}",
        item_after["finish_by"]
    );
    assert!(
        status_same,
        "(e) a finish-by that passed while no process ran must not change the item's status: \
         before {}, after {}",
        item_before["status"], item_after["status"]
    );
    assert!(
        claim_same && claim_valid && no_release_at_restart,
        "(e) the claim must be the one read before the kill, its lease live, with no release \
         and no second claim: the same {claim_same}, live {claim_valid}, ledger \
         {kinds_after_restart:?}; before the kill {}, after the second boot {}",
        item_before["claim"],
        item_after["claim"]
    );
    assert!(
        binding_same && session_same,
        "(e) the binding and the session must be the ones read before the kill: binding \
         {binding_same}, session {session_same}"
    );
    assert!(
        recovered,
        "(e) a finish-by that passed while no process ran must not keep the waiting \
         continuation from its turn: no turn started from a notice after the second boot"
    );
    assert_eq!(
        recovered_starts.len(),
        1,
        "(e) after the second boot, with no write and no prompt, exactly one turn must start \
         from the notice"
    );
    assert!(
        one_continuation && one_continuation_stored,
        "(e) that turn must run under the item as revised, and the store must hold exactly one \
         open input that carries a notice while it waits: {open_notices_at_hold:?}"
    );
    assert!(
        first_answered,
        "(f) the continuation's turn must make its tool call and read the tool's answer"
    );
    assert!(
        answer_tied && store_tied && ledger_tied,
        "(f) the continuation's write must land on the original item under the claim the \
         restart kept, the finish-by and the status unchanged, with no release and no second \
         claim: the tool's answer {answer_tied}, the store {store_tied}, the ledger \
         {ledger_tied} ({kinds_tied:?}); finish-by before the kill {}, in the answer {}, in the \
         store {}",
        item_before["finish_by"],
        answered_item["finish_by"],
        item_tied["finish_by"]
    );
    assert_eq!(
        starts_after_write.len(),
        1,
        "(e) through the end of the continuation's turn and its own write, still exactly one \
         turn must have started from the notice after the second boot"
    );
}

// ---------------------------------------------------------------------------
// Rows 3 and 4: the launch key absent, and false
// ---------------------------------------------------------------------------

/// The control by itself: a goal the host creates for a seated member starts
/// no turn, and a later prompt's request is the first the model sees.
fn a_host_goal_starts_no_turn(row: &'static str, switch: Switch) {
    say(
        row,
        format!("gateway binary: {}", gateway_binary().display()),
    );
    say_scene(row);
    let off = Scene::new(row, "off");
    let mut gateway = off.boot("off", switch);
    let pursuit_lines = gateway.pursuit_lines();
    let status_before = gateway.read_status("before the host's write");
    let requests_before = off.model.seen();
    gateway.say(format!(
        "before the host's write: model requests seen: {requests_before}"
    ));
    read_store(row, "off", &off.state, "before the host's write");
    let goal = gateway.create_goal(ORIGINAL);
    gateway.settle(CONTROL_QUIET);
    let requests_after_goal = off.model.seen();
    gateway.say(format!(
        "after the host's write and {CONTROL_QUIET:?}: model requests seen: {requests_after_goal}"
    ));
    gateway.read_item(&goal.item_id, "after the quiet wait");
    let bindings = gateway.read_bindings("after the quiet wait");
    read_store(row, "off", &off.state, "after the quiet wait");
    gateway.print_stderr("after the quiet wait");
    let turn = gateway.turn(PROBE_PROMPT);
    let requests = off.print_requests("off", 0);
    gateway.read_status("after the prompt");
    gateway.shutdown_best_effort();
    drop(gateway);

    // A launch that was refused never reaches this line (the boot asserts
    // that init was accepted), so what follows reads a serving gateway.
    let serving = status_before["state"] == json!("active") && bindings.len() == 1;
    let control = serving
        && requests_before == 0
        && requests_after_goal == 0
        && turn == json!("completed")
        && requests
            .first()
            .is_some_and(|request| last_message(request).contains(PROBE_PROMPT))
        && notice_starts(&requests, 0).is_empty();
    say(
        row,
        format!(
            "READING (0) the launch was accepted and the gateway serves (init answered without \
             an error, the identity is seated, the goal's create was answered with its \
             binding): {}",
            verdict(serving)
        ),
    );
    say(
        row,
        format!(
            "READING (a) the control with the launch key {} (the committed goal starts no turn; \
             a later prompt's request is the model's first; no turn starts from a notice): {}",
            switch.label(),
            verdict(control)
        ),
    );
    say(
        row,
        format!(
            "pursuit lines on the gateway's stderr, printed only: {}",
            pursuit_lines.len()
        ),
    );

    assert_eq!(
        status_before["state"],
        json!("active"),
        "the identity must be seated before the write: {status_before}"
    );
    assert_eq!(requests_before, 0, "no request before the write");
    assert_eq!(
        requests_after_goal,
        0,
        "with the launch key {} the committed goal must start no turn",
        switch.label()
    );
    assert_eq!(
        bindings.len(),
        1,
        "the goal's binding exists and is the store's only one: {bindings:?}"
    );
    assert_eq!(
        turn,
        json!("completed"),
        "the later prompt's turn must complete"
    );
    assert!(
        requests
            .first()
            .is_some_and(|request| last_message(request).contains(PROBE_PROMPT)),
        "the later prompt's request must be the first the model sees"
    );
    assert!(
        notice_starts(&requests, 0).is_empty(),
        "no turn may start from an attention notice"
    );
}

/// Row 3. The launch key absent: the gateway as it is launched today. This
/// row states nothing the key's own code decides, so it reads the same
/// against a gateway binary built before the key existed (named with
/// `WORKGRAPH_PURSUIT_ROWS_GATEWAY_BIN`).
#[test]
fn a_host_goal_starts_no_turn_with_the_launch_key_absent() {
    a_host_goal_starts_no_turn("row3", Switch::Absent);
}

/// Row 4. The launch key stated false: the same as absent.
#[test]
fn a_host_goal_starts_no_turn_with_the_launch_key_false() {
    a_host_goal_starts_no_turn("row4", Switch::Off);
}

// ---------------------------------------------------------------------------
// Row 5: launches that are refused
// ---------------------------------------------------------------------------

/// Row 5. The pursuit line's launch key is gone: the host's switch is the
/// one opt-in. A launch that names `runtime_options.workgraph_pursuit`,
/// true or false, is refused at init as naming a field this gateway does
/// not know, before it has made its state directory. A launch with the
/// WorkGraph off still starts, with the host's switch on as with it absent:
/// it has no WorkGraph, so it has no pursuit and no ledger.
#[test]
fn a_launch_that_names_the_removed_launch_key_is_refused() {
    let row = "row5";
    say(
        row,
        format!("gateway binary: {}", gateway_binary().display()),
    );
    let mut answers = Vec::new();
    // Whether the launch's state directory existed after each answer.
    let mut gateway_state_made = Vec::new();
    for (label, switch, extra) in [
        (
            "removed-key-true",
            Switch::Absent,
            json!({ REMOVED_LAUNCH_KEY: true }),
        ),
        (
            "removed-key-false",
            Switch::On,
            json!({ REMOVED_LAUNCH_KEY: false }),
        ),
        (
            "workgraph-off-switch-absent",
            Switch::Absent,
            json!({ "workgraph": false }),
        ),
        (
            "workgraph-off-switch-on",
            Switch::On,
            json!({ "workgraph": false }),
        ),
    ] {
        let scene = Scene::new(row, label);
        let mut gateway = Gateway::start(row, label, scene.scratch.path());
        let mut params = scene.init_params(switch);
        for (key, value) in extra.as_object().expect("extra options") {
            params["runtime_options"][key] = value.clone();
        }
        gateway.say(format!(
            "init with the host switch {} and runtime_options {}",
            switch.label(),
            head(&extra.to_string(), 120)
        ));
        let response = gateway.request("meta/init", params, INIT_TIMEOUT);
        let error = response
            .get("error")
            .map(|error| error["message"].as_str().unwrap_or_default().to_string());
        gateway.say(format!(
            "init answered: {}",
            error.as_ref().map_or_else(
                || "no error".to_string(),
                |error| format!("error {:?}", head(error, 240))
            )
        ));
        gateway.print_stderr("after init");
        if error.is_none() {
            gateway.shutdown_best_effort();
        }
        drop(gateway);
        gateway_state_made.push((label, scene.state.exists()));
        answers.push((label, error));
    }

    let names_the_removed_key = |answer: &Option<String>| {
        answer.as_ref().is_some_and(|error| {
            error.contains("unsupported runtime_options fields")
                && error.contains(REMOVED_LAUNCH_KEY)
        })
    };
    let refused_true = names_the_removed_key(&answers[0].1);
    let refused_false = names_the_removed_key(&answers[1].1);
    let refused_before_state = !gateway_state_made[0].1 && !gateway_state_made[1].1;
    let starts_with_workgraph_off = answers[2].1.is_none() && answers[3].1.is_none();
    say(
        row,
        format!(
            "READING (a) a launch that names the removed launch key true is refused at init, \
             by name: {}",
            verdict(refused_true)
        ),
    );
    say(
        row,
        format!(
            "READING (b) a launch that names it false, on a host whose switch is on, is \
             refused the same way: {}",
            verdict(refused_false)
        ),
    );
    say(
        row,
        format!(
            "READING (c) both refusals come before the launch made its state directory (the \
             directory existed after each answer: {gateway_state_made:?}): {}",
            verdict(refused_before_state)
        ),
    );
    say(
        row,
        format!(
            "READING (d) the WorkGraph off still starts, with the host's switch absent and \
             with it on: {}",
            verdict(starts_with_workgraph_off)
        ),
    );
    assert!(
        refused_true,
        "a launch that names the removed launch key must be refused as naming an unknown \
         field: {:?}",
        answers[0].1
    );
    assert!(
        refused_false,
        "the removed launch key must be refused whatever its value and whatever the host's \
         switch says: {:?}",
        answers[1].1
    );
    assert!(
        refused_before_state,
        "the refusal must come before the launch made its state directory: \
         {gateway_state_made:?}"
    );
    assert!(
        starts_with_workgraph_off,
        "the WorkGraph off must still start, whatever the host's switch says: {:?}, {:?}",
        answers[2].1, answers[3].1
    );
}

// ---------------------------------------------------------------------------
// Row 6: a member's write wakes another bound member
// ---------------------------------------------------------------------------

/// Row 6. A member's write through its own WorkGraph tools is told to the
/// launch's pursuit: the colleague, which no goal is bound to, revises the
/// item of the pursuer's goal in a prompted turn, and the pursuer takes one
/// turn from the notice under the item as the colleague left it.
#[test]
fn a_members_tool_write_wakes_another_bound_member() {
    let row = "row6";
    say(
        row,
        format!("gateway binary: {}", gateway_binary().display()),
    );
    say_scene(row);
    let scene = Scene::new(row, "on");
    let mut gateway = scene.boot("on", Switch::On);
    let colleague_before = gateway.read_status_of(COLLEAGUE, "before any write");

    // Setup: the goal bound to the pursuer, and its own wake turn.
    let goal = gateway.create_goal(ORIGINAL);
    let goal_woke = gateway.eventually(WAKE_WAIT, || {
        !notice_starts(&scene.model.requests(), 0).is_empty()
    });
    gateway.settle(SETTLE);
    let setup_requests = scene.print_requests("on", 0);
    let item_before = gateway.read_item(&goal.item_id, "before the colleague's write");
    let from = setup_requests.len();

    // The colleague's prompted turn makes one call of its own
    // `workgraph_update` on the pursuer's item.
    scene.model.script_calls_on_turn_carrying(WRITER_PROMPT, 1);
    let ticket = gateway.send_tracked_as(COLLEAGUE, WRITER_PROMPT);
    let colleague_asked = gateway.eventually(WAKE_WAIT, || scene.model.seen() > from);
    scene.model.answer_scripted_call(
        "workgraph_update",
        &json!({
            "id": goal.item_id,
            "expected_revision": item_before["revision"],
            "description": LATER,
        }),
    );
    let waited = gateway.request(
        "meta/wait_for_turn",
        json!({ "identity": COLLEAGUE, "ticket": ticket, "timeout_ms": 90_000 }),
        Duration::from_mins(2),
    );
    gateway.say(format!(
        "the colleague's turn: wait ended with {}",
        head(&waited.to_string(), 200)
    ));
    let woke = gateway.eventually(WAKE_WAIT, || {
        !notice_starts(&scene.model.requests(), from).is_empty()
    });
    gateway.settle(SETTLE);
    let requests = scene.print_requests("on", from);
    let call_result = tool_result(&requests, from);
    gateway.say(format!(
        "the colleague's call: result {}",
        call_result.as_ref().map_or_else(
            || "NOT SEEN".to_string(),
            |(index, text)| format!("in request #{index}: {:?}", head(text, 300))
        )
    ));
    let item_after = gateway.read_item(&goal.item_id, "after the colleague's write");
    gateway.read_bindings("after the colleague's write");
    read_store(row, "on", &scene.state, "after the colleague's write");
    gateway.print_stderr("after the colleague's write");
    gateway.shutdown_best_effort();
    drop(gateway);

    let wakes = notice_starts(&requests, from);
    let admitted = item_after["revision"].as_u64()
        == item_before["revision"]
            .as_u64()
            .map(|revision| revision + 1)
        && item_after["description"] == json!(LATER);
    let woke_the_pursuer = wakes.len() == 1
        && wakes
            .first()
            .is_some_and(|index| last_message(&requests[*index]).contains(LATER));
    say(
        row,
        format!(
            "READING (a) the colleague's own tool call revised the pursuer's item (revision {} \
             -> {}, description as written): {}",
            item_before["revision"],
            item_after["revision"],
            verdict(admitted)
        ),
    );
    say(
        row,
        format!(
            "READING (b) that write started exactly one turn from a notice under the item as \
             the colleague left it (turns from a notice after the write: {}): {}",
            wakes.len(),
            verdict(woke_the_pursuer)
        ),
    );

    assert_eq!(
        colleague_before["state"],
        json!("active"),
        "scene: the colleague must be seated: {colleague_before}"
    );
    assert!(
        goal_woke,
        "scene: the goal's own wake turn never reached the model"
    );
    assert_eq!(
        notice_starts(&setup_requests, 0).len(),
        1,
        "scene: the goal's creation starts exactly one turn before the colleague writes"
    );
    assert!(
        colleague_asked,
        "scene: the colleague's prompted turn never reached the model"
    );
    assert!(
        admitted,
        "the colleague's write must be admitted: item before {item_before}, after {item_after}, \
         call result {call_result:?}"
    );
    assert!(
        woke,
        "a member's committed write must start a turn of the member the item's goal is bound to"
    );
    assert_eq!(
        wakes.len(),
        1,
        "the colleague's one write must start exactly one turn from a notice"
    );
    assert!(
        last_message(&requests[wakes[0]]).contains(LATER),
        "the pursuer's turn must start under the item as the colleague left it: {}",
        digest(wakes[0], &requests[wakes[0]])
    );
}

// ---------------------------------------------------------------------------
// Row 7: a bound member's own write starts no turn of its own
// ---------------------------------------------------------------------------

/// Row 7. The pursuer's wake turn revises its own item through its own
/// WorkGraph tools. That write starts no turn; one more revision by the host
/// then starts exactly one, so the pursuit was still attached. Before the
/// revision the same turn calls `workgraph_claim` on the item: a member that
/// pursues an item has no claim tool under its binding, so the call is
/// answered `access_denied` and writes nothing.
#[test]
fn a_bound_members_own_tool_write_starts_no_turn_of_its_own() {
    let row = "row7";
    say(
        row,
        format!("gateway binary: {}", gateway_binary().display()),
    );
    say_scene(row);
    let scene = Scene::new(row, "on");
    // The goal's wake turn waits at the model and makes two calls: a claim,
    // which the pursuer has no tool for, and then the revision.
    scene.model.script_calls_on_turn_carrying(ORIGINAL, 2);
    let mut gateway = scene.boot("on", Switch::On);
    let goal = gateway.create_goal(ORIGINAL);
    let goal_woke = gateway.eventually(WAKE_WAIT, || scene.model.seen() > 0);
    let item_before = gateway.read_item(&goal.item_id, "while the wake turn waits at the model");
    // A member that pursues an item has no claim tool under its binding:
    // its own claim call is answered as denied and writes nothing.
    scene.model.answer_scripted_call(
        "workgraph_claim",
        &json!({
            "id": goal.item_id,
            "expected_revision": item_before["revision"],
            "owner": { "key": goal.owner_key },
            "lease_seconds": 3600,
        }),
    );
    let claim_answered = gateway.eventually(WAKE_WAIT, || {
        tool_result(&scene.model.requests(), 0).is_some()
    });
    let claim_result = tool_result(&scene.model.requests(), 0);
    let item_after_claim = gateway.read_item(&goal.item_id, "after the pursuer's own claim call");
    let after_claim = claim_result.as_ref().map_or(0, |(index, _)| index + 1);
    gateway.say(format!(
        "the pursuer's own claim call: answered {claim_answered}; result {:?}; item revision \
         {} -> {}; claim {}",
        claim_result.as_ref().map(|(_, text)| head(text, 200)),
        item_before["revision"],
        item_after_claim["revision"],
        item_after_claim["claim"],
    ));
    assert!(
        claim_result
            .as_ref()
            .is_some_and(|(_, text)| text.contains("access_denied"))
            && item_after_claim["revision"] == item_before["revision"]
            && item_after_claim["claim"].is_null(),
        "a pursuing member's own claim call is answered access_denied and writes nothing: \
         result {claim_result:?}, item before {item_before}, after {item_after_claim}"
    );
    scene.model.answer_scripted_call(
        "workgraph_update",
        &json!({
            "id": goal.item_id,
            "expected_revision": item_before["revision"],
            "description": REVISED,
        }),
    );
    let wrote = gateway.eventually(WAKE_WAIT, || {
        tool_result(&scene.model.requests(), after_claim).is_some()
    });
    gateway.settle(CONTROL_QUIET);
    let requests = scene.print_requests("on", 0);
    let call_result = tool_result(&requests, after_claim);
    gateway.say(format!(
        "the pursuer's own call: result {}",
        call_result.as_ref().map_or_else(
            || "NOT SEEN".to_string(),
            |(index, text)| format!("in request #{index}: {:?}", head(text, 300))
        )
    ));
    let item_after = gateway.read_item(&goal.item_id, "after the pursuer's own write");
    read_store(row, "on", &scene.state, "after the pursuer's own write");
    gateway.print_stderr("after the pursuer's own write");

    // The tail: the pursuit is still attached.
    let from = requests.len();
    gateway.revise(&goal.item_id, LATER);
    let tail_woke = gateway.eventually(WAKE_WAIT, || {
        !notice_starts(&scene.model.requests(), from).is_empty()
    });
    gateway.settle(SETTLE);
    let tail_requests = scene.print_requests("on", from);
    gateway.print_stderr("after the tail");
    gateway.shutdown_best_effort();
    drop(gateway);

    let own_wakes = notice_starts(&requests, 0);
    let admitted = item_after["revision"].as_u64()
        == item_before["revision"]
            .as_u64()
            .map(|revision| revision + 1)
        && item_after["description"] == json!(REVISED);
    let no_turn_of_its_own = admitted && own_wakes == vec![0];
    let tail_wakes = notice_starts(&tail_requests, from);
    let tail = tail_wakes.len() == 1
        && tail_wakes
            .first()
            .is_some_and(|index| last_message(&tail_requests[*index]).contains(LATER));
    say(
        row,
        format!(
            "READING (a) the pursuer's own tool call revised its item (revision {} -> {}) and \
             started no turn (turns from a notice by then: {:?}): {}",
            item_before["revision"],
            item_after["revision"],
            own_wakes,
            verdict(no_turn_of_its_own)
        ),
    );
    say(
        row,
        format!(
            "READING (b) the tail (one more revision by the host starts exactly one more turn, \
             under that revision): {}",
            verdict(tail)
        ),
    );

    assert!(
        goal_woke,
        "scene: the goal's own wake turn never reached the model"
    );
    assert!(
        wrote,
        "scene: the wake turn's scripted call never came back as a tool result"
    );
    assert!(
        admitted,
        "the pursuer's own write must be admitted: item before {item_before}, after \
         {item_after}, call result {call_result:?}"
    );
    assert_eq!(
        own_wakes,
        vec![0],
        "a pursuing member's own write must start no turn: the goal's wake is the only turn \
         from a notice"
    );
    assert!(
        tail_woke,
        "tail: one more revision by the host must start a turn"
    );
    assert_eq!(
        tail_wakes.len(),
        1,
        "tail: the revision must start exactly one turn"
    );
    assert!(
        last_message(&tail_requests[tail_wakes[0]]).contains(LATER),
        "tail: the turn must start under the host's revision: {}",
        digest(tail_wakes[0], &tail_requests[tail_wakes[0]])
    );
}

// ---------------------------------------------------------------------------
// Row 8: a binding that is not in the pursue mode
// ---------------------------------------------------------------------------

/// Row 8. The launch key covers the bindings in the pursue mode only. With
/// the key true, a goal bound to the pursuer in the observe mode starts no
/// turn, at its creation or at a later revision; in the same launch a goal
/// bound to the colleague in the pursue mode starts exactly one, so the
/// launch's pursuit was composed and the quiet is the mode's.
#[test]
fn a_binding_that_is_not_in_the_pursue_mode_starts_no_turn_with_the_launch_key_true() {
    let row = "row8";
    say(
        row,
        format!("gateway binary: {}", gateway_binary().display()),
    );
    say_scene(row);
    let scene = Scene::new(row, "on");
    let mut gateway = scene.boot("on", Switch::On);
    let status_before = gateway.read_status("before any write");
    let requests_before = scene.model.seen();

    // The observe-mode goal, bound to the pursuer, and one revision of it.
    let observed = gateway.create_goal_as(identity(), ORIGINAL, Some("observe"));
    gateway.settle(CONTROL_QUIET);
    let requests_after_create = scene.model.seen();
    gateway.say(format!(
        "after the observe-mode goal and {CONTROL_QUIET:?}: model requests seen: \
         {requests_after_create}"
    ));
    gateway.revise(&observed.item_id, REVISED);
    gateway.settle(CONTROL_QUIET);
    let requests_after_revision = scene.model.seen();
    gateway.say(format!(
        "after its revision and {CONTROL_QUIET:?}: model requests seen: {requests_after_revision}"
    ));
    let bindings_observed = gateway.read_bindings("after the observe-mode goal's revision");
    read_store(
        row,
        "on",
        &scene.state,
        "after the observe-mode goal's revision",
    );

    // The pursue-mode goal, bound to the colleague, in the same launch.
    let from = scene.model.seen();
    let pursued = gateway.create_goal_as(COLLEAGUE, LATER, Some("pursue"));
    let pursued_woke = gateway.eventually(WAKE_WAIT, || {
        !notice_starts(&scene.model.requests(), from).is_empty()
    });
    gateway.settle(SETTLE);
    let requests = scene.print_requests("on", 0);
    let bindings = gateway.read_bindings("after the pursue-mode goal");
    gateway.print_stderr("after the pursue-mode goal");
    gateway.shutdown_best_effort();
    drop(gateway);

    let mode_of = |binding_id: &str| {
        bindings
            .iter()
            .find(|binding| binding["binding_id"] == json!(binding_id))
            .map(|binding| binding["mode"].clone())
    };
    let serving = status_before["state"] == json!("active")
        && requests_before == 0
        && bindings_observed.len() == 1;
    let unaffected = serving
        && mode_of(&observed.binding_id) == Some(json!("observe"))
        && requests_after_create == 0
        && requests_after_revision == 0
        && !requests.iter().any(|request| {
            starts_from_notice(request)
                && (last_message(request).contains(ORIGINAL)
                    || last_message(request).contains(REVISED))
        });
    let wakes = notice_starts(&requests, 0);
    let pursued_wakes = mode_of(&pursued.binding_id) == Some(json!("pursue"))
        && wakes.len() == 1
        && wakes
            .first()
            .is_some_and(|index| last_message(&requests[*index]).contains(LATER));
    say(
        row,
        format!(
            "READING (0) the launch was accepted and the gateway serves (init answered without \
             an error, the identity is seated, the observe-mode goal's create was answered \
             with its binding): {}",
            verdict(serving)
        ),
    );
    say(
        row,
        format!(
            "READING (a) the binding in the observe mode is unaffected with the key true (no \
             turn at its goal's creation or at its item's revision): {}",
            verdict(unaffected)
        ),
    );
    say(
        row,
        format!(
            "READING (b) in the same launch the binding in the pursue mode is woken (exactly \
             one turn from a notice, under its own goal; turns from a notice: {}): {}",
            wakes.len(),
            verdict(pursued_wakes)
        ),
    );

    assert_eq!(
        status_before["state"],
        json!("active"),
        "the identity must be seated before the write: {status_before}"
    );
    assert_eq!(requests_before, 0, "no request before the first write");
    assert_eq!(
        bindings_observed.len(),
        1,
        "the observe-mode goal's binding exists and is the store's only one by then: \
         {bindings_observed:?}"
    );
    assert_eq!(
        mode_of(&observed.binding_id),
        Some(json!("observe")),
        "scene: the first goal's binding must be stored in the observe mode: {bindings:?}"
    );
    assert_eq!(
        requests_after_create, 0,
        "a goal bound in the observe mode must start no turn at its creation"
    );
    assert_eq!(
        requests_after_revision, 0,
        "a revision of an item bound in the observe mode must start no turn"
    );
    assert_eq!(
        mode_of(&pursued.binding_id),
        Some(json!("pursue")),
        "scene: the second goal's binding must be stored in the pursue mode: {bindings:?}"
    );
    assert!(
        pursued_woke,
        "in the same launch a goal bound in the pursue mode must start a turn"
    );
    assert_eq!(
        wakes.len(),
        1,
        "exactly one turn starts from a notice in this launch: the pursue-mode goal's"
    );
    assert!(
        last_message(&requests[wakes[0]]).contains(LATER),
        "the one turn must start under the pursue-mode goal: {}",
        digest(wakes[0], &requests[wakes[0]])
    );
}

// ---------------------------------------------------------------------------
// Row 9: an accepted launch that wakes nobody
// ---------------------------------------------------------------------------

/// Row 9. A limit, shown: an accepted launch can wake nobody. With the key
/// true, a goal bound in the owner form to a member key that no member of
/// the launch's mob holds is created and its write is weighed: the pursuit
/// finds no member to hand the turn to, the gateway says so on its log, as
/// one warning for the goal, and nothing is kept. A second write is weighed
/// anew, with the same outcome, and is said at debug level.
/// The gateway serves throughout.
#[test]
fn a_goal_bound_to_a_key_no_member_holds_wakes_nobody_and_the_gateway_says_so() {
    let row = "row9";
    say(
        row,
        format!("gateway binary: {}", gateway_binary().display()),
    );
    say_scene(row);
    let scene = Scene::new(row, "on");
    let mut gateway = scene.boot("on", Switch::On);
    let status_before = gateway.read_status("before any write");
    let requests_before = scene.model.seen();

    let absent_key = format!("mob/{MOB_ID}/agent/nobody-holds-this-key");
    let created = gateway.request(
        "meta/workgraph/goal/create",
        json!({
            "title": "watch the queue",
            "description": ORIGINAL,
            "target": { "kind": "owner", "owner_key": { "kind": "agent", "id": absent_key } },
        }),
        RPC_TIMEOUT,
    );
    gateway.say(format!(
        "host write meta/workgraph/goal/create onto the key {absent_key:?}: {}",
        head(&created.to_string(), 400)
    ));
    let item_id = created["result"]["item"]["id"].as_str().map(str::to_string);
    // The pursuit weighs the write on a task of its own and says on the
    // gateway's log that it could ask nobody: the row waits for that line,
    // then keeps the quiet window.
    let warned = stderr_line_counter(&gateway, &[REFUSED_HAND_OVER_LINE, " WARN "]);
    let _ = gateway.eventually(LOG_LINE_WAIT, || warned() >= 1);
    gateway.settle(CONTROL_QUIET);
    let requests_after_create = scene.model.seen();
    let refusals_after_create = gateway.refused_hand_overs();
    let warnings_after_create = gateway.stderr_lines_with_both(REFUSED_HAND_OVER_LINE, " WARN ");
    gateway.say(format!(
        "after the goal and {CONTROL_QUIET:?}: model requests seen: {requests_after_create}; \
         lines on the gateway's log that say nobody could be asked: {refusals_after_create}, \
         of which warnings: {warnings_after_create}"
    ));
    if let Some(item_id) = item_id.as_deref() {
        gateway.revise(item_id, REVISED);
        // The line about the revision: the row waits for it as for the
        // first.
        let refused = stderr_line_counter(&gateway, &[REFUSED_HAND_OVER_LINE]);
        let _ = gateway.eventually(LOG_LINE_WAIT, || refused() > refusals_after_create);
    }
    gateway.settle(CONTROL_QUIET);
    let requests_after_revision = scene.model.seen();
    let refusals_after_revision = gateway.refused_hand_overs();
    let warnings_after_revision = gateway.stderr_lines_with_both(REFUSED_HAND_OVER_LINE, " WARN ");
    gateway.say(format!(
        "after one revision and {CONTROL_QUIET:?}: model requests seen: \
         {requests_after_revision}; lines on the gateway's log that say nobody could be \
         asked: {refusals_after_revision}, of which warnings: {warnings_after_revision}"
    ));
    let bindings = gateway.read_bindings("after the revision");
    read_store(row, "on", &scene.state, "after the revision");
    gateway.print_stderr("after the revision");
    let turn = gateway.turn(PROBE_PROMPT);
    let requests = scene.print_requests("on", 0);
    gateway.shutdown_best_effort();
    drop(gateway);

    let serving = status_before["state"] == json!("active")
        && requests_before == 0
        && created.get("error").is_none()
        && item_id.is_some()
        && bindings.len() == 1;
    let nobody_woken = serving
        && requests_after_create == 0
        && requests_after_revision == 0
        && notice_starts(&requests, 0).is_empty();
    let said_so = warnings_after_create == 1
        && warnings_after_revision == 1
        && refusals_after_revision > refusals_after_create;
    let still_serves = turn == json!("completed")
        && requests
            .first()
            .is_some_and(|request| last_message(request).contains(PROBE_PROMPT));
    say(
        row,
        format!(
            "READING (0) the launch was accepted and the gateway serves (init answered without \
             an error, the identity is seated, the goal's create was answered with its \
             binding): {}",
            verdict(serving)
        ),
    );
    say(
        row,
        format!(
            "READING (a) nobody is woken (no model request after the goal or after its \
             revision; no turn from a notice at all): {}",
            verdict(nobody_woken)
        ),
    );
    say(
        row,
        format!(
            "READING (b) the gateway says so and keeps nothing (one warning for the goal: \
             {warnings_after_create} after the goal, {warnings_after_revision} after the \
             revision; lines that say nobody could be asked: {refusals_after_create} after \
             the goal, more after the revision, weighed anew: {refusals_after_revision}): {}",
            verdict(said_so)
        ),
    );
    say(
        row,
        format!(
            "READING (c) the gateway still serves (a prompt to a seated member completes and \
             its request is the model's first): {}",
            verdict(still_serves)
        ),
    );

    assert_eq!(
        status_before["state"],
        json!("active"),
        "the identity must be seated before the write: {status_before}"
    );
    assert!(
        created.get("error").is_none(),
        "scene: the goal onto a key no member holds must be created: {created}"
    );
    assert_eq!(
        bindings.len(),
        1,
        "the goal's binding exists and is the store's only one: {bindings:?}"
    );
    assert_eq!(
        requests_after_create, 0,
        "a goal bound to a key no member holds must start no turn"
    );
    assert_eq!(
        requests_after_revision, 0,
        "a revision of that goal's item must start no turn"
    );
    assert_eq!(
        (warnings_after_create, warnings_after_revision),
        (1, 1),
        "the gateway must warn once, for the goal, that nobody could be asked for its turn"
    );
    assert!(
        refusals_after_revision > refusals_after_create,
        "the revision must be weighed anew and said again, below a warning: \
         {refusals_after_create} lines before, {refusals_after_revision} after"
    );
    assert_eq!(
        turn,
        json!("completed"),
        "the gateway must still serve a prompt to a seated member"
    );
    assert!(
        requests
            .first()
            .is_some_and(|request| last_message(request).contains(PROBE_PROMPT)),
        "the prompt's request must be the first the model sees"
    );
    assert!(
        notice_starts(&requests, 0).is_empty(),
        "no turn may start from an attention notice"
    );
}

// ---------------------------------------------------------------------------
// Row 11
// ---------------------------------------------------------------------------

/// A member the host makes on the mob under its own id, no identity: the
/// writer of row 11.
const PLAIN_WRITER: &str = "plain-writer";
/// The member row 11's goal is bound to, made the same way.
const PLAIN_WATCHER: &str = "plain-watcher";

/// Row 11. The pursuit holds from the moment the launch's mob exists, also
/// on a second boot. Two members that the host made on the mob under their
/// own ids (no identity) outlive a kill of the gateway process. The writer's
/// prompted turn runs at the kill; on the second boot the mob's own resume
/// takes that turn up again, and its first act is one call of its own
/// `workgraph_update` on the item of the watcher's goal. That write is a
/// committed write to pursued work by a member that does not pursue it, made
/// as early as a write can be made on that launch: the watcher must take one
/// turn from the notice, under the item as the writer left it, and only one.
///
/// What this row is: a pin of the second-boot case from end to end. It is
/// not the row that is red without the opening and the bind of the pursuit:
/// on this rig it passes without them too, because the launch attaches
/// before the turn that the load takes up again reaches its write. It was
/// seen red only with the attach delayed by three seconds, a change that is
/// in no commit. The rows that are red without the opening and the bind are
/// the mob crate's rows for an opened pursuit.
///
/// What this row does not show: a write that is told before the pursuit has
/// its mob waits in the memory of the one process that loads the mob. A
/// notice that waits there when that process is killed is lost with it.
/// Nothing in this row, or in what it pins, recovers a notice across a kill.
#[test]
fn a_recovered_turns_write_at_the_second_boot_wakes_the_other_bound_member() {
    let row = "row11";
    say(
        row,
        format!("gateway binary: {}", gateway_binary().display()),
    );
    say_scene(row);
    let scene = Scene::new(row, "boot-1");
    let mut gateway = scene.boot("boot-1", Switch::On);

    // Setup: two members made on the mob under their own ids, the goal bound
    // to the watcher, and the goal's own wake turn.
    for member in [PLAIN_WRITER, PLAIN_WATCHER] {
        let made = gateway.call(
            "meta/ensure_member",
            json!({ "role": "specialist", "agent_identity": member }),
        );
        gateway.say(format!(
            "host call meta/ensure_member {member}: {}",
            head(&made.to_string(), 200)
        ));
    }
    gateway.settle(Duration::from_secs(3));
    let before_goal = scene.model.seen();
    let created = gateway.call(
        "meta/workgraph/goal/create",
        json!({
            "title": "watch the queue",
            "description": ORIGINAL,
            "target": { "kind": "identity", "identity": PLAIN_WATCHER },
        }),
    );
    let item_id = created["item"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("goal/create returned no item id: {created}"))
        .to_string();
    gateway.say(format!(
        "host write meta/workgraph/goal/create: item={item_id} binding={} mode={} target={}",
        created["attention"]["binding_id"],
        created["attention"]["mode"],
        created["attention"]["target"],
    ));
    let goal_woke = gateway.eventually(WAKE_WAIT, || {
        !notice_starts(&scene.model.requests(), before_goal).is_empty()
    });
    gateway.settle(SETTLE);
    let wakes_before_kill = notice_starts(&scene.model.requests(), before_goal).len();

    // The writer's prompted turn is held at the model: it runs at the kill.
    scene.model.hold_requests_carrying(HELD_PROMPT);
    let before_prompt = scene.model.seen();
    let sent = gateway.call(
        "meta/send_message",
        json!({ "member_id": PLAIN_WRITER, "message": HELD_PROMPT }),
    );
    gateway.say(format!(
        "host call meta/send_message to {PLAIN_WRITER}: {}",
        head(&sent.to_string(), 200)
    ));
    let prompt_held = gateway.eventually(WAKE_WAIT, || {
        scene.model.requests()[before_prompt..]
            .iter()
            .any(|request| last_message(request).contains(HELD_PROMPT))
    });
    gateway.say(format!(
        "the writer's prompt turn reached the model and is held there: {prompt_held}"
    ));

    // Readings before the kill.
    let item_before = gateway.read_item(&item_id, "before the kill");
    let bindings_before = gateway.read_bindings("before the kill");
    read_store(row, "boot-1", &scene.state, "before the kill");
    let requests_at_kill = scene.print_requests("boot-1", 0).len();
    gateway.print_stderr("before the kill");
    let scene_faults = [
        (
            !goal_woke,
            "the goal's own wake turn never reached the model",
        ),
        (
            wakes_before_kill != 1,
            "the goal's creation did not start exactly one turn of the watcher",
        ),
        (
            !prompt_held,
            "the writer's prompt turn never reached the model, so nothing ran at the kill",
        ),
        (
            bindings_before.len() != 1,
            "the store does not hold exactly the watcher's one binding",
        ),
    ]
    .into_iter()
    .filter(|(fault, _)| *fault)
    .map(|(_, text)| text)
    .collect::<Vec<_>>();
    assert!(
        scene_faults.is_empty(),
        "scene: the row's scene did not come about before the kill, so the process was not \
         killed and nothing after it was read: {scene_faults:?}\n{}",
        gateway.stderr_tail()
    );

    // The kill. The writer's turn, when the second boot takes it up again,
    // is answered at once with its one call: the model holds the answer
    // before the gateway is started.
    let exit = gateway.kill();
    gateway.say(format!(
        "stop mode: kill of the gateway process, no shutdown request sent; exit: {exit}"
    ));
    drop(gateway);
    scene.model.release();
    scene.model.script_calls_on_turn_carrying(HELD_PROMPT, 1);
    let write = json!({
        "id": item_id,
        "expected_revision": item_before["revision"],
        "description": LATER,
    });
    scene.model.answer_scripted_call("workgraph_update", &write);
    say(
        row,
        format!(
            "[between] the model holds the writer's one call before the second boot: \
             workgraph_update {write}"
        ),
    );

    // The second boot on the same state directory. The test writes nothing
    // and sends nothing.
    let mut gateway = scene.boot("boot-2", Switch::On);
    let written_at_init = tool_result(&scene.model.requests(), requests_at_kill).is_some();
    gateway.say(format!(
        "when the second launch answered init, the writer's call had already been answered by \
         its tool: {written_at_init} (printed, not asserted)"
    ));
    let wrote = gateway.eventually(RECOVERY_WAIT, || {
        tool_result(&scene.model.requests(), requests_at_kill).is_some()
    });
    let woke = gateway.eventually(WAKE_WAIT, || {
        !notice_starts(&scene.model.requests(), requests_at_kill).is_empty()
    });
    gateway.settle(SETTLE);
    let requests = scene.print_requests("boot-2", requests_at_kill);
    let call_result = tool_result(&requests, requests_at_kill);
    gateway.say(format!(
        "the writer's call: result {}",
        call_result.as_ref().map_or_else(
            || "NOT SEEN".to_string(),
            |(index, text)| format!("in request #{index}: {:?}", head(text, 300))
        )
    ));
    let item_after = gateway.read_item(&item_id, "after the second boot");
    gateway.read_bindings("after the second boot");
    read_store(row, "boot-2", &scene.state, "after the second boot");
    gateway.print_stderr("after the second boot");
    let pursuit_lines = gateway.pursuit_lines();
    let refused = gateway.refused_hand_overs();
    gateway.shutdown_best_effort();
    drop(gateway);

    let wakes = notice_starts(&requests, requests_at_kill);
    let admitted = item_after["revision"].as_u64()
        == item_before["revision"]
            .as_u64()
            .map(|revision| revision + 1)
        && item_after["description"] == json!(LATER);
    say(
        row,
        format!(
            "READING (g) the writer's recovered turn revised the watcher's item (revision {} -> \
             {}, description as written): {}; pursuit lines on the second gateway's stderr: {}; \
             refused hand-overs logged: {refused}",
            item_before["revision"],
            item_after["revision"],
            verdict(wrote && admitted),
            pursuit_lines.len()
        ),
    );
    say(
        row,
        format!(
            "READING (h) that write started exactly one turn of the watcher from a notice, \
             under the item as the writer left it (turns from a notice after the second boot: \
             {}): {}",
            wakes.len(),
            verdict(
                wakes.len() == 1
                    && wakes
                        .first()
                        .is_some_and(|index| last_message(&requests[*index]).contains(LATER))
            )
        ),
    );

    assert!(
        wrote && admitted,
        "scene: the writer's recovered turn must make its one write: item before {item_before}, \
         after {item_after}, call result {call_result:?}"
    );
    assert!(
        woke,
        "(h) a committed write that the mob's own resume let a recovered turn make must start \
         a turn of the member the item's goal is bound to: no turn started from a notice after \
         the second boot (the write was told before the launch's pursuit was listening, and \
         nothing kept it); the write was answered before init returned: {written_at_init}"
    );
    assert_eq!(
        wakes.len(),
        1,
        "(h) the writer's one write must start exactly one turn from a notice, also when it \
         was told before the pursuit had its mob"
    );
    assert!(
        last_message(&requests[wakes[0]]).contains(LATER),
        "(h) the watcher's turn must start under the item as the writer left it: {}",
        digest(wakes[0], &requests[wakes[0]])
    );
}

// ---------------------------------------------------------------------------
// Row 12
// ---------------------------------------------------------------------------

/// What the gateway's log line holds when it has attached a pursuit to the
/// launch's mob.
const PURSUIT_ATTACHED_LINE: &str = "workgraph pursuit: attached to the launch's mob";

/// Every row of one table of a SQLite file under the state directory, each
/// row as the bytes of its columns in order, the rows sorted; or why the
/// table could not be read. Opened read only.
fn table_rows(state: &Path, file: &str, table: &str) -> Result<Vec<Vec<u8>>, String> {
    let path =
        find_file(state, file, 3).ok_or_else(|| format!("no {file} under the state directory"))?;
    let connection =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|error| format!("open {}: {error}", path.display()))?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(|error| format!("busy timeout: {error}"))?;
    let mut statement = connection
        .prepare(&format!("SELECT * FROM {table}"))
        .map_err(|error| format!("prepare the read of {table}: {error}"))?;
    let columns = statement.column_count();
    let mut rows = statement
        .query_map([], |row| {
            let mut bytes = Vec::new();
            for column in 0..columns {
                let (tag, value): (u8, Vec<u8>) = match row.get_ref(column)? {
                    rusqlite::types::ValueRef::Null => (0, Vec::new()),
                    rusqlite::types::ValueRef::Integer(value) => (1, value.to_le_bytes().to_vec()),
                    rusqlite::types::ValueRef::Real(value) => (2, value.to_le_bytes().to_vec()),
                    rusqlite::types::ValueRef::Text(text) => (3, text.to_vec()),
                    rusqlite::types::ValueRef::Blob(blob) => (4, blob.to_vec()),
                };
                bytes.push(tag);
                bytes.extend_from_slice(
                    &u64::try_from(value.len()).unwrap_or(u64::MAX).to_le_bytes(),
                );
                bytes.extend_from_slice(&value);
            }
            Ok(bytes)
        })
        .map_err(|error| format!("read {table}: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("read a row of {table}: {error}"))?;
    rows.sort();
    Ok(rows)
}

/// One line for a table read: its row count and the bytes its rows hold.
fn say_table(row: &str, when: &str, table: &str, rows: &Result<Vec<Vec<u8>>, String>) {
    say(
        row,
        match rows {
            Ok(rows) => format!(
                "{when}: {table}: {} rows, {} bytes",
                rows.len(),
                rows.iter().map(Vec::len).sum::<usize>()
            ),
            Err(error) => format!("{when}: {table}: NOT READ: {error}"),
        },
    );
}

/// Row 12. A candidate launch composes no pursuit, whatever the launch key
/// says: it speaks for no composition and acts nowhere. A launch that does
/// speak for its composition, with the key true, binds a goal to the
/// identity and the goal starts its turn; that launch ends in order. A
/// candidate launch on the same state directory then states the key true.
/// It is accepted and serves; it attaches no pursuit; a write through its
/// own surface is refused; no turn starts; and the stored attention
/// bindings read byte for byte as before it, with no new stored input.
///
/// A candidate launch refuses the writes that would show a pursuit at work,
/// so the one thing an attached pursuit leaves outside the process is the
/// gateway's own line about it. This row reads that line; it is the only
/// row that asserts on one.
#[test]
fn a_candidate_launch_that_states_the_launch_key_attaches_no_pursuit_and_writes_nothing() {
    let row = "row12";
    say(
        row,
        format!("gateway binary: {}", gateway_binary().display()),
    );
    say_scene(row);
    let scene = Scene::new(row, "boot-1");

    // The stored state, made by a launch that speaks for its composition
    // with the key true: a goal bound to the identity, and its wake turn.
    let mut gateway = scene.boot("boot-1", Switch::On);
    let goal = gateway.create_goal(ORIGINAL);
    let goal_woke = gateway.eventually(WAKE_WAIT, || {
        !notice_starts(&scene.model.requests(), 0).is_empty()
    });
    gateway.settle(SETTLE);
    let first_attached = gateway.pursuit_attach_lines();
    let first_wakes = notice_starts(&scene.model.requests(), 0).len();
    gateway.read_bindings("before the candidate launch");
    gateway.print_stderr("before the candidate launch");
    gateway.say(format!(
        "the launch that speaks for its composition: pursuit attach lines {first_attached}, \
         turns from a notice {first_wakes}"
    ));
    gateway.shutdown_best_effort();
    drop(gateway);

    // Readings with no process running.
    let requests_before = scene.print_requests("between", 0).len();
    let bindings_before = table_rows(&scene.state, "workgraph.sqlite3", "workgraph_attention");
    let items_before = table_rows(&scene.state, "workgraph.sqlite3", "workgraph_items");
    let inputs_before = table_rows(&scene.state, "runtime.sqlite", "runtime_input_states");
    say_table(
        row,
        "before the candidate launch",
        "workgraph_attention",
        &bindings_before,
    );
    say_table(
        row,
        "before the candidate launch",
        "workgraph_items",
        &items_before,
    );
    say_table(
        row,
        "before the candidate launch",
        "runtime_input_states",
        &inputs_before,
    );
    let scene_faults = [
        (
            !goal_woke || first_wakes != 1,
            "the goal did not start exactly one turn on the launch that speaks for its composition",
        ),
        // The control of assertion (i), asserted here: the count that must
        // be 0 on the candidate launch is 1 on this launch. If the gateway's
        // line changes its words, the row is red at this fault and not green
        // at (i).
        (
            first_attached != 1,
            "the launch that speaks for its composition did not say once that it attached a pursuit",
        ),
        (
            !bindings_before.as_ref().is_ok_and(|rows| rows.len() == 1),
            "the store does not hold exactly the goal's one attention binding row",
        ),
        (
            inputs_before.is_err(),
            "the runtime store's input rows could not be read",
        ),
    ]
    .into_iter()
    .filter(|(fault, _)| *fault)
    .map(|(_, text)| text)
    .collect::<Vec<_>>();
    assert!(
        scene_faults.is_empty(),
        "scene: the stored state the candidate launch is read against did not come about: \
         {scene_faults:?}"
    );

    // The candidate launch on the same state directory, the key true.
    let mut gateway = scene.boot_as("candidate", Switch::On, true);
    let attached = gateway.pursuit_attach_lines();
    let item = gateway.read_item(&goal.item_id, "on the candidate launch");
    let answer = gateway.request(
        "meta/workgraph/update",
        json!({
            "id": goal.item_id,
            "expected_revision": item["revision"],
            "description": LATER,
        }),
        RPC_TIMEOUT,
    );
    gateway.say(format!(
        "host write meta/workgraph/update on the candidate launch answered: {}",
        head(&answer.to_string(), 400)
    ));
    gateway.settle(CONTROL_QUIET);
    let requests_after = scene.print_requests("candidate", requests_before).len();
    let item_after = gateway.read_item(&goal.item_id, "on the candidate launch, after the write");
    gateway.read_bindings("on the candidate launch, after the write");
    gateway.print_stderr("on the candidate launch");
    let pursuit_lines = gateway.pursuit_lines();
    let refused_hand_overs = gateway.refused_hand_overs();
    gateway.shutdown_best_effort();
    drop(gateway);

    // Readings with no process running, again.
    let bindings_after = table_rows(&scene.state, "workgraph.sqlite3", "workgraph_attention");
    let items_after = table_rows(&scene.state, "workgraph.sqlite3", "workgraph_items");
    let inputs_after = table_rows(&scene.state, "runtime.sqlite", "runtime_input_states");
    say_table(
        row,
        "after the candidate launch",
        "workgraph_attention",
        &bindings_after,
    );
    say_table(
        row,
        "after the candidate launch",
        "workgraph_items",
        &items_after,
    );
    say_table(
        row,
        "after the candidate launch",
        "runtime_input_states",
        &inputs_after,
    );
    let write_refused = answer.get("error").is_some()
        && item_after["revision"] == item["revision"]
        && item_after["description"] == item["description"];
    let bindings_unchanged = bindings_before.is_ok() && bindings_before == bindings_after;
    let no_new_input = inputs_before
        .as_ref()
        .ok()
        .zip(inputs_after.as_ref().ok())
        .is_some_and(|(before, after)| before.len() == after.len());
    say(
        row,
        format!(
            "READING (i) the candidate launch attached no pursuit (attach lines on its stderr: \
             {attached}; all pursuit lines: {}; refused hand-overs logged: {refused_hand_overs}): \
             {}",
            pursuit_lines.len(),
            verdict(attached == 0)
        ),
    );
    for line in &pursuit_lines {
        say(row, format!("candidate stderr: {}", head(line, 300)));
    }
    say(
        row,
        format!(
            "READING (j) no turn started on the candidate launch (model requests before \
             {requests_before}, after {requests_after}) and its surface refused the write: {}",
            verdict(requests_after == requests_before && write_refused)
        ),
    );
    say(
        row,
        format!(
            "READING (k) the attention binding rows read byte for byte as before the candidate \
             launch: {}; no new stored input: {}; the item rows are unchanged: {} (the item rows \
             are printed, not asserted)",
            verdict(bindings_unchanged),
            verdict(no_new_input),
            items_before.is_ok() && items_before == items_after
        ),
    );

    assert_eq!(
        attached, 0,
        "(i) a candidate launch must compose and attach no pursuit, whatever the launch key \
         says: its stderr says it attached one"
    );
    assert_eq!(
        requests_after, requests_before,
        "(j) no turn may start on a candidate launch"
    );
    assert!(
        write_refused,
        "(j) the candidate launch's own surface must refuse the write and leave the item as \
         it was: answer {answer}, item before {item}, after {item_after}"
    );
    assert!(
        bindings_unchanged,
        "(k) the attention binding rows must read byte for byte as before the candidate launch"
    );
    assert!(
        no_new_input,
        "(k) a candidate launch must store no new input: before {:?} rows, after {:?} rows",
        inputs_before.as_ref().map(Vec::len),
        inputs_after.as_ref().map(Vec::len)
    );
}

// ---------------------------------------------------------------------------
// Row 13
// ---------------------------------------------------------------------------

/// The runtime store's write lock, taken by this test on a connection of its
/// own and held until the gateway process is dead.
///
/// The gateway stores an admitted input in one transaction on this file, and
/// that transaction starts by taking the same lock. While this value lives
/// no input can be stored, whenever the gateway tries. The connection writes
/// nothing: it begins, reads and rolls back, and its close leaves the
/// write-ahead log as the gateway left it.
struct RuntimeStoreHold {
    connection: rusqlite::Connection,
    path: PathBuf,
}

impl RuntimeStoreHold {
    fn open(path: &Path) -> Result<rusqlite::Connection, String> {
        let connection = rusqlite::Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )
        .map_err(|error| format!("open {} for the lock: {error}", path.display()))?;
        connection
            .set_db_config(
                rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
                true,
            )
            .map_err(|error| format!("keep the close from checkpointing: {error}"))?;
        Ok(connection)
    }

    /// Take the lock, waiting for a write of the gateway that is under way.
    fn take(state: &Path) -> Result<Self, String> {
        Self::take_on(state, "runtime.sqlite")
    }

    /// Take the write lock of the SQLite file `file` under the state
    /// directory: the runtime store's, or the WorkGraph store's.
    fn take_on(state: &Path, file: &str) -> Result<Self, String> {
        let path = find_file(state, file, 3)
            .ok_or_else(|| format!("no {file} under the state directory"))?;
        let connection = Self::open(&path)?;
        connection
            .busy_timeout(Duration::from_secs(30))
            .map_err(|error| format!("busy timeout: {error}"))?;
        connection
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|error| format!("BEGIN IMMEDIATE on {}: {error}", path.display()))?;
        Ok(Self { connection, path })
    }

    /// The store's input rows, read on the connection that holds the lock.
    fn inputs(&self) -> Result<Vec<StoredInput>, String> {
        inputs_on(&self.connection).map(|(inputs, _)| inputs)
    }

    fn journal_mode(&self) -> String {
        self.connection
            .query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
            .unwrap_or_else(|error| format!("NOT READ: {error}"))
    }

    /// Whether another writer is refused the lock at once: the hold is in
    /// force for every connection but this one.
    fn refuses_a_second_writer(&self) -> Result<bool, String> {
        let contender = Self::open(&self.path)?;
        contender
            .busy_timeout(Duration::ZERO)
            .map_err(|error| format!("busy timeout of the second writer: {error}"))?;
        match contender.execute_batch("BEGIN IMMEDIATE") {
            Ok(()) => {
                let _ = contender.execute_batch("ROLLBACK");
                Ok(false)
            }
            Err(rusqlite::Error::SqliteFailure(failure, _))
                if failure.code == rusqlite::ErrorCode::DatabaseBusy =>
            {
                Ok(true)
            }
            Err(error) => Err(format!("the second writer's BEGIN IMMEDIATE: {error}")),
        }
    }

    /// End the hold: roll back, having written nothing, and close.
    fn release(self) -> Result<(), String> {
        self.connection
            .execute_batch("ROLLBACK")
            .map_err(|error| format!("ROLLBACK: {error}"))?;
        self.connection
            .close()
            .map_err(|(_, error)| format!("close: {error}"))
    }
}

/// How many input rows the runtime store holds when none of them is open;
/// `None` while one is open or the store cannot be read.
fn settled_input_rows(state: &Path) -> Option<usize> {
    stored_inputs(state)
        .ok()
        .filter(|(inputs, _)| !inputs.iter().any(StoredInput::is_open))
        .map(|(inputs, _)| inputs.len())
}

/// Counts the lines of `gateway`'s stderr that hold every text of `texts`,
/// without borrowing the gateway, so that a row can wait for a line with
/// [`Gateway::eventually`]. The gateway writes its log on one pipe and its
/// answers on another, and this process reads each on a thread of its own:
/// a line the gateway has written can still be on its way when an answer,
/// a model request or a stored row that came after it has been read.
fn stderr_line_counter(
    gateway: &Gateway,
    texts: &'static [&'static str],
) -> impl Fn() -> usize + use<> {
    let stderr = Arc::clone(&gateway.stderr);
    move || {
        stderr
            .lock()
            .map(|sink| {
                sink.iter()
                    .filter(|line| texts.iter().all(|text| line.contains(text)))
                    .count()
            })
            .unwrap_or_default()
    }
}

/// Counts the lines of `gateway`'s stderr that say a pursuit was attached,
/// without borrowing the gateway.
fn attach_line_counter(gateway: &Gateway) -> impl Fn() -> usize + use<> {
    let stderr = Arc::clone(&gateway.stderr);
    move || {
        stderr
            .lock()
            .map(|sink| {
                sink.iter()
                    .filter(|line| line.contains(PURSUIT_ATTACHED_LINE))
                    .count()
            })
            .unwrap_or_default()
    }
}

/// Whether the lease of `item`'s claim ends after now.
fn lease_is_live(item: &Value) -> bool {
    item["claim"]["lease_expires_at"]
        .as_str()
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .is_some_and(|at| at > chrono::Utc::now())
}

/// Whether `item` holds a claim in the owner key of `goal`'s member whose
/// lease ends after now and whose expiry nobody observed.
fn the_claim_is_the_members_and_unexpired(item: &Value, goal: &Goal) -> bool {
    !item["claim"].is_null()
        && item["claim"]["owner"]["key"] == goal.owner_key
        && lease_is_live(item)
        && item["claim"]["expiry_observed_at"].is_null()
}

fn stored_ids(inputs: &[StoredInput]) -> Vec<String> {
    inputs.iter().map(|input| input.input_id.clone()).collect()
}

/// How many events of `kind` a ledger that was read whole holds.
fn kind_count(kinds: Option<&[String]>, kind: &str) -> Option<usize> {
    kinds.map(|kinds| kinds.iter().filter(|found| *found == kind).count())
}

fn say_inputs(row: &str, when: &str, inputs: &Result<Vec<StoredInput>, String>) {
    match inputs {
        Ok(inputs) => {
            say(
                row,
                format!(
                    "{when}: runtime store holds {} input rows ({} open)",
                    inputs.len(),
                    inputs.iter().filter(|input| input.is_open()).count()
                ),
            );
            for input in inputs {
                say(
                    row,
                    format!(
                        "{when}: input {} state={} bytes={} notice={} revised={}",
                        input.input_id,
                        input.current_state,
                        input.bytes,
                        input.carries_notice,
                        input.carries_revised
                    ),
                );
            }
        }
        Err(error) => say(row, format!("{when}: runtime store NOT READ: {error}")),
    }
}

/// Row 13. Row 2's goal and claim, and a host revision whose continuation
/// is never stored: this test holds the runtime store's write lock from
/// before the revision until the gateway process is dead, so the revision
/// commits in the WorkGraph store and no input can be stored for it. The
/// process is killed with no shutdown request. A second boot on the same
/// state directory, with the launch key true, gets no write and no prompt.
///
/// What the row asks of the second boot, within `RECOVERY_WAIT`:
///
/// - (a) exactly one turn from a notice, under the revision;
/// - (b) the item's claim as before the kill, field by field, its lease
///   live and no expiry observed;
/// - (c) no release and no second claim in the ledger;
/// - (d) the same binding and the same session;
/// - (e) one new stored input, not open once its turn ended;
/// - (f) the revision still the item's newest write.
///
/// KILL ROW (a): the kill comes after the ledger's record of the start and
/// before the admission. Under the lock the pursuit weighs the revision:
/// the WorkGraph store records the start, and the hand-over waits for the
/// runtime store. The row waits until the goal status read shows the
/// record "started" and kills then. The second boot's start-time pass
/// finds that start outstanding and hands the same attempt over again:
/// the session never held its input, so it is admitted once and runs
/// once, and the record reads "weighed" under the count of starts it held
/// at the kill.
///
/// The row says which of three things a run was: the scene did not come
/// about (a named fault, asserted first); the expected failure, (a) alone,
/// with a later revision in the same boot starting exactly one turn under
/// its own text, which shows the second boot's pursuit at work and leaves
/// no place for a late turn of the first revision; or anything else, which
/// is inconclusive and says so.
///
/// No sleep stands for the window. The lock is the control: it is taken
/// when the store holds no open input, a second writer is shown to be
/// refused while it is held, and it is given up only after the kill.
#[test]
fn a_committed_write_whose_wake_was_not_admitted_at_a_kill_takes_one_turn_under_the_same_claim() {
    let row = "row13";
    say(
        row,
        format!("gateway binary: {}", gateway_binary().display()),
    );
    say_scene(row);
    let scene = Scene::new(row, "boot-1");
    let mut gateway = scene.boot("boot-1", Switch::On);
    let attach_lines = attach_line_counter(&gateway);
    let _ = gateway.eventually(Duration::from_secs(30), || attach_lines() >= 1);
    let first_attached = attach_lines();
    gateway.say(format!(
        "pursuit attach lines on this boot's stderr: {first_attached}"
    ));
    gateway.read_status("before any write");

    // Setup: the goal (its wake turn), then a claim in the member's own
    // name (its wake turn). Each turn is awaited by what it leaves: its
    // request at the model, then a store with no open input.
    let goal = gateway.create_goal(ORIGINAL);
    let goal_woke = gateway.eventually(WAKE_WAIT, || {
        !notice_starts(&scene.model.requests(), 0).is_empty()
    });
    let goal_turn_ended = gateway.eventually(WAKE_WAIT, || {
        settled_input_rows(&scene.state).is_some_and(|rows| rows >= 1)
    });
    let rows_after_goal = settled_input_rows(&scene.state).unwrap_or_default();
    gateway.say(format!(
        "setup: the goal's wake turn reached the model: {goal_woke}; its input is no longer \
         open: {goal_turn_ended} (input rows: {rows_after_goal})"
    ));
    scene.say_turns("boot-1", "after the goal's own wake turn");
    let before_claim = scene.model.seen();
    let item = gateway.read_item(&goal.item_id, "setup, before the claim");
    let claimed = gateway.call(
        "meta/workgraph/claim",
        json!({
            "id": goal.item_id,
            "expected_revision": item["revision"],
            "owner": goal.owner_key,
            "lease_seconds": 3600
        }),
    );
    gateway.say(format!(
        "host write meta/workgraph/claim in the member's own owner key {} (written by the host \
         through the gateway's method, not made by the member): item revision -> {}",
        goal.owner_key, claimed["item"]["revision"]
    ));
    let claim_woke = gateway.eventually(WAKE_WAIT, || {
        !notice_starts(&scene.model.requests(), before_claim).is_empty()
    });
    let claim_turn_ended = gateway.eventually(WAKE_WAIT, || {
        settled_input_rows(&scene.state).is_some_and(|rows| rows > rows_after_goal)
    });
    gateway.say(format!(
        "setup: the claim's own wake turn reached the model: {claim_woke}; its input is no \
         longer open: {claim_turn_ended}"
    ));
    scene.say_turns("boot-1", "after the claim's own wake turn");

    // Readings before the lock, through the gateway. Under the lock the
    // gateway is asked for one thing only, the revision.
    let status_before = gateway.read_status("before the lock");
    let item_before = gateway.read_item(&goal.item_id, "before the lock");
    let bindings_before = gateway.read_bindings("before the lock");
    let kinds_before = gateway.say_claim_events();
    gateway.say_claim("ORIGINAL claim (before the lock)", &item_before);
    let store_before = read_store(row, "boot-1", &scene.state, "before the lock");
    let requests_before_lock = scene.print_requests("boot-1", 0).len();
    let lease_live_before = lease_is_live(&item_before);

    let setup_faults = [
        (
            first_attached != 1,
            "the first boot did not say once that it attached a pursuit",
        ),
        (
            !goal_woke || !goal_turn_ended,
            "the goal's own wake turn did not reach the model and end",
        ),
        (
            !claim_woke || !claim_turn_ended,
            "the claim's own wake turn did not reach the model and end, so a continuation may \
             still have been on its way when the lock was to be taken",
        ),
        (
            item_before["claim"].is_null()
                || !item_before["claim"]["expiry_observed_at"].is_null()
                || !lease_live_before,
            "the item holds no live claim before the lock",
        ),
        (
            store_before
                .as_ref()
                .is_none_or(|inputs| inputs.iter().any(StoredInput::is_open)),
            "the runtime store was not read, or held an open input, before the lock",
        ),
        (
            kinds_before.is_none(),
            "the WorkGraph ledger was not read whole before the lock",
        ),
    ]
    .into_iter()
    .filter(|(fault, _)| *fault)
    .map(|(_, text)| text)
    .collect::<Vec<_>>();
    assert!(
        setup_faults.is_empty(),
        "scene: the setup did not come about, so no lock was taken, nothing was written and the \
         process was not killed: {setup_faults:?}\n{}",
        gateway.stderr_tail()
    );

    // The hold: from here until the process is dead no input can be stored.
    let hold = RuntimeStoreHold::take(&scene.state).unwrap_or_else(|error| {
        panic!(
            "scene: the runtime store's write lock was not taken, so nothing was written and \
             the process was not killed: {error}\n{}",
            gateway.stderr_tail()
        )
    });
    let journal_mode = hold.journal_mode();
    let refused_at_lock = hold.refuses_a_second_writer();
    let inputs_at_lock = hold.inputs();
    gateway.say(format!(
        "THE HOLD: write lock taken on {} (journal mode {journal_mode}) by a connection of this \
         test; a second writer is refused it at once: {refused_at_lock:?}",
        hold.path.display()
    ));
    say_inputs(
        row,
        "[boot-1] under the lock, before the write",
        &inputs_at_lock,
    );

    // The warranted work: one host revision of the claimed item. Its answer
    // carries the item's new revision: the write is committed.
    let answer = gateway.try_request(
        "meta/workgraph/update",
        json!({
            "id": goal.item_id,
            "expected_revision": item_before["revision"],
            "description": REVISED,
        }),
        RPC_TIMEOUT,
    );
    gateway.say(format!(
        "host write meta/workgraph/update under the lock answered: {}",
        answer.as_ref().map_or_else(
            || format!("NO ANSWER within {RPC_TIMEOUT:?}"),
            |answer| head(&answer.to_string(), 400)
        )
    ));
    let written = answer
        .as_ref()
        .filter(|answer| answer.get("error").is_none())
        .map_or(Value::Null, |answer| answer["result"]["item"].clone());
    let write_committed = written["revision"].as_u64()
        == item_before["revision"]
            .as_u64()
            .map(|revision| revision + 1)
        && written["description"] == REVISED;
    let write_kept_the_claim =
        !item_before["claim"].is_null() && written["claim"] == item_before["claim"];

    // The boundary: the ledger records the start of the revision's turn
    // while its hand-over waits for the store this test holds.
    let record_before_write = ledger_record_in_file(&scene.state, &goal.binding_id);
    let start_recorded = gateway.eventually(Duration::from_secs(45), || {
        ledger_record_in_file(&scene.state, &goal.binding_id)
            .is_ok_and(|record| record.is_started())
    });
    let record_at_kill = ledger_record_in_file(&scene.state, &goal.binding_id);
    gateway.say(format!(
        "the ledger's record of the goal's binding: when the write answered \
         {record_before_write:?}; at the kill {record_at_kill:?}; a start is recorded under \
         the lock: {start_recorded}"
    ));

    // Readings at the kill, on the connection that holds the lock. A read
    // on that connection cannot by itself show a row another connection
    // stored: that no input was stored is carried by the second writer
    // being refused the lock, above and here, and by the read on a fresh
    // connection after the lock is given up.
    let inputs_at_kill = hold.inputs();
    let refused_at_kill = hold.refuses_a_second_writer();
    let requests_at_kill = scene.print_requests("boot-1", requests_before_lock).len();
    say_inputs(row, "[boot-1] under the lock, at the kill", &inputs_at_kill);
    let nothing_stored = inputs_at_lock
        .as_ref()
        .ok()
        .zip(inputs_at_kill.as_ref().ok())
        .is_some_and(|(before, at_kill)| {
            stored_ids(before) == stored_ids(at_kill)
                && !at_kill
                    .iter()
                    .any(|input| input.is_open() || input.carries_revised)
        });
    gateway.say(format!(
        "at the kill: the write is committed (item revision {} -> {}, the revision's \
         description): {write_committed}; its answer holds the claim read before the lock: \
         {write_kept_the_claim}; the input rows are the ones read before the write, none open, \
         none under the revision: {nothing_stored}; model requests since the lock: {}; a second \
         writer is still refused the lock: {refused_at_kill:?}",
        item_before["revision"],
        written["revision"],
        requests_at_kill - requests_before_lock
    ));
    gateway.print_stderr("at the kill");
    let kill_faults = [
        (
            refused_at_lock != Ok(true) || refused_at_kill != Ok(true),
            "a second writer was not refused the runtime store's write lock while this test \
             held it: the hold was not shown to be in force",
        ),
        (
            answer.is_none(),
            "the host's write did not answer while the lock was held",
        ),
        (
            answer.is_some() && !write_committed,
            "the host's write was refused, or its answer does not carry the next revision \
             under the revision's description",
        ),
        (
            write_committed && !write_kept_the_claim,
            "the write's answer does not hold the claim read before the lock",
        ),
        (
            !nothing_stored,
            "the input rows at the kill are not the ones read before the write, or one is \
             open or under the revision",
        ),
        (
            requests_at_kill != requests_before_lock,
            "the model saw a request between the lock and the kill",
        ),
        (
            !start_recorded,
            "the ledger did not record the start of the revision's turn under the lock",
        ),
    ]
    .into_iter()
    .filter(|(fault, _)| *fault)
    .map(|(_, text)| text)
    .collect::<Vec<_>>();
    assert!(
        kill_faults.is_empty(),
        "scene: the row's scene did not come about under the lock, so the process was not \
         killed and nothing after it was read: {kill_faults:?}\n{}",
        gateway.stderr_tail()
    );

    // The kill: no shutdown request, the process is killed and reaped. Only
    // then is the lock given up.
    let exit = gateway.kill();
    gateway.say(format!(
        "stop mode: kill of the gateway process (Child::kill, SIGKILL on this platform), no \
         shutdown request sent; exit: {exit}"
    ));
    gateway.print_stderr("after the kill");
    drop(gateway);
    let released = hold.release();
    say(
        row,
        format!("[between] the lock is given up after the kill, nothing written: {released:?}"),
    );
    let store_between = read_store(row, "between", &scene.state, "after the kill, no process");
    scene.say_turns("between", "after the kill, no process");
    let requests_after_kill = scene.model.seen();
    let rows_at_kill = inputs_at_kill.as_ref().map_or(0, Vec::len);
    let store_kept = store_between
        .as_ref()
        .zip(inputs_at_kill.as_ref().ok())
        .is_some_and(|(between, at_kill)| {
            stored_ids(between) == stored_ids(at_kill) && !between.iter().any(StoredInput::is_open)
        });

    // The second boot on the same state directory. From here the test makes
    // no write and sends no prompt until the bound has passed or the turn
    // has come.
    let mut gateway = scene.boot("boot-2", Switch::On);
    let attach_lines = attach_line_counter(&gateway);
    let _ = gateway.eventually(Duration::from_secs(30), || attach_lines() >= 1);
    let second_attached = attach_lines();
    let recovered = gateway.eventually(RECOVERY_WAIT, || {
        !notice_starts(&scene.model.requests(), requests_at_kill).is_empty()
    });
    gateway.say(format!(
        "after the second boot (pursuit attach lines {second_attached}), with no write and no \
         prompt: a turn started from a notice within {RECOVERY_WAIT:?}: {recovered}"
    ));
    let turn_ended = recovered
        && gateway.eventually(WAKE_WAIT, || {
            settled_input_rows(&scene.state).is_some_and(|rows| rows > rows_at_kill)
        });

    // Readings at the end of the bound, before any further write.
    let after_bound = scene.print_requests("boot-2", requests_at_kill);
    let recovered_starts = notice_starts(&after_bound, requests_at_kill);
    let status_after = gateway.read_status("at the end of the bound");
    let item_after = gateway.read_item(&goal.item_id, "at the end of the bound");
    let bindings_after = gateway.read_bindings("at the end of the bound");
    let kinds_after = gateway.say_claim_events();
    let store_after = read_store(row, "boot-2", &scene.state, "at the end of the bound");
    gateway.print_stderr("at the end of the bound");
    gateway.say_resume_gate_lines("at the end of the bound");
    gateway.say_claim("ORIGINAL claim (before the kill)", &item_before);
    gateway.say_claim("RECOVERED claim (after the second boot)", &item_after);
    let original_lease_live = lease_is_live(&item_before);
    let record_after = gateway.ledger_record(&goal.binding_id, "at the end of the bound");
    // The start-time pass writes its lines on a task of its own, and they
    // reach this process on another pipe than the answers read above. Once
    // the turn has come, the row waits for the two lines it expects before
    // it counts.
    if recovered {
        let again = stderr_line_counter(&gateway, &[HANDED_OVER_AGAIN_LINE]);
        let admitted = stderr_line_counter(&gateway, &[ADMITTED_NOW_LINE]);
        let _ = gateway.eventually(LOG_LINE_WAIT, || again() >= 1 && admitted() >= 1);
    }
    let handed_over_again = gateway.stderr_lines_with(HANDED_OVER_AGAIN_LINE);
    let admitted_at_the_second_hand_over = gateway.stderr_lines_with(ADMITTED_NOW_LINE);
    let held_at_the_second_hand_over = gateway.stderr_lines_with(HELD_ITS_INPUT_LINE);
    let record_weighed_under_the_same_start = record_at_kill
        .as_ref()
        .ok()
        .zip(record_after.as_ref())
        .is_some_and(|(at_kill, after)| after.is_weighed() && after.starts == at_kill.starts);
    gateway.say(format!(
        "READING (h) the ledger's record after the second boot: {record_after:?}; weighed, \
         under the count of starts it held at the kill: {}; the pursuit said that it handed \
         the outstanding start over again: {handed_over_again} time(s)",
        verdict(record_weighed_under_the_same_start)
    ));

    let claimed_before = kind_count(kinds_before.as_deref(), "claimed");
    let claimed_after = kind_count(kinds_after.as_deref(), "claimed");
    let released_before = kind_count(kinds_before.as_deref(), "released");
    let released_after = kind_count(kinds_after.as_deref(), "released");
    let one_turn = recovered_starts.len() == 1
        && last_message(&after_bound[recovered_starts[0]]).contains(REVISED)
        && !last_message(&after_bound[recovered_starts[0]]).contains(ORIGINAL);
    let claim_same = !item_before["claim"].is_null() && item_before["claim"] == item_after["claim"];
    let claim_valid =
        item_after["claim"]["expiry_observed_at"].is_null() && lease_is_live(&item_after);
    let ledger_same = claimed_after == Some(1)
        && claimed_after == claimed_before
        && released_after == Some(0)
        && released_after == released_before;
    let binding_same = !bindings_before.is_empty()
        && bindings_before.len() == bindings_after.len()
        && bindings_before
            .iter()
            .zip(&bindings_after)
            .all(|(before, after)| {
                ["binding_id", "status", "target", "work_ref"]
                    .iter()
                    .all(|member| before[member] == after[member])
            });
    let session_same = !status_before["session_id"].is_null()
        && status_before["session_id"] == status_after["session_id"];
    let new_rows = store_after
        .as_ref()
        .map(|inputs| inputs.len().saturating_sub(rows_at_kill));
    let one_new_input = turn_ended
        && new_rows == Some(1)
        && store_after
            .as_ref()
            .is_some_and(|inputs| !inputs.iter().any(StoredInput::is_open));
    let write_newest = item_after["revision"] == written["revision"]
        && item_after["description"] == written["description"];
    gateway.say(format!(
        "session before the kill={} after the second boot={}; item revision written={} after \
         the second boot={}; new input rows since the kill: {new_rows:?}; the original claim's \
         lease is still live (read at {}): {original_lease_live}",
        status_before["session_id"],
        status_after["session_id"],
        written["revision"],
        item_after["revision"],
        chrono::Utc::now().to_rfc3339()
    ));

    // The second boot's pursuit at work: one later revision must start
    // exactly one turn, under its own text, and that turn must end. Made
    // after every reading above, so it changes none.
    let before_later = scene.model.seen();
    let rows_before_later = store_after.as_ref().map_or(rows_at_kill, Vec::len);
    gateway.revise(&goal.item_id, LATER);
    let later_woke = gateway.eventually(WAKE_WAIT, || {
        let requests = scene.model.requests();
        notice_starts(&requests, before_later)
            .iter()
            .any(|index| last_message(&requests[*index]).contains(LATER))
    });
    let later_turn_ended = later_woke
        && gateway.eventually(WAKE_WAIT, || {
            settled_input_rows(&scene.state).is_some_and(|rows| rows > rows_before_later)
        });
    let end_requests = scene.print_requests("boot-2", before_later);
    // Every turn from a notice since the kill, with the text it carries. A
    // turn for the first revision that came only with the later one would
    // carry the later text: it would be a second turn after that revision,
    // and it is counted there.
    let turns_since_kill = notice_starts(&end_requests, requests_at_kill);
    for index in &turns_since_kill {
        let text = last_message(&end_requests[*index]);
        gateway.say(format!(
            "turn from a notice since the kill: request #{index}, {} the later revision; \
             carries the first description: {}, the revision: {}, the later revision: {}",
            if *index < before_later {
                "before"
            } else {
                "after"
            },
            text.contains(ORIGINAL),
            text.contains(REVISED),
            text.contains(LATER)
        ));
    }
    let turns_after_later = turns_since_kill
        .iter()
        .filter(|index| **index >= before_later)
        .count();
    let turns_under_later = turns_since_kill
        .iter()
        .filter(|index| {
            **index >= before_later && last_message(&end_requests[**index]).contains(LATER)
        })
        .count();
    let turns_not_under_later = turns_since_kill
        .iter()
        .filter(|index| !last_message(&end_requests[**index]).contains(LATER))
        .count();
    let one_later_turn = later_turn_ended && turns_after_later == 1 && turns_under_later == 1;
    gateway.say(format!(
        "after the later revision: its turn ended: {later_turn_ended}; turns from a notice \
         after it: {turns_after_later}, of which under its text: {turns_under_later}; turns \
         from a notice since the kill that are not under the later revision: \
         {turns_not_under_later}"
    ));
    read_store(row, "boot-2", &scene.state, "after the later revision");
    scene.say_turns("boot-2", "after the later revision");
    gateway.print_stderr("after the later revision");
    gateway.shutdown_best_effort();

    let late_faults = [
        (
            released.is_err(),
            "the lock was not given up cleanly after the kill",
        ),
        (
            !store_kept,
            "with no process running, the runtime store did not read as it did at the kill",
        ),
        (
            requests_after_kill != requests_at_kill,
            "the model saw a request between the last reading under the lock and the death of \
             the process",
        ),
        (
            second_attached != 1,
            "the second boot did not say once that it attached a pursuit",
        ),
        (
            !original_lease_live,
            "the lease of the claim read before the kill ran out before the bound's end",
        ),
        (
            kinds_after.is_none(),
            "the WorkGraph ledger was not read whole after the second boot",
        ),
        (
            store_after.is_none(),
            "the runtime store was not read after the second boot",
        ),
    ]
    .into_iter()
    .filter(|(fault, _)| *fault)
    .map(|(_, text)| text)
    .collect::<Vec<_>>();

    say(
        row,
        format!(
            "READING (a) exactly one turn from a notice after the second boot, under the \
             revision (turns from a notice: {}): {}",
            recovered_starts.len(),
            verdict(one_turn)
        ),
    );
    say(
        row,
        format!(
            "READING (b) the claim as before the kill, field by field: {}; its lease live and \
             no expiry observed: {}",
            verdict(claim_same),
            verdict(claim_valid)
        ),
    );
    say(
        row,
        format!(
            "READING (c) the ledger holds one claim and no release, as before the kill: {}",
            verdict(ledger_same)
        ),
    );
    say(
        row,
        format!(
            "READING (d) the same binding (id, status, target, item): {}; the same session: {}",
            verdict(binding_same),
            verdict(session_same)
        ),
    );
    say(
        row,
        format!(
            "READING (e) one new stored input, not open once its turn ended: {}",
            if recovered {
                verdict(one_new_input)
            } else {
                "not reached (no turn came)"
            }
        ),
    );
    say(
        row,
        format!(
            "READING (f) the revision is still the item's newest write: {}",
            verdict(write_newest)
        ),
    );
    say(
        row,
        format!(
            "READING (g) a later revision in the second boot started exactly one turn from a \
             notice, under its own text, within {WAKE_WAIT:?}, and that turn ended: {}",
            verdict(one_later_turn)
        ),
    );
    let rest_holds = claim_same && claim_valid && ledger_same && binding_same && session_same;
    let class = if !late_faults.is_empty() {
        "SCENE FAULT"
    } else if !later_woke {
        "INCONCLUSIVE (the second boot's pursuit started no turn for a later revision either)"
    } else if !one_later_turn {
        "INCONCLUSIVE (the later revision did not start exactly one turn under its own text)"
    } else if one_turn && rest_holds && one_new_input && write_newest {
        "PASS"
    } else if !recovered
        && rest_holds
        && write_newest
        && new_rows == Some(0)
        && turns_not_under_later == 0
    {
        "(a) ALONE FAILED (the expected failure)"
    } else {
        "INCONCLUSIVE (not (a) alone)"
    };
    say(row, format!("RESULT CLASS: {class}"));

    assert!(
        late_faults.is_empty(),
        "scene: the readings after the kill are not the row's scene: {late_faults:?}"
    );
    assert!(
        later_woke,
        "inconclusive: a later revision in the second boot started no turn within \
         {WAKE_WAIT:?}, so a missing turn for the first revision says nothing about its \
         weighing"
    );
    assert!(
        one_later_turn,
        "inconclusive: the later revision in the second boot must start exactly one turn from \
         a notice, under its own text, and that turn must end: turns after it \
         {turns_after_later}, under its text {turns_under_later}, ended {later_turn_ended}; a \
         second turn there could be the first revision's, weighed late"
    );
    assert!(
        one_turn,
        "(a) the write committed before the kill, whose continuation was never stored, must \
         take exactly one turn from a notice under the revision within {RECOVERY_WAIT:?} of \
         the second boot: turns from a notice {}; result class: {class}; (b) claim the same \
         {claim_same}, live {claim_valid}; (c) ledger {ledger_same}; (d) binding \
         {binding_same}, session {session_same}; (f) the revision newest {write_newest}; new \
         input rows {new_rows:?}",
        recovered_starts.len()
    );
    assert!(
        claim_same && claim_valid,
        "(b) the claim must be the one read before the kill, its lease live and no expiry \
         observed: before {}, after {}",
        item_before["claim"],
        item_after["claim"]
    );
    assert!(
        ledger_same,
        "(c) the ledger must hold one claim and no release, as before the kill: before \
         {kinds_before:?}, after {kinds_after:?}"
    );
    assert!(
        binding_same && session_same,
        "(d) the binding and the session must be the ones read before the kill: bindings \
         before {bindings_before:?}, after {bindings_after:?}; session before {}, after {}",
        status_before["session_id"],
        status_after["session_id"]
    );
    assert!(
        one_new_input,
        "(e) the turn must leave exactly one new stored input, not open once it ended: new \
         input rows {new_rows:?}"
    );
    assert!(
        write_newest,
        "(f) the revision must still be the item's newest write: written {}, after the second \
         boot {}",
        written["revision"], item_after["revision"]
    );
    assert!(
        record_weighed_under_the_same_start,
        "(h) the record must read weighed under the count of starts it held at the kill: at \
         the kill {record_at_kill:?}, after the second boot {record_after:?}"
    );
    assert_eq!(
        handed_over_again, 1,
        "(h) the second boot must hand the outstanding start over again exactly once"
    );
    assert_eq!(
        (
            admitted_at_the_second_hand_over,
            held_at_the_second_hand_over
        ),
        (1, 0),
        "(h) the session held no input of the attempt, so no request of it had left the \
         process: it admits the turn's input at the second hand-over"
    );
}

// ---------------------------------------------------------------------------
// Row 14
// ---------------------------------------------------------------------------

/// What a read of one table answers: its rows, or why it could not be
/// read.
type TableRows = Result<Vec<Vec<u8>>, String>;

/// The tables a start-time pass could leave a trace in: the attention
/// bindings, the items, the stored inputs, and the attention ledger's own
/// (which a store without a ledger does not have: an unreadable table reads
/// equal to itself).
fn pass_trace_tables(state: &Path) -> Vec<(&'static str, TableRows)> {
    [
        ("workgraph.sqlite3", "workgraph_attention"),
        ("workgraph.sqlite3", "workgraph_items"),
        ("workgraph.sqlite3", "workgraph_attention_weighing"),
        ("workgraph.sqlite3", "workgraph_attention_weighing_head"),
        ("runtime.sqlite", "runtime_input_states"),
    ]
    .into_iter()
    .map(|(file, table)| (table, table_rows(state, file, table)))
    .collect()
}

impl Gateway {
    /// The goal status read's start-pass member for `binding_id`, whole.
    fn start_pass(&mut self, binding_id: &str) -> Value {
        let status = self.call(
            "meta/workgraph/goal/status",
            json!({ "binding_id": binding_id }),
        );
        status["attention_start_pass"].clone()
    }

    /// Read the start-pass member until it says the pass is complete, and
    /// answer the last reading.
    fn complete_start_pass(&mut self, binding_id: &str, deadline: Duration) -> Value {
        let start = Instant::now();
        loop {
            let read = self.start_pass(binding_id);
            if read["pass"] == json!("complete") || start.elapsed() >= deadline {
                return read;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Row 14. The start-time pass and a candidate launch, with the host's
/// switch for starting attention turns on in the host configuration of
/// every boot, and the pursuit line's launch key stated nowhere.
///
/// - Boot 1 speaks for its composition. Its pass ran at its start, before
///   the goal existed: the goal the host then binds to the identity reads
///   "complete, not asked" under that pass's identity. The goal's creation
///   starts the identity's one turn, which ends before the launch is
///   stopped.
/// - Boot 2 is a candidate launch on the same state directory. It makes no
///   pass: the goal's binding reads "not run: the host does not act", at
///   once and again after a quiet time; the model sees no request; and the
///   attention bindings, the items, the stored inputs and the attention
///   ledger's tables read byte for byte as before it.
/// - Boot 3 speaks for its composition again, the control: its pass asks
///   about the binding, so the read is "complete" under another identity
///   with a decision that is not "not asked".
#[test]
fn a_candidate_launch_makes_no_start_time_pass_with_the_hosts_switch_on() {
    let row = "row14";
    say(
        row,
        format!("gateway binary: {}", gateway_binary().display()),
    );
    say_scene(row);
    let scene = Scene::new(row, "boot-1");
    say(
        row,
        "host configuration of every boot: [tools] workgraph_attention_ledger_enabled = true, \
         with the scene's witness directory",
    );

    // Boot 1: the stored state, made by a launch that speaks for its
    // composition.
    let mut gateway = scene.boot("boot-1", Switch::On);
    let goal = gateway.create_goal(ORIGINAL);
    let first = gateway.complete_start_pass(&goal.binding_id, WAKE_WAIT);
    gateway.say(format!(
        "boot 1, the goal made after the pass: attention_start_pass = {first}"
    ));
    let goal_turn_ended = gateway.eventually(WAKE_WAIT, || {
        settled_input_rows(&scene.state).is_some_and(|rows| rows >= 1)
    });
    gateway.settle(SETTLE);
    let wakes_first = notice_starts(&scene.model.requests(), 0).len();
    gateway.shutdown_best_effort();
    drop(gateway);
    let requests_before = scene.print_requests("between", 0).len();
    let tables_before = pass_trace_tables(&scene.state);
    assert_eq!(
        (first["pass"].clone(), first["decision"]["kind"].clone()),
        (json!("complete"), json!("not_asked")),
        "scene: boot 1's pass ran before the goal existed: {first}"
    );
    assert!(
        wakes_first == 1 && goal_turn_ended,
        "scene: the goal's creation starts the identity's one turn, and it ends before the \
         launch is stopped: turns from a notice {wakes_first}, ended {goal_turn_ended}"
    );
    assert!(
        tables_before[0]
            .1
            .as_ref()
            .is_ok_and(|rows| rows.len() == 1),
        "scene: the store holds exactly the goal's one attention binding row"
    );

    // Boot 2: the candidate launch.
    let mut gateway = scene.boot_as("candidate", Switch::On, true);
    let at_once = gateway.start_pass(&goal.binding_id);
    gateway.settle(CONTROL_QUIET);
    let after_quiet = gateway.start_pass(&goal.binding_id);
    let requests_after = scene.print_requests("candidate", requests_before).len();
    gateway.print_stderr("on the candidate launch");
    gateway.shutdown_best_effort();
    drop(gateway);
    let tables_after = pass_trace_tables(&scene.state);
    let does_not_act = json!({ "pass": "not_run", "reason": "host_does_not_act" });
    let unchanged = tables_before
        .iter()
        .zip(&tables_after)
        .filter(|(before, after)| before != after)
        .map(|(before, _)| before.0)
        .collect::<Vec<_>>();
    say(
        row,
        format!(
            "READING (l) the candidate launch made no pass (attention_start_pass at once: \
             {at_once}; after {CONTROL_QUIET:?}: {after_quiet}): {}",
            verdict(at_once == does_not_act && after_quiet == does_not_act)
        ),
    );
    say(
        row,
        format!(
            "READING (m) no turn started on the candidate launch (model requests before \
             {requests_before}, after {requests_after}) and the tables read as before it \
             (changed: {unchanged:?}): {}",
            verdict(requests_after == requests_before && unchanged.is_empty())
        ),
    );

    // Boot 3: the control, a launch that speaks for its composition.
    let mut gateway = scene.boot("boot-3", Switch::On);
    let third = gateway.complete_start_pass(&goal.binding_id, WAKE_WAIT);
    gateway.say(format!(
        "boot 3, the control: attention_start_pass = {third}"
    ));
    gateway.shutdown_best_effort();
    drop(gateway);

    assert_eq!(
        at_once, does_not_act,
        "(l) a candidate launch makes no start-time pass and says why"
    );
    assert_eq!(
        after_quiet, does_not_act,
        "(l) no pass runs on a candidate launch later either"
    );
    assert_eq!(
        requests_after, requests_before,
        "(m) no turn may start on a candidate launch"
    );
    assert!(
        unchanged.is_empty(),
        "(m) the candidate launch changed stored rows: {unchanged:?}"
    );
    assert_eq!(
        third["pass"],
        json!("complete"),
        "control: a launch that speaks for its composition makes the pass: {third}"
    );
    assert_ne!(
        third["decision"]["kind"],
        json!("not_asked"),
        "control: that pass asked about the goal's binding: {third}"
    );
    assert_ne!(
        third["pass_id"], first["pass_id"],
        "control: each host start is a pass of its own"
    );
}

// ---------------------------------------------------------------------------
// Kill rows: a start that is outstanding when the process is killed
// ---------------------------------------------------------------------------
//
// The attention ledger records the start of a turn before the turn is handed
// to the member's session. A process that is killed after that record leaves
// a start outstanding, and the next boot's start-time pass does not know
// what became of its hand-over. Each row kills the real `rpc_gateway
// --persistent` process (SIGKILL, no shutdown request) at one boundary and
// reads what the second boot does: the model's requests, the ledger's
// record, the session and the stored inputs.
//
// - (a) after the ledger's start record and before the admission: row 13.
// - (b) after the admission is committed, with its turn not begun.
// - (c) during the run: the turn's model request had left the process.
// - (c2) during the run, with a later write of the item waiting behind it.
// - (d) after the run and before the completion is recorded.
// - (e) the member on a new session.
// - (f) a turn that is owed with no start recorded.

/// What the pursuit says when it hands a start that was outstanding at the
/// host start over again.
const HANDED_OVER_AGAIN_LINE: &str = "was handed over again under its attempt's key";
/// What the pursuit says when the session answered a second hand-over as
/// holding the attempt's input: nothing was put into the session.
const HELD_ITS_INPUT_LINE: &str = "it took no second input";
/// What the pursuit says when the session held no input of the attempt and
/// admitted the turn's input at the second hand-over.
const ADMITTED_NOW_LINE: &str = "it admitted the turn's input now";
/// What the pursuit says when the machine allows no second hand-over.
const NOT_HANDED_OVER_AGAIN_LINE: &str = "is not handed over again";
/// What the pursuit says when it records a completion from the session's
/// answer to a second hand-over.
const COMPLETED_FROM_THE_ANSWER_LINE: &str =
    "its completion had not been recorded; it is recorded now";
/// What the turn's executor says when it could not record the turn's end.
const END_NOT_RECORDED_LINE: &str = "the end of an attention turn was not recorded";

/// A binding's record in the attention ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LedgerRecord {
    /// The record's value, in lower case.
    record: String,
    starts: u64,
}

impl LedgerRecord {
    fn is_started(&self) -> bool {
        self.record == "started"
    }

    fn is_weighed(&self) -> bool {
        self.record == "weighed"
    }
}

/// The record of `binding_id` as the WorkGraph store's ledger table holds
/// it, read from the file on a read-only connection: for the moments when
/// no process runs, or when the gateway must be asked for nothing.
fn ledger_record_in_file(state: &Path, binding_id: &str) -> Result<LedgerRecord, String> {
    let path = find_file(state, "workgraph.sqlite3", 3)
        .ok_or_else(|| "no workgraph.sqlite3 under the state directory".to_string())?;
    let connection =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|error| format!("open {}: {error}", path.display()))?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(|error| format!("busy timeout: {error}"))?;
    let text: String = connection
        .query_row(
            "SELECT weighing_json FROM workgraph_attention_weighing WHERE binding_id = ?1",
            [binding_id],
            |row| row.get(0),
        )
        .map_err(|error| format!("read the ledger row of {binding_id}: {error}"))?;
    let weighing: Value =
        serde_json::from_str(&text).map_err(|error| format!("decode the ledger row: {error}"))?;
    let record = weighing["record"]
        .as_str()
        .ok_or_else(|| format!("the ledger row names no record: {text}"))?
        .to_lowercase();
    let starts = weighing["starts"]
        .as_u64()
        .ok_or_else(|| format!("the ledger row names no count of starts: {text}"))?;
    Ok(LedgerRecord { record, starts })
}

impl Gateway {
    /// The record of `binding_id` as the goal status read answers it,
    /// printed; `None` when the read shows no row.
    fn ledger_record(&mut self, binding_id: &str, when: &str) -> Option<LedgerRecord> {
        let status = self.call(
            "meta/workgraph/goal/status",
            json!({ "binding_id": binding_id }),
        );
        let view = &status["attention_weighing"];
        self.say(format!(
            "{when}: the goal status read's ledger member: {}",
            head(&view.to_string(), 400)
        ));
        let record = view["record"].as_str()?.to_lowercase();
        let starts = view["starts"].as_u64()?;
        Some(LedgerRecord { record, starts })
    }

    /// How many lines of this boot's stderr hold `text`.
    fn stderr_lines_with(&self, text: &str) -> usize {
        self.stderr
            .lock()
            .map(|sink| sink.iter().filter(|line| line.contains(text)).count())
            .unwrap_or_default()
    }

    /// How many lines of this boot's stderr hold both texts.
    fn stderr_lines_with_both(&self, text: &str, also: &str) -> usize {
        self.stderr
            .lock()
            .map(|sink| {
                sink.iter()
                    .filter(|line| line.contains(text) && line.contains(also))
                    .count()
            })
            .unwrap_or_default()
    }
}

/// The id of the stored input that is open and carries the attention
/// notice under the revision, when exactly one does. Only an open input's
/// row holds its notice: a consumed one keeps its id and its state.
fn open_revised_notice_input(state: &Path) -> Option<String> {
    let (inputs, _) = stored_inputs(state).ok()?;
    let mut open = inputs
        .into_iter()
        .filter(|input| input.is_open() && input.carries_notice && input.carries_revised);
    let first = open.next()?;
    open.next().is_none().then_some(first.input_id)
}

/// The ids of every stored input in the store's order, and how many of the
/// inputs are open.
fn stored_input_ids(state: &Path) -> Option<(Vec<String>, usize)> {
    stored_inputs(state).ok().map(|(inputs, _)| {
        let open = inputs.iter().filter(|input| input.is_open()).count();
        (stored_ids(&inputs), open)
    })
}

/// The state the store holds for input `input_id`.
fn stored_input_state(state: &Path, input_id: &str) -> Option<String> {
    stored_inputs(state)
        .ok()?
        .0
        .into_iter()
        .find(|input| input.input_id == input_id)
        .map(|input| input.current_state)
}

/// Whether the stored input `input_id` is there and no longer open.
fn stored_input_ended(state: &Path, input_id: &str) -> bool {
    stored_inputs(state).is_ok_and(|(inputs, _)| {
        inputs
            .iter()
            .any(|input| input.input_id == input_id && !input.is_open())
    })
}

/// The requests from `from` on that start from a notice under the revision.
fn revised_notice_requests(requests: &[Value], from: usize) -> Vec<usize> {
    notice_starts(requests, from)
        .into_iter()
        .filter(|index| last_message(&requests[*index]).contains(REVISED))
        .collect()
}

/// The first boot of a kill row, with the host's switch on: a goal the host
/// made for the identity and the host's claim in the identity's own key,
/// each with its turn ended, and the readings the row compares against.
struct KillRow {
    scene: Scene,
    gateway: Gateway,
    goal: Goal,
    /// The identity's status before the scene.
    status: Value,
    /// The ledger's record before the scene: weighed.
    record: LedgerRecord,
}

fn kill_row_setup(row: &'static str) -> KillRow {
    say(
        row,
        format!("gateway binary: {}", gateway_binary().display()),
    );
    say_scene(row);
    let scene = Scene::new(row, "boot-1");
    let mut gateway = scene.boot("boot-1", Switch::On);
    let goal = gateway.create_goal(ORIGINAL);
    let goal_woke = gateway.eventually(WAKE_WAIT, || {
        !notice_starts(&scene.model.requests(), 0).is_empty()
    });
    let goal_turn_ended = gateway.eventually(WAKE_WAIT, || {
        settled_input_rows(&scene.state).is_some_and(|rows| rows >= 1)
    });
    let rows_after_goal = settled_input_rows(&scene.state).unwrap_or_default();
    let before_claim = scene.model.seen();
    let item = gateway.read_item(&goal.item_id, "setup, before the claim");
    let claimed = gateway.call(
        "meta/workgraph/claim",
        json!({
            "id": goal.item_id,
            "expected_revision": item["revision"],
            "owner": goal.owner_key,
            "lease_seconds": 3600
        }),
    );
    gateway.say(format!(
        "host write meta/workgraph/claim in the member's own owner key {}: item revision -> {}",
        goal.owner_key, claimed["item"]["revision"]
    ));
    let claim_woke = gateway.eventually(WAKE_WAIT, || {
        !notice_starts(&scene.model.requests(), before_claim).is_empty()
    });
    let claim_turn_ended = gateway.eventually(WAKE_WAIT, || {
        settled_input_rows(&scene.state).is_some_and(|rows| rows > rows_after_goal)
    });
    // Two facts, kept apart: who authenticated the claim operation at the
    // host's door, and who owns the claim.
    let named_for_the_claim = gateway.call(
        "meta/workgraph/goal/status",
        json!({ "binding_id": goal.binding_id }),
    )["attention_weighing"]["marked_by"]
        .clone();
    gateway.say(format!(
        "no authenticated principal at claim creation: the claim was made by \
         meta/workgraph/claim over the gateway's own stdin door, and the gateway names no \
         writer for it (goal status marked_by: {named_for_the_claim})"
    ));
    gateway.say(format!(
        "the original claim, as the door answered it: owner {}; claimed_at {}, expiry {} \
         (this build's claim has no separate lease id)",
        claimed["item"]["claim"]["owner"]["key"],
        claimed["item"]["claim"]["claimed_at"],
        claimed["item"]["claim"]["lease_expires_at"],
    ));
    scene.say_turns("boot-1", "after the setup");
    let status = gateway.read_status("after the setup");
    let record = gateway.ledger_record(&goal.binding_id, "after the setup");
    read_store(row, "boot-1", &scene.state, "after the setup");
    gateway.say(format!(
        "setup: the goal's turn reached the model {goal_woke} and ended {goal_turn_ended}; the \
         claim's turn reached the model {claim_woke} and ended {claim_turn_ended}; the ledger's \
         record: {record:?}"
    ));
    assert!(
        goal_woke
            && goal_turn_ended
            && claim_woke
            && claim_turn_ended
            && record.as_ref().is_some_and(LedgerRecord::is_weighed),
        "scene: the setup did not come about (the goal's turn and the claim's turn each \
         reached the model and ended, and the record reads weighed), so nothing was killed\n{}",
        gateway.stderr_tail()
    );
    let record = record.expect("checked above");
    KillRow {
        scene,
        gateway,
        goal,
        status,
        record,
    }
}

/// Kill the gateway with no shutdown request and say so.
fn kill_now(mut gateway: Gateway) {
    let exit = gateway.kill();
    gateway.say(format!(
        "stop mode: kill of the gateway process (Child::kill, SIGKILL on this platform), no \
         shutdown request sent; exit: {exit}"
    ));
    gateway.print_stderr("after the kill");
}

/// What a kill row reads once its second boot has settled.
struct AfterTheSecondBoot {
    /// Requests since the kill that start from a notice.
    notice_requests: usize,
    /// Of those, the ones under the revision.
    revised_notice_requests: usize,
    record: Option<LedgerRecord>,
    status: Value,
    /// The ids of the stored inputs, and how many of the inputs are open.
    inputs: Option<(Vec<String>, usize)>,
    handed_over_again: usize,
    /// Second hand-overs the session answered as holding the input.
    held_its_input: usize,
    /// Second hand-overs at which the session admitted the input.
    admitted_now: usize,
    not_handed_over_again: usize,
    completed_from_the_answer: usize,
}

fn read_after_the_second_boot(
    scene: &Scene,
    gateway: &mut Gateway,
    goal: &Goal,
    requests_at_kill: usize,
) -> AfterTheSecondBoot {
    let pass = gateway.complete_start_pass(&goal.binding_id, Duration::from_mins(1));
    gateway.say(format!(
        "the second boot's start-time pass, as the goal status read answers it: {}",
        head(&pass.to_string(), 400)
    ));
    let requests = scene.print_requests("boot-2", requests_at_kill);
    let status = gateway.read_status("after the second boot");
    let record = gateway.ledger_record(&goal.binding_id, "after the second boot");
    read_store(scene.row, "boot-2", &scene.state, "after the second boot");
    gateway.print_stderr("after the second boot");
    gateway.say_resume_gate_lines("after the second boot");
    let read = AfterTheSecondBoot {
        notice_requests: notice_starts(&requests, requests_at_kill).len(),
        revised_notice_requests: revised_notice_requests(&requests, requests_at_kill).len(),
        record,
        status,
        inputs: stored_input_ids(&scene.state),
        handed_over_again: gateway.stderr_lines_with(HANDED_OVER_AGAIN_LINE),
        held_its_input: gateway.stderr_lines_with(HELD_ITS_INPUT_LINE),
        admitted_now: gateway.stderr_lines_with(ADMITTED_NOW_LINE),
        not_handed_over_again: gateway.stderr_lines_with(NOT_HANDED_OVER_AGAIN_LINE),
        completed_from_the_answer: gateway.stderr_lines_with(COMPLETED_FROM_THE_ANSWER_LINE),
    };
    gateway.say(format!(
        "after the second boot: requests since the kill that start from a notice: {} (under \
         the revision: {}); the ledger's record: {:?}; stored inputs (ids, open): {:?}; the \
         pursuit's lines: handed over again {} (the session held the input {}, admitted it \
         now {}), not handed over again {}, completion recorded from the session's answer {}",
        read.notice_requests,
        read.revised_notice_requests,
        read.record,
        read.inputs,
        read.handed_over_again,
        read.held_its_input,
        read.admitted_now,
        read.not_handed_over_again,
        read.completed_from_the_answer
    ));
    read
}

/// KILL ROW (b): the kill comes after the admission is committed, with its
/// turn not begun. A prompt turn is held at the model; the host's revision
/// starts a turn whose continuation is admitted and waits behind it; the
/// ledger reads "started" and the runtime store holds the open input. The
/// process is killed.
///
/// The return of the admission to the pursuit cannot be cut on this rig: no
/// control stands between the store's commit and the answer. The pursuit
/// keeps nothing from that answer but a task that waits for the turn's end,
/// so a process killed right after the commit leaves the same stored state
/// as this row's kill: the record started, the input stored, its turn not
/// begun.
///
/// How the row knows the turn had not begun: at the kill the store holds
/// the continuation's input in the state "queued". It was admitted and
/// never staged, so no model request of it had left the process, and the
/// model saw no request from a notice since the prompt was sent.
///
/// The second boot hands the outstanding start over again. The session
/// holds that attempt's input and takes no second one: one turn from a
/// notice runs under the revision, the turn's first, no further input is
/// stored, and the record reads "weighed" under the count of starts it
/// held at the kill.
///
/// The held prompt turn is another matter and is not this row's reading:
/// it is an ordinary prompt whose request had left the process, and the
/// runtime's recovery sends it again after the second boot. The row prints
/// that and asserts nothing on it.
#[test]
fn kill_b_an_admitted_start_whose_turn_had_not_begun_takes_one_turn_after_the_second_boot() {
    let row = "kill-b";
    let KillRow {
        scene,
        mut gateway,
        goal,
        status: status_before,
        record: record_before,
    } = kill_row_setup(row);

    scene.model.hold_requests_carrying(HELD_PROMPT);
    let before_prompt = scene.model.seen();
    let ticket = gateway.send_tracked(HELD_PROMPT);
    let prompt_held = gateway.eventually(WAKE_WAIT, || {
        scene.model.requests()[before_prompt..]
            .iter()
            .any(|request| last_message(request).contains(HELD_PROMPT))
    });
    gateway.say(format!(
        "the prompt turn (ticket {ticket}) reached the model and is held there: {prompt_held}"
    ));
    gateway.revise(&goal.item_id, REVISED);
    let admitted = gateway.eventually(Duration::from_secs(45), || {
        open_continuation_under(&scene.state, REVISED)
    });
    let record_at_kill = gateway.ledger_record(&goal.binding_id, "at the kill");
    read_store(row, "boot-1", &scene.state, "at the kill");
    let requests_at_kill = scene.print_requests("boot-1", before_prompt).len();
    let no_turn_begun = notice_starts(&scene.model.requests(), before_prompt).is_empty();
    let continuation = open_revised_notice_input(&scene.state);
    let continuation_state = continuation
        .as_deref()
        .and_then(|input_id| stored_input_state(&scene.state, input_id));
    let inputs_at_kill = stored_input_ids(&scene.state);
    gateway.say(format!(
        "at the kill: the continuation under the revision is stored and open: {admitted} \
         (its input: {continuation:?}, in the state {continuation_state:?}; stored inputs, \
         open: {inputs_at_kill:?}); no turn from a notice has begun: {no_turn_begun}; the \
         record: {record_at_kill:?}"
    ));
    assert!(
        prompt_held
            && admitted
            && no_turn_begun
            && continuation_state.as_deref() == Some("queued")
            && inputs_at_kill.is_some()
            && record_at_kill.as_ref().is_some_and(
                |record| record.is_started() && record.starts == record_before.starts + 1
            ),
        "scene: the row's scene did not come about (a held prompt turn, one open stored \
         continuation under the revision, no turn from a notice, the record started under one \
         more start), so the process was not killed\n{}",
        gateway.stderr_tail()
    );
    let record_at_kill = record_at_kill.expect("checked above");

    kill_now(gateway);
    scene.model.release();
    let mut gateway = scene.boot("boot-2", Switch::On);
    let turn_came = gateway.eventually(RECOVERY_WAIT, || {
        !revised_notice_requests(&scene.model.requests(), requests_at_kill).is_empty()
    });
    let settled = gateway.eventually(RECOVERY_WAIT, || settled_input_rows(&scene.state).is_some());
    gateway.settle(SETTLE);
    // The pursuit's lines reach this process on another pipe than what the
    // row has waited for. Once the turn has come and its input is settled,
    // the row waits for the two lines it expects before the read.
    if turn_came && settled {
        let again = stderr_line_counter(&gateway, &[HANDED_OVER_AGAIN_LINE]);
        let held = stderr_line_counter(&gateway, &[HELD_ITS_INPUT_LINE]);
        let _ = gateway.eventually(LOG_LINE_WAIT, || again() >= 1 && held() >= 1);
    }
    let after = read_after_the_second_boot(&scene, &mut gateway, &goal, requests_at_kill);
    gateway.shutdown_best_effort();

    assert!(
        turn_came && settled,
        "(b) the admitted continuation must take its turn after the second boot and every \
         stored input must end: a turn came {turn_came}, the store settled {settled}"
    );
    assert_eq!(
        (after.notice_requests, after.revised_notice_requests),
        (1, 1),
        "(b) exactly one turn from a notice after the second boot, under the revision"
    );
    assert_eq!(
        after.inputs,
        inputs_at_kill.map(|(ids, _)| (ids, 0)),
        "(b) the stored inputs are the ones the store held at the kill, none open: the \
         session took no second input for the attempt"
    );
    assert_eq!(
        after.record,
        Some(LedgerRecord {
            record: "weighed".to_string(),
            starts: record_at_kill.starts,
        }),
        "(b) the record reads weighed under the count of starts it held at the kill"
    );
    assert_eq!(
        (
            after.handed_over_again,
            after.held_its_input,
            after.admitted_now
        ),
        (1, 1, 0),
        "(b) the second boot hands the outstanding start over again exactly once, and the \
         session answers that it holds the input: nothing is put into it"
    );
    assert_eq!(
        status_before["session_id"], after.status["session_id"],
        "(b) the member's session is the one before the kill"
    );
}

/// KILL ROW (c): the kill comes during the run. The host's revision starts
/// a turn, its request is held at the model and the ledger reads "started".
/// The turn's input is staged: its model request has left the process. The
/// process is killed.
///
/// The rule the row holds the second boot to: a model request that left the
/// process is not sent again, and a start whose request may have been
/// issued is never read as one that started nothing. After the kill no
/// further request carries the turn's notice; the session takes no second
/// input for the attempt; no second start is recorded for it; and the start
/// is recorded as ended incomplete under the count it held at the kill.
///
/// The second boot hands the outstanding start over again under the same
/// key, and the session answers that it holds the input. That hand-over
/// puts nothing into the session. The session's own runtime stages the
/// input it holds a second time; that stage is no first dispatch of the
/// started turn, so its executor refuses it before any model request and
/// writes nothing. The input ends abandoned at its attempt cap, and the
/// pursuit, told of that end, hands the ledger what the session's runtime
/// holds of the input: it was staged, so the start ended incomplete.
///
/// ONE LATER ACTION ON THE ORIGINAL CLAIM, after the kill. The colleague,
/// which pursues nothing, then revises the item through its own WorkGraph
/// tools: a write the ledger names, made after the restart. It gets
/// exactly one turn of the pursuer, from a notice under the item as the
/// colleague left it; that turn is told that an earlier turn ended
/// without completing; one more start is counted; and the item's claim is
/// the one made before the kill. Of the four outcomes that are kept
/// apart, this row shows the two of the kill; the stop row shows the two
/// of the ordinary stop. A named write made BEFORE the kill is not this
/// row's.
#[test]
fn kill_c_a_start_whose_turn_ran_at_the_kill_sends_no_request_again_after_the_second_boot() {
    let row = "kill-c";
    let KillRow {
        scene,
        mut gateway,
        goal,
        status: status_before,
        record: record_before,
    } = kill_row_setup(row);

    scene.model.hold_requests_carrying(REVISED);
    let before_revision = scene.model.seen();
    gateway.revise(&goal.item_id, REVISED);
    let running = gateway.eventually(WAKE_WAIT, || {
        !revised_notice_requests(&scene.model.requests(), before_revision).is_empty()
    });
    let record_at_kill = gateway.ledger_record(&goal.binding_id, "at the kill");
    let item_at_kill = gateway.read_item(&goal.item_id, "at the kill");
    read_store(row, "boot-1", &scene.state, "at the kill");
    let requests_at_kill = scene.print_requests("boot-1", before_revision).len();
    let held_requests = revised_notice_requests(&scene.model.requests(), before_revision).len();
    let turn_input = open_revised_notice_input(&scene.state);
    let turn_input_state = turn_input
        .as_deref()
        .and_then(|input_id| stored_input_state(&scene.state, input_id));
    let inputs_at_kill = stored_input_ids(&scene.state);
    gateway.say(format!(
        "at the kill: the turn's request is held at the model: {running} (requests under the \
         revision: {held_requests}); the turn's input: {turn_input:?}, in the state \
         {turn_input_state:?}; stored inputs, open: {inputs_at_kill:?}; the record: \
         {record_at_kill:?}"
    ));
    assert!(
        running
            && held_requests == 1
            && turn_input.is_some()
            && inputs_at_kill.is_some()
            && record_at_kill.as_ref().is_some_and(
                |record| record.is_started() && record.starts == record_before.starts + 1
            ),
        "scene: the row's scene did not come about (one request of the turn held at the model, \
         its one input open, the record started under one more start), so the process was not \
         killed\n{}",
        gateway.stderr_tail()
    );
    let record_at_kill = record_at_kill.expect("checked above");

    kill_now(gateway);
    scene.model.release();
    let mut gateway = scene.boot("boot-2", Switch::On);
    gateway.settle(CONTROL_QUIET);
    // The held input is staged again, refused before any request and
    // abandoned at its cap; the pursuit records the end once the session's
    // runtime holds that terminal.
    let ended_incomplete = gateway.eventually(RECOVERY_WAIT, || {
        ledger_record_in_file(&scene.state, &goal.binding_id)
            .is_ok_and(|record| record.record == "ended_incomplete")
    });
    let after = read_after_the_second_boot(&scene, &mut gateway, &goal, requests_at_kill);
    let requests_since_kill = scene.model.seen() - requests_at_kill;
    gateway.say(format!(
        "after the second boot and {CONTROL_QUIET:?}: model requests since the kill: \
         {requests_since_kill}, of which from the turn's notice: {}; the record came to read \
         \"ended incomplete\" within {RECOVERY_WAIT:?}: {ended_incomplete}; the record: {:?}",
        after.revised_notice_requests, after.record
    ));
    let stderr_tail = gateway.stderr_tail();
    // A later write the ledger names, made after the restart: read only
    // when the start has been recorded as ended incomplete, and asserted
    // on after the readings of the old request.
    let later = ended_incomplete
        .then(|| a_colleagues_own_tool_write(&scene, &mut gateway, &goal, "boot-2"));
    gateway.shutdown_best_effort();

    assert_eq!(
        (after.notice_requests, after.revised_notice_requests),
        (0, 0),
        "(c) the turn's model request left the process before the kill: no request carries \
         its notice after the second boot"
    );
    assert_eq!(
        after.inputs.as_ref().map(|(ids, _)| ids),
        inputs_at_kill.as_ref().map(|(ids, _)| ids),
        "(c) the session takes no second input for the attempt"
    );
    assert_eq!(
        after.admitted_now, 0,
        "(c) a second hand-over puts nothing into a session that holds the input"
    );
    assert_eq!(
        after.record.as_ref().map(|record| record.starts),
        Some(record_at_kill.starts),
        "(c) no second start is recorded for the attempt"
    );
    assert!(
        ended_incomplete
            && after
                .record
                .as_ref()
                .is_some_and(|record| record.record == "ended_incomplete"),
        "(c) a start whose request left the process is recorded as ended incomplete, never as \
         one that started nothing: {:?}\n{stderr_tail}",
        after.record
    );
    assert_eq!(
        status_before["session_id"], after.status["session_id"],
        "(c) the member's session is the one before the kill"
    );

    let later = later.expect("the later write is made once the start ended incomplete");
    assert!(
        later.revised(),
        "scene: the colleague's own tool call did not revise the item: before {}, after {}",
        later.item_before,
        later.item_after
    );
    assert_eq!(
        later.wakes.len(),
        1,
        "(c) a named write after the incomplete end gets exactly one turn"
    );
    assert!(
        last_message(&later.requests[later.wakes[0]]).contains(LATER),
        "(c) that turn starts under the item as the colleague left it: {}",
        digest(later.wakes[0], &later.requests[later.wakes[0]])
    );
    assert!(
        later.told_of_the_end,
        "(c) that turn is told that an earlier turn for the work ended without completing: {}",
        digest(later.wakes[0], &later.requests[later.wakes[0]])
    );
    assert!(
        later.names_the_colleague_and_not_the_claims_owner(&goal),
        "(c) the later write is named for a distinct writer: the gateway names the colleague by \
         its own key, which is not the key that owns the claim: writer {}, marked at {}, the \
         colleague's key {}, the claim's owner key {}",
        later.writer,
        later.marked_item_revision,
        later.colleagues_key,
        goal.owner_key
    );
    assert_eq!(
        later.claimed_and_released,
        Some((1, 0)),
        "(c) no reclaim: the ledger holds the one claim made before the kill and no release"
    );
    assert_eq!(
        later.record.map(|record| record.starts),
        Some(record_at_kill.starts + 1),
        "(c) one more start is counted for the named write, and no other"
    );
    assert_eq!(
        later.item_after["claim"], item_at_kill["claim"],
        "(c) the later turn is taken on the claim that was made before the kill"
    );
    assert!(
        the_claim_is_the_members_and_unexpired(&later.item_after, &goal),
        "(c) at the later action the claim is in the member's own key and its lease has not \
         run out, with no expiry observed: {}",
        later.item_after["claim"]
    );
}

/// KILL ROW (c2): the kill comes during the run, and a later write of the
/// item waits behind it. The host's revision starts a turn, its request is
/// held at the model and the ledger reads "started"; the host then revises
/// the item once more. That write starts nothing while the first turn is
/// outstanding: it waits behind it. The process is killed.
///
/// The rule the row holds the second boot to is row (c)'s: the first turn's
/// model request left the process, so no request carries its notice after
/// the kill, and no second input is admitted for its attempt. Nothing
/// says that its run completed, so no completion is recorded for it: the
/// session answers a second hand-over as holding the input, and its
/// receipt of that input is not one of a completed run. The session's
/// runtime stages the held input again, the executor refuses it before any
/// model call, the input ends abandoned at its attempt cap, and the start
/// is recorded as ended incomplete under the count it held at the kill.
///
/// The later write is an obligation of its own, and it was made through
/// the host's stdin door, which names nobody. After an incomplete end a
/// write nobody is named for owes no turn: no turn starts under the later
/// text, no input is stored for one, and the goal waits for a named
/// writer's write or an operator's acknowledgment.
#[test]
fn kill_c2_a_write_behind_a_turn_that_ran_at_the_kill_sends_no_request_of_that_turn_again() {
    let row = "kill-c2";
    let KillRow {
        scene,
        mut gateway,
        goal,
        status: status_before,
        record: record_before,
    } = kill_row_setup(row);

    scene.model.hold_requests_carrying(REVISED);
    let before_revision = scene.model.seen();
    gateway.revise(&goal.item_id, REVISED);
    let running = gateway.eventually(WAKE_WAIT, || {
        !revised_notice_requests(&scene.model.requests(), before_revision).is_empty()
    });
    let turn_input = open_revised_notice_input(&scene.state);
    // The write behind the running turn.
    gateway.revise(&goal.item_id, LATER);
    gateway.settle(SETTLE);
    let record_at_kill = gateway.ledger_record(&goal.binding_id, "at the kill");
    let item_at_kill = gateway.read_item(&goal.item_id, "at the kill");
    read_store(row, "boot-1", &scene.state, "at the kill");
    let requests_at_kill = scene.print_requests("boot-1", before_revision).len();
    let inputs_at_kill = stored_input_ids(&scene.state);
    let later_requests_at_kill = scene.model.requests()[before_revision..]
        .iter()
        .filter(|request| last_message(request).contains(LATER))
        .count();
    gateway.print_stderr("at the kill");
    gateway.say(format!(
        "at the kill: the first turn's request is held at the model: {running}; its input: \
         {turn_input:?}; requests since the first revision: {}; requests under the later text: \
         {later_requests_at_kill}; stored inputs, open: {inputs_at_kill:?}; the record: \
         {record_at_kill:?}; the item's description is the later text: {}",
        requests_at_kill - before_revision,
        item_at_kill["description"] == LATER
    ));
    assert!(
        running
            && turn_input.is_some()
            && requests_at_kill - before_revision == 1
            && later_requests_at_kill == 0
            && item_at_kill["description"] == LATER
            && record_at_kill.as_ref().is_some_and(
                |record| record.is_started() && record.starts == record_before.starts + 1
            ),
        "scene: the row's scene did not come about (one request of the first turn held at the \
         model, the item revised once more behind it, no request under the later text, the \
         record started under one more start), so the process was not killed\n{}",
        gateway.stderr_tail()
    );
    let record_at_kill = record_at_kill.expect("checked above");

    kill_now(gateway);
    scene.model.release();
    let mut gateway = scene.boot("boot-2", Switch::On);
    // The first turn's held input is staged again, refused before any
    // request and abandoned at its cap; the pursuit records the end once
    // the session's runtime holds that terminal, and asks about the later
    // write then.
    let ended_incomplete = gateway.eventually(RECOVERY_WAIT, || {
        ledger_record_in_file(&scene.state, &goal.binding_id)
            .is_ok_and(|record| record.record == "ended_incomplete")
    });
    gateway.settle(CONTROL_QUIET);
    let after = read_after_the_second_boot(&scene, &mut gateway, &goal, requests_at_kill);
    let requests = scene.model.requests();
    let later_turns = notice_starts(&requests, requests_at_kill)
        .into_iter()
        .filter(|index| last_message(&requests[*index]).contains(LATER))
        .count();
    let new_inputs = after
        .inputs
        .as_ref()
        .zip(inputs_at_kill.as_ref())
        .map(|((after, _), (at_kill, _))| after.len().saturating_sub(at_kill.len()));
    gateway.say(format!(
        "after the second boot: requests from the first turn's notice: {}; the record came to \
         read \"ended incomplete\" within {RECOVERY_WAIT:?}: {ended_incomplete}; turns from a \
         notice under the later text: {later_turns}; stored inputs more than at the kill: \
         {new_inputs:?}; the record: {:?}",
        after.revised_notice_requests, after.record
    ));
    let stderr_tail = gateway.stderr_tail();
    gateway.shutdown_best_effort();

    assert_eq!(
        after.revised_notice_requests, 0,
        "(c2) the first turn's model request left the process before the kill: no request \
         carries its notice after the second boot"
    );
    assert_eq!(
        after.completed_from_the_answer, 0,
        "(c2) nothing says the first turn's run completed: no completion is recorded for it"
    );
    assert!(
        ended_incomplete
            && after.record.as_ref().is_some_and(|record| {
                record.record == "ended_incomplete" && record.starts == record_at_kill.starts
            }),
        "(c2) the first turn's start is recorded as ended incomplete under the count it held \
         at the kill: at the kill {record_at_kill:?}, after {:?}\n{stderr_tail}",
        after.record
    );
    assert_eq!(
        later_turns, 0,
        "(c2) the later write names nobody: after the incomplete end it starts no turn"
    );
    assert_eq!(
        (new_inputs, after.admitted_now),
        (Some(0), 0),
        "(c2) no second input is admitted for the first turn's attempt, and none is stored \
         for the later write"
    );
    assert_eq!(
        status_before["session_id"], after.status["session_id"],
        "(c2) the member's session is the one before the kill"
    );
}

/// KILL ROW (d): the kill comes after the run and before its completion is
/// recorded. The turn's request is held at the model; this test takes the
/// WorkGraph store's write lock; the model answers. The turn returns, its
/// executor cannot record the completion while the lock is held, and the
/// runtime then commits the run: the input reads consumed and the record
/// still reads "started". The process is killed, and only then is the lock
/// given up.
///
/// The second boot hands the outstanding start over again. The session
/// answers for the input it holds, which a completed run consumed, and the
/// pursuit records the completion from that answer. No turn runs: the model
/// sees no request after the kill. A later revision then starts exactly one
/// turn, which shows the record is not left started.
#[test]
fn kill_d_a_run_that_ended_with_its_completion_unrecorded_is_completed_with_no_second_run() {
    let row = "kill-d";
    let KillRow {
        scene,
        mut gateway,
        goal,
        status: status_before,
        record: record_before,
    } = kill_row_setup(row);

    scene.model.hold_requests_carrying(REVISED);
    let before_revision = scene.model.seen();
    gateway.revise(&goal.item_id, REVISED);
    let running = gateway.eventually(WAKE_WAIT, || {
        !revised_notice_requests(&scene.model.requests(), before_revision).is_empty()
    });
    let record_while_running = gateway.ledger_record(&goal.binding_id, "with the turn held");
    let turn_input = open_revised_notice_input(&scene.state);
    gateway.say(format!("the turn's stored input: {turn_input:?}"));
    assert!(
        running
            && turn_input.is_some()
            && record_while_running.as_ref().is_some_and(
                |record| record.is_started() && record.starts == record_before.starts + 1
            ),
        "scene: the turn under the revision did not reach the model with the record started \
         under one more start, so no lock was taken and the process was not killed\n{}",
        gateway.stderr_tail()
    );
    let record_while_running = record_while_running.expect("checked above");
    let turn_input = turn_input.expect("checked above");

    // The hold: from here until the process is dead nothing can be written
    // to the WorkGraph store. The gateway is asked for nothing under it.
    let hold =
        RuntimeStoreHold::take_on(&scene.state, "workgraph.sqlite3").unwrap_or_else(|error| {
            panic!(
                "scene: the WorkGraph store's write lock was not taken, so the model was not \
                 released and the process was not killed: {error}\n{}",
                gateway.stderr_tail()
            )
        });
    let refused_at_lock = hold.refuses_a_second_writer();
    gateway.say(format!(
        "THE HOLD: write lock taken on {} by a connection of this test; a second writer is \
         refused it at once: {refused_at_lock:?}",
        hold.path.display()
    ));
    scene.model.release();
    // The executor waits for the store's lock for as long as its busy
    // timeout, then leaves the start recorded, and the run is committed.
    let consumed = gateway.eventually(Duration::from_secs(150), || {
        stored_input_ended(&scene.state, &turn_input)
    });
    let inputs_at_kill = stored_input_ids(&scene.state);
    let end_not_recorded = gateway.stderr_lines_with(END_NOT_RECORDED_LINE);
    let record_at_kill = ledger_record_in_file(&scene.state, &goal.binding_id);
    let refused_at_kill = hold.refuses_a_second_writer();
    read_store(row, "boot-1", &scene.state, "at the kill");
    let requests_at_kill = scene.print_requests("boot-1", before_revision).len();
    gateway.print_stderr("at the kill");
    gateway.say(format!(
        "at the kill: the turn's input reads consumed: {consumed}; the executor said that the \
         turn's end was not recorded: {end_not_recorded} time(s); the record in the store's \
         file: {record_at_kill:?}; a second writer is still refused the lock: {refused_at_kill:?}"
    ));
    assert!(
        refused_at_lock == Ok(true)
            && refused_at_kill == Ok(true)
            && consumed
            && record_at_kill.as_ref() == Ok(&record_while_running),
        "scene: the row's scene did not come about under the lock (the hold in force, the \
         turn's input consumed, the record still started under the same count), so the process \
         was not killed\n{}",
        gateway.stderr_tail()
    );

    kill_now(gateway);
    let released = hold.release();
    say(
        row,
        format!("[between] the lock is given up after the kill, nothing written: {released:?}"),
    );
    assert!(released.is_ok(), "scene: the lock was not given up cleanly");
    let record_between = ledger_record_in_file(&scene.state, &goal.binding_id);
    say(
        row,
        format!("[between] the record with no process running: {record_between:?}"),
    );

    let mut gateway = scene.boot("boot-2", Switch::On);
    let completed = gateway.eventually(RECOVERY_WAIT, || {
        ledger_record_in_file(&scene.state, &goal.binding_id)
            .is_ok_and(|record| record.is_weighed())
    });
    gateway.settle(SETTLE);
    // The pursuit's lines reach this process on another pipe than the file
    // the row has waited for. Once the record reads weighed, the row waits
    // for the three lines it expects before the read.
    if completed {
        let again = stderr_line_counter(&gateway, &[HANDED_OVER_AGAIN_LINE]);
        let held = stderr_line_counter(&gateway, &[HELD_ITS_INPUT_LINE]);
        let recorded = stderr_line_counter(&gateway, &[COMPLETED_FROM_THE_ANSWER_LINE]);
        let _ = gateway.eventually(LOG_LINE_WAIT, || {
            again() >= 1 && held() >= 1 && recorded() >= 1
        });
    }
    let after = read_after_the_second_boot(&scene, &mut gateway, &goal, requests_at_kill);
    let requests_since_kill = scene.model.seen() - requests_at_kill;

    // The control: the record is not left started, so the next revision
    // starts exactly one turn.
    let before_later = scene.model.seen();
    gateway.revise(&goal.item_id, LATER);
    let later_woke = gateway.eventually(WAKE_WAIT, || {
        let requests = scene.model.requests();
        notice_starts(&requests, before_later)
            .iter()
            .any(|index| last_message(&requests[*index]).contains(LATER))
    });
    let later_ended =
        later_woke && gateway.eventually(WAKE_WAIT, || settled_input_rows(&scene.state).is_some());
    gateway.settle(SETTLE);
    let later_turns = notice_starts(&scene.print_requests("boot-2", before_later), before_later);
    let record_at_end = gateway.ledger_record(&goal.binding_id, "after the later revision");
    gateway.print_stderr("after the later revision");
    gateway.shutdown_best_effort();

    assert!(
        completed,
        "(d) the record must read weighed after the second boot, with no write and no prompt"
    );
    assert_eq!(
        (requests_since_kill, after.notice_requests),
        (0, 0),
        "(d) no turn runs after the second boot: the model sees no request"
    );
    assert_eq!(
        after.inputs, inputs_at_kill,
        "(d) the stored inputs are the ones the store held at the kill, none open: no second \
         input for the attempt"
    );
    assert_eq!(
        after.record,
        Some(LedgerRecord {
            record: "weighed".to_string(),
            starts: record_while_running.starts,
        }),
        "(d) the record reads weighed under the count of starts it held at the kill"
    );
    assert_eq!(
        (after.held_its_input, after.admitted_now),
        (1, 0),
        "(d) the session answers that it holds the input: nothing is put into it"
    );
    assert_eq!(
        (after.handed_over_again, after.completed_from_the_answer),
        (1, 1),
        "(d) the second boot hands the outstanding start over again once, and records the \
         completion once from the session's answer"
    );
    assert_eq!(
        status_before["session_id"], after.status["session_id"],
        "(d) the member's session is the one before the kill"
    );
    assert!(
        later_ended && later_turns.len() == 1,
        "(d) control: a later revision starts exactly one turn, which ends: turns \
         {later_turns:?}, ended {later_ended}"
    );
    assert_eq!(
        record_at_end,
        Some(LedgerRecord {
            record: "weighed".to_string(),
            starts: record_while_running.starts + 1,
        }),
        "(d) control: the later revision's turn is one more start, and it is weighed"
    );
}

/// KILL ROW (e): the member is reset while its turn runs, and is on a new
/// session at the second boot. The host's revision starts a turn and its
/// request is held at the model: the ledger reads "started" for the
/// member's first session. The host resets the identity while that turn
/// runs, which gives it a new session; the turn's input is abandoned with
/// its run. The turn's request had left the process, so what it did is not
/// known: the pursuit, told of the turn's end, reads what the first
/// session's runtime holds of that input and the start is recorded as ended
/// incomplete, under the same count. The process is killed.
///
/// The second boot's pass finds no start outstanding: nothing is handed
/// over again and nothing is asked of the machine for a second hand-over,
/// no turn runs on the member's new session, and the record stays "ended
/// incomplete" under the same count, for a named writer's write or an
/// operator's acknowledgment.
#[test]
fn kill_e_a_start_cut_by_a_reset_of_its_member_is_ended_incomplete_and_never_handed_over_again() {
    let row = "kill-e";
    let KillRow {
        scene,
        mut gateway,
        goal,
        status: status_before,
        record: record_before,
    } = kill_row_setup(row);

    scene.model.hold_requests_carrying(REVISED);
    let before_revision = scene.model.seen();
    gateway.revise(&goal.item_id, REVISED);
    let running = gateway.eventually(WAKE_WAIT, || {
        !revised_notice_requests(&scene.model.requests(), before_revision).is_empty()
    });
    let record_while_running = gateway.ledger_record(&goal.binding_id, "with the turn held");

    // The identity is given a new session while its turn is held.
    let reset = gateway.try_request("meta/reset", json!({ "identity": identity() }), RPC_TIMEOUT);
    gateway.say(format!(
        "host call meta/reset of the identity, with its turn held at the model: {}",
        reset.as_ref().map_or_else(
            || "NO ANSWER".to_string(),
            |answer| head(&answer.to_string(), 400)
        )
    ));
    let reset_answered = reset
        .as_ref()
        .is_some_and(|answer| answer.get("error").is_none());
    // The held request is let go: its run is gone, so its answer reaches
    // nobody. A run that still lived would end here and be read below.
    scene.model.release();
    // The pursuit records the end once the first session's runtime holds
    // the terminal of the turn's input.
    let ended_incomplete = gateway.eventually(WAKE_WAIT, || {
        ledger_record_in_file(&scene.state, &goal.binding_id)
            .is_ok_and(|record| record.record == "ended_incomplete")
    });
    gateway.settle(SETTLE);
    gateway.print_stderr("after the reset");
    let status_after_reset = if reset_answered {
        gateway.read_status("after the reset")
    } else {
        Value::Null
    };
    let record_at_kill = ledger_record_in_file(&scene.state, &goal.binding_id);
    read_store(row, "boot-1", &scene.state, "at the kill");
    let requests_at_kill = scene.print_requests("boot-1", before_revision).len();
    let new_session = !status_after_reset["session_id"].is_null()
        && status_after_reset["session_id"] != status_before["session_id"];
    gateway.say(format!(
        "at the kill: the turn under the revision reached the model: {running}; the record \
         while it was held: {record_while_running:?}; the reset answered without an error: \
         {reset_answered}; the identity's session before {} and now {}: another one: \
         {new_session}; the record came to read \"ended incomplete\": {ended_incomplete}; the \
         record in the store's file: {record_at_kill:?}",
        status_before["session_id"], status_after_reset["session_id"],
    ));
    assert!(
        running
            && reset_answered
            && new_session
            && record_while_running.as_ref().is_some_and(
                |record| record.is_started() && record.starts == record_before.starts + 1
            ),
        "scene: the row's scene did not come about (a turn held at the model with the record \
         started under one more start, the identity reset to another session), so the process \
         was not killed\n{}",
        gateway.stderr_tail()
    );
    let record_while_running = record_while_running.expect("checked above");
    assert!(
        ended_incomplete
            && record_at_kill.as_ref().is_ok_and(|record| {
                record.record == "ended_incomplete" && record.starts == record_while_running.starts
            }),
        "(e) the start whose turn the reset cut is recorded as ended incomplete under the same \
         count before the kill: while it ran {record_while_running:?}, at the kill \
         {record_at_kill:?}\n{}",
        gateway.stderr_tail()
    );
    let record_at_kill = record_at_kill.expect("checked above");

    kill_now(gateway);
    let mut gateway = scene.boot("boot-2", Switch::On);
    gateway.settle(CONTROL_QUIET);
    let after = read_after_the_second_boot(&scene, &mut gateway, &goal, requests_at_kill);
    let said_another_target =
        gateway.stderr_lines_with_both(NOT_HANDED_OVER_AGAIN_LINE, "AnotherTarget");
    gateway.say(format!(
        "the pursuit's lines that say the start is not handed over again because it was \
         recorded for another target: {said_another_target}"
    ));
    gateway.shutdown_best_effort();

    assert_eq!(
        after.status["session_id"], status_after_reset["session_id"],
        "(e) the member holds the session the reset gave it"
    );
    assert_eq!(
        after.notice_requests, 0,
        "(e) no turn runs after the second boot for the start that ended incomplete"
    );
    assert_eq!(
        (
            after.handed_over_again,
            after.not_handed_over_again,
            said_another_target
        ),
        (0, 0, 0),
        "(e) no start is outstanding at the second boot: nothing is handed over again and the \
         machine is not asked for a second hand-over"
    );
    assert_eq!(
        after.record,
        Some(record_at_kill),
        "(e) the record stays ended incomplete under the same count"
    );
}

/// A member the host makes on the mob under its own id after the goal that
/// is bound to its key: the member of kill row (f).
const LATE_MEMBER: &str = "plain-late";

/// KILL ROW (f), kept distinct: a turn that is owed with no start recorded.
/// The host makes a goal bound, in the owner form, to the key of a member
/// that does not exist yet, and claims the item in that key: the ledger's
/// record owes the first turn, the pursuit finds nobody to ask for, and no
/// start is recorded. The host then makes the member, which is no WorkGraph
/// write and starts nothing. The process is killed.
///
/// The second boot's pass asks about the binding: the turn is owed and no
/// start stands, so the first start is recorded and handed over, once. One
/// turn from a notice runs, and the record reads "weighed" under one start.
/// Nothing is handed over again: no start was outstanding.
#[test]
fn kill_f_a_turn_owed_with_no_start_recorded_starts_once_after_the_second_boot() {
    let row = "kill-f";
    say(
        row,
        format!("gateway binary: {}", gateway_binary().display()),
    );
    say_scene(row);
    let scene = Scene::new(row, "boot-1");
    let mut gateway = scene.boot("boot-1", Switch::On);

    let late_key = json!({ "kind": "agent", "id": format!("mob/{MOB_ID}/agent/{LATE_MEMBER}") });
    let created = gateway.call(
        "meta/workgraph/goal/create",
        json!({
            "title": "watch the queue",
            "description": ORIGINAL,
            "target": { "kind": "owner", "owner_key": late_key },
        }),
    );
    let goal = Goal {
        item_id: created["item"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("goal/create returned no item id: {created}"))
            .to_string(),
        binding_id: created["attention"]["binding_id"]
            .as_str()
            .unwrap_or_else(|| panic!("goal/create returned no binding id: {created}"))
            .to_string(),
        owner_key: created["attention"]["target"]["owner_key"].clone(),
    };
    gateway.say(format!(
        "host write meta/workgraph/goal/create onto the key {late_key}: item={} binding={} \
         mode={}",
        goal.item_id, goal.binding_id, created["attention"]["mode"]
    ));
    let item = gateway.read_item(&goal.item_id, "before the claim");
    let claimed = gateway.call(
        "meta/workgraph/claim",
        json!({
            "id": goal.item_id,
            "expected_revision": item["revision"],
            "owner": goal.owner_key,
            "lease_seconds": 3600
        }),
    );
    gateway.say(format!(
        "host write meta/workgraph/claim in the key {}: item revision -> {}",
        goal.owner_key, claimed["item"]["revision"]
    ));
    gateway.settle(SETTLE);
    let made = gateway.call(
        "meta/ensure_member",
        json!({ "role": "specialist", "agent_identity": LATE_MEMBER }),
    );
    gateway.say(format!(
        "host call meta/ensure_member {LATE_MEMBER}: {}",
        head(&made.to_string(), 200)
    ));
    gateway.settle(CONTROL_QUIET);
    let record_at_kill = gateway.ledger_record(&goal.binding_id, "at the kill");
    let item_at_kill = gateway.read_item(&goal.item_id, "at the kill");
    read_store(row, "boot-1", &scene.state, "at the kill");
    let requests_at_kill = scene.print_requests("boot-1", 0).len();
    gateway.print_stderr("at the kill");
    gateway.say(format!(
        "at the kill: model requests seen: {requests_at_kill}; the record: {record_at_kill:?}"
    ));
    assert!(
        requests_at_kill == 0
            && !item_at_kill["claim"].is_null()
            && record_at_kill
                .as_ref()
                .is_some_and(|record| !record.is_started()
                    && !record.is_weighed()
                    && record.starts == 0),
        "scene: the row's scene did not come about (a claimed item, no request at the model, \
         a record that is neither started nor weighed and counts no start), so the process was \
         not killed\n{}",
        gateway.stderr_tail()
    );

    kill_now(gateway);
    let mut gateway = scene.boot("boot-2", Switch::On);
    let turn_came = gateway.eventually(RECOVERY_WAIT, || {
        !notice_starts(&scene.model.requests(), requests_at_kill).is_empty()
    });
    let settled = turn_came
        && gateway.eventually(WAKE_WAIT, || {
            settled_input_rows(&scene.state).is_some_and(|rows| rows >= 1)
        });
    gateway.settle(SETTLE);
    let after = read_after_the_second_boot(&scene, &mut gateway, &goal, requests_at_kill);
    let item_after = gateway.read_item(&goal.item_id, "after the second boot");
    gateway.shutdown_best_effort();

    assert!(
        turn_came && settled,
        "(f) the owed turn must start after the second boot, with no write and no prompt, and \
         end: a turn came {turn_came}, the store settled {settled}"
    );
    assert_eq!(
        after.notice_requests, 1,
        "(f) exactly one turn from a notice after the second boot"
    );
    assert_eq!(
        after.record,
        Some(LedgerRecord {
            record: "weighed".to_string(),
            starts: 1,
        }),
        "(f) the record reads weighed under its first start"
    );
    assert_eq!(
        (after.handed_over_again, after.not_handed_over_again),
        (0, 0),
        "(f) no start was outstanding: nothing is asked to be handed over again"
    );
    assert_eq!(
        item_at_kill["claim"], item_after["claim"],
        "(f) the claim is the one made before the kill"
    );
}

impl Gateway {
    /// Stop the gateway in the ordinary way: ask for an orderly shutdown
    /// and wait for the process to exit by itself. Answers whether the
    /// shutdown was answered without an error and whether the process
    /// exited within the wait.
    fn stop_in_order(&mut self) -> (bool, bool) {
        let answer = self.try_request("meta/shutdown", json!({}), SHUTDOWN_TIMEOUT);
        let answered = answer
            .as_ref()
            .is_some_and(|answer| answer.get("error").is_none());
        self.say(format!(
            "stop mode: an orderly shutdown (meta/shutdown), no kill: {}",
            answer.map_or_else(
                || "NO ANSWER".to_string(),
                |answer| head(&answer.to_string(), 200)
            )
        ));
        drop(self.stdin.take());
        let start = Instant::now();
        let mut exited = false;
        while start.elapsed() < SHUTDOWN_TIMEOUT {
            self.pump();
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                exited = true;
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        self.print_stderr("after the orderly shutdown");
        (answered, exited)
    }
}

/// The second boot's line for a mob that a completed Stop left stopped and
/// that is lifted only once the owners of its continuity are registered.
const LEFT_STOPPED_LINE: &str = "mob left Stopped pending continuity registration";

/// What a later write by a named writer led to, as a row reads it.
struct LaterNamedWrite {
    /// The colleague's prompted turn reached the model.
    colleague_asked: bool,
    item_before: Value,
    item_after: Value,
    /// The requests since the write, and those of them that start from a
    /// notice.
    requests: Vec<Value>,
    wakes: Vec<usize>,
    /// The one turn from a notice says that an earlier turn for the work
    /// ended without completing.
    told_of_the_end: bool,
    record: Option<LedgerRecord>,
    /// Whom the gateway names as the writer of the later write, read from
    /// the goal status (`marked_by`) while the one later turn is held at
    /// the model, with the item revision it marked.
    writer: Value,
    marked_item_revision: Value,
    /// The colleague's own owner key.
    colleagues_key: Value,
    /// The claim and release events the gateway's WorkGraph ledger holds
    /// after the later turn, or `None` when it was not read whole.
    claimed_and_released: Option<(usize, usize)>,
}

impl LaterNamedWrite {
    /// The colleague's own tool call revised the item once, to the later
    /// text.
    fn revised(&self) -> bool {
        self.colleague_asked
            && self.item_after["revision"].as_u64()
                == self.item_before["revision"]
                    .as_u64()
                    .map(|revision| revision + 1)
            && self.item_after["description"] == json!(LATER)
    }
}

/// A later write the ledger names: the colleague, which pursues nothing,
/// revises the item through its own WorkGraph tools in a prompted turn.
/// Answers what that write led to, printed.
fn a_colleagues_own_tool_write(
    scene: &Scene,
    gateway: &mut Gateway,
    goal: &Goal,
    boot: &str,
) -> LaterNamedWrite {
    let from = scene.model.seen();
    let item_before = gateway.read_item(&goal.item_id, "before the colleague's write");
    let colleague = gateway.read_status_of(COLLEAGUE, "before the colleague's write");
    let colleagues_key = json!({
        "kind": "agent",
        "id": format!(
            "mob/{MOB_ID}/agent/{}",
            colleague["member_id"].as_str().unwrap_or_default()
        ),
    });
    // The one turn of the pursuer that follows waits at the model while the
    // gateway is asked whom it names as the writer of the write.
    scene.model.hold_notice_turns_carrying(LATER);
    scene.model.script_calls_on_turn_carrying(WRITER_PROMPT, 1);
    let ticket = gateway.send_tracked_as(COLLEAGUE, WRITER_PROMPT);
    let colleague_asked = gateway.eventually(WAKE_WAIT, || scene.model.seen() > from);
    scene.model.answer_scripted_call(
        "workgraph_update",
        &json!({
            "id": goal.item_id,
            "expected_revision": item_before["revision"],
            "description": LATER,
        }),
    );
    let waited = gateway.request(
        "meta/wait_for_turn",
        json!({ "identity": COLLEAGUE, "ticket": ticket, "timeout_ms": 90_000 }),
        Duration::from_mins(2),
    );
    gateway.say(format!(
        "the colleague's turn: wait ended with {}",
        head(&waited.to_string(), 200)
    ));
    let woke = gateway.eventually(WAKE_WAIT, || {
        !notice_starts(&scene.model.requests(), from).is_empty()
    });
    let held = gateway.call(
        "meta/workgraph/goal/status",
        json!({ "binding_id": goal.binding_id }),
    )["attention_weighing"]
        .clone();
    let writer = held["marked_by"].clone();
    let marked_item_revision = held["marked_item_revision"].clone();
    gateway.say(format!(
        "the later action: the item's description revised through the tool workgraph_update by \
         the distinct authenticated writer the gateway names while the one later turn is held \
         at the model (goal status marked_by): {writer}, marked at item revision \
         {marked_item_revision}; the colleague's own key: {colleagues_key}; the claim's owner \
         key: {}",
        goal.owner_key
    ));
    scene.model.release();
    gateway.settle(SETTLE);
    let requests = scene.print_requests(boot, from);
    let wakes = notice_starts(&requests, from);
    let item_after = gateway.read_item(&goal.item_id, "after the colleague's write");
    let record = gateway.ledger_record(&goal.binding_id, "after the colleague's write");
    let told_of_the_end = wakes.first().is_some_and(|index| {
        requests[*index]
            .to_string()
            .contains("ended without completing")
    });
    let claimed_and_released = gateway.say_claim_events().map(|kinds| {
        (
            kinds.iter().filter(|kind| *kind == "claimed").count(),
            kinds.iter().filter(|kind| *kind == "released").count(),
        )
    });
    gateway.say(format!(
        "after the colleague's write: the item's revision {} -> {}; a turn from a notice came: \
         {woke}; turns from a notice: {}; that turn is told that an earlier turn ended without \
         completing: {told_of_the_end}; the record: {record:?}",
        item_before["revision"],
        item_after["revision"],
        wakes.len()
    ));
    gateway.print_stderr("after the colleague's write");
    LaterNamedWrite {
        colleague_asked,
        item_before,
        item_after,
        requests,
        wakes,
        told_of_the_end,
        record,
        writer,
        marked_item_revision,
        colleagues_key,
        claimed_and_released,
    }
}

impl LaterNamedWrite {
    /// The gateway names the colleague, by its own key, as the writer of
    /// the later write, at the revision that write made; and that key is
    /// not the key that owns the claim.
    fn names_the_colleague_and_not_the_claims_owner(&self, goal: &Goal) -> bool {
        self.writer == json!({ "writer": "member", "owner": self.colleagues_key })
            && self.colleagues_key != goal.owner_key
            && self.marked_item_revision == self.item_after["revision"]
    }
}

/// STOP ROW: an ordinary stop comes during the run. The host's revision
/// starts a turn, its request is held at the model and the ledger reads
/// "started". The turn's input is staged: its model request has left the
/// process. The gateway is then stopped in the ordinary way, by its own
/// shutdown, with no kill.
///
/// Of the four outcomes that are kept apart (the old request is not sent
/// again; exactly one authorized later action happens on the original
/// claim; each for an ordinary stop and for a kill), this row shows the two
/// of the ordinary stop.
///
/// THE OLD REQUEST IS NOT SENT AGAIN. A completed stop leaves the mob
/// stopped in its store, where a kill leaves it running. The second boot
/// resumes it stopped, binds the pursuit, and lifts the mob only after
/// that, once the owners of its continuity are registered. The pursuit
/// asks nothing while the mob does not run. Once it runs, the pass finds
/// the start outstanding and hands the same attempt over again; the
/// session holds the kept input and takes no second one; the session's
/// runtime stages that input again, its executor refuses it as no first
/// dispatch before any model request, and the input ends abandoned at its
/// attempt cap. The pursuit, which holds the turn's handle from the second
/// hand-over, reads that end and the start is recorded as ended incomplete
/// under the count it held at the stop: no request carries the turn's
/// notice after the stop, and the record does not stay "started".
///
/// ONE LATER ACTION ON THE ORIGINAL CLAIM. The colleague, which pursues
/// nothing, then revises the item through its own WorkGraph tools: a write
/// the ledger names. It gets exactly one turn of the pursuer, from a
/// notice under the item as the colleague left it; that turn is told that
/// an earlier turn ended without completing; one more start is counted;
/// and the item's claim is the one made before the stop.
///
/// Asked while the mob was still stopped, the second hand-over failed as
/// an invalid transition, the pursuit held no handle, the kept input was
/// abandoned with nobody to read its end, and the record stayed "started".
#[test]
fn stop_a_start_whose_turn_ran_at_an_ordinary_stop_is_ended_incomplete_and_a_named_write_gets_one_turn()
 {
    let row = "stop-a";
    let KillRow {
        scene,
        mut gateway,
        goal,
        status: status_before,
        record: record_before,
    } = kill_row_setup(row);

    scene.model.hold_requests_carrying(REVISED);
    let before_revision = scene.model.seen();
    gateway.revise(&goal.item_id, REVISED);
    let running = gateway.eventually(WAKE_WAIT, || {
        !revised_notice_requests(&scene.model.requests(), before_revision).is_empty()
    });
    let record_at_stop = gateway.ledger_record(&goal.binding_id, "at the stop");
    let item_at_stop = gateway.read_item(&goal.item_id, "at the stop");
    read_store(row, "boot-1", &scene.state, "at the stop");
    let requests_at_stop = scene.print_requests("boot-1", before_revision).len();
    let inputs_at_stop = stored_input_ids(&scene.state);
    gateway.say(format!(
        "at the stop: the turn's request is held at the model: {running}; stored inputs, open: \
         {inputs_at_stop:?}; the record: {record_at_stop:?}"
    ));
    assert!(
        running
            && inputs_at_stop.is_some()
            && record_at_stop.as_ref().is_some_and(
                |record| record.is_started() && record.starts == record_before.starts + 1
            ),
        "scene: the row's scene did not come about (one request of the turn held at the model, \
         the record started under one more start), so the gateway was not stopped\n{}",
        gateway.stderr_tail()
    );
    let record_at_stop = record_at_stop.expect("checked above");

    let (answered, exited) = gateway.stop_in_order();
    scene.model.release();
    assert!(
        answered && exited,
        "scene: the gateway did not stop in the ordinary way (the shutdown answered without an \
         error: {answered}; the process exited by itself: {exited})\n{}",
        gateway.stderr_tail()
    );
    drop(gateway);

    let mut gateway = scene.boot("boot-2", Switch::On);
    gateway.settle(CONTROL_QUIET);
    // Once the mob runs, the kept input is staged again, refused before
    // any request and abandoned at its cap; the pursuit records the end
    // once the session's runtime holds that terminal.
    let ended_incomplete = gateway.eventually(RECOVERY_WAIT, || {
        ledger_record_in_file(&scene.state, &goal.binding_id)
            .is_ok_and(|record| record.record == "ended_incomplete")
    });
    let after = read_after_the_second_boot(&scene, &mut gateway, &goal, requests_at_stop);
    // The gateway wrote this line while it started, on another pipe than
    // its answers: the row waits for it before it counts.
    let stopped = stderr_line_counter(&gateway, &[LEFT_STOPPED_LINE]);
    let _ = gateway.eventually(LOG_LINE_WAIT, || stopped() >= 1);
    let left_stopped = gateway.stderr_lines_with(LEFT_STOPPED_LINE);
    gateway.say(format!(
        "after the second boot: its lines that say the mob was left stopped until its \
         continuity owners were registered: {left_stopped}; the record came to read \"ended \
         incomplete\" within {RECOVERY_WAIT:?}: {ended_incomplete}; the record: {:?}",
        after.record
    ));
    let stderr_after_the_boot = gateway.stderr_tail();
    assert!(
        left_stopped >= 1,
        "scene: the second boot did not resume a stopped mob, so the stop was not the ordinary \
         one this row is about\n{stderr_after_the_boot}"
    );
    assert_eq!(
        (after.notice_requests, after.revised_notice_requests),
        (0, 0),
        "the turn's model request left the process before the stop: no request carries its \
         notice after the second boot"
    );
    assert_eq!(
        after.inputs.as_ref().map(|(ids, _)| ids),
        inputs_at_stop.as_ref().map(|(ids, _)| ids),
        "the session takes no second input for the attempt"
    );
    assert!(
        ended_incomplete
            && after.record.as_ref().is_some_and(|record| {
                record.record == "ended_incomplete" && record.starts == record_at_stop.starts
            }),
        "a start whose turn ran at an ordinary stop does not stay started: it is recorded as \
         ended incomplete under the count it held at the stop: at the stop {record_at_stop:?}, \
         after {:?}\n{stderr_after_the_boot}",
        after.record
    );
    assert_eq!(
        status_before["session_id"], after.status["session_id"],
        "the member's session is the one before the stop"
    );

    let later = a_colleagues_own_tool_write(&scene, &mut gateway, &goal, "boot-2");
    gateway.shutdown_best_effort();
    assert!(
        later.revised(),
        "scene: the colleague's own tool call did not revise the item: before {}, after {}",
        later.item_before,
        later.item_after
    );
    assert_eq!(
        later.wakes.len(),
        1,
        "a named write after the incomplete end gets exactly one turn"
    );
    assert!(
        last_message(&later.requests[later.wakes[0]]).contains(LATER),
        "that turn starts under the item as the colleague left it: {}",
        digest(later.wakes[0], &later.requests[later.wakes[0]])
    );
    assert!(
        later.told_of_the_end,
        "that turn is told that an earlier turn for the work ended without completing: {}",
        digest(later.wakes[0], &later.requests[later.wakes[0]])
    );
    assert!(
        later.names_the_colleague_and_not_the_claims_owner(&goal),
        "the later write is named for a distinct writer: the gateway names the colleague by its \
         own key, which is not the key that owns the claim: writer {}, marked at {}, the \
         colleague's key {}, the claim's owner key {}",
        later.writer,
        later.marked_item_revision,
        later.colleagues_key,
        goal.owner_key
    );
    assert_eq!(
        later.claimed_and_released,
        Some((1, 0)),
        "no reclaim: the ledger holds the one claim made before the stop and no release"
    );
    assert_eq!(
        later.record.map(|record| record.starts),
        Some(record_at_stop.starts + 1),
        "one more start is counted for the named write, and no other"
    );
    assert_eq!(
        later.item_after["claim"], item_at_stop["claim"],
        "the later turn is taken on the claim that was made before the stop"
    );
    assert!(
        the_claim_is_the_members_and_unexpired(&later.item_after, &goal),
        "at the later action the claim is in the member's own key and its lease has not run \
         out, with no expiry observed: {}",
        later.item_after["claim"]
    );
}

/// A PURSUE BINDING IS NOT MOVED WHILE ITS START IS OUTSTANDING. A host's
/// revision starts a turn of the pursuer and its request is held at the
/// model: the record reads "started", and the row prints it before
/// anything else. The host then asks for the ordinary reassignment of that
/// binding onto the colleague, over the gateway's own stdin door
/// (`meta/workgraph/attention/reassign`).
///
/// The door refuses it, and says why: the binding is in the pursue mode,
/// and the authority that a reassignment requires is derived only for a
/// binding in the coordinate mode. The refusal moves nothing. After it the
/// binding has the same revision, the same status and the same target; the
/// pursuer's record is the same record, still "started" under the same
/// count; the ledger holds no further event; and the model received no
/// further request.
///
/// This row holds a refusal. It shows no reassignment of a pursued item
/// and no other way to move one.
#[test]
fn a_pursue_binding_is_not_reassigned_while_its_start_is_outstanding() {
    let row = "reassign-refused";
    let KillRow {
        scene,
        mut gateway,
        goal,
        record: record_before,
        ..
    } = kill_row_setup(row);

    scene.model.hold_notice_turns_carrying(REVISED);
    let before_revision = scene.model.seen();
    gateway.revise(&goal.item_id, REVISED);
    let running = gateway.eventually(WAKE_WAIT, || {
        !revised_notice_requests(&scene.model.requests(), before_revision).is_empty()
    });
    let before = gateway.call(
        "meta/workgraph/goal/status",
        json!({ "binding_id": goal.binding_id }),
    );
    let binding_before = before["attention"].clone();
    let record_started = before["attention_weighing"].clone();
    gateway.say(format!(
        "THE START IS OUTSTANDING before the reassignment is asked for: the turn's request is \
         held at the model: {running}; the pursuer's record as the goal status reads it: \
         {record_started}; the binding: mode {}, status {}, revision {}, target {}",
        binding_before["mode"],
        binding_before["status"],
        binding_before["machine_state"]["revision"],
        binding_before["target"]
    ));
    let events_before = gateway.say_claim_events();
    let requests_before = scene.model.seen();
    assert!(
        running
            && binding_before["mode"] == json!("pursue")
            && record_started["record"] == json!("started")
            && record_started["starts"].as_u64() == Some(record_before.starts + 1)
            && events_before.is_some(),
        "scene: the row's scene did not come about (a binding in the pursue mode whose start \
         is outstanding: one request of its turn held at the model, the record started under \
         one more start), so no reassignment was asked for: {record_started}\n{}",
        gateway.stderr_tail()
    );

    let answer = gateway.request(
        "meta/workgraph/attention/reassign",
        json!({
            "binding_id": goal.binding_id,
            "expected_revision": binding_before["machine_state"]["revision"],
            "target": { "kind": "identity", "identity": COLLEAGUE },
        }),
        RPC_TIMEOUT,
    );
    gateway.say(format!(
        "the ordinary reassignment over the stdin door, no principal: {answer}"
    ));
    gateway.settle(SETTLE);
    let after = gateway.call(
        "meta/workgraph/goal/status",
        json!({ "binding_id": goal.binding_id }),
    );
    let binding_after = after["attention"].clone();
    let record_after = after["attention_weighing"].clone();
    let events_after = gateway.say_claim_events();
    let requests_after = scene.model.seen();
    gateway.say(format!(
        "after the refusal: the binding: mode {}, status {}, revision {}, target {}; the \
         pursuer's record: {record_after}; model requests before {requests_before}, after \
         {requests_after}",
        binding_after["mode"],
        binding_after["status"],
        binding_after["machine_state"]["revision"],
        binding_after["target"]
    ));
    let stderr_tail = gateway.stderr_tail();
    scene.model.release();
    gateway.shutdown_best_effort();

    let detail = answer["error"]["data"]["detail"]
        .as_str()
        .unwrap_or_default();
    assert_eq!(
        (
            answer["error"]["code"].as_i64(),
            answer["error"]["data"]["kind"].as_str()
        ),
        (Some(-32000), Some("workgraph_error")),
        "the reassignment of a binding in the pursue mode is refused as a WorkGraph error: \
         {answer}\n{stderr_tail}"
    );
    assert!(
        detail.contains(&goal.binding_id)
            && detail.contains("'pursue' mode")
            && detail.contains("coordinate"),
        "the refusal names the binding, its mode and the restriction: {detail}"
    );
    assert_eq!(
        binding_after, binding_before,
        "the refusal moves nothing of the binding: the same revision, status and target"
    );
    assert_eq!(
        record_after, record_started,
        "the pursuer's record is the same record: still started, under the same count"
    );
    assert_eq!(
        events_after, events_before,
        "the ledger holds no further event"
    );
    assert_eq!(
        requests_after, requests_before,
        "the model received no further request"
    );
}
