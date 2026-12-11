//! One `rpc_gateway --persistent` process and a loopback model, for a row
//! that reads what the gateway's own composition does.
//!
//! # What this file holds
//!
//! - [`Gateway`]: the child process, its stdio JSON-RPC, its host callbacks
//!   (the roster only), its Console over HTTP, and its shutdown.
//! - The loopback model ([`start_model`]): a chat-completions server that
//!   records every request and answers `ok`, or one tool call where a user
//!   message the request ends on asks for it with [`CALL_TOOL`], or the same
//!   call twice in one answer where it asks with [`CALL_TOOL_TWICE`]. The
//!   first request that ends on a message with [`SLOW_ANSWER`] is answered
//!   only after a long wait, so a row can meet a run while it waits for its
//!   model. No provider is called and no provider key reaches the gateway.
//! - The host configuration that binds a mob's realm to that model
//!   ([`host_config_text`]).
//!
//! A test crate includes it with `#[path = "support/gateway_process.rs"]`
//! and also declares `mod gateway_shutdown` from
//! `support/gateway_shutdown.rs`: the shutdown answer is checked there.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub const INIT_TIMEOUT: Duration = Duration::from_mins(3);
pub const RPC_TIMEOUT: Duration = Duration::from_mins(1);
pub const SETTLE_TIMEOUT: Duration = Duration::from_mins(2);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_mins(3);
const EXIT_TIMEOUT: Duration = Duration::from_mins(1);
/// The thread that reads the gateway's standard error keeps this many lines
/// and drops the ones after them.
const STDERR_LINES_KEPT: usize = 4_000;

/// Every request the loopback model received, in arrival order.
pub type ModelLog = Arc<Mutex<Vec<Value>>>;

// ---------------------------------------------------------------------------
// Host configuration
// ---------------------------------------------------------------------------

fn realm_binding(realm: &str, model: &str) -> String {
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
default_model = "{model}"
provider_default = true
"#
    )
}

/// The host configuration that serves `model` from the loopback model at
/// `base_url`, for the global realm and the realm of the mob `mob`.
pub fn host_config_text(base_url: &str, mob: &str, model: &str) -> String {
    let mut config = format!(
        r#"
[self_hosted]
default_model = "{model}"

[self_hosted.servers.loop]
base_url = "{base_url}"

[self_hosted.models."{model}"]
server = "loop"
remote_model = "{model}"
display_name = "Gateway process test model"
family = "{model}"
"#
    );
    config.push_str(&realm_binding("global", model));
    config.push_str(&realm_binding(&format!("mob.{mob}"), model));
    config
}

/// One roster entry: an addressable identity of `profile`.
pub fn roster_spec(identity: &str, profile: &str) -> Value {
    json!({
        "identity": identity,
        "profile": profile,
        "addressability": "addressable",
        "display_name": null,
        "labels": {},
        "context": null,
        "additional_instructions": []
    })
}

// ---------------------------------------------------------------------------
// Loopback model
// ---------------------------------------------------------------------------

/// The text of one chat-completions message.
pub fn message_text(message: &Value) -> String {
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

/// Whether a model request carries `marker` in one of its messages.
pub fn carries(request: &Value, marker: &str) -> bool {
    request["messages"].as_array().is_some_and(|messages| {
        messages
            .iter()
            .any(|message| message_text(message).contains(marker))
    })
}

/// The last message of a model request: its role and its text.
pub fn last_message(request: &Value) -> (String, String) {
    request["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .map(|last| {
            (
                last["role"].as_str().unwrap_or_default().to_string(),
                message_text(last),
            )
        })
        .unwrap_or_default()
}

/// The texts of the messages of `role` in a model request, in order.
pub fn texts_of_role(request: &Value, role: &str) -> Vec<String> {
    request["messages"]
        .as_array()
        .map(|messages| {
            messages
                .iter()
                .filter(|message| message["role"] == role)
                .map(message_text)
                .collect()
        })
        .unwrap_or_default()
}

/// The texts of the user messages a model request ends on: what the turn it
/// asks for started with, after the model's last answer or the last tool
/// answer. A turn may start with more than one (a schedule's fire is its
/// prompt and then the wake's own line).
pub fn trailing_user_texts(request: &Value) -> Vec<String> {
    let Some(messages) = request["messages"].as_array() else {
        return Vec::new();
    };
    let mut texts: Vec<String> = messages
        .iter()
        .rev()
        .take_while(|message| message["role"] == "user")
        .map(message_text)
        .collect();
    texts.reverse();
    texts
}

