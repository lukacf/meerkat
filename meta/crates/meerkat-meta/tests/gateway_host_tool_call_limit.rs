//! The time limit of a host tool call, over the real gateway process.
//!
//! A host tool is a tool the host application serves to its agents: the
//! gateway sends `callback/call_tool` and waits for the host's answer. That
//! wait has a limit. These rows launch the shipped `rpc_gateway --persistent`
//! binary with a mob of one roster member, a loopback chat-completions model
//! run by this test (no provider is called), and this test as the SDK host.
//! The model calls the host's tool, and the host does not answer.
//!
//! When the wait ends at a time bound, three parties are told, each in typed
//! form:
//!
//! - the operator: one WARN line on the gateway's standard error that names
//!   the tool, the bound and the reason;
//! - the host: the notification `callback/call_tool/cut`, with the id of the
//!   call it no longer has to answer, the tool, the reason and the bound;
//! - the agent: an error tool result with the code `timeout`, and, when the
//!   bound was the gateway's own limit, `data` that names it.
//!
//! The agent's event stream keeps the execution facts of a timed-out call:
//! one `tool_execution_timed_out` with the call's id, the tool and the bound,
//! and after it one `tool_execution_completed` that is an error. The rows
//! read them from the stream the gateway serves over HTTP.
//!
//! The limit is also readable before it is reached: the `accepted` answer of
//! `meta/init` advertises it, and every `callback/call_tool` says what the
//! call has left.
//!
//! The rows:
//!
//! - a tool of the host's session builder (`callback/build_agent`) and a tool
//!   of its agent customizer (`customize_build`) are cut at the gateway's
//!   limit, alike. These two rows wait the real limit, two minutes each;
//! - a tool whose operator configured a shorter `tools.tool_timeouts` entry
//!   is cut at that bound, logged and told with that reason, and the agent
//!   gets the tool timeout it always got;
//! - an answered call names its time limit, is not logged and is not told;
//! - a second call of the tool in the same answer of the model, where the
//!   agent runs one tool call at a time, waits for its dispatch slot behind
//!   the first. It gets the slot when the first is cut, and its own time is
//!   used up by then: it is not sent to the host. Behind a call cut at the
//!   gateway's limit (two more rows that wait the real limit) and behind a
//!   call cut at an operator's tool timeout;
//! - a call that is in flight when the gateway is killed is sent to the host
//!   again by the start that resumes the member's run. Both requests carry
//!   the call's dedupe key, and it is the same key.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "support/gateway_process.rs"]
#[allow(dead_code)]
mod gateway_process;
#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

use gateway_process::{
    CALL_TOOL, CALL_TOOL_TWICE, ModelLog, host_config_text, last_message, requests_where,
    roster_spec, start_model, texts_of_role,
};

const MOB: &str = "host-tool-limit";
const MODEL: &str = "host-tool-limit-model";
const MEMBER: &str = "agent:worker";

/// The tool the host serves, and never answers in the cut rows.
const HOST_TOOL: &str = "slow_host_tool";
/// The host's answer in the answered rows.
const HOST_ANSWER: &str = "HOST-ANSWERED after the slow work";

/// The gateway's host tool call time limit.
const LIMIT_MS: u64 = 120_000;
/// The operator's shorter bound of the configured row.
const OPERATOR_TIMEOUT_MS: u64 = 2_000;

/// The notification that tells the host a call was cut.
const CUT_NOTIFICATION: &str = "callback/call_tool/cut";
/// The reason of a cut at the gateway's own limit.
const REASON_GATEWAY_LIMIT: &str = "host_tool_call_time_limit";
/// The reason of a cut at the tool timeout the operator configured.
const REASON_TOOL_TIMEOUT: &str = "tool_timeout";
/// What the gateway's log line about a cut says.
const CUT_LOG: &str = "host tool call cut";

const INIT_TIMEOUT: Duration = Duration::from_mins(3);
const RPC_TIMEOUT: Duration = Duration::from_mins(1);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_mins(3);
const EXIT_TIMEOUT: Duration = Duration::from_mins(1);
/// How long a row waits for the agent to be told of a cut at the limit. A
/// gateway without the limit on a path ends that call at its 130-second
/// wire deadline, and the row reads what the agent was told then.
const LIMIT_ROW_WAIT: Duration = Duration::from_secs(LIMIT_MS / 1_000 + 60);
/// How long a row waits for a log line the gateway has already written to
/// reach this process, and for the gateway's standard error to end once the
/// process has exited.
const LOG_LINE_WAIT: Duration = Duration::from_secs(30);
/// The thread that reads the gateway's standard error keeps this many lines
/// and drops the ones after them.
const STDERR_LINES_KEPT: usize = 20_000;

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
"#
    )
}

/// How the host gives its tool to the member.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Registration {
    /// The host's session builder returns it from `callback/build_agent`.
    SessionBuilder,
    /// The host's agent customizer adds it in `customize_build`.
    AgentCustomizer,
}

fn host_tool_spec() -> Value {
    json!({
        "name": HOST_TOOL,
        "description": "Do slow work on the host.",
        "input_schema": { "type": "object", "properties": {} }
    })
}

// ---------------------------------------------------------------------------
// The SDK host: one gateway child process and its stdio
// ---------------------------------------------------------------------------

struct Host {
    label: &'static str,
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    stderr: Arc<Mutex<Vec<String>>>,
    /// Set by the thread that reads the gateway's standard error when the
    /// stream has ended: `stderr` then holds every line it will keep.
    stderr_ended: Arc<AtomicBool>,
    registration: Registration,
    /// The host's answer to a call of its tool; `None` withholds it.
    tool_answer: Option<&'static str>,
    /// Every `callback/call_tool` request, with when it arrived.
    tool_calls: Vec<(Instant, Value)>,
    /// Every cut notification, with when it arrived.
    cuts: Vec<(Instant, Value)>,
    /// The `accepted` answer of `meta/init`.
    accepted: Value,
    /// Where the gateway serves HTTP, from the init's settlement.
    http_base_url: String,
}