/// The recorded model requests that hold `condition`.
pub fn requests_where(log: &ModelLog, condition: impl Fn(&Value) -> bool) -> Vec<Value> {
    log.lock()
        .unwrap()
        .iter()
        .filter(|request| condition(request))
        .cloned()
        .collect()
}

/// A user message that holds this marker asks the model for one tool call:
/// `CALL-TOOL <tool name> <JSON arguments>`.
pub const CALL_TOOL: &str = "CALL-TOOL ";

/// A user message that holds this marker asks the model for the same tool
/// call twice in one answer: `CALL-TOOL-TWICE <tool name> <JSON arguments>`.
pub const CALL_TOOL_TWICE: &str = "CALL-TOOL-TWICE ";

/// The tool calls `request` asks for, if one of the user messages it ends on
/// holds [`CALL_TOOL`] (one call) or [`CALL_TOOL_TWICE`] (the same call
/// twice): the tool's name and its arguments, once for each call. A request
/// that ends on a tool's answer asks for none, so the model answers a
/// refused call in prose and never calls again.
fn scripted_calls(request: &Value) -> Vec<(String, Value)> {
    let texts = trailing_user_texts(request);
    let scripted = |marker: &str| -> Option<(String, Value)> {
        let text = texts.iter().find(|text| text.contains(marker))?;
        let rest = &text[text.find(marker)? + marker.len()..];
        let (name, arguments) = rest.split_once(' ')?;
        let arguments = serde_json::Deserializer::from_str(arguments)
            .into_iter::<Value>()
            .next()?
            .ok()?;
        Some((name.to_string(), arguments))
    };
    match scripted(CALL_TOOL_TWICE) {
        Some(call) => vec![call.clone(), call],
        None => scripted(CALL_TOOL).into_iter().collect(),
    }
}

/// A user message that holds this marker makes the model wait
/// [`SLOW_ANSWER_DELAY`] before it answers the first request that ends on
/// that message; a later request that ends on the same message is answered
/// at once. The request is logged when it arrives, so a row can end a
/// gateway while a member's run waits for its model, and the run can end
/// under the next gateway.
pub const SLOW_ANSWER: &str = "SLOW-ANSWER";

/// How long the model waits before it answers a request that asks for a slow
/// answer: longer than any row keeps a gateway that waits for it.
const SLOW_ANSWER_DELAY: Duration = Duration::from_mins(10);

async fn chat_completions(
    axum::extract::State(log): axum::extract::State<ModelLog>,
    axum::Json(request): axum::Json<Value>,
) -> impl axum::response::IntoResponse {
    let calls = scripted_calls(&request);
    let asked = trailing_user_texts(&request);
    let (number, slow) = {
        let mut log = log.lock().unwrap();
        // Slow only the first time a request ends on the message.
        let slow = asked.iter().any(|text| {
            text.contains(SLOW_ANSWER)
                && !log
                    .iter()
                    .any(|earlier| trailing_user_texts(earlier).contains(text))
        });
        log.push(request);
        (log.len(), slow)
    };
    if slow {
        tokio::time::sleep(SLOW_ANSWER_DELAY).await;
    }
    let payload = if calls.is_empty() {
        concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
            "data: {\"choices\":[{\"finish_reason\":\"stop\"}],",
            "\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string()
    } else {
        // One call keeps the id it always had; two calls of one answer are
        // told apart by their place in it.
        let single = calls.len() == 1;
        let tool_calls: Vec<Value> = calls
            .into_iter()
            .enumerate()
            .map(|(index, (name, arguments))| {
                let id = if single {
                    format!("call_scripted_{number}")
                } else {
                    format!("call_scripted_{number}_{index}")
                };
                json!({
                    "index": index,
                    "id": id,
                    "type": "function",
                    "function": { "name": name, "arguments": arguments.to_string() },
                })
            })
            .collect();
        let delta = json!({ "choices": [{ "delta": { "tool_calls": tool_calls } }] });
        format!(
            "data: {delta}\n\n\
             data: {{\"choices\":[{{\"finish_reason\":\"tool_calls\"}}],\
             \"usage\":{{\"prompt_tokens\":1,\"completion_tokens\":1}}}}\n\n\
             data: [DONE]\n\n"
        )
    };
    ([("content-type", "text/event-stream")], payload)
}

async fn models() -> impl axum::response::IntoResponse {
    axum::Json(json!({ "data": [] }))
}