impl Host {
    fn boot(
        label: &'static str,
        registration: Registration,
        tool_answer: Option<&'static str>,
        scratch: &Scratch,
    ) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rpc_gateway"));
        command
            .arg("--persistent")
            .env_remove("RUST_LOG")
            .env("XDG_STATE_HOME", &scratch.xdg_state)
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
            "RKAT_GOOGLE_API_KEY",
            "GOOGLE_API_KEY",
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
        let stderr_ended = Arc::new(AtomicBool::new(false));
        let ended = Arc::clone(&stderr_ended);
        thread::spawn(move || {
            for line in BufReader::new(child_stderr).lines() {
                // A line that cannot be read ends the reading without the
                // mark below: the lines held are then not all the process
                // wrote.
                let Ok(line) = line else { return };
                let Ok(mut sink) = sink.lock() else { return };
                if sink.len() < STDERR_LINES_KEPT {
                    sink.push(line);
                }
            }
            ended.store(true, Ordering::Release);
        });
        let mut host = Self {
            label,
            child,
            stdin: Some(stdin),
            lines: rx,
            stderr,
            stderr_ended,
            registration,
            tool_answer,
            tool_calls: Vec::new(),
            cuts: Vec::new(),
            accepted: Value::Null,
            http_base_url: String::new(),
        };
        host.init(scratch);
        host
    }

    /// `meta/init` under the accepted-then-settled protocol: the `accepted`
    /// answer is kept, and the launch is ready once it settled so.
    fn init(&mut self, scratch: &Scratch) {
        let mut params = json!({
            "init_protocol": "accepted_then_settled",
            "init_id": format!("init-{}", self.label),
            "persistent_state": scratch.state,
            "mob_config": mob_config(),
            "has_roster_provider": true,
            "runtime_options": {
                "meerkat_config_path": scratch.host_config,
                "identity_bootstrap_mode": { "mode": "eager_materialize" },
                // The rows read the member's event stream over HTTP with
                // no sign-in.
                "console_require_app_auth": false
            }
        });
        match self.registration {
            Registration::SessionBuilder => params["has_session_builder"] = json!(true),
            Registration::AgentCustomizer => params["has_agent_customizer"] = json!(true),
        }
        self.send(
            &json!({ "jsonrpc": "2.0", "id": "init", "method": "meta/init", "params": params }),
        );
        let accepted = self.read_until(INIT_TIMEOUT, "the accepted init answer", |message| {
            message.get("method").is_none() && message["id"] == "init"
        });
        assert_eq!(
            accepted["result"]["init_state"],
            json!("accepted"),
            "[{}] init was not accepted: {accepted}\n{}",
            self.label,
            self.stderr_tail()
        );
        self.accepted = accepted["result"].clone();
        let settled = self.read_until(INIT_TIMEOUT, "the init settlement", |message| {
            message.get("method").and_then(Value::as_str) == Some("meta/init_settled")
        });
        assert_eq!(
            settled["params"]["outcome"],
            json!("ready"),
            "[{}] init did not settle ready: {settled}\n{}",
            self.label,
            self.stderr_tail()
        );
        self.http_base_url = settled["params"]["http_base_url"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "[{}] the settlement names no HTTP address: {settled}",
                    self.label
                )
            })
            .to_string();
    }

    fn send(&mut self, value: &Value) {
        let stdin = self.stdin.as_mut().expect("gateway stdin remains open");
        writeln!(stdin, "{value}").expect("write to the gateway");
        stdin.flush().expect("flush to the gateway");
    }

    fn stderr_tail(&self) -> String {
        let Ok(sink) = self.stderr.lock() else {
            return "[stderr unavailable]".to_string();
        };
        let start = sink.len().saturating_sub(80);
        format!(
            "--- [{}] gateway stderr ---\n{}",
            self.label,
            sink[start..].join("\n")
        )
    }

    /// The gateway's standard error lines that hold `needle`.
    fn stderr_lines_with(&self, needle: &str) -> Vec<String> {
        self.stderr
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.contains(needle))
            .cloned()
            .collect()
    }

    /// The gateway's standard error lines that hold `needle`, read once
    /// `count` of them are there or `deadline` has passed. A line the
    /// gateway wrote before an answer can arrive here after that answer:
    /// the two travel on different pipes, each read by a thread of its own.
    /// The gateway is served meanwhile.
    fn stderr_lines_with_at_least(
        &mut self,
        needle: &str,
        count: usize,
        deadline: Duration,
    ) -> Vec<String> {
        self.serve_until(deadline, |host| {
            host.stderr_lines_with(needle).len() >= count
        });
        self.stderr_lines_with(needle)
    }

    /// Every line of the gateway's standard error that holds `needle`, read
    /// after the stream has ended, so the lines are all the process wrote.
    /// The stream ends when the process has ended: call it after
    /// [`Self::shutdown_and_reap`]. Panics when the stream has not been read
    /// to its end within `deadline`, and when as many lines were kept as are
    /// kept at most: the process may then have written lines that were
    /// dropped.
    fn whole_stderr_lines_with(&self, needle: &str, deadline: Duration) -> Vec<String> {
        let start = Instant::now();
        while !self.stderr_ended.load(Ordering::Acquire) {
            assert!(
                start.elapsed() < deadline,
                "[{}] the gateway's standard error did not end within {deadline:?}, or a line \
                 of it could not be read\n{}",
                self.label,
                self.stderr_tail()
            );
            thread::sleep(Duration::from_millis(25));
        }
        let kept = self.stderr.lock().unwrap().len();
        assert!(
            kept < STDERR_LINES_KEPT,
            "[{}] {kept} lines of the gateway's standard error were kept, the limit; later \
             ones may have been dropped, so the whole stream cannot be counted",
            self.label
        );
        self.stderr_lines_with(needle)
    }

    /// Serve one message of the gateway as the SDK host: answer its
    /// callbacks, keep its tool calls and its cut notifications.
    fn serve(&mut self, message: &Value) {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return;
        };
        let Some(id) = message.get("id").cloned() else {
            // A notification: nothing is answered.
            if method == CUT_NOTIFICATION {
                self.cuts.push((Instant::now(), message.clone()));
            }
            return;
        };
        let result = match method {
            "callback/roster_provider/roster" => json!([roster_spec(MEMBER, "worker")]),
            "callback/build_agent" => match self.registration {
                Registration::SessionBuilder => json!({ "tools": [host_tool_spec()] }),
                Registration::AgentCustomizer => json!({}),
            },
            "callback/agent_customizer/customize_build" => {
                let mut draft = message["params"]["draft"].clone();
                if self.registration == Registration::AgentCustomizer {
                    draft["external_tools"] = json!([host_tool_spec()]);
                }
                draft
            }
            "callback/call_tool" => {
                assert_eq!(message["params"]["tool"], json!(HOST_TOOL), "{message}");
                self.tool_calls.push((Instant::now(), message.clone()));
                match self.tool_answer {
                    Some(answer) => json!({ "content": answer }),
                    // Withheld: the host's tool is still at work.
                    None => return,
                }
            }
            other if other.starts_with("callback/") => Value::Null,
            _ => return,
        };
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    /// Read the gateway's messages, serving each, until `wanted` accepts
    /// one: that message.
    fn read_until(
        &mut self,
        deadline: Duration,
        waiting_for: &str,
        wanted: impl Fn(&Value) -> bool,
    ) -> Value {
        let start = Instant::now();
        loop {
            let line = deadline
                .checked_sub(start.elapsed())
                .and_then(|remaining| self.lines.recv_timeout(remaining).ok());
            let Some(line) = line else {
                panic!(
                    "[{}] {waiting_for} did not arrive within {deadline:?}\n{}",
                    self.label,
                    self.stderr_tail()
                );
            };
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if wanted(&message) {
                return message;
            }
            self.serve(&message);
        }
    }

    /// One request of the host: its whole response.
    fn request(&mut self, id: &str, method: &str, params: Value, deadline: Duration) -> Value {
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        self.read_until(deadline, method, |message| {
            message.get("method").is_none() && message["id"] == id
        })
    }

    /// Serve the gateway until `condition` holds or `deadline` passes;
    /// whether it held.
    fn serve_until(
        &mut self,
        deadline: Duration,
        mut condition: impl FnMut(&Self) -> bool,
    ) -> bool {
        let start = Instant::now();
        loop {
            while let Ok(line) = self.lines.try_recv() {
                if let Ok(message) = serde_json::from_str::<Value>(line.trim()) {
                    self.serve(&message);
                }
            }
            if condition(self) {
                return true;
            }
            if start.elapsed() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Send the member a tracked turn whose model calls the host's tool, and
    /// return the turn's ticket.
    fn send_tool_calling_turn(&mut self) -> String {
        self.send_tracked_turn(format!("{CALL_TOOL}{HOST_TOOL} {{}}"))
    }

    /// Send the member a tracked turn whose model calls the host's tool
    /// twice in one answer, and return the turn's ticket.
    fn send_turn_that_calls_the_tool_twice(&mut self) -> String {
        self.send_tracked_turn(format!("{CALL_TOOL_TWICE}{HOST_TOOL} {{}}"))
    }

    fn send_tracked_turn(&mut self, content: String) -> String {
        let sent = self.request(
            "send",
            "meta/send",
            json!({ "identity": MEMBER, "content": content, "track_turn": true }),
            RPC_TIMEOUT,
        );
        assert!(
            sent.get("error").is_none(),
            "[{}] meta/send failed: {sent}\n{}",
            self.label,
            self.stderr_tail()
        );
        sent["result"]["turn"]["ticket"]
            .as_str()
            .unwrap_or_else(|| panic!("[{}] untracked turn: {sent}", self.label))
            .to_string()
    }

    /// Wait for the turn of `ticket` to end, and return how it ended.
    fn turn_end(&mut self, ticket: &str) -> Value {
        let wait = self.request(
            "wait",
            "meta/wait_for_turn",
            json!({ "identity": MEMBER, "ticket": ticket, "timeout_ms": 120_000 }),
            Duration::from_mins(3),
        );
        wait["result"]["state"].clone()
    }

    fn shutdown_and_reap(&mut self) {
        let shutdown = self.request("shutdown", "meta/shutdown", json!({}), SHUTDOWN_TIMEOUT);
        gateway_shutdown::assert_persistent_shutdown_completed(
            &shutdown,
            &format!("[{}] shutdown\n{}", self.label, self.stderr_tail()),
        );
        drop(self.stdin.take());
        let start = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("poll gateway exit") {
                break status;
            }
            assert!(
                start.elapsed() < EXIT_TIMEOUT,
                "[{}] the gateway did not exit within {EXIT_TIMEOUT:?}\n{}",
                self.label,
                self.stderr_tail()
            );
            thread::sleep(Duration::from_millis(25));
        };
        assert!(
            status.success(),
            "[{}] exit status {status}\n{}",
            self.label,
            self.stderr_tail()
        );
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------------------------------------------------------------------------
// One row's directories and model
// ---------------------------------------------------------------------------

struct Scratch {
    _dir: tempfile::TempDir,
    state: std::path::PathBuf,
    host_config: std::path::PathBuf,
    xdg_state: std::path::PathBuf,
    log: ModelLog,
}

/// The row's directories, its loopback model and the host configuration
/// that serves the member's model from it, followed by `operator_config`.
fn scratch(operator_config: &str) -> Scratch {
    let dir = tempfile::tempdir().expect("scratch dir");
    let log: ModelLog = Arc::new(Mutex::new(Vec::new()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = dir.path().join("config.toml");
    write_host_config(&host_config, &base_url, operator_config);
    Scratch {
        state: dir.path().join("state"),
        xdg_state: dir.path().join("xdg-state"),
        host_config,
        log,
        _dir: dir,
    }
}

fn write_host_config(path: &Path, base_url: &str, operator_config: &str) {
    let mut text = host_config_text(base_url, MOB, MODEL);
    text.push_str(operator_config);
    std::fs::write(path, text).expect("write host config");
}

/// The answers of the host's tool the member's model was given, in order:
/// the text of every model request that ends on a tool's answer.
fn tool_answers_given_to_the_model(log: &ModelLog) -> Vec<String> {
    requests_where(log, |request| last_message(request).0 == "tool")
        .iter()
        .map(|request| last_message(request).1)
        .collect()
}

/// What a row found missing or wrong, each in one line. A row reports all of
/// it at its end, so one run shows every party that was not told.
#[derive(Default)]
struct Findings(Vec<String>);

impl Findings {
    fn expect(&mut self, holds: bool, finding: impl FnOnce() -> String) {
        if !holds {
            self.0.push(finding());
        }
    }

    fn assert_none(self, host: &Host) {
        assert!(
            self.0.is_empty(),
            "[{}] {} finding(s):\n- {}\n{}",
            host.label,
            self.0.len(),
            self.0.join("\n- "),
            host.stderr_tail()
        );
    }
}

/// The member's agent events, as the gateway's HTTP stream carries them. A
/// thread reads the stream from its start, which replays the member's
/// earlier events and then goes on live, and keeps every event.
#[derive(Clone, Default)]
struct AgentEvents {
    events: Arc<Mutex<Vec<Value>>>,
    /// How the stream opened: its status, or why it did not open.
    opened: Arc<Mutex<String>>,
}

impl AgentEvents {
    fn follow(host: &Host) -> Self {
        let followed = Self::default();
        let sink = followed.clone();
        let url = format!("{}/agents/{MEMBER}/events", host.http_base_url);
        thread::spawn(move || {
            let response = reqwest::blocking::Client::builder()
                // The stream stays open for the row's whole length.
                .timeout(None::<Duration>)
                .build()
                .and_then(|client| client.get(&url).send());
            let response = match response {
                Ok(response) => {
                    sink.note(format!("answered {} at {url}", response.status()));
                    response
                }
                Err(error) => {
                    sink.note(format!("did not open at {url}: {error}"));
                    return;
                }
            };
            for line in BufReader::new(response).lines() {
                let Ok(line) = line else { break };
                let Some(data) = line.strip_prefix("data:") else {
                    continue;
                };
                let Ok(event) = serde_json::from_str::<Value>(data.trim()) else {
                    continue;
                };
                let Ok(mut events) = sink.events.lock() else {
                    break;
                };
                events.push(event);
            }
        });
        followed
    }

    fn note(&self, opened: String) {
        if let Ok(mut slot) = self.opened.lock() {
            *slot = opened;
        }
    }

    /// The events of `kind` about the host's tool, each with its place in
    /// the stream, in order.
    fn of_the_host_tool(&self, kind: &str) -> Vec<(usize, Value)> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .enumerate()
            .filter(|(_, event)| event["type"] == kind && event["name"] == HOST_TOOL)
            .map(|(place, event)| (place, event.clone()))
            .collect()
    }

    /// What the stream held, for a finding: how it opened and the type of
    /// every event it carried.
    fn account(&self) -> String {
        let kinds = self
            .events
            .lock()
            .unwrap()
            .iter()
            .map(|event| event["type"].as_str().unwrap_or("?").to_string())
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "the stream {}; its events: [{kinds}]",
            self.opened.lock().unwrap()
        )
    }
}

/// The execution facts of a timed-out call on the member's event stream:
/// one `tool_execution_timed_out` with the call's id, the tool and the
/// bound, and after it one `tool_execution_completed` for the same call that
/// is an error. What shows a timed-out call to a person and what exports a
/// run's trajectory read the first.
fn expect_the_timeout_on_the_event_stream(
    findings: &mut Findings,
    host: &mut Host,
    events: &AgentEvents,
    bound_ms: u64,
) {
    // Give the stream's reader the moment it needs to have read the round.
    host.serve_until(Duration::from_secs(10), |_| {
        !events
            .of_the_host_tool("tool_execution_completed")
            .is_empty()
    });
    let timed_out = events.of_the_host_tool("tool_execution_timed_out");
    let completed = events.of_the_host_tool("tool_execution_completed");
    findings.expect(timed_out.len() == 1, || {
        format!(
            "the event stream holds {} tool_execution_timed_out events for the tool, not one ({})",
            timed_out.len(),
            events.account()
        )
    });
    findings.expect(completed.len() == 1, || {
        format!(
            "the event stream holds {} tool_execution_completed events for the tool, not one ({})",
            completed.len(),
            events.account()
        )
    });
    let (Some((timed_out_at, timed_out)), Some((completed_at, completed))) =
        (timed_out.first(), completed.first())
    else {
        return;
    };
    findings.expect(timed_out["timeout_ms"] == json!(bound_ms), || {
        format!("tool_execution_timed_out does not name {bound_ms} ms: {timed_out}")
    });
    findings.expect(
        timed_out["id"].as_str().is_some_and(|id| !id.is_empty())
            && timed_out["id"] == completed["id"],
        || {
            format!(
                "the two events name the calls {} and {}",
                timed_out["id"], completed["id"]
            )
        },
    );
    findings.expect(completed["is_error"] == json!(true), || {
        format!("tool_execution_completed is no error: {completed}")
    });
    findings.expect(timed_out_at < completed_at, || {
        format!(
            "tool_execution_timed_out is event {timed_out_at} of the stream and \
             tool_execution_completed is event {completed_at}"
        )
    });
}

/// The execution facts of an answered call on the member's event stream: one
/// `tool_execution_completed` that is no error, and no
/// `tool_execution_timed_out`.
fn expect_no_timeout_on_the_event_stream(
    findings: &mut Findings,
    host: &mut Host,
    events: &AgentEvents,
) {
    host.serve_until(Duration::from_secs(10), |_| {
        !events
            .of_the_host_tool("tool_execution_completed")
            .is_empty()
    });
    let timed_out = events.of_the_host_tool("tool_execution_timed_out");
    let completed = events.of_the_host_tool("tool_execution_completed");
    findings.expect(timed_out.is_empty(), || {
        format!("an answered call raised tool_execution_timed_out: {timed_out:?}")
    });
    findings.expect(
        completed.len() == 1 && completed[0].1["is_error"] == json!(false),
        || {
            format!(
                "the event stream does not hold one tool_execution_completed that is no error \
                 for the tool: {completed:?} ({})",
                events.account()
            )
        },
    );
}

/// The host's tool call and what the call said it has left, checked
/// against `bound_ms`: the call names a time limit of at most the bound and
/// of nearly all of it.
fn expect_time_limit_on_the_call(findings: &mut Findings, host: &Host, bound_ms: u64) {
    let Some((_, call)) = host.tool_calls.first() else {
        findings
            .0
            .push("the host never received callback/call_tool".to_string());
        return;
    };
    let named = call["params"]["time_limit_ms"].as_u64();
    findings.expect(named.is_some_and(|ms| ms > 0 && ms <= bound_ms), || {
        format!(
            "callback/call_tool names no time_limit_ms of at most {bound_ms}: {}",
            call["params"]
        )
    });
    // What the call spent before it reached the host is counted off the
    // bound, and that is little.
    findings.expect(
        named.is_none_or(|ms| ms.saturating_add(3_000) >= bound_ms),
        || {
            format!(
                "callback/call_tool names a time_limit_ms far below the bound {bound_ms}: {}",
                call["params"]["time_limit_ms"]
            )
        },
    );
}

/// The JSON document of a tool's answer as the model was given it.
fn tool_answer_json(text: &str) -> Value {
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        return value;
    }
    text.find('{')
        .and_then(|start| {
            serde_json::Deserializer::from_str(&text[start..])
                .into_iter::<Value>()
                .next()
        })
        .and_then(Result::ok)
        .unwrap_or(Value::Null)
}

/// The one cut notification, checked against the call it names, `reason`
/// and `bound_ms`.
fn expect_the_host_was_told(findings: &mut Findings, host: &Host, reason: &str, bound_ms: u64) {
    findings.expect(host.cuts.len() == 1, || {
        format!(
            "the host got {} `{CUT_NOTIFICATION}` notifications, not one: {:?}",
            host.cuts.len(),
            host.cuts.iter().map(|(_, cut)| cut).collect::<Vec<_>>()
        )
    });
    let (Some((called_at, call)), Some((cut_at, cut))) =
        (host.tool_calls.first(), host.cuts.first())
    else {
        return;
    };
    let params = &cut["params"];
    findings.expect(params["callback_id"] == call["id"], || {
        format!(
            "the cut names callback {} and the call was {}",
            params["callback_id"], call["id"]
        )
    });
    findings.expect(params["tool"] == json!(HOST_TOOL), || {
        format!("the cut names the tool {}", params["tool"])
    });
    findings.expect(params["scope_id"] == call["params"]["scope_id"], || {
        format!(
            "the cut names the scope {} and the call was in {}",
            params["scope_id"], call["params"]["scope_id"]
        )
    });
    findings.expect(params["reason"] == json!(reason), || {
        format!("the cut's reason is {}, not {reason:?}", params["reason"])
    });
    findings.expect(params["limit_ms"] == json!(bound_ms), || {
        format!(
            "the cut's limit_ms is {}, not {bound_ms}",
            params["limit_ms"]
        )
    });
    // The cut comes at the bound: never well before it, and not long after.
    let waited = cut_at.duration_since(*called_at);
    let bound = Duration::from_millis(bound_ms);
    findings.expect(
        waited + Duration::from_secs(5) >= bound && waited <= bound + Duration::from_secs(30),
        || format!("the cut came {waited:?} after the call, and the bound is {bound:?}"),
    );
}

/// The gateway's one log line about the cut: a warning that names the tool,
/// the bound and the reason. The gateway wrote it before the agent was
/// answered, on another pipe than its answers, so the row waits for it.
fn expect_the_cut_was_logged(
    findings: &mut Findings,
    host: &mut Host,
    reason: &str,
    bound_ms: u64,
) {
    let lines = host.stderr_lines_with_at_least(CUT_LOG, 1, LOG_LINE_WAIT);
    findings.expect(lines.len() == 1, || {
        format!(
            "the gateway logged {} lines with {CUT_LOG:?}, not one: {lines:?}",
            lines.len()
        )
    });
    let Some(line) = lines.first() else {
        return;
    };
    for field in [
        " WARN ".to_string(),
        format!("tool={HOST_TOOL}"),
        format!("limit_ms={bound_ms}"),
        format!("reason={reason}"),
    ] {
        findings.expect(line.contains(&field), || {
            format!("the log line lacks {field:?}: {line}")
        });
    }
}

/// A host tool that outlasts the gateway's limit: the row of both
/// registrations.
fn a_tool_that_outlasts_the_limit_is_cut_logged_and_told(
    label: &'static str,
    registration: Registration,
) {
    let scratch = scratch("");
    let mut host = Host::boot(label, registration, None, &scratch);
    let events = AgentEvents::follow(&host);
    let mut findings = Findings::default();
    findings.expect(
        host.accepted["host_tool_call_time_limit_ms"] == json!(LIMIT_MS),
        || {
            format!(
                "the accepted init answer does not advertise \
                 host_tool_call_time_limit_ms {LIMIT_MS}: {}",
                host.accepted
            )
        },
    );

    let ticket = host.send_tool_calling_turn();
    let log = Arc::clone(&scratch.log);
    let agent_was_answered = host.serve_until(LIMIT_ROW_WAIT, |_| {
        !tool_answers_given_to_the_model(&log).is_empty()
    });
    assert!(
        agent_was_answered,
        "[{label}] the agent got no answer of the tool within {LIMIT_ROW_WAIT:?}\n{}",
        host.stderr_tail()
    );
    // The notification is written before the agent is answered; give this
    // host's reader the moment it needs to have read it.
    host.serve_until(Duration::from_secs(3), |host| !host.cuts.is_empty());

    expect_time_limit_on_the_call(&mut findings, &host, LIMIT_MS);
    expect_the_host_was_told(&mut findings, &host, REASON_GATEWAY_LIMIT, LIMIT_MS);
    expect_the_cut_was_logged(&mut findings, &mut host, REASON_GATEWAY_LIMIT, LIMIT_MS);
    // The gateway's own cut keeps the execution facts of a tool timeout.
    expect_the_timeout_on_the_event_stream(&mut findings, &mut host, &events, LIMIT_MS);

    // The agent: the code and the message of a tool timeout, and the typed
    // account of whose limit it was.
    let answers = tool_answers_given_to_the_model(&scratch.log);
    let answer = tool_answer_json(&answers[0]);
    findings.expect(
        answer
            == json!({
                "error": "timeout",
                "message": format!("Tool '{HOST_TOOL}' timed out after {LIMIT_MS}ms"),
                "data": { "kind": REASON_GATEWAY_LIMIT, "limit_ms": LIMIT_MS }
            }),
        || {
            format!(
                "the agent's tool result is not the timeout that names the gateway's limit: {}",
                answers[0]
            )
        },
    );

    // The turn goes on and ends: the cut ended the call, not the run.
    let ended = host.turn_end(&ticket);
    findings.expect(ended == json!("completed"), || {
        format!("the turn ended {ended}, not completed")
    });
    findings.expect(host.tool_calls.len() == 1, || {
        format!("the host's tool was called {} times", host.tool_calls.len())
    });
    host.shutdown_and_reap();
    expect_cut_lines_in_all(&mut findings, &host, 1, 1);
    findings.assert_none(&host);
}

/// A tool of the host's session builder is cut at the gateway's limit.
#[test]
fn a_session_builder_tool_that_outlasts_the_limit_is_cut_logged_and_told() {
    a_tool_that_outlasts_the_limit_is_cut_logged_and_told(
        "builder-limit",
        Registration::SessionBuilder,
    );
}

/// A tool of the host's agent customizer is cut at the same limit, the same
/// way.
#[test]
fn an_agent_customizer_tool_that_outlasts_the_limit_is_cut_logged_and_told() {
    a_tool_that_outlasts_the_limit_is_cut_logged_and_told(
        "customizer-limit",
        Registration::AgentCustomizer,
    );
}

/// A tool the operator gave a shorter `tools.tool_timeouts` entry is cut at
/// that bound: the row of both registrations. The agent gets the tool
/// timeout it always got, the cut is logged, and the host is told whose
/// bound it was.
fn a_tool_cut_at_the_operators_tool_timeout_is_logged_and_told(
    label: &'static str,
    registration: Registration,
) {
    let scratch = scratch(&format!(
        "\n[tools.tool_timeouts]\n{HOST_TOOL} = \"{}s\"\n",
        OPERATOR_TIMEOUT_MS / 1_000
    ));
    let mut host = Host::boot(label, registration, None, &scratch);
    let events = AgentEvents::follow(&host);
    let mut findings = Findings::default();

    let ticket = host.send_tool_calling_turn();
    let log = Arc::clone(&scratch.log);
    let agent_was_answered = host.serve_until(Duration::from_mins(1), |_| {
        !tool_answers_given_to_the_model(&log).is_empty()
    });
    assert!(
        agent_was_answered,
        "[{label}] the agent got no answer of the tool within a minute: the operator's \
         tools.tool_timeouts entry did not bound the host tool\n{}",
        host.stderr_tail()
    );
    host.serve_until(Duration::from_secs(3), |host| !host.cuts.is_empty());

    expect_time_limit_on_the_call(&mut findings, &host, OPERATOR_TIMEOUT_MS);
    expect_the_host_was_told(
        &mut findings,
        &host,
        REASON_TOOL_TIMEOUT,
        OPERATOR_TIMEOUT_MS,
    );
    expect_the_cut_was_logged(
        &mut findings,
        &mut host,
        REASON_TOOL_TIMEOUT,
        OPERATOR_TIMEOUT_MS,
    );
    expect_the_timeout_on_the_event_stream(&mut findings, &mut host, &events, OPERATOR_TIMEOUT_MS);

    // The agent: the plain tool timeout of the configured bound, as before.
    let answers = tool_answers_given_to_the_model(&scratch.log);
    let answer = tool_answer_json(&answers[0]);
    findings.expect(
        answer
            == json!({
                "error": "timeout",
                "message": format!("Tool '{HOST_TOOL}' timed out after {OPERATOR_TIMEOUT_MS}ms"),
            }),
        || {
            format!(
                "the agent's tool result is not the configured tool timeout: {}",
                answers[0]
            )
        },
    );

    let ended = host.turn_end(&ticket);
    findings.expect(ended == json!("completed"), || {
        format!("the turn ended {ended}, not completed")
    });
    host.shutdown_and_reap();
    expect_cut_lines_in_all(&mut findings, &host, 1, 1);
    findings.assert_none(&host);
}

#[test]
fn a_session_builder_tool_cut_at_the_operators_tool_timeout_is_logged_and_told() {
    a_tool_cut_at_the_operators_tool_timeout_is_logged_and_told(
        "builder-operator",
        Registration::SessionBuilder,
    );
}

#[test]
fn an_agent_customizer_tool_cut_at_the_operators_tool_timeout_is_logged_and_told() {
    a_tool_cut_at_the_operators_tool_timeout_is_logged_and_told(
        "customizer-operator",
        Registration::AgentCustomizer,
    );
}

/// An answered call: the row of both registrations. The call names its
/// time limit, the agent gets the host's answer, nothing is logged about a
/// cut and the host is told of none.
fn an_answered_call_names_its_time_limit_and_is_not_cut(
    label: &'static str,
    registration: Registration,
) {
    let scratch = scratch("");
    let mut host = Host::boot(label, registration, Some(HOST_ANSWER), &scratch);
    let events = AgentEvents::follow(&host);
    let mut findings = Findings::default();
    findings.expect(
        host.accepted["host_tool_call_time_limit_ms"] == json!(LIMIT_MS),
        || {
            format!(
                "the accepted init answer does not advertise \
                 host_tool_call_time_limit_ms {LIMIT_MS}: {}",
                host.accepted
            )
        },
    );

    let ticket = host.send_tool_calling_turn();
    let ended = host.turn_end(&ticket);
    findings.expect(ended == json!("completed"), || {
        format!("the turn ended {ended}, not completed")
    });
    expect_time_limit_on_the_call(&mut findings, &host, LIMIT_MS);
    let answers = tool_answers_given_to_the_model(&scratch.log);
    findings.expect(answers == [HOST_ANSWER.to_string()], || {
        format!("the agent was given {answers:?}, not the host's answer")
    });
    // Nothing is cut: no notification, no log line, no timeout event.
    host.serve_until(Duration::from_secs(1), |_| false);
    findings.expect(host.cuts.is_empty(), || {
        format!("an answered call was told of a cut: {:?}", host.cuts)
    });
    let logged = host.stderr_lines_with(CUT_LOG);
    findings.expect(logged.is_empty(), || {
        format!("an answered call was logged as cut: {logged:?}")
    });
    expect_no_timeout_on_the_event_stream(&mut findings, &mut host, &events);
    host.shutdown_and_reap();
    expect_cut_lines_in_all(&mut findings, &host, 0, 0);
    findings.assert_none(&host);
}

#[test]
fn an_answered_session_builder_tool_call_names_its_time_limit_and_is_not_cut() {
    an_answered_call_names_its_time_limit_and_is_not_cut(
        "builder-answered",
        Registration::SessionBuilder,
    );
}

#[test]
fn an_answered_agent_customizer_tool_call_names_its_time_limit_and_is_not_cut() {
    an_answered_call_names_its_time_limit_and_is_not_cut(
        "customizer-answered",
        Registration::AgentCustomizer,
    );
}

// ---------------------------------------------------------------------------
// A call that waits for its dispatch slot behind a call that is cut
// ---------------------------------------------------------------------------

/// The operator's setting that lets an agent run one tool call at a time.
const ONE_CALL_AT_A_TIME: &str = "\n[tools]\nmax_concurrent = 1\n";

/// The answers of the host's tool for one answer of the model that called it
/// more than once: the tool messages of the first model request that ends on
/// a tool's answer, in the order of the calls.
fn tool_answers_of_the_batch(log: &ModelLog) -> Vec<String> {
    requests_where(log, |request| last_message(request).0 == "tool")
        .first()
        .map(|request| texts_of_role(request, "tool"))
        .unwrap_or_default()
}

/// What the rows of a queued call read of the host: it was sent one call of
/// the tool, and the one cut it was told of is that call's.
fn expect_one_call_reached_the_host(
    findings: &mut Findings,
    host: &Host,
    reason: &str,
    bound_ms: u64,
) {
    findings.expect(host.tool_calls.len() == 1, || {
        format!(
            "the host was sent {} calls of the tool, not one; the last said it had {} ms left",
            host.tool_calls.len(),
            host.tool_calls
                .last()
                .map_or(Value::Null, |(_, call)| call["params"]["time_limit_ms"]
                    .clone())
        )
    });
    expect_the_host_was_told(findings, host, reason, bound_ms);
}

/// After the gateway has exited: its whole standard error holds between
/// `least` and `most` lines about a cut. A count read while the gateway runs
/// cannot hold that, since a line can be written, or can arrive, after it.
fn expect_cut_lines_in_all(findings: &mut Findings, host: &Host, least: usize, most: usize) {
    let lines = host.whole_stderr_lines_with(CUT_LOG, LOG_LINE_WAIT);
    findings.expect((least..=most).contains(&lines.len()), || {
        format!(
            "the gateway's whole log holds {} lines with {CUT_LOG:?}, not {least} to {most}: \
             {lines:?}",
            lines.len()
        )
    });
}

/// The gateway's log lines about cuts, and how many of them say the host was
/// told. Every line names the tool, `bound_ms` and `reason`. The gateway
/// wrote the lines before the agent was answered, on another pipe than its
/// answers, so the read waits until `wanted` of them are there.
fn cut_lines(
    findings: &mut Findings,
    host: &mut Host,
    reason: &str,
    bound_ms: u64,
    wanted: usize,
) -> (Vec<String>, usize) {
    let lines = host.stderr_lines_with_at_least(CUT_LOG, wanted, LOG_LINE_WAIT);
    for line in &lines {
        for field in [
            format!("tool={HOST_TOOL}"),
            format!("limit_ms={bound_ms}"),
            format!("reason={reason}"),
        ] {
            findings.expect(line.contains(&field), || {
                format!("a log line lacks {field:?}: {line}")
            });
        }
    }
    let told = lines
        .iter()
        .filter(|line| line.contains("host_told=true"))
        .count();
    (lines, told)
}

/// A call that waits for its dispatch slot behind a call the gateway cuts at
/// its limit: the row of both registrations. The model calls the tool twice
/// in one answer and the agent runs one tool call at a time, so the second
/// call gets the slot when the first is cut, 120 seconds after both were
/// dispatched. Its own time is used up by then. It is not sent to the host:
/// the agent is given the timeout for both calls, the host is told of the
/// one call it was sent, and the log has a line for each.
fn a_call_queued_behind_a_cut_at_the_limit_is_not_sent(
    label: &'static str,
    registration: Registration,
) {
    let scratch = scratch(ONE_CALL_AT_A_TIME);
    let mut host = Host::boot(label, registration, None, &scratch);
    let mut findings = Findings::default();

    let ticket = host.send_turn_that_calls_the_tool_twice();
    let log = Arc::clone(&scratch.log);
    let agent_was_answered = host.serve_until(LIMIT_ROW_WAIT, |_| {
        !tool_answers_given_to_the_model(&log).is_empty()
    });
    assert!(
        agent_was_answered,
        "[{label}] the agent got no answer of the tool within {LIMIT_ROW_WAIT:?}\n{}",
        host.stderr_tail()
    );
    // A queued call that is sent after all reaches this host in the moment
    // the first is cut; give the host's reader the time to have read it.
    host.serve_until(Duration::from_secs(3), |_| false);

    expect_one_call_reached_the_host(&mut findings, &host, REASON_GATEWAY_LIMIT, LIMIT_MS);

    let timeout = json!({
        "error": "timeout",
        "message": format!("Tool '{HOST_TOOL}' timed out after {LIMIT_MS}ms"),
        "data": { "kind": REASON_GATEWAY_LIMIT, "limit_ms": LIMIT_MS }
    });
    let answers = tool_answers_of_the_batch(&scratch.log);
    findings.expect(
        answers.len() == 2
            && answers
                .iter()
                .all(|answer| tool_answer_json(answer) == timeout),
        || {
            format!(
                "the agent was not given the gateway's timeout for each of its two calls: \
                 {answers:?}"
            )
        },
    );

    // One line for the call the host was told of, and one for the call that
    // was not sent.
    let (lines, told) = cut_lines(&mut findings, &mut host, REASON_GATEWAY_LIMIT, LIMIT_MS, 2);
    findings.expect(lines.len() == 2 && told == 1, || {
        format!(
            "the log does not hold one line for the cut call and one for the call that was not \
             sent: {lines:?}"
        )
    });

    let ended = host.turn_end(&ticket);
    findings.expect(ended == json!("completed"), || {
        format!("the turn ended {ended}, not completed")
    });
    host.shutdown_and_reap();
    expect_cut_lines_in_all(&mut findings, &host, 2, 2);
    findings.assert_none(&host);
}

#[test]
fn a_session_builder_call_queued_behind_a_cut_at_the_limit_is_not_sent() {
    a_call_queued_behind_a_cut_at_the_limit_is_not_sent(
        "builder-queued-limit",
        Registration::SessionBuilder,
    );
}

#[test]
fn an_agent_customizer_call_queued_behind_a_cut_at_the_limit_is_not_sent() {
    a_call_queued_behind_a_cut_at_the_limit_is_not_sent(
        "customizer-queued-limit",
        Registration::AgentCustomizer,
    );
}

/// The same behind a call that is cut at the operator's tool timeout: the
/// row of both registrations. The second call gets its slot when the agent
/// loop ends the first, two seconds after both were dispatched, and is not
/// sent to the host. The agent is given the plain tool timeout for both
/// calls and the host is told of the one call it was sent.
///
/// Where the second call's own deadline has passed when it gets the slot,
/// the agent loop ends it before it reaches the gateway, and the gateway
/// logs nothing for it. Where a moment of its time is left, the gateway does
/// not send it and logs that. A gateway that sends a call with a moment left
/// passes this row only when the first of the two happens.
fn a_call_queued_behind_a_cut_at_the_operators_tool_timeout_is_not_sent(
    label: &'static str,
    registration: Registration,
) {
    let scratch = scratch(&format!(
        "{ONE_CALL_AT_A_TIME}\n[tools.tool_timeouts]\n{HOST_TOOL} = \"{}s\"\n",
        OPERATOR_TIMEOUT_MS / 1_000
    ));
    let mut host = Host::boot(label, registration, None, &scratch);
    let mut findings = Findings::default();

    let ticket = host.send_turn_that_calls_the_tool_twice();
    let log = Arc::clone(&scratch.log);
    let agent_was_answered = host.serve_until(Duration::from_mins(1), |_| {
        !tool_answers_given_to_the_model(&log).is_empty()
    });
    assert!(
        agent_was_answered,
        "[{label}] the agent got no answer of the tool within a minute\n{}",
        host.stderr_tail()
    );
    host.serve_until(Duration::from_secs(3), |_| false);

    expect_one_call_reached_the_host(
        &mut findings,
        &host,
        REASON_TOOL_TIMEOUT,
        OPERATOR_TIMEOUT_MS,
    );

    let timeout = json!({
        "error": "timeout",
        "message": format!("Tool '{HOST_TOOL}' timed out after {OPERATOR_TIMEOUT_MS}ms"),
    });
    let answers = tool_answers_of_the_batch(&scratch.log);
    findings.expect(
        answers.len() == 2
            && answers
                .iter()
                .all(|answer| tool_answer_json(answer) == timeout),
        || {
            format!(
                "the agent was not given the tool timeout for each of its two calls: {answers:?}"
            )
        },
    );

    // The cut call's line, and at most one more, for a second call the
    // gateway did not send.
    let (lines, told) = cut_lines(
        &mut findings,
        &mut host,
        REASON_TOOL_TIMEOUT,
        OPERATOR_TIMEOUT_MS,
        1,
    );
    findings.expect(told == 1 && lines.len() <= 2, || {
        format!(
            "the log does not hold the cut call's line and at most one for a call that was not \
             sent: {lines:?}"
        )
    });

    let ended = host.turn_end(&ticket);
    findings.expect(ended == json!("completed"), || {
        format!("the turn ended {ended}, not completed")
    });
    host.shutdown_and_reap();
    expect_cut_lines_in_all(&mut findings, &host, 1, 2);
    findings.assert_none(&host);
}

#[test]
fn a_session_builder_call_queued_behind_an_operator_cut_is_not_sent() {
    a_call_queued_behind_a_cut_at_the_operators_tool_timeout_is_not_sent(
        "builder-queued-operator",
        Registration::SessionBuilder,
    );
}

#[test]
fn an_agent_customizer_call_queued_behind_an_operator_cut_is_not_sent() {
    a_call_queued_behind_a_cut_at_the_operators_tool_timeout_is_not_sent(
        "customizer-queued-operator",
        Registration::AgentCustomizer,
    );
}

/// What is wrong with the `dedupe_key` of a `callback/call_tool` request,
/// each fault in a few words; nothing when it is the key Core makes for the
/// call: the run, the round, the call's id, and Core's digest of the tool's
/// name and the call's arguments.
fn dedupe_key_faults(params: &Value) -> Vec<String> {
    let Some(key) = params.get("dedupe_key") else {
        return vec!["the request carries no `dedupe_key`".to_string()];
    };
    let mut faults = Vec::new();
    if key["run_id"].as_str().is_none_or(str::is_empty) {
        faults.push("`run_id` is no string".to_string());
    }
    if key["round"].as_u64().is_none() {
        faults.push("`round` is no whole number".to_string());
    }
    if key["call_id"].as_str().is_none_or(str::is_empty) {
        faults.push("`call_id` is no string".to_string());
    }
    let arguments = serde_json::value::RawValue::from_string(params["arguments"].to_string())
        .expect("the request's arguments are JSON");
    let digest = meerkat_core::tool_call_digest(HOST_TOOL, &arguments)
        .expect("Core digests the tool's name and the call's arguments");
    if key["call_digest"] != json!(digest) {
        faults.push(format!(
            "`call_digest` is not Core's digest of the tool and its arguments, {digest}"
        ));
    }
    faults
}

/// A call of the host's tool is in flight when the gateway is killed: the
/// row of both registrations. The start after the kill resumes the member's
/// run and sends the call to the host again, because delivery is at least
/// once. Both requests carry the call's dedupe key, and it is the same key:
/// the host can tell that the second request is the first call sent again,
/// and a tool whose effect must not happen twice can skip it.
fn a_call_in_flight_at_a_kill_is_sent_again_under_the_same_dedupe_key(
    killed: &'static str,
    resumed: &'static str,
    registration: Registration,
) {
    let scratch = scratch("");
    let mut findings = Findings::default();

    // The launch that is killed: the member calls the host's tool and the
    // host does not answer.
    let mut old = Host::boot(killed, registration, None, &scratch);
    old.send_tool_calling_turn();
    let called = old.serve_until(Duration::from_mins(2), |host| !host.tool_calls.is_empty());
    assert!(
        called,
        "[{killed}] the host's tool was not called within two minutes\n{}",
        old.stderr_tail()
    );
    let first = old.tool_calls[0].1["params"].clone();
    // Dropping the host kills its gateway process, with the call in flight.
    drop(old);

    // The start after the kill: the host answers its tool from now on.
    let mut new = Host::boot(resumed, registration, Some(HOST_ANSWER), &scratch);
    let sent_again = new.serve_until(Duration::from_mins(2), |host| !host.tool_calls.is_empty());
    assert!(
        sent_again,
        "[{resumed}] the call was not sent again within two minutes of the start after the \
         kill\n{}",
        new.stderr_tail()
    );
    let again = new.tool_calls[0].1["params"].clone();

    let faults = dedupe_key_faults(&first);
    findings.expect(faults.is_empty(), || {
        format!(
            "the first request does not carry its call's dedupe key ({}): {first}",
            faults.join("; ")
        )
    });
    let faults = dedupe_key_faults(&again);
    findings.expect(faults.is_empty(), || {
        format!(
            "the request sent again does not carry its call's dedupe key ({}): {again}",
            faults.join("; ")
        )
    });
    findings.expect(
        first.get("dedupe_key").is_some() && first.get("dedupe_key") == again.get("dedupe_key"),
        || {
            format!(
                "the request sent again does not carry the first request's dedupe key: first \
                 {}, again {}",
                first.get("dedupe_key").unwrap_or(&Value::Null),
                again.get("dedupe_key").unwrap_or(&Value::Null)
            )
        },
    );

    // The run goes on with the host's answer to the call sent again.
    let log = Arc::clone(&scratch.log);
    let answered = new.serve_until(Duration::from_mins(1), |_| {
        tool_answers_given_to_the_model(&log)
            .iter()
            .any(|answer| answer.contains(HOST_ANSWER))
    });
    findings.expect(answered, || {
        format!(
            "the member's model was not given the host's answer to the call sent again: {:?}",
            tool_answers_given_to_the_model(&scratch.log)
        )
    });
    // A later turn of the member ends: the run that was resumed is over by
    // then, and it sent the host the one call.
    let ticket = new.send_tracked_turn("answer in one word".to_string());
    let ended = new.turn_end(&ticket);
    findings.expect(ended == json!("completed"), || {
        format!("a turn after the resumed run ended {ended}, not completed")
    });
    findings.expect(new.tool_calls.len() == 1, || {
        format!(
            "the start after the kill sent the host {} calls of the tool, not one",
            new.tool_calls.len()
        )
    });

    new.shutdown_and_reap();
    findings.assert_none(&new);
}

#[test]
fn a_session_builder_call_in_flight_at_a_kill_is_sent_again_under_the_same_dedupe_key() {
    a_call_in_flight_at_a_kill_is_sent_again_under_the_same_dedupe_key(
        "builder-killed",
        "builder-resumed",
        Registration::SessionBuilder,
    );
}

#[test]
fn an_agent_customizer_call_in_flight_at_a_kill_is_sent_again_under_the_same_dedupe_key() {
    a_call_in_flight_at_a_kill_is_sent_again_under_the_same_dedupe_key(
        "customizer-killed",
        "customizer-resumed",
        Registration::AgentCustomizer,
    );
}