/// Start the loopback model; returns its base URL.
pub fn start_model(log: ModelLog) -> String {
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
                .with_state(log);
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
    format!("http://{address}")
}

// ---------------------------------------------------------------------------
// Child gateway process
// ---------------------------------------------------------------------------

/// The door a launch's host gives its members' tools through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostToolsDoor {
    /// The host's session builder (`callback/build_agent`): the tools are in
    /// the member's build.
    SessionBuilder,
    /// The host's agent customizer
    /// (`callback/agent_customizer/customize_build`).
    AgentCustomizer,
    /// A host's agent customizer that answers every build of a member with
    /// an error: it never gives its tools, so the gateway never publishes
    /// them to a member.
    RefusingAgentCustomizer,
}

/// The tools a launch's host gives each of its members, and what it answers
/// a call of one.
#[derive(Clone, Debug)]
pub struct HostTools {
    /// The door the host gives them through.
    pub door: HostToolsDoor,
    /// The tools' specs: `name`, `description` and `input_schema`.
    pub tools: Vec<Value>,
    /// The content the host answers a call of one of them with.
    pub answer: String,
}

/// What one launch is given.
pub struct Launch<'a> {
    /// A name for the launch in failure messages.
    pub label: &'a str,
    pub state: &'a Path,
    pub host_config: &'a Path,
    pub xdg_state: &'a Path,
    /// The mob's definition, as `meta/init` takes it.
    pub mob_config: String,
    /// The roster the launch's roster callback answers.
    pub roster: Vec<Value>,
    /// The Console's sign-in configuration (`runtime_options.auth_config`);
    /// `None` for an Open Console.
    pub auth_config: Option<Value>,
    /// Whether the launch is a candidate: one that does not speak for the
    /// composition (`runtime_options.mob_composition.authority`).
    pub candidate: bool,
    /// More members of `runtime_options`, laid over the launch's own; `None`
    /// for none.
    pub runtime_options: Option<Value>,
    /// The tools the launch's host gives its members; `None` for a host that
    /// gives none and has neither a session builder nor an agent customizer.
    pub host_tools: Option<HostTools>,
}

pub struct Gateway {
    label: String,
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    stderr: Arc<Mutex<Vec<String>>>,
    /// Set by the thread that reads the gateway's standard error when the
    /// stream has ended: `stderr` then holds every line it will keep.
    stderr_ended: Arc<AtomicBool>,
    next_id: u64,
    roster: Vec<Value>,
    host_tools: Option<HostTools>,
    host_tool_calls: Vec<Value>,
    callbacks: Vec<String>,
    http_base_url: String,
    init_result: Value,
}

impl Gateway {
    /// One gateway process. Its session identities go below `xdg_state`, a
    /// directory of the test, and no provider key reaches it.
    fn start(
        label: &str,
        xdg_state: &Path,
        roster: Vec<Value>,
        host_tools: Option<HostTools>,
    ) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rpc_gateway"));
        command
            .arg("--persistent")
            .env_remove("RUST_LOG")
            .env("XDG_STATE_HOME", xdg_state)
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
        Self {
            label: label.to_string(),
            child,
            stdin: Some(stdin),
            lines: rx,
            stderr,
            stderr_ended,
            next_id: 0,
            roster,
            host_tools,
            host_tool_calls: Vec::new(),
            callbacks: Vec::new(),
            http_base_url: String::new(),
            init_result: Value::Null,
        }
    }

    /// Launch the gateway: the mob with its roster, and the Console over
    /// HTTP, Open or under the launch's sign-in configuration.
    pub fn boot(launch: Launch<'_>) -> Self {
        let door = launch.host_tools.as_ref().map(|host_tools| host_tools.door);
        let mut gateway = Self::start(
            launch.label,
            launch.xdg_state,
            launch.roster,
            launch.host_tools,
        );
        let mut runtime_options = json!({
            "meerkat_config_path": launch.host_config,
            "identity_bootstrap_mode": { "mode": "eager_materialize" },
            "http_listen": "127.0.0.1:0",
        });
        match launch.auth_config {
            Some(auth_config) => runtime_options["auth_config"] = auth_config,
            // An Open Console is stated: a launch that names no sign-in
            // configuration and does not say so requires a token no caller
            // can hold.
            None => runtime_options["console_require_app_auth"] = json!(false),
        }
        if launch.candidate {
            runtime_options["mob_composition"] = json!({ "authority": "candidate" });
        }
        if let Some(Value::Object(more)) = launch.runtime_options {
            for (key, value) in more {
                runtime_options[key.as_str()] = value;
            }
        }
        let mut params = json!({
            "persistent_state": launch.state,
            "mob_config": launch.mob_config,
            "has_roster_provider": true,
            "runtime_options": runtime_options,
        });
        match door {
            Some(HostToolsDoor::SessionBuilder) => params["has_session_builder"] = json!(true),
            Some(HostToolsDoor::AgentCustomizer | HostToolsDoor::RefusingAgentCustomizer) => {
                params["has_agent_customizer"] = json!(true);
            }
            None => {}
        }
        let response = gateway.request("meta/init", params, INIT_TIMEOUT);
        assert!(
            response.get("error").is_none(),
            "[{}] init failed: {response}\n{}",
            gateway.label,
            gateway.stderr_tail()
        );
        gateway.http_base_url = response["result"]["http_base_url"]
            .as_str()
            .expect("HTTP base URL")
            .trim_end_matches('/')
            .to_string();
        gateway.init_result = response["result"].clone();
        gateway
    }

    /// The result of the launch's `meta/init`.
    pub fn init_result(&self) -> &Value {
        &self.init_result
    }

    /// The parameters of every call of a host tool the gateway sent this
    /// launch (`callback/call_tool`), in order.
    pub fn host_tool_calls(&self) -> &[Value] {
        &self.host_tool_calls
    }

    /// The method of every callback the gateway asked of this launch's host,
    /// in order.
    pub fn callbacks(&self) -> &[String] {
        &self.callbacks
    }

    /// The lines of the gateway's standard error so far that hold `needle`.
    pub fn stderr_lines_with(&self, needle: &str) -> Vec<String> {
        let Ok(sink) = self.stderr.lock() else {
            return Vec::new();
        };
        sink.iter()
            .filter(|line| line.contains(needle))
            .cloned()
            .collect()
    }

    /// The lines of the gateway's standard error that hold `needle`, read
    /// once `count` of them are there or `deadline` has passed. A line the
    /// gateway wrote before an answer can arrive here after that answer:
    /// the two travel on different pipes, each read by a thread of its own.
    /// The gateway's callbacks are answered meanwhile.
    pub fn stderr_lines_with_at_least(
        &mut self,
        needle: &str,
        count: usize,
        deadline: Duration,
    ) -> Vec<String> {
        let sink = Arc::clone(&self.stderr);
        self.eventually(deadline, || {
            sink.lock().is_ok_and(|lines| {
                lines.iter().filter(|line| line.contains(needle)).count() >= count
            })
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
    pub fn whole_stderr_lines_with(&self, needle: &str, deadline: Duration) -> Vec<String> {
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
        let kept = self
            .stderr
            .lock()
            .expect("the standard error lines are readable")
            .len();
        assert!(
            kept < STDERR_LINES_KEPT,
            "[{}] {kept} lines of the gateway's standard error were kept, the limit; later \
             ones may have been dropped, so the whole stream cannot be counted",
            self.label
        );
        self.stderr_lines_with(needle)
    }

    fn send(&mut self, value: &Value) {
        let stdin = self.stdin.as_mut().expect("gateway stdin remains open");
        writeln!(stdin, "{}", serde_json::to_string(value).expect("encode"))
            .expect("write request");
        stdin.flush().expect("flush request");
    }

    /// The last lines the gateway wrote to its standard error.
    pub fn stderr_tail(&self) -> String {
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

    /// One request of the stdio host: the whole response.
    pub fn request(&mut self, method: &str, params: Value, deadline: Duration) -> Value {
        self.next_id += 1;
        let id = format!("{}-{}", self.label, self.next_id);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let start = Instant::now();
        loop {
            let Some(remaining) = deadline.checked_sub(start.elapsed()) else {
                panic!(
                    "[{}] no response to {method} within {deadline:?}\n{}",
                    self.label,
                    self.stderr_tail()
                );
            };
            let Ok(line) = self.lines.recv_timeout(remaining) else {
                panic!(
                    "[{}] no response to {method} within {deadline:?}\n{}",
                    self.label,
                    self.stderr_tail()
                );
            };
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if message.get("method").is_none()
                && message.get("id").and_then(Value::as_str) == Some(id.as_str())
            {
                return message;
            }
            self.answer_callback(&message);
        }
    }

    /// One request of the stdio host that must succeed: its result.
    pub fn call(&mut self, method: &str, params: Value) -> Value {
        let response = self.request(method, params, RPC_TIMEOUT);
        assert!(
            response.get("error").is_none(),
            "[{}] {method} failed: {response}\n{}",
            self.label,
            self.stderr_tail()
        );
        response["result"].clone()
    }

    /// The launch's roster callback is answered with the launch's roster. A
    /// launch whose host gives tools answers the gateway's other callbacks
    /// too: its door gives the tools, a call of one is answered and kept,
    /// and every other callback is answered with nothing.
    fn answer_callback(&mut self, message: &Value) {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return;
        };
        let Some(id) = message.get("id").cloned() else {
            return;
        };
        if !method.starts_with("callback/") {
            return;
        }
        self.callbacks.push(method.to_string());
        let result = if method == "callback/roster_provider/roster" {
            Value::Array(self.roster.clone())
        } else {
            let Some(host_tools) = self.host_tools.clone() else {
                panic!(
                    "[{}] unexpected host callback {method}: this launch's host provides only a \
                     roster",
                    self.label
                );
            };
            match method {
                "callback/build_agent" => match host_tools.door {
                    HostToolsDoor::SessionBuilder => json!({ "tools": host_tools.tools }),
                    HostToolsDoor::AgentCustomizer | HostToolsDoor::RefusingAgentCustomizer => {
                        json!({})
                    }
                },
                "callback/agent_customizer/customize_build"
                    if host_tools.door == HostToolsDoor::RefusingAgentCustomizer =>
                {
                    self.send(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32000,
                            "message": "the host's customizer gives no tools yet",
                        },
                    }));
                    return;
                }
                "callback/agent_customizer/customize_build" => {
                    let mut draft = message["params"]["draft"].clone();
                    if host_tools.door == HostToolsDoor::AgentCustomizer {
                        draft["external_tools"] = Value::Array(host_tools.tools);
                    }
                    draft
                }
                "callback/call_tool" => {
                    self.host_tool_calls.push(message["params"].clone());
                    json!({ "content": host_tools.answer })
                }
                _ => Value::Null,
            }
        };
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    fn pump(&mut self) {
        while let Ok(line) = self.lines.try_recv() {
            if let Ok(message) = serde_json::from_str::<Value>(line.trim()) {
                self.answer_callback(&message);
            }
        }
    }

    /// Poll `condition` until it holds or `deadline` passes, answering the
    /// gateway's callbacks meanwhile; `false` on timeout.
    pub fn eventually(&mut self, deadline: Duration, mut condition: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        loop {
            self.pump();
            if condition() {
                return true;
            }
            if start.elapsed() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// Shut the gateway down through `meta/shutdown`, check the answer of a
    /// stock persistent gateway, and wait for the process to exit cleanly.
    pub fn shutdown_and_reap(&mut self) {
        let response = self.request("meta/shutdown", json!({}), SHUTDOWN_TIMEOUT);
        super::gateway_shutdown::assert_persistent_shutdown_completed(
            &response,
            &format!("[{}] shutdown\n{}", self.label, self.stderr_tail()),
        );
        drop(self.stdin.take());
        let start = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("poll gateway exit") {
                break status;
            }
            if start.elapsed() >= EXIT_TIMEOUT {
                let tail = self.stderr_tail();
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!(
                    "[{}] gateway did not exit within {EXIT_TIMEOUT:?}\n{tail}",
                    self.label
                );
            }
            self.pump();
            thread::sleep(Duration::from_millis(25));
        };
        assert!(
            status.success(),
            "[{}] gateway exited with {status}\n{}",
            self.label,
            self.stderr_tail()
        );
    }

    /// One Console JSON-RPC request over HTTP, through the Console's own
    /// request door: the whole response body. `bearer` is the caller's
    /// token on a Console that requires sign-in, and `None` on an Open one.
    pub fn console_rpc(&self, bearer: Option<&str>, method: &str, params: Value) -> Value {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_mins(1))
            .build()
            .expect("HTTP client");
        let mut request = client
            .post(format!("{}/console/rpc", self.http_base_url))
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }));
        if let Some(bearer) = bearer {
            request = request.bearer_auth(bearer);
        }
        let response = request.send().unwrap_or_else(|error| {
            panic!(
                "[{}] the Console did not answer {method}: {error}\n{}",
                self.label,
                self.stderr_tail()
            )
        });
        response.json().unwrap_or(Value::Null)
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Whether a JSON-RPC answer carries no error.
pub fn answered(response: &Value) -> bool {
    response.get("error").is_none_or(Value::is_null)
}
