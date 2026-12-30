//! `meta/init`, accepted then settled (#550), against the REAL rpc_gateway.
//!
//! - An SDK that does not opt in gets exactly the legacy single response and
//!   never sees `accepted`, progress or a settlement.
//! - An opted-in SDK gets `accepted` (echoing its `init_id`) before any
//!   startup work, ordered `meta/init_progress` phases, and one `ready`
//!   `meta/init_settled` carrying the init result.
//! - A refusal before the first durable phase settles `failed` with
//!   `durable_effects: "none"`; one after it settles `failed` with
//!   `"possible"`; a refusal before acceptance stays the plain error response.
//! - A `meta/shutdown` sent while init is still running settles the init
//!   `failed` (reason `shutdown_requested`) only after cleanup, and is then
//!   answered.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;
use tempfile::TempDir;

/// Hang detector, not a latency bound (see `gateway_exit_reason`).
const BACKSTOP: Duration = Duration::from_secs(90);

const MOB_CONFIG: &str = r#"
[mob]
id = "gateway-init-protocol-test"

[profiles.default]
model = "gpt-5.5"
external_addressable = true
"#;

struct Gateway {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout_lines: mpsc::Receiver<String>,
    stderr_lines: Arc<Mutex<Vec<String>>>,
    _workspace: TempDir,
    state: TempDir,
}

impl Gateway {
    fn spawn() -> Self {
        Self::spawn_with_identity_root(None)
    }

    /// [`Self::spawn`] of the stdio gateway binary at `binary` instead of
    /// this build's.
    fn spawn_binary(binary: &std::path::Path) -> Self {
        Self::spawn_binary_with_identity_root(binary, None)
    }

    /// `spawn`, with the comms identity root at `identity_root` instead of
    /// a directory of this gateway's own. No provider key reaches the
    /// gateway, whichever its test process holds.
    fn spawn_with_identity_root(identity_root: Option<&std::path::Path>) -> Self {
        Self::spawn_binary_with_identity_root(
            std::path::Path::new(env!("CARGO_BIN_EXE_rpc_gateway")),
            identity_root,
        )
    }

    /// [`Self::spawn_with_identity_root`] of the stdio gateway binary at
    /// `binary`.
    fn spawn_binary_with_identity_root(
        binary: &std::path::Path,
        identity_root: Option<&std::path::Path>,
    ) -> Self {
        Self::spawn_binary_logging(binary, identity_root, None)
    }

    /// [`Self::spawn_with_identity_root`], with the gateway's log filter
    /// set to `log_filter` when one is given.
    fn spawn_logging(identity_root: Option<&std::path::Path>, log_filter: Option<&str>) -> Self {
        Self::spawn_binary_logging(
            std::path::Path::new(env!("CARGO_BIN_EXE_rpc_gateway")),
            identity_root,
            log_filter,
        )
    }

    /// [`Self::spawn_binary_with_identity_root`], with the gateway's log
    /// filter (`RUST_LOG`) set to `log_filter` when one is given; else the
    /// gateway keeps its own default.
    fn spawn_binary_logging(
        binary: &std::path::Path,
        identity_root: Option<&std::path::Path>,
        log_filter: Option<&str>,
    ) -> Self {
        let workspace = tempfile::tempdir().expect("workspace tempdir");
        let state = tempfile::tempdir().expect("state tempdir");
        let identity_root = identity_root.map_or_else(
            || workspace.path().join("xdg-state"),
            std::path::Path::to_path_buf,
        );
        let mut command = Command::new(binary);
        command
            .arg("--persistent")
            .current_dir(workspace.path())
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("OPENAI_API_KEY")
            .env_remove("GEMINI_API_KEY")
            .env("XDG_STATE_HOME", identity_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(log_filter) = log_filter {
            command.env("RUST_LOG", log_filter);
        }
        let mut child = command.spawn().expect("spawn rpc_gateway");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let stderr = child.stderr.take().expect("stderr");
        let stderr_lines = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&stderr_lines);
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                sink.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(line);
            }
        });
        let (tx, stdout_lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin: Some(stdin),
            stdout_lines,
            stderr_lines,
            _workspace: workspace,
            state,
        }
    }

    fn send(&mut self, value: Value) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{value}").expect("write");
        stdin.flush().expect("flush");
    }

    fn init(&mut self, params: Value) {
        let state = self.state.path().to_path_buf();
        self.init_at(params, &state);
    }

    /// `init` against `state` instead of this gateway's own state directory.
    fn init_at(&mut self, mut params: Value, state: &std::path::Path) {
        params["mob_config"] = json!(MOB_CONFIG);
        params["persistent_state"] = json!(state);
        self.send(json!({
            "jsonrpc": "2.0", "id": "init", "method": "meta/init", "params": params,
        }));
    }

    /// Next stdout message within the backstop, or a panic naming the wait.
    fn next(&mut self, waiting_for: &str) -> Value {
        let start = Instant::now();
        loop {
            let remaining = BACKSTOP.saturating_sub(start.elapsed());
            let line = self
                .stdout_lines
                .recv_timeout(remaining)
                .unwrap_or_else(|_| {
                    panic!(
                        "no stdout line while waiting for {waiting_for}\nstderr:\n{}",
                        self.stderr_lines.lock().unwrap().join("\n")
                    )
                });
            if let Ok(message) = serde_json::from_str::<Value>(line.trim()) {
                return message;
            }
        }
    }

    /// Read messages until `done` accepts one, answering provider callbacks
    /// with `answer` (or a method-not-found error) on the way. Returns every
    /// message seen, the accepted one last.
    fn read_until(
        &mut self,
        waiting_for: &str,
        mut answer: impl FnMut(&str) -> Option<Value>,
        mut done: impl FnMut(&Value) -> bool,
    ) -> Vec<Value> {
        let mut seen = Vec::new();
        loop {
            let message = self.next(waiting_for);
            if let (Some(method), Some(id)) = (
                message.get("method").and_then(Value::as_str),
                message.get("id").cloned(),
            ) {
                let reply = match answer(method) {
                    Some(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                    None => json!({
                        "jsonrpc": "2.0", "id": id,
                        "error": { "code": -32601, "message": format!("no handler for {method}") },
                    }),
                };
                self.send(reply);
            }
            let finished = done(&message);
            seen.push(message);
            if finished {
                return seen;
            }
        }
    }

    /// Close stdin, then wait for and reap the gateway, returning its actual
    /// exit status for the caller to judge.
    fn wait_exit(&mut self) -> std::process::ExitStatus {
        drop(self.stdin.take());
        let start = Instant::now();
        while start.elapsed() < BACKSTOP {
            if let Some(status) = self.child.try_wait().expect("try_wait") {
                return status;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        panic!("gateway did not exit");
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn is_settled(message: &Value) -> bool {
    message.get("method").and_then(Value::as_str) == Some("meta/init_settled")
}

fn progress_phases(messages: &[Value]) -> Vec<String> {
    messages
        .iter()
        .filter(|m| m.get("method").and_then(Value::as_str) == Some("meta/init_progress"))
        .map(|m| {
            m["params"]["phase"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

#[test]
fn legacy_init_gets_exactly_the_single_response() {
    let mut gateway = Gateway::spawn();
    gateway.init(json!({}));
    let response = gateway.next("the legacy init response");
    assert_eq!(response["id"], "init");
    let result = &response["result"];
    assert!(result["http_base_url"].is_string(), "{response}");
    assert!(
        result.get("init_state").is_none(),
        "legacy SDK saw accepted: {response}"
    );
    assert_eq!(result["stdio_shutdown_handshake"], true);
    // Nothing init-protocol-shaped follows: shut down and check the tail.
    gateway.send(json!({ "jsonrpc": "2.0", "id": "bye", "method": "meta/shutdown", "params": {} }));
    let tail = gateway.read_until("the shutdown answer", |_| None, |m| m["id"] == "bye");
    assert!(
        tail.iter().all(|m| !is_settled(m)
            && m.get("method").and_then(Value::as_str) != Some("meta/init_progress")),
        "{tail:?}"
    );
}

#[test]
fn opted_in_init_is_accepted_then_progresses_then_settles_ready() {
    let mut gateway = Gateway::spawn();
    gateway.init(json!({ "init_protocol": "accepted_then_settled", "init_id": "init-t1" }));
    let accepted = gateway.next("the accepted response");
    assert_eq!(accepted["id"], "init");
    assert_eq!(accepted["result"]["init_state"], "accepted", "{accepted}");
    assert_eq!(accepted["result"]["init_id"], "init-t1");
    assert_eq!(accepted["result"]["provider_callback_timeout_ms"], 130_000);
    assert_eq!(accepted["result"]["stdio_shutdown_handshake"], true);
    assert!(
        accepted["result"].get("http_base_url").is_none(),
        "accepted is not readiness"
    );

    let seen = gateway.read_until("the ready settlement", |_| None, is_settled);
    let settled = seen.last().unwrap();
    assert_eq!(settled["params"]["init_id"], "init-t1");
    assert_eq!(settled["params"]["outcome"], "ready", "{settled}");
    assert!(settled["params"]["http_base_url"].is_string());
    assert!(
        settled.get("id").is_none(),
        "a settlement is a notification"
    );
    let phases = progress_phases(&seen);
    for expected in [
        "storage",
        "owner_publication",
        "prepare",
        "schedules",
        "serve",
    ] {
        assert!(
            phases.contains(&expected.to_string()),
            "missing {expected} in {phases:?}"
        );
    }
    assert!(
        seen.iter()
            .all(|m| m.get("id").and_then(Value::as_str) != Some("init")),
        "the init request is answered once"
    );
}

// -- The ready report names the members the start left broken --------------
//
// Each row boots real gateways over one state directory and one comms
// identity root, as the restarts of one installation do. The first boot of a
// row seats its roster under the default restore, which builds no member, so
// the session limit is not reached; a later boot restores the members as its
// row says. The members answer from the demo model: no provider key is set.
// The row for a member broken after ready seats its members on a loopback
// model that holds every answer until the row releases it (`HeldModel`).

/// The mob of the ready-report rows: turn-driven members a roster seats.
const READY_REPORT_MOB_CONFIG: &str = r#"
[mob]
id = "gateway-ready-report-test"

[profiles.default]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.default.tools]
comms = true
"#;

/// Core's refusal of a session past `runtime_options.max_sessions = 2`.
const SESSION_LIMIT_REASON: &str = "Max sessions reached (2/2)";

/// The mob id of [`READY_REPORT_MOB_CONFIG`], for its realm's binding.
const READY_REPORT_MOB_ID: &str = "gateway-ready-report-test";

/// The model [`HeldModel`] serves.
const HELD_MODEL: &str = "ready-report-held-model";

/// [`READY_REPORT_MOB_CONFIG`] with its members on [`HELD_MODEL`].
fn held_model_mob_config() -> String {
    let config = READY_REPORT_MOB_CONFIG.replace(
        "model = \"gpt-5.5\"",
        &format!("model = \"{HELD_MODEL}\"\nprovider = \"self_hosted\""),
    );
    assert_ne!(
        config, READY_REPORT_MOB_CONFIG,
        "the profile names its model"
    );
    config
}

/// The binding of `realm` to the loopback server of [`HeldModel`].
fn held_model_realm_binding(realm: &str) -> String {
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
default_model = "{HELD_MODEL}"
provider_default = true
"#
    )
}

/// A streamed answer that ends the turn.
const HELD_MODEL_REPLY: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"done\"}}]}\n\n\
                                data: {\"choices\":[{\"finish_reason\":\"stop\"}],\
                                \"usage\":{\"prompt_tokens\":10,\"completion_tokens\":1}}\n\n\
                                data: [DONE]\n\n";

/// A loopback chat-completions model that holds every answer until the row
/// releases it: a member woken onto it holds its session's live work, and
/// with it a place under `max_sessions`, until then. A row can hold it
/// again after a release.
struct HeldModel {
    /// The host config that binds the ready-report mob's realm to it.
    host_config: std::path::PathBuf,
    _dir: TempDir,
    release: tokio::sync::watch::Sender<bool>,
}

async fn held_chat_completions(
    axum::extract::State(mut released): axum::extract::State<tokio::sync::watch::Receiver<bool>>,
) -> impl axum::response::IntoResponse {
    let _ = released.wait_for(|released| *released).await;
    ([("content-type", "text/event-stream")], HELD_MODEL_REPLY)
}

async fn held_models() -> impl axum::response::IntoResponse {
    axum::Json(json!({ "data": [] }))
}

impl HeldModel {
    fn start() -> Self {
        let (release, released) = tokio::sync::watch::channel(false);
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
                        axum::routing::post(held_chat_completions),
                    )
                    .route(
                        "/chat/completions",
                        axum::routing::post(held_chat_completions),
                    )
                    .route("/v1/models", axum::routing::get(held_models))
                    .route("/models", axum::routing::get(held_models))
                    .with_state(released);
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
        let dir = tempfile::tempdir().expect("held model config dir");
        let host_config = dir.path().join("config.toml");
        let mut config = format!(
            r#"
[self_hosted]
default_model = "{HELD_MODEL}"

[self_hosted.servers.loop]
base_url = "http://{address}"

[self_hosted.models."{HELD_MODEL}"]
server = "loop"
remote_model = "{HELD_MODEL}"
display_name = "Ready report held model"
family = "{HELD_MODEL}"
"#
        );
        config.push_str(&held_model_realm_binding("global"));
        config.push_str(&held_model_realm_binding(&format!(
            "mob.{READY_REPORT_MOB_ID}"
        )));
        std::fs::write(&host_config, config).expect("write host config");
        Self {
            host_config,
            _dir: dir,
            release,
        }
    }

    /// Answer every held request, and every later one at once.
    fn release(&self) {
        self.release.send(true).expect("release the model");
    }

    /// Hold every request made from now on, until the next release.
    fn hold(&self) {
        self.release.send(false).expect("hold the model");
    }
}

/// The stdio gateway's default log filter restated, plus the mob crate at
/// DEBUG: the filter of the boots of the session limit rows that wake
/// members. The mob crate writes a member's wake at DEBUG and its retries at
/// INFO, which the default filter drops; with them a failing run's kept
/// stderr says what became of each wake.
const WAKES_LOGGED: &str = "warn,meerkat_meta=info,rpc_gateway=info,meerkat_mob=debug";

/// The gateway's ready-time warning about the members its mob holds broken.
const READY_LOG_MESSAGE: &str = "the mob's start left members broken";

/// The most members that warning names; it counts the rest.
const READY_LOG_NAMED_MEMBERS: usize = 8;

/// The keys of the init result of a start that left no member broken.
const HEALTHY_INIT_RESULT_KEYS: [&str; 11] = [
    "contract_version",
    "control_listen_address",
    "http_base_url",
    "http_public_base_url",
    "identity_bootstrap",
    "loaded_modules",
    "member_restore",
    "runtime_fingerprint",
    "runtime_origin",
    "stdio_shutdown_handshake",
    "stdio_shutdown_horizon_ms",
];

fn roster_identities(members: usize) -> Vec<String> {
    (1..=members).map(|index| format!("m{index:02}")).collect()
}

fn object_keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value
        .as_object()
        .unwrap_or_else(|| panic!("an object: {value}"))
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

/// The `broken_members` entries of an init result or a `meta/status`
/// result, by member id. Empty when the field is absent.
fn broken_members(report: &Value) -> std::collections::BTreeMap<String, Value> {
    report
        .get("broken_members")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    let member = entry["member_id"].as_str().unwrap_or_else(|| {
                        panic!("a broken member entry names its member: {entry}")
                    });
                    (member.to_string(), entry.clone())
                })
                .collect()
        })
        .unwrap_or_default()
}

/// What the status looks of a row answered, kept for a failure's text only:
/// per look the time since the row began to look, and its `broken_members`
/// answer.
#[derive(Default)]
struct StatusLooks {
    looks: Vec<(Duration, String)>,
}

impl StatusLooks {
    /// How many of the last looks a failure's text shows one by one.
    const SHOWN: usize = 20;

    /// Keep the answer `status` gave `elapsed` after the row began to look.
    fn record(&mut self, elapsed: Duration, status: &Value) {
        let answer = match status
            .get("result")
            .and_then(|result| result.get("broken_members"))
        {
            Some(broken) => broken.to_string(),
            None if status.get("error").is_some() => format!("error: {}", status["error"]),
            None => "absent".to_string(),
        };
        self.looks.push((elapsed, answer));
    }

    /// The looks in short: their count, each run of looks that gave one
    /// answer with its first and last time, and the last [`Self::SHOWN`]
    /// looks one by one.
    fn told(&self) -> String {
        let mut runs: Vec<(Duration, Duration, usize, &str)> = Vec::new();
        for (elapsed, answer) in &self.looks {
            match runs.last_mut() {
                Some((_, last, count, same)) if *same == answer.as_str() => {
                    *last = *elapsed;
                    *count += 1;
                }
                _ => runs.push((*elapsed, *elapsed, 1, answer.as_str())),
            }
        }
        let runs: Vec<String> = runs
            .iter()
            .map(|(first, last, count, answer)| {
                format!("{count} from {first:.3?} to {last:.3?} answered broken_members {answer}")
            })
            .collect();
        let last: Vec<String> = self
            .looks
            .iter()
            .skip(self.looks.len().saturating_sub(Self::SHOWN))
            .map(|(elapsed, answer)| format!("{elapsed:.3?}: {answer}"))
            .collect();
        format!(
            "{} look(s); by answer: {runs:?}; the last {}: {last:?}",
            self.looks.len(),
            last.len()
        )
    }
}

/// Per request of `requests`, what its response in `answers` accepted: the
/// completion baseline's epoch and the fencing token, or the error it
/// answered. For a failure's text only.
fn accepted_sends(requests: &[(String, &str, Value)], answers: &[Value]) -> Vec<String> {
    requests
        .iter()
        .zip(answers)
        .map(|((id, _, _), answer)| match answer.get("result") {
            Some(result) => format!(
                "{id}: epoch {} token {}",
                result["completion_baseline"]["epoch"], result["fencing_token"]
            ),
            None => format!("{id}: {}", answer["error"]),
        })
        .collect()
}

/// What one read answered, in short: its result, or its error.
fn answer_of(response: &Value) -> String {
    match response.get("result") {
        Some(result) => result.to_string(),
        None => format!("error: {}", response["error"]),
    }
}

/// Per member a request of `requests` names, what the gateway answers now
/// for its completion cursor and then for its member status: the cursors of
/// all members first (that read touches no session), the member statuses
/// after them. A read the gateway does not answer ends the reads, and the
/// text says so: the reads never replace the failure text they are part of.
/// For a failure's text only.
fn member_reads(boot: &mut ReadyReportBoot, requests: &[(String, &str, Value)]) -> String {
    let identities: Vec<&str> = requests
        .iter()
        .filter_map(|(_, _, params)| params["identity"].as_str())
        .collect();
    let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let cursors: Vec<String> = identities
            .iter()
            .map(|identity| {
                let answer = boot.call(
                    &format!("cursor-{identity}"),
                    "meta/completion_cursor",
                    json!({ "identity": identity }),
                );
                format!("{identity}: {}", answer_of(&answer))
            })
            .collect();
        let statuses: Vec<String> = identities
            .iter()
            .map(|identity| {
                let answer = boot.call(
                    &format!("member-status-{identity}"),
                    "meta/member_status",
                    json!({ "member_id": identity }),
                );
                format!("{identity}: {}", answer_of(&answer))
            })
            .collect();
        format!("completion cursors {cursors:?}; member statuses {statuses:?}")
    }));
    read.unwrap_or_else(|_| "unknown (the gateway did not answer a read)".to_string())
}

/// What a failing row keeps of its run, for its failure text only: what
/// each send was accepted with, where the gateway's whole stderr was written
/// (in the row's own directory, which is kept for reading after such a
/// failure; that file can name members and sessions and is not for sharing
/// as it is), what the gateway answers for each member's completion cursor
/// and member status, and what the status looks answered. The stderr is
/// written before the member reads are made, so the kept log ends at the
/// failure.
fn kept_of_the_run(
    home: &mut ReadyReportHome,
    boot: &mut ReadyReportBoot,
    requests: &[(String, &str, Value)],
    answers: &[Value],
    looks: &StatusLooks,
) -> String {
    let stderr = boot.stderr_kept_in(home.kept());
    let members = member_reads(boot, requests);
    format!(
        "accepted sends: {:?}\nmember reads: {members}\nstatus looks: {}\ngateway stderr: {stderr}",
        accepted_sends(requests, answers),
        looks.told()
    )
}

/// The directories the boots of one ready-report row share.
struct ReadyReportHome {
    root: TempDir,
}

impl ReadyReportHome {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().expect("ready-report home"),
        }
    }

    /// This home's directory, kept after the row ends: a failing row's
    /// text names a file in it.
    fn kept(&mut self) -> &std::path::Path {
        self.root.disable_cleanup(true);
        self.root.path()
    }

    /// Boot a gateway over this home with a roster of `members` identities
    /// and `runtime_options`, through its ready settlement. With
    /// `customizer` the SDK side also answers the agent customizer, and
    /// counts the member builds it is asked for.
    fn boot(
        &self,
        init_id: &str,
        members: usize,
        runtime_options: Value,
        customizer: bool,
    ) -> ReadyReportBoot {
        self.boot_logging(init_id, members, runtime_options, customizer, None, None)
    }

    /// [`Self::boot`], with the gateway's log filter set to `log_filter`
    /// when one is given, and the members on `model` instead of the demo
    /// model when one is given.
    fn boot_logging(
        &self,
        init_id: &str,
        members: usize,
        runtime_options: Value,
        customizer: bool,
        log_filter: Option<&str>,
        model: Option<&HeldModel>,
    ) -> ReadyReportBoot {
        self.boot_as(
            init_id,
            members,
            runtime_options,
            customizer,
            log_filter,
            model,
            false,
        )
    }

    /// [`Self::boot`] of a gateway whose SDK side answers the session
    /// builder: the gateway asks it before each member build, and it agrees
    /// to every build until the row sets
    /// [`ReadyReportBoot::refused_build`].
    fn boot_with_session_builder(
        &self,
        init_id: &str,
        members: usize,
        runtime_options: Value,
    ) -> ReadyReportBoot {
        self.boot_as(init_id, members, runtime_options, false, None, None, true)
    }

    /// The boot every form above makes. With `session_builder` the init
    /// names a session builder on the SDK side.
    #[allow(clippy::too_many_arguments)]
    fn boot_as(
        &self,
        init_id: &str,
        members: usize,
        mut runtime_options: Value,
        customizer: bool,
        log_filter: Option<&str>,
        model: Option<&HeldModel>,
        session_builder: bool,
    ) -> ReadyReportBoot {
        let state = self.root.path().join("state");
        std::fs::create_dir_all(&state).expect("state directory");
        let gateway = Gateway::spawn_logging(Some(&self.root.path().join("xdg-state")), log_filter);
        let mob_config = match model {
            Some(model) => {
                runtime_options["meerkat_config_path"] = json!(model.host_config);
                held_model_mob_config()
            }
            None => {
                runtime_options["demo_llm"] = json!(true);
                READY_REPORT_MOB_CONFIG.to_string()
            }
        };
        let mut params = json!({
            "init_protocol": "accepted_then_settled",
            "init_id": init_id,
            "mob_config": mob_config,
            "persistent_state": state,
            "has_roster_provider": true,
            "runtime_options": runtime_options,
        });
        if customizer {
            params["has_agent_customizer"] = json!(true);
        }
        if session_builder {
            params["has_session_builder"] = json!(true);
        }
        let roster = roster_identities(members)
            .into_iter()
            .map(|identity| {
                json!({
                    "identity": identity,
                    "profile": "default",
                    "addressability": "addressable",
                    "display_name": null,
                    "labels": {},
                    "context": null,
                    "additional_instructions": [],
                })
            })
            .collect();
        let mut boot = ReadyReportBoot {
            gateway,
            roster: Value::Array(roster),
            customizer_builds: 0,
            refused_build: None,
            settled: Value::Null,
        };
        boot.gateway.send(json!({
            "jsonrpc": "2.0", "id": "init", "method": "meta/init", "params": params,
        }));
        let seen = boot.pump("the ready settlement", is_settled);
        boot.settled = seen.last().expect("a settlement")["params"].clone();
        assert_eq!(
            boot.settled["outcome"], "ready",
            "{init_id}: {}",
            boot.settled
        );
        boot
    }
}

/// One boot of a ready-report row, past its ready settlement.
struct ReadyReportBoot {
    gateway: Gateway,
    /// What the roster callback answers.
    roster: Value,
    /// The member builds the agent customizer was asked for so far.
    customizer_builds: usize,
    /// The reason the session builder refuses every member build with from
    /// now on. `None`: it agrees to every build, changing nothing.
    refused_build: Option<&'static str>,
    /// The `meta/init_settled` params.
    settled: Value,
}

impl ReadyReportBoot {
    /// Read messages until `done` accepts one, answering the roster, the
    /// agent customizer and the session builder callbacks on the way.
    /// Returns every message seen, the accepted one last.
    fn pump(&mut self, waiting_for: &str, mut done: impl FnMut(&Value) -> bool) -> Vec<Value> {
        let mut seen = Vec::new();
        loop {
            let message = self.gateway.next(waiting_for);
            if let (Some(method), Some(id)) = (
                message.get("method").and_then(Value::as_str),
                message.get("id").cloned(),
            ) {
                let reply = match method {
                    "callback/roster_provider/roster" => {
                        json!({ "jsonrpc": "2.0", "id": id, "result": self.roster })
                    }
                    "callback/agent_customizer/customize_build" => {
                        self.customizer_builds += 1;
                        json!({ "jsonrpc": "2.0", "id": id, "result": message["params"]["draft"] })
                    }
                    "callback/agent_customizer/after_create" => {
                        json!({ "jsonrpc": "2.0", "id": id, "result": null })
                    }
                    "callback/build_agent" => match self.refused_build {
                        Some(reason) => json!({
                            "jsonrpc": "2.0", "id": id,
                            "error": { "code": -32000, "message": reason },
                        }),
                        None => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
                    },
                    other => json!({
                        "jsonrpc": "2.0", "id": id,
                        "error": { "code": -32601, "message": format!("no handler for {other}") },
                    }),
                };
                self.gateway.send(reply);
            }
            let finished = done(&message);
            seen.push(message);
            if finished {
                return seen;
            }
        }
    }

    /// Send a request and return its response.
    fn call(&mut self, id: &str, method: &str, params: Value) -> Value {
        self.gateway.send(json!({
            "jsonrpc": "2.0", "id": id, "method": method, "params": params,
        }));
        let mut seen = self.pump(method, |message| {
            message.get("method").is_none() && message["id"] == id
        });
        seen.pop().expect("the response")
    }

    /// Send every `(id, method, params)` request at once and return the
    /// responses in request order.
    fn call_all(&mut self, requests: &[(String, &str, Value)]) -> Vec<Value> {
        for (id, method, params) in requests {
            self.gateway.send(json!({
                "jsonrpc": "2.0", "id": id, "method": method, "params": params,
            }));
        }
        let mut pending: std::collections::BTreeSet<&str> =
            requests.iter().map(|(id, _, _)| id.as_str()).collect();
        let seen = self.pump("the responses of the requests sent together", |message| {
            if message.get("method").is_none()
                && let Some(id) = message["id"].as_str()
            {
                pending.remove(id);
            }
            pending.is_empty()
        });
        requests
            .iter()
            .map(|(id, _, _)| {
                seen.iter()
                    .find(|message| message.get("method").is_none() && message["id"] == id.as_str())
                    .cloned()
                    .expect("the response")
            })
            .collect()
    }

    /// The members `meta/list_members` reads broken.
    fn members_listed_broken(&mut self) -> std::collections::BTreeSet<String> {
        let listed = self.call("list-members", "meta/list_members", json!({}));
        listed["result"]
            .as_array()
            .unwrap_or_else(|| panic!("a member list: {listed}"))
            .iter()
            .filter(|member| member["state"] == "broken")
            .map(|member| {
                member["agent_identity"]
                    .as_str()
                    .unwrap_or_else(|| panic!("a listed member names itself: {member}"))
                    .to_string()
            })
            .collect()
    }

    /// The gateway's stderr lines that carry `needle`, waiting a while for
    /// the first: the gateway writes its log before the line it answers with,
    /// and this process reads the two pipes on separate threads.
    fn stderr_lines_with(&self, needle: &str) -> Vec<String> {
        let start = Instant::now();
        loop {
            let lines: Vec<String> = self
                .gateway
                .stderr_lines
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .filter(|line| line.contains(needle))
                .cloned()
                .collect();
            if !lines.is_empty() || start.elapsed() > Duration::from_secs(10) {
                return lines;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Write every stderr line the gateway wrote so far to a file in
    /// `directory` and say where: the line count and the path, or why the
    /// file could not be written. For a failure's text only.
    fn stderr_kept_in(&self, directory: &std::path::Path) -> String {
        let lines = self
            .gateway
            .stderr_lines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let path = directory.join("gateway-stderr.log");
        match std::fs::write(&path, lines.join("\n")) {
            Ok(()) => format!("{} line(s) in {}", lines.len(), path.display()),
            Err(error) => format!(
                "{} line(s), not written to {}: {error}",
                lines.len(),
                path.display()
            ),
        }
    }

    /// Shut the gateway down and require an ordinary exit.
    fn stop(mut self) {
        let answer = self.call("bye", "meta/shutdown", json!({}));
        assert_eq!(answer["result"]["shutdown"], true, "{answer}");
        let status = self.gateway.wait_exit();
        assert!(status.success(), "gateway exit status: {status}");
    }
}

/// A start that restores more members than `max_sessions` admits is ready,
/// and its ready report names exactly the members Core holds broken, each
/// with Core's reason: the same entries `meta/status` answers with. The
/// session limit's refusal carries no machine code, so the entries carry
/// none. The gateway also warns once, with the count and the names.
#[test]
fn ready_report_names_exactly_the_members_the_start_left_broken() {
    let home = ReadyReportHome::new();
    let seated = home.boot("init-rr1-seat", 3, json!({ "max_sessions": 2 }), false);
    assert!(
        seated.settled.get("broken_members").is_none(),
        "a start that builds no member leaves none broken: {}",
        seated.settled
    );
    seated.stop();

    let mut eager = home.boot(
        "init-rr1-eager",
        3,
        json!({ "member_restore": "eager", "max_sessions": 2 }),
        false,
    );
    let listed_broken = eager.members_listed_broken();
    assert_eq!(
        listed_broken.len(),
        1,
        "two sessions for three restored members leave one broken: {listed_broken:?}"
    );
    assert!(
        eager.settled.get("broken_members").is_some(),
        "the ready report names the members the start left broken: {}",
        eager.settled
    );
    let named = broken_members(&eager.settled);
    assert_eq!(
        named
            .keys()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>(),
        listed_broken,
        "{}",
        eager.settled
    );
    for (member, entry) in &named {
        assert_eq!(
            object_keys(entry),
            ["error", "member_id"],
            "{member}: a session limit refusal has no machine code: {entry}"
        );
        assert!(
            entry["error"]
                .as_str()
                .is_some_and(|error| error.contains(SESSION_LIMIT_REASON)),
            "{member}: {entry}"
        );
    }

    let status = eager.call("status", "meta/status", json!({}));
    assert_eq!(
        status["result"]["broken_members"], eager.settled["broken_members"],
        "meta/status names the same members: {status}"
    );

    let warnings = eager.stderr_lines_with(READY_LOG_MESSAGE);
    assert_eq!(warnings.len(), 1, "one ready-time warning: {warnings:?}");
    assert!(
        warnings[0].contains("broken_member_count=1"),
        "{warnings:?}"
    );
    for member in named.keys() {
        assert!(warnings[0].contains(member.as_str()), "{warnings:?}");
    }
    eager.stop();
}

/// A start that left no member broken writes the init result it wrote
/// before a ready report could name one: the same keys with no
/// `broken_members`, as the legacy response and as the ready settlement,
/// with or without restored members.
#[test]
fn ready_report_of_a_healthy_start_is_unchanged() {
    let mut legacy = Gateway::spawn();
    legacy.init(json!({}));
    let response = legacy.next("the legacy init response");
    assert_eq!(
        object_keys(&response["result"]),
        HEALTHY_INIT_RESULT_KEYS,
        "{response}"
    );

    let home = ReadyReportHome::new();
    home.boot("init-rr2-seat", 3, json!({}), false).stop();
    let eager = home.boot(
        "init-rr2-eager",
        3,
        json!({ "member_restore": "eager" }),
        false,
    );
    let mut settled_keys: Vec<&str> = HEALTHY_INIT_RESULT_KEYS.to_vec();
    settled_keys.extend(["init_id", "outcome"]);
    settled_keys.sort_unstable();
    assert_eq!(
        object_keys(&eager.settled),
        settled_keys,
        "{}",
        eager.settled
    );
    assert_eq!(
        eager.settled["identity_bootstrap"]["counts"]["broken"], 0,
        "{}",
        eager.settled
    );
    assert_eq!(
        eager.settled["member_restore"],
        json!({ "boot_set": "observed" })
    );
    assert!(
        eager.stderr_lines_with(READY_LOG_MESSAGE).is_empty(),
        "a healthy start warns of no broken member"
    );
    eager.stop();
}

/// The reason the session builder of the row for a member broken after ready
/// refuses the member's build with.
const REFUSED_BUILD_REASON: &str = "the host refuses the build of this member";

/// The ready report is a snapshot of the moment the gateway became ready. A
/// member that breaks later (here: the host's session builder refuses the
/// build of its first wake) is named by `meta/status`, which reads the mob
/// when it is asked; the settlement written at ready named none.
#[test]
fn a_member_broken_after_ready_is_named_by_status_and_not_by_the_ready_report() {
    let home = ReadyReportHome::new();
    home.boot_with_session_builder("init-rr3-seat", 3, json!({}))
        .stop();

    let mut lazy = home.boot_with_session_builder("init-rr3-lazy", 3, json!({}));
    assert!(
        lazy.settled.get("broken_members").is_none(),
        "the default restore builds no member, so none is broken at ready: {}",
        lazy.settled
    );
    let before = lazy.call("status-before", "meta/status", json!({}));
    assert!(before["result"].get("broken_members").is_none(), "{before}");

    // From here the host refuses every member build it is asked for. One
    // delivery wakes one member, and that member's build is the one refused.
    // What the delivery itself answers is not this row's subject: the answer
    // is kept for the failure text only.
    lazy.refused_build = Some(REFUSED_BUILD_REASON);
    let delivery = lazy.call(
        "send-m01",
        "meta/send",
        json!({ "identity": "m01", "content": "wake" }),
    );
    let start = Instant::now();
    // What each status look answered: kept for a failure's text only.
    let mut looks = StatusLooks::default();
    let broken = loop {
        let status = lazy.call("status-after", "meta/status", json!({}));
        looks.record(start.elapsed(), &status);
        let broken = broken_members(&status["result"]);
        if !broken.is_empty() {
            break broken;
        }
        if start.elapsed() >= BACKSTOP {
            let listed = lazy.call("list-after", "meta/list_members", json!({}));
            panic!(
                "no member read broken after the host refused its build\n\
                 delivery: {delivery}\nmembers: {listed}\nstatus looks: {}",
                looks.told()
            );
        }
        thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(
        broken.keys().map(String::as_str).collect::<Vec<_>>(),
        ["m01"],
        "{broken:?}\ndelivery: {delivery}\nstatus looks: {}",
        looks.told()
    );
    assert!(
        broken["m01"]["error"]
            .as_str()
            .is_some_and(|error| error.contains(REFUSED_BUILD_REASON)),
        "{broken:?}\ndelivery: {delivery}"
    );
    assert!(
        lazy.settled.get("broken_members").is_none(),
        "the settlement is not rewritten"
    );
    lazy.stop();
}

/// The stdio gateway's default limit on sessions with live work
/// (`runtime_options.max_sessions`).
const DEFAULT_SESSION_LIMIT: usize = 16;

/// Core's refusal of a session past [`DEFAULT_SESSION_LIMIT`].
const DEFAULT_SESSION_LIMIT_REASON: &str = "Max sessions reached (16/16)";

/// How the warning of a wake that is to be retried begins its reason when
/// the step that was refused is a seat's first create.
const MET_AT_FIRST_CREATE: &str = "failed to create the session of member";

/// How that warning begins its reason when the step that was refused is the
/// resume of the session a member already has.
const MET_AT_SESSION_RESUME: &str = "the restore of durable session";

/// The ticket of the turn a delivery sent with `track_turn` was accepted
/// with.
fn ticket_of(delivery: &Value) -> Option<String> {
    delivery["result"]["turn"]["ticket"]
        .as_str()
        .map(str::to_string)
}

/// The shared body of the rows for a wake that finds every place under the
/// session limit taken. Every member of `lazy`'s roster, which has one
/// member more than the limit has places, is sent to at once while `model`
/// holds every answer. One delivery is answered with the retryable wake
/// refusal (`-32052`, `identity_wake_retryable`): nothing of it is accepted,
/// the member stays seated, and `meta/status` names no broken member and
/// names that member alone as one whose wake ended retryable
/// (`retrying_members`, with the kind `resume_gate_unavailable`). The
/// gateway's log names the limit (`limit_reason`) in a warning, and that
/// warning says where the wake met it (`met_at`: the words Core's restore
/// gives the step that was refused, which tell a first create from the
/// resume of a session). Once the held turns have ended, the same delivery,
/// sent again, is accepted, its turn completes, the identity's completion
/// cursor counts it, and the status names no member as retrying.
fn one_wake_past_the_session_limit_is_refused_retryably_and_wakes_later(
    home: &mut ReadyReportHome,
    lazy: &mut ReadyReportBoot,
    model: &HeldModel,
    members: usize,
    limit_reason: &str,
    met_at: &str,
) {
    let requests: Vec<(String, &str, Value)> = roster_identities(members)
        .into_iter()
        .map(|identity| {
            (
                format!("send-{identity}"),
                "meta/send",
                json!({ "identity": identity, "content": "wake", "track_turn": true }),
            )
        })
        .collect();
    let deliveries = lazy.call_all(&requests);
    let status = lazy.call("status-refused", "meta/status", json!({}));
    let mut looks = StatusLooks::default();
    looks.record(Duration::ZERO, &status);

    let mut refused = Vec::new();
    let mut tickets = Vec::new();
    for ((_, _, params), delivery) in requests.iter().zip(&deliveries) {
        let identity = params["identity"].as_str().expect("an identity");
        match (delivery.get("error"), ticket_of(delivery)) {
            (Some(error), _) => refused.push((identity.to_string(), error.clone())),
            (None, Some(ticket)) => tickets.push((identity.to_string(), ticket)),
            (None, None) => panic!(
                "{identity}: an accepted delivery names its turn: {delivery}\n{}",
                kept_of_the_run(home, lazy, &requests, &deliveries, &looks)
            ),
        }
    }
    assert_eq!(
        refused.len(),
        1,
        "one delivery more than the limit has places is refused: {refused:?}\n{}",
        kept_of_the_run(home, lazy, &requests, &deliveries, &looks)
    );
    let (late, refusal) = refused.remove(0);
    eprintln!("SESSION-LIMIT the delivery to the member past the limit was answered: {refusal}");
    assert_eq!(
        (
            &refusal["code"],
            &refusal["data"]["kind"],
            &refusal["data"]["retryable"],
            &refusal["data"]["identity"],
        ),
        (
            &json!(-32052),
            &json!("identity_wake_retryable"),
            &json!(true),
            &json!(late),
        ),
        "the delivery is refused retryably: {refusal}\n{}",
        kept_of_the_run(home, lazy, &requests, &deliveries, &looks)
    );
    assert!(
        status["result"].get("broken_members").is_none(),
        "a member whose wake found no place is not broken: {status}\n{}",
        kept_of_the_run(home, lazy, &requests, &deliveries, &looks)
    );
    let listed_broken = lazy.members_listed_broken();
    assert!(
        listed_broken.is_empty(),
        "no member is listed broken: {listed_broken:?}"
    );
    // The status names the member whose wake found no place as one whose
    // wake ended retryable, with the kind of that end, and names no other
    // member so. The status reads the state the mob's actor last published,
    // so the row looks until it names one.
    let looking = Instant::now();
    let retrying = loop {
        let status = lazy.call("status-retrying", "meta/status", json!({}));
        if let Some(retrying) = status["result"].get("retrying_members") {
            break retrying.clone();
        }
        assert!(
            looking.elapsed() < BACKSTOP,
            "the status names the member whose wake ended retryable: {status}\n{}",
            kept_of_the_run(home, lazy, &requests, &deliveries, &looks)
        );
        thread::sleep(Duration::from_millis(100));
    };
    eprintln!("SESSION-LIMIT the status named as retrying: {retrying}");
    assert_eq!(
        retrying,
        json!([{ "member_id": late, "kind": "resume_gate_unavailable" }]),
        "exactly the member past the limit, with the kind of its wake's end\n{}",
        kept_of_the_run(home, lazy, &requests, &deliveries, &looks)
    );
    let limit_lines = lazy.stderr_lines_with(limit_reason);
    assert!(
        limit_lines
            .iter()
            .any(|line| line.contains("WARN") && line.contains(met_at)),
        "the gateway's log names the limit the wake met, in a warning that says where \
         ({met_at:?}): {limit_lines:?}\n{}",
        kept_of_the_run(home, lazy, &requests, &deliveries, &looks)
    );

    // The held turns end: every place is free again.
    model.release();
    for (identity, ticket) in &tickets {
        let turn = lazy.call(
            &format!("turn-{identity}"),
            "meta/wait_for_turn",
            json!({ "identity": identity, "ticket": ticket, "timeout_ms": 60_000 }),
        );
        assert_eq!(
            turn["result"]["state"], "completed",
            "{identity}: a held turn completes once the model answers: {turn}"
        );
    }

    // The same delivery, sent again: accepted now, and its turn completes.
    let again = lazy.call(
        "send-again",
        "meta/send",
        json!({ "identity": late, "content": "wake", "track_turn": true }),
    );
    let ticket = ticket_of(&again).unwrap_or_else(|| {
        panic!(
            "{late}: the delivery sent again is accepted with its turn: {again}\n{}",
            kept_of_the_run(home, lazy, &requests, &deliveries, &looks)
        )
    });
    let turn = lazy.call(
        "turn-again",
        "meta/wait_for_turn",
        json!({ "identity": late, "ticket": ticket, "timeout_ms": 60_000 }),
    );
    assert_eq!(
        turn["result"]["state"], "completed",
        "{late}: the turn of the delivery sent again completes: {turn}"
    );
    let counted = lazy.call(
        "completion-again",
        "meta/wait_for_completion",
        json!({
            "identity": late,
            "after": again["result"]["completion_baseline"],
            "timeout_ms": 60_000,
        }),
    );
    eprintln!("SESSION-LIMIT the identity's completion wait after that turn answered: {counted}");
    assert_eq!(
        counted["result"]["outcome"], "completed",
        "{late}: the identity's completion cursor counts the turn: {counted}"
    );
    let after = lazy.call("status-after", "meta/status", json!({}));
    assert!(after["result"].get("broken_members").is_none(), "{after}");
    assert!(
        after["result"].get("retrying_members").is_none(),
        "a member that came up is no longer named as retrying: {after}"
    );
}

/// A member whose first wake finds every place under the session limit taken
/// is not broken. One member more than the stdio gateway's default limit
/// admits is seated, and none of them has a session yet. All are sent to at
/// once: the wakes of sixteen members take the limit's places, and the first
/// create of the seventeenth is refused
/// ([`one_wake_past_the_session_limit_is_refused_retryably_and_wakes_later`]).
#[test]
fn a_member_past_the_default_session_limit_is_refused_retryably_and_wakes_once_a_place_is_free() {
    let members = DEFAULT_SESSION_LIMIT + 1;
    let model = HeldModel::start();
    let mut home = ReadyReportHome::new();
    // No `max_sessions`: both boots run on the gateway's default.
    home.boot_logging(
        "init-sl1-seat",
        members,
        json!({}),
        false,
        None,
        Some(&model),
    )
    .stop();
    let mut lazy = home.boot_logging(
        "init-sl1-lazy",
        members,
        json!({}),
        false,
        Some(WAKES_LOGGED),
        Some(&model),
    );
    one_wake_past_the_session_limit_is_refused_retryably_and_wakes_later(
        &mut home,
        &mut lazy,
        &model,
        members,
        DEFAULT_SESSION_LIMIT_REASON,
        MET_AT_FIRST_CREATE,
    );
    lazy.stop();
}

/// The same for members that have a session already. Three members each run
/// one turn, the gateway is stopped and started again, which leaves them
/// dormant over their sessions, and all three are sent to at once at a limit
/// of two. Two wakes resume their members and take both places; the resume
/// of the third finds none
/// ([`one_wake_past_the_session_limit_is_refused_retryably_and_wakes_later`]).
#[test]
fn a_member_with_a_session_woken_past_the_session_limit_is_refused_retryably_and_wakes_later() {
    let model = HeldModel::start();
    // The members' first turns are answered at once.
    model.release();
    let mut home = ReadyReportHome::new();
    let mut first = home.boot_logging(
        "init-sl3-first",
        3,
        json!({ "max_sessions": 2 }),
        false,
        None,
        Some(&model),
    );
    for identity in roster_identities(3) {
        let sent = first.call(
            &format!("first-{identity}"),
            "meta/send",
            json!({ "identity": identity, "content": "first", "track_turn": true }),
        );
        let ticket = ticket_of(&sent)
            .unwrap_or_else(|| panic!("{identity}: the first delivery names its turn: {sent}"));
        let turn = first.call(
            &format!("first-turn-{identity}"),
            "meta/wait_for_turn",
            json!({ "identity": identity, "ticket": ticket, "timeout_ms": 60_000 }),
        );
        assert_eq!(
            turn["result"]["state"], "completed",
            "{identity}: the first turn completes: {turn}"
        );
    }
    first.stop();

    // From here the model holds every answer.
    model.hold();
    let mut lazy = home.boot_logging(
        "init-sl3-lazy",
        3,
        json!({ "max_sessions": 2 }),
        false,
        Some(WAKES_LOGGED),
        Some(&model),
    );
    assert!(
        lazy.settled.get("broken_members").is_none(),
        "the default restore builds no member, so none is broken at ready: {}",
        lazy.settled
    );
    one_wake_past_the_session_limit_is_refused_retryably_and_wakes_later(
        &mut home,
        &mut lazy,
        &model,
        3,
        SESSION_LIMIT_REASON,
        MET_AT_SESSION_RESUME,
    );
    lazy.stop();
}

/// What the sender of a turn is told when the turn of a member that is
/// already live finds no place under the session limit. Three members are
/// live and idle (each has run one turn), the limit is two, and the model
/// holds every answer while all three are sent to at once. Two turns take
/// the limit's two places. The third delivery is accepted like the other
/// two, with its ticket; its turn is offered three times, finds no place
/// each time, and is abandoned. Three answers are pinned:
///
/// - the delivery answers without an error and names its turn;
/// - the ticket's wait settles `failed`, with the limit's sentence as its
///   error;
/// - the identity's completion wait, issued as soon as the delivery was
///   answered, is told nothing and ends at its own deadline.
///
/// The member is not broken, and a turn sent to it once the held turns have
/// ended completes.
#[test]
fn a_live_members_turn_past_the_session_limit_fails_its_ticket_and_the_identity_wait_times_out() {
    let model = HeldModel::start();
    // The members' first turns are answered at once.
    model.release();
    let mut home = ReadyReportHome::new();
    home.boot_logging(
        "init-sl2-seat",
        3,
        json!({ "max_sessions": 2 }),
        false,
        None,
        Some(&model),
    )
    .stop();
    let mut live = home.boot_logging(
        "init-sl2-live",
        3,
        json!({ "max_sessions": 2 }),
        false,
        Some(WAKES_LOGGED),
        Some(&model),
    );

    // Each member runs one turn, one after the other: all three are live
    // and idle afterwards, and an idle member holds no place.
    for identity in roster_identities(3) {
        let first = live.call(
            &format!("first-{identity}"),
            "meta/send",
            json!({ "identity": identity, "content": "first", "track_turn": true }),
        );
        let ticket = ticket_of(&first)
            .unwrap_or_else(|| panic!("{identity}: the first delivery names its turn: {first}"));
        let turn = live.call(
            &format!("first-turn-{identity}"),
            "meta/wait_for_turn",
            json!({ "identity": identity, "ticket": ticket, "timeout_ms": 60_000 }),
        );
        assert_eq!(
            turn["result"]["state"], "completed",
            "{identity}: the first turn completes: {turn}"
        );
    }

    // From here the model holds every answer: a turn that starts keeps its
    // place until the row releases the model.
    model.hold();
    let requests: Vec<(String, &str, Value)> = roster_identities(3)
        .into_iter()
        .map(|identity| {
            (
                format!("send-{identity}"),
                "meta/send",
                json!({ "identity": identity, "content": "held", "track_turn": true }),
            )
        })
        .collect();
    let deliveries = live.call_all(&requests);
    let looks = StatusLooks::default();

    // The first answer: every delivery is accepted and names its turn.
    let tickets: Vec<(String, String)> = requests
        .iter()
        .zip(&deliveries)
        .map(|((_, _, params), delivery)| {
            let identity = params["identity"].as_str().expect("an identity");
            let ticket = ticket_of(delivery).unwrap_or_else(|| {
                panic!(
                    "{identity}: the delivery to a live member is accepted with its turn: \
                     {delivery}\n{}",
                    kept_of_the_run(&mut home, &mut live, &requests, &deliveries, &looks)
                )
            });
            (identity.to_string(), ticket)
        })
        .collect();

    // The third answer is asked for first, as soon as the deliveries are
    // answered: the identity's completion wait from each delivery's baseline.
    let waits: Vec<(String, &str, Value)> = requests
        .iter()
        .zip(&deliveries)
        .map(|((_, _, params), delivery)| {
            let identity = params["identity"].as_str().expect("an identity");
            (
                format!("completion-{identity}"),
                "meta/wait_for_completion",
                json!({
                    "identity": identity,
                    "after": delivery["result"]["completion_baseline"],
                    "timeout_ms": 5_000,
                }),
            )
        })
        .collect();
    let waited = live.call_all(&waits);

    // The second answer: one turn failed for the limit, two are held.
    let start = Instant::now();
    let (late, ticket) = loop {
        let failed: Vec<&(String, String)> = tickets
            .iter()
            .filter(|(identity, ticket)| {
                let turn = live.call(
                    &format!("turn-{identity}"),
                    "meta/turn_result",
                    json!({ "identity": identity, "ticket": ticket }),
                );
                turn["result"]["state"] == "failed"
            })
            .collect();
        if let [(identity, ticket)] = failed.as_slice() {
            break (identity.clone(), ticket.clone());
        }
        assert!(
            failed.is_empty(),
            "one turn finds no place, the other two hold the limit's places: {failed:?}\n{}",
            kept_of_the_run(&mut home, &mut live, &requests, &deliveries, &looks)
        );
        assert!(
            start.elapsed() < BACKSTOP,
            "no turn was reported failed\n{}",
            kept_of_the_run(&mut home, &mut live, &requests, &deliveries, &looks)
        );
        thread::sleep(Duration::from_millis(100));
    };
    let turn = live.call(
        "turn-abandoned",
        "meta/wait_for_turn",
        json!({ "identity": late, "ticket": ticket, "timeout_ms": 30_000 }),
    );
    eprintln!("SESSION-LIMIT the ticket of the turn that found no place answered: {turn}");
    assert_eq!(
        (&turn["result"]["state"], &turn["result"]["wait"]),
        (&json!("failed"), &json!("settled")),
        "{late}: the ticket's wait settles failed: {turn}"
    );
    let error = turn["result"]["error"].as_str().unwrap_or_default();
    assert!(
        error.contains("was abandoned") && error.contains(SESSION_LIMIT_REASON),
        "{late}: the failed turn's error is the limit's sentence: {turn}"
    );

    let wait = requests
        .iter()
        .zip(&waited)
        .find(|((_, _, params), _)| params["identity"] == late.as_str())
        .map(|(_, wait)| wait)
        .expect("the abandoned member's completion wait");
    eprintln!("SESSION-LIMIT the identity's completion wait of that member answered: {wait}");
    assert_eq!(
        wait["result"]["outcome"], "timed_out",
        "{late}: the identity's completion wait is told nothing: {wait}"
    );

    let status = live.call("status-abandoned", "meta/status", json!({}));
    assert!(
        status["result"].get("broken_members").is_none(),
        "a live member whose turn found no place is not broken: {status}"
    );
    assert!(
        !live.stderr_lines_with("MaxAttemptsExhausted").is_empty(),
        "the gateway warns of the abandoned input\n{}",
        kept_of_the_run(&mut home, &mut live, &requests, &deliveries, &looks)
    );

    // The held turns end, and the member whose turn was abandoned runs the
    // next turn sent to it.
    model.release();
    for (identity, ticket) in tickets.iter().filter(|(identity, _)| *identity != late) {
        let turn = live.call(
            &format!("held-turn-{identity}"),
            "meta/wait_for_turn",
            json!({ "identity": identity, "ticket": ticket, "timeout_ms": 60_000 }),
        );
        assert_eq!(
            turn["result"]["state"], "completed",
            "{identity}: a held turn completes once the model answers: {turn}"
        );
    }
    let next = live.call(
        "send-next",
        "meta/send",
        json!({ "identity": late, "content": "next", "track_turn": true }),
    );
    let ticket = ticket_of(&next)
        .unwrap_or_else(|| panic!("{late}: the next delivery names its turn: {next}"));
    let turn = live.call(
        "turn-next",
        "meta/wait_for_turn",
        json!({ "identity": late, "ticket": ticket, "timeout_ms": 60_000 }),
    );
    assert_eq!(
        turn["result"]["state"], "completed",
        "{late}: the next turn completes: {turn}"
    );
    live.stop();
}

/// The ready-time warning names at most `READY_LOG_NAMED_MEMBERS` members
/// and counts the rest; the ready report itself lists every one.
#[test]
fn ready_log_line_names_a_bounded_number_of_members_and_counts_the_rest() {
    let members = READY_LOG_NAMED_MEMBERS + 3;
    let home = ReadyReportHome::new();
    home.boot(
        "init-rr4-seat",
        members,
        json!({ "max_sessions": 2 }),
        false,
    )
    .stop();

    let eager = home.boot(
        "init-rr4-eager",
        members,
        json!({ "member_restore": "eager", "max_sessions": 2 }),
        false,
    );
    let named = broken_members(&eager.settled);
    assert_eq!(
        named.len(),
        members - 2,
        "the ready report lists every broken member: {}",
        eager.settled
    );
    let warnings = eager.stderr_lines_with(READY_LOG_MESSAGE);
    assert_eq!(warnings.len(), 1, "one ready-time warning: {warnings:?}");
    let line = &warnings[0];
    assert!(
        line.contains(&format!("broken_member_count={}", named.len())),
        "{line}"
    );
    let named_in_line = named
        .keys()
        .filter(|member| line.contains(member.as_str()))
        .count();
    assert_eq!(named_in_line, READY_LOG_NAMED_MEMBERS, "{line}");
    assert!(line.contains("and 1 more"), "{line}");
    eager.stop();
}

/// Reading the broken members builds no member: a restart under the default
/// restore asks the agent customizer for no member build before ready, and
/// for none when `meta/status` reads the same list.
#[test]
fn the_ready_report_and_the_status_read_build_no_member() {
    let home = ReadyReportHome::new();
    home.boot("init-rr5-seat", 3, json!({}), true).stop();

    let mut lazy = home.boot("init-rr5-lazy", 3, json!({}), true);
    assert_eq!(
        lazy.customizer_builds, 0,
        "the default restore builds no member before ready"
    );
    assert!(
        lazy.settled.get("broken_members").is_none(),
        "{}",
        lazy.settled
    );
    let status = lazy.call("status", "meta/status", json!({}));
    assert!(status["result"].get("broken_members").is_none(), "{status}");
    assert_eq!(
        lazy.customizer_builds, 0,
        "reading the broken members built a member"
    );
    lazy.stop();
}

/// The agent whose stored record the rows below write in a later form.
const LATER_FORM_IDENTITY: &str = "later";

/// The member of that stored record which this build does not know.
const LATER_FORM_MEMBER: &str = "a_member_this_build_does_not_know";

/// The gateway's ready-time warning about the agents whose stored record it
/// cannot read.
const UNREADABLE_READY_LOG_MESSAGE: &str = "whose stored record this build cannot read";

/// The mob store a launch over `state` keeps.
fn mob_store_of(state: &std::path::Path) -> std::path::PathBuf {
    state.join("event_log.sqlite3")
}

/// The records of the ready-report mob's agents in the store under `state`,
/// as Core counts a store no mob runs over: how many there are, and how many
/// of them this build cannot read.
fn stored_identity_records(state: &std::path::Path) -> (usize, usize) {
    let rows = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime for the store read")
        .block_on(meerkat_mob::MobStorage::read_identity_record_rows(
            mob_store_of(state),
        ))
        .expect("Core counts the store's identity records");
    rows.get(&meerkat_mob::MobId::from(READY_REPORT_MOB_ID))
        .map_or((0, 0), |rows| (rows.created_rows, rows.unreadable))
}

/// Write into the mob store under `state` the record of one more agent of
/// the ready-report mob, `identity`, in the form a later build would have
/// written it: this build's own record of a present agent, with one member
/// more that this build does not know. Nothing else of the store is
/// touched, and the store must be the ready-report mob's.
fn write_an_identity_record_of_a_later_form(state: &std::path::Path, identity: &str) {
    let member = meerkat_meta::member_comms_id::roster_member_id_for_identity(identity);
    let record = meerkat_mob::CreatedIdentityRecord::with_spec(
        meerkat_mob::MobId::from(READY_REPORT_MOB_ID),
        meerkat_mob::CreatedIdentitySpec::new(member.clone(), "default"),
        1,
        meerkat_mob::CreatedIdentityPresence::Present,
        meerkat_mob::CreatedIdentityProvenance::new(format!("create-the-{identity}-agent"), 1),
    )
    .expect("this build's record of the agent");
    let mut stored = serde_json::to_value(&record).expect("encode the record");
    stored
        .as_object_mut()
        .expect("a record object")
        .insert(LATER_FORM_MEMBER.to_string(), json!(true));
    let store =
        rusqlite::Connection::open(mob_store_of(state)).expect("the store the first launch left");
    store
        .busy_timeout(Duration::from_secs(10))
        .expect("set a busy timeout");
    let events_of_the_mob: u32 = store
        .query_row(
            "SELECT COUNT(*) FROM mob_events
             WHERE json_extract(CAST(event_json AS TEXT), '$.event.mob_id') = ?1",
            rusqlite::params![READY_REPORT_MOB_ID],
            |row| row.get(0),
        )
        .expect("count the mob's events");
    assert!(
        events_of_the_mob >= 1,
        "the store is the ready-report mob's: it holds the mob's events"
    );
    let written = store
        .execute(
            "INSERT INTO mob_identity_intents (mob_id, agent_identity, record_json)
             VALUES (?1, ?2, ?3)",
            rusqlite::params![
                READY_REPORT_MOB_ID,
                member.as_str(),
                serde_json::to_vec(&stored).expect("encode the stored record")
            ],
        )
        .expect("write the record of a later form");
    assert_eq!(written, 1, "one record written");
}

/// The members `meta/list_members` reads that are not broken.
fn members_listed_not_broken(boot: &mut ReadyReportBoot) -> std::collections::BTreeSet<String> {
    let listed = boot.call("list-members", "meta/list_members", json!({}));
    listed["result"]
        .as_array()
        .unwrap_or_else(|| panic!("a member list: {listed}"))
        .iter()
        .filter(|member| member["state"] != "broken")
        .map(|member| {
            member["agent_identity"]
                .as_str()
                .unwrap_or_else(|| panic!("a listed member names itself: {member}"))
                .to_string()
        })
        .collect()
}

/// A start over a store that holds one agent's record in a form this build
/// cannot read (a later build wrote it, and the deployment went back to this
/// one) is ready, restores every other agent as a start without that record
/// does, and names the one: in its ready report, in `meta/status`, and in one
/// warning that carries names only. Nothing is guessed about the agent: the
/// report carries its name and what the record itself says of why it does
/// not read. The store keeps the record as it was written.
#[test]
fn a_start_names_the_agent_whose_record_this_build_cannot_read_and_restores_the_rest() {
    let home = ReadyReportHome::new();
    let state = home.root.path().join("state");
    let mut seated = home.boot("init-ur1-seat", 3, json!({}), false);
    assert!(
        seated.settled.get("unreadable_identities").is_none(),
        "a start over records it reads names none: {}",
        seated.settled
    );
    let status = seated.call("status", "meta/status", json!({}));
    assert!(
        status["result"].get("unreadable_identities").is_none(),
        "{status}"
    );
    seated.stop();

    let (records, unreadable) = stored_identity_records(&state);
    assert_eq!(unreadable, 0, "the first launch left no record unread");
    write_an_identity_record_of_a_later_form(&state, LATER_FORM_IDENTITY);
    assert_eq!(
        stored_identity_records(&state),
        (records + 1, 1),
        "Core counts the written record as one this build cannot read"
    );

    let mut again = home.boot(
        "init-ur1-again",
        3,
        json!({ "member_restore": "eager" }),
        false,
    );

    // Every other agent is restored as a start without the record restores
    // it.
    assert_eq!(
        again.settled["identity_bootstrap"]["counts"]["broken"], 0,
        "{}",
        again.settled
    );
    assert_eq!(
        again.settled["member_restore"],
        json!({ "boot_set": "observed" }),
        "{}",
        again.settled
    );
    assert!(
        again.settled.get("broken_members").is_none(),
        "{}",
        again.settled
    );
    assert_eq!(
        members_listed_not_broken(&mut again),
        roster_identities(3)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        "the roster's members are restored and none is broken"
    );

    // The one is named, with what its record says of why it does not read.
    let named = again.settled["unreadable_identities"].clone();
    assert_eq!(
        named.as_array().map(Vec::len),
        Some(1),
        "the ready report names the agent whose record this build cannot read: {}",
        again.settled
    );
    assert_eq!(object_keys(&named[0]), ["detail", "identity"], "{named}");
    assert_eq!(named[0]["identity"], LATER_FORM_IDENTITY, "{named}");
    assert!(
        named[0]["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains(LATER_FORM_MEMBER)),
        "the entry says what the record does not read for: {named}"
    );
    let mut settled_keys: Vec<&str> = HEALTHY_INIT_RESULT_KEYS.to_vec();
    settled_keys.extend(["init_id", "outcome", "unreadable_identities"]);
    settled_keys.sort_unstable();
    assert_eq!(
        object_keys(&again.settled),
        settled_keys,
        "the ready report is a healthy start's with the one member more: {}",
        again.settled
    );

    let status = again.call("status", "meta/status", json!({}));
    assert_eq!(
        status["result"]["unreadable_identities"], named,
        "meta/status names the same agent: {status}"
    );

    let warnings = again.stderr_lines_with(UNREADABLE_READY_LOG_MESSAGE);
    assert_eq!(warnings.len(), 1, "one ready-time warning: {warnings:?}");
    assert!(
        warnings[0].contains("unreadable_identity_count=1"),
        "{warnings:?}"
    );
    assert!(warnings[0].contains(LATER_FORM_IDENTITY), "{warnings:?}");
    assert!(
        !warnings[0].contains(LATER_FORM_MEMBER),
        "the warning carries names only: {warnings:?}"
    );
    again.stop();

    assert_eq!(
        stored_identity_records(&state),
        (records + 1, 1),
        "the start left the record as it was written"
    );
}

/// The default restore names the agent too, and reading it builds no
/// member: a restart asks the agent customizer for no member build before
/// ready, and for none when `meta/status` reads the same list.
#[test]
fn naming_the_agent_whose_record_cannot_be_read_builds_no_member() {
    let home = ReadyReportHome::new();
    let state = home.root.path().join("state");
    home.boot("init-ur2-seat", 3, json!({}), true).stop();
    write_an_identity_record_of_a_later_form(&state, LATER_FORM_IDENTITY);

    let mut lazy = home.boot("init-ur2-lazy", 3, json!({}), true);
    assert_eq!(
        lazy.customizer_builds, 0,
        "the default restore builds no member before ready"
    );
    let named = lazy.settled["unreadable_identities"].clone();
    assert_eq!(
        named.as_array().map(Vec::len),
        Some(1),
        "the ready report names the agent whose record this build cannot read: {}",
        lazy.settled
    );
    assert_eq!(named[0]["identity"], LATER_FORM_IDENTITY, "{named}");
    let status = lazy.call("status", "meta/status", json!({}));
    assert_eq!(status["result"]["unreadable_identities"], named, "{status}");
    assert_eq!(
        lazy.customizer_builds, 0,
        "reading the agents whose record cannot be read built a member"
    );
    lazy.stop();
}

/// A mob can hold more agents whose stored record this build cannot read
/// than Core lists on one page of its identity entries. The ready report
/// and `meta/status` name every one of them once, in identity order, each
/// with what its record says of why it does not read, and the ready-time
/// warning counts them all.
#[test]
fn a_start_names_every_agent_whose_record_cannot_be_read_past_one_page_of_entries() {
    let later: Vec<String> = (0..=meerkat_mob::IDENTITY_ENTRY_PAGE_MAX)
        .map(|index| format!("{LATER_FORM_IDENTITY}{index:03}"))
        .collect();
    let home = ReadyReportHome::new();
    let state = home.root.path().join("state");
    home.boot("init-ur4-seat", 3, json!({}), false).stop();
    let (records, unreadable) = stored_identity_records(&state);
    assert_eq!(unreadable, 0, "the first launch left no record unread");
    for identity in &later {
        write_an_identity_record_of_a_later_form(&state, identity);
    }
    assert_eq!(
        stored_identity_records(&state),
        (records + later.len(), later.len()),
        "Core counts each written record as one this build cannot read"
    );

    let mut again = home.boot("init-ur4-again", 3, json!({}), false);
    let named = again.settled["unreadable_identities"].clone();
    let entries = named.as_array().cloned().unwrap_or_default();
    let names: Vec<&str> = entries
        .iter()
        .map(|entry| {
            entry["identity"]
                .as_str()
                .unwrap_or_else(|| panic!("an entry names its agent: {entry}"))
        })
        .collect();
    let not_named: Vec<&str> = later
        .iter()
        .map(String::as_str)
        .filter(|identity| !names.contains(identity))
        .collect();
    assert!(
        not_named.is_empty(),
        "the ready report names {} of the {} agents whose record this build cannot read: a \
         start reads every page of Core's identity entries, and this one left out {} of them, \
         the first {:?}",
        names.len(),
        later.len(),
        not_named.len(),
        not_named.first()
    );
    assert_eq!(names, later, "each agent is named once, in identity order");
    let without_reason: Vec<&str> = entries
        .iter()
        .filter(|entry| {
            !entry["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains(LATER_FORM_MEMBER))
        })
        .filter_map(|entry| entry["identity"].as_str())
        .collect();
    assert!(
        without_reason.is_empty(),
        "every entry says what its record does not read for; these do not: {without_reason:?}"
    );

    let status = again.call("status", "meta/status", json!({}));
    let status_named = &status["result"]["unreadable_identities"];
    assert!(
        *status_named == named,
        "meta/status names the same agents: it names {} against the ready report's {}",
        status_named.as_array().map_or(0, Vec::len),
        names.len()
    );

    let warnings = again.stderr_lines_with(UNREADABLE_READY_LOG_MESSAGE);
    assert_eq!(warnings.len(), 1, "one ready-time warning: {warnings:?}");
    assert!(
        warnings[0].contains(&format!("unreadable_identity_count={}", later.len())),
        "{warnings:?}"
    );
    again.stop();
}

/// A start that reads every record writes no warning about a record it
/// cannot read: the gateway warns only of a start that found one. Neither
/// the ready report nor `meta/status` carries the list.
#[test]
fn a_start_that_reads_every_record_warns_of_no_record_it_cannot_read() {
    let home = ReadyReportHome::new();
    home.boot("init-ur5-seat", 3, json!({}), false).stop();

    let mut again = home.boot(
        "init-ur5-again",
        3,
        json!({ "member_restore": "eager" }),
        false,
    );
    assert!(
        again.settled.get("unreadable_identities").is_none(),
        "{}",
        again.settled
    );
    let status = again.call("status", "meta/status", json!({}));
    assert!(
        status["result"].get("unreadable_identities").is_none(),
        "{status}"
    );
    let warnings = again.stderr_lines_with(UNREADABLE_READY_LOG_MESSAGE);
    assert!(
        warnings.is_empty(),
        "a start that reads every record warns of none it cannot read: {warnings:?}"
    );
    again.stop();
}

/// The gateway's answer to `GET /healthz` at the listener the ready report
/// `settled` names, to a request that accepts `accept` when one is given:
/// the status code and the body.
fn health_answer(settled: &Value, accept: Option<&str>) -> (u16, String) {
    let base_url = settled["http_base_url"]
        .as_str()
        .unwrap_or_else(|| panic!("the ready report names the gateway's listener: {settled}"));
    let authority = base_url
        .strip_prefix("http://")
        .unwrap_or_else(|| panic!("a plain http base url: {base_url}"))
        .trim_end_matches('/');
    let mut stream =
        std::net::TcpStream::connect(authority).expect("connect to the gateway's listener");
    stream
        .set_read_timeout(Some(BACKSTOP))
        .expect("set a read timeout");
    let accept = accept.map_or_else(String::new, |accept| format!("Accept: {accept}\r\n"));
    write!(
        stream,
        "GET /healthz HTTP/1.1\r\nHost: {authority}\r\n{accept}Connection: close\r\n\r\n"
    )
    .expect("write the health request");
    let mut answer = String::new();
    std::io::Read::read_to_string(&mut stream, &mut answer).expect("read the health answer");
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("an http answer with a head and a body: {answer}"));
    let code = head
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("an http status line: {head}"));
    (code, body.to_string())
}

/// The JSON summary `/healthz` answers at the listener the ready report
/// `settled` names.
fn health_summary(settled: &Value) -> Value {
    let (code, body) = health_answer(settled, Some("application/json"));
    assert_eq!(code, 200, "the health summary answers: {body}");
    serde_json::from_str(&body)
        .unwrap_or_else(|error| panic!("a JSON health summary ({error}): {body}"))
}

/// The gateway's own `/healthz` reads Core's count of the agents whose
/// stored record this build cannot read. Over a store whose records all
/// read, the JSON summary reads `ok` and carries no count. Over a store
/// that holds one such record it reads `degraded` and counts the one,
/// naming none, while the plain-text liveness answer stays `ok`.
#[test]
fn the_health_summary_counts_the_agent_whose_record_this_build_cannot_read() {
    let home = ReadyReportHome::new();
    let state = home.root.path().join("state");
    let seated = home.boot("init-ur6-seat", 3, json!({}), false);
    let summary = health_summary(&seated.settled);
    assert_eq!(
        summary["status"], "ok",
        "a start that reads every record: {summary}"
    );
    assert!(
        summary.get("unreadable_identity_count").is_none(),
        "a start that reads every record counts none: {summary}"
    );
    seated.stop();

    write_an_identity_record_of_a_later_form(&state, LATER_FORM_IDENTITY);
    let again = home.boot("init-ur6-again", 3, json!({}), false);
    let summary = health_summary(&again.settled);
    assert_eq!(
        summary["unreadable_identity_count"], 1,
        "the summary counts the agent whose record this build cannot read: {summary}"
    );
    assert_eq!(summary["status"], "degraded", "{summary}");
    assert!(
        summary.get("unreadable_identities").is_none(),
        "the summary names no agent: {summary}"
    );
    let (code, text) = health_answer(&again.settled, None);
    assert_eq!(
        (code, text.trim()),
        (200, "ok"),
        "the plain-text liveness answer stays ok"
    );
    again.stop();
}

/// The mob store under `state` between two launches, when no process holds
/// it: the database file's bytes once its write-ahead log is folded into
/// it, and every catalog object and row it holds.
///
/// A launch can leave committed pages in the write-ahead log, so the raw
/// file is not comparable across launches. Folding the log moves pages and
/// changes none: a launch that committed no write leaves the folded file
/// byte for byte.
struct SettledMobStore {
    database: Vec<u8>,
    content: Vec<String>,
}

fn settled_mob_store(state: &std::path::Path) -> SettledMobStore {
    let path = mob_store_of(state);
    {
        let store = rusqlite::Connection::open(&path).expect("open the mob store");
        let (busy, _log, _folded): (i64, i64, i64) = store
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .expect("fold the write-ahead log");
        assert_eq!(busy, 0, "no process holds the store between launches");
    }
    let store =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open the mob store read-only");
    let mut content = Vec::new();
    let mut tables = Vec::new();
    {
        let mut statement = store
            .prepare("SELECT type, name, tbl_name, COALESCE(sql, '') FROM sqlite_master")
            .expect("prepare the catalog read");
        let mut rows = statement.query([]).expect("the catalog");
        while let Some(row) = rows.next().expect("a catalog object") {
            let kind: String = row.get(0).expect("type");
            let name: String = row.get(1).expect("name");
            let table: String = row.get(2).expect("table");
            let sql: String = row.get(3).expect("sql");
            if kind == "table" {
                tables.push(name.clone());
            }
            content.push(format!("catalog|{kind}|{name}|{table}|{sql}"));
        }
    }
    for table in tables {
        let mut statement = store
            .prepare(&format!("SELECT * FROM \"{table}\""))
            .expect("prepare a table read");
        let columns = statement.column_count();
        let mut rows = statement.query([]).expect("the table's rows");
        while let Some(row) = rows.next().expect("a row") {
            let values = (0..columns)
                .map(|column| {
                    row.get::<_, rusqlite::types::Value>(column)
                        .expect("a value")
                })
                .collect::<Vec<_>>();
            content.push(format!("row|{table}|{values:?}"));
        }
    }
    content.sort();
    drop(store);
    SettledMobStore {
        database: std::fs::read(&path).expect("the mob store's bytes"),
        content,
    }
}

/// A candidate launch answers the same. Over the same state directory it
/// names the agent the production launch names, in its ready report and in
/// `meta/status`, and naming it writes nothing: the candidate leaves the mob
/// store, with its write-ahead log folded, byte for byte what it was, the
/// record that does not read included.
#[test]
fn a_candidate_launch_names_the_same_agent_and_leaves_the_mob_store_as_it_was() {
    let home = ReadyReportHome::new();
    let state = home.root.path().join("state");
    home.boot("init-ur3-seat", 3, json!({}), false).stop();
    write_an_identity_record_of_a_later_form(&state, LATER_FORM_IDENTITY);
    let before = settled_mob_store(&state);

    let mut candidate = home.boot(
        "init-ur3-candidate",
        3,
        json!({ "mob_composition": { "authority": "candidate" } }),
        false,
    );
    let named = candidate.settled["unreadable_identities"].clone();
    let status = candidate.call("status", "meta/status", json!({}));
    let settled = candidate.settled.clone();
    candidate.stop();

    // What the candidate launch left of the mob store, read before the
    // naming is judged so that a failure of either says both.
    let after = settled_mob_store(&state);
    let changed: Vec<&String> = after
        .content
        .iter()
        .filter(|line| !before.content.contains(line))
        .chain(
            before
                .content
                .iter()
                .filter(|line| !after.content.contains(line)),
        )
        .collect();
    let same_bytes = after.database == before.database;

    assert_eq!(
        named.as_array().map(Vec::len),
        Some(1),
        "a candidate's ready report names the agent whose record this build cannot read \
         (the candidate left the mob store's file byte for byte: {same_bytes}; objects and \
         rows it changed: {changed:#?}): {settled}"
    );
    assert_eq!(named[0]["identity"], LATER_FORM_IDENTITY, "{named}");
    assert_eq!(
        status["result"]["unreadable_identities"], named,
        "a candidate's meta/status names the same agent: {status}"
    );
    assert!(
        changed.is_empty(),
        "the candidate launch changed no object and no row of the mob store: {changed:#?}"
    );
    assert!(
        same_bytes,
        "the candidate launch left the mob store's file byte for byte"
    );

    let production = home.boot("init-ur3-production", 3, json!({}), false);
    assert_eq!(
        production.settled["unreadable_identities"], named,
        "the production launch after it names the same agent: {}",
        production.settled
    );
    production.stop();
}

/// The words of the gateway's ready-time warning for trust it is missing.
const MISSING_TRUST_LOG_MESSAGE: &str = "the start found trust it is missing";

/// The file of the runtime hosts a gateway has paired, in its state directory.
const PAIRED_HOSTS_FILE: &str = "runtime-host-pairings.json";

/// A health status no released build knows: the word of a later form.
const LATER_FORM_HEALTH_STATUS: &str = "a_status_this_build_does_not_know";

/// The kinds of the entries of `report`'s `missing_trust`, in the report's
/// order; none when the report carries no such member.
fn missing_trust_kinds(report: &Value) -> Vec<String> {
    report["missing_trust"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    entry["kind"]
                        .as_str()
                        .unwrap_or_else(|| panic!("an entry names its kind: {entry}"))
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Write a file of paired runtime hosts into `state` that holds one record
/// this build reads and one of a later form, whose health status is a word
/// this build does not know. Answers the two host keys, the readable
/// record's first.
fn write_paired_hosts_with_a_record_of_a_later_form(state: &std::path::Path) -> (String, String) {
    let readable = meerkat_meta::GatewayPeerKeys::ephemeral().pubkey_b64();
    let later = meerkat_meta::GatewayPeerKeys::ephemeral().pubkey_b64();
    let mut hosts = serde_json::Map::new();
    hosts.insert(
        readable.clone(),
        json!({
            "endpoint": "tcp://127.0.0.1:1",
            "host_label": "a host this build reads",
            "paired_at_unix_secs": 1,
            "pairing_generation": 1,
        }),
    );
    hosts.insert(
        later.clone(),
        json!({
            "endpoint": "tcp://127.0.0.1:2",
            "host_label": "a host a later build paired",
            "paired_at_unix_secs": 2,
            "pairing_generation": 1,
            "last_health_status": LATER_FORM_HEALTH_STATUS,
        }),
    );
    std::fs::write(
        state.join(PAIRED_HOSTS_FILE),
        serde_json::to_vec_pretty(&json!({ "hosts": hosts })).expect("encode the pairing file"),
    )
    .expect("write the pairing file");
    (readable, later)
}

/// A start that finds no signing key in a state directory that was already
/// in use mints a new one, as before, and now says so. Every peer that
/// pinned the old key refuses this gateway until it is paired again, and
/// until now nothing told the operator. The ready report and `meta/status`
/// carry one `missing_trust` entry, and the gateway warns once. The start
/// is not refused, its agents are restored, and the next start, which finds
/// the key this one minted, has nothing to say.
#[test]
fn a_start_that_mints_its_key_over_a_used_state_directory_says_so() {
    let home = ReadyReportHome::new();
    let state = home.root.path().join("state");
    let seated = home.boot("init-mt1-seat", 3, json!({}), false);
    assert!(
        seated.settled.get("missing_trust").is_none(),
        "a first start mints its key over an empty directory and says nothing: {}",
        seated.settled
    );
    seated.stop();
    let key = state.join("peer_key.ed25519");
    let first_key = std::fs::read(&key).expect("the first launch left its signing key");
    std::fs::remove_file(&key).expect("remove the signing key");

    let mut again = home.boot("init-mt1-again", 3, json!({}), false);
    let settled = again.settled.clone();
    assert_eq!(
        missing_trust_kinds(&settled),
        ["gateway_key_minted_over_existing_state"],
        "the ready report says that this start minted its key over a directory in use: {settled}"
    );
    let entry = &settled["missing_trust"][0];
    assert_eq!(object_keys(entry), ["kind", "path"], "{entry}");
    assert_eq!(entry["path"], json!(key.display().to_string()), "{entry}");
    let mut settled_keys: Vec<&str> = HEALTHY_INIT_RESULT_KEYS.to_vec();
    settled_keys.extend(["init_id", "missing_trust", "outcome"]);
    settled_keys.sort_unstable();
    assert_eq!(
        object_keys(&settled),
        settled_keys,
        "the ready report is a healthy start's with the one member more: {settled}"
    );
    let status = again.call("status", "meta/status", json!({}));
    assert_eq!(
        status["result"]["missing_trust"], settled["missing_trust"],
        "meta/status says the same: {status}"
    );
    assert_ne!(
        std::fs::read(&key).expect("the start minted a key"),
        first_key,
        "the key is a new one, as before"
    );
    assert_eq!(
        members_listed_not_broken(&mut again),
        roster_identities(3)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        "the roster's members are restored and none is broken"
    );
    let warnings = again.stderr_lines_with(MISSING_TRUST_LOG_MESSAGE);
    assert_eq!(warnings.len(), 1, "one ready-time warning: {warnings:?}");
    assert!(
        warnings[0].contains("gateway_key_minted_over_existing_state"),
        "{warnings:?}"
    );
    assert!(
        !warnings[0].contains(&key.display().to_string()),
        "the warning carries the kind and its count, not the key's path: {warnings:?}"
    );
    again.stop();

    let third = home.boot("init-mt1-third", 3, json!({}), false);
    assert!(
        third.settled.get("missing_trust").is_none(),
        "the next start finds the key the last one minted: {}",
        third.settled
    );
    third.stop();
}

/// A start whose file of paired runtime hosts holds one record of a later
/// form refuses the whole file, as before: no pairing is in force, and a
/// later pairing cannot be pinned over one this build could not read. Until
/// now the refusal was kept in silence. The ready report and `meta/status`
/// name the file with the load's own error, and the one record that does
/// not decode by its host key; the record this build reads is not named.
/// The start is not refused, and the file is left as it was.
#[test]
fn a_start_names_the_paired_host_whose_record_this_build_cannot_read() {
    let home = ReadyReportHome::new();
    let state = home.root.path().join("state");
    home.boot("init-mt2-seat", 3, json!({}), false).stop();
    let (readable, later) = write_paired_hosts_with_a_record_of_a_later_form(&state);
    let file = state.join(PAIRED_HOSTS_FILE);
    let written = std::fs::read(&file).expect("the pairing file");

    let mut again = home.boot("init-mt2-again", 3, json!({}), false);
    let settled = again.settled.clone();
    assert_eq!(
        missing_trust_kinds(&settled),
        [
            "runtime_host_pairings_unreadable",
            "runtime_host_pairing_unreadable"
        ],
        "the ready report names the file and the one record: {settled}"
    );
    let whole = &settled["missing_trust"][0];
    assert_eq!(object_keys(whole), ["detail", "kind", "path"], "{whole}");
    assert_eq!(whole["path"], json!(file.display().to_string()), "{whole}");
    assert!(
        whole["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains(LATER_FORM_HEALTH_STATUS)),
        "the file's entry carries the load's own error: {whole}"
    );
    let one = &settled["missing_trust"][1];
    assert_eq!(object_keys(one), ["detail", "host_key", "kind"], "{one}");
    assert_eq!(one["host_key"], json!(later), "{one}");
    assert!(
        one["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains(LATER_FORM_HEALTH_STATUS)),
        "the record's entry says what does not decode: {one}"
    );
    assert!(
        !settled["missing_trust"].to_string().contains(&readable),
        "the record this build reads is not named: {settled}"
    );
    let status = again.call("status", "meta/status", json!({}));
    assert_eq!(
        status["result"]["missing_trust"], settled["missing_trust"],
        "meta/status says the same: {status}"
    );
    assert_eq!(
        members_listed_not_broken(&mut again),
        roster_identities(3)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        "the roster's members are restored and none is broken"
    );
    let warnings = again.stderr_lines_with(MISSING_TRUST_LOG_MESSAGE);
    assert_eq!(warnings.len(), 1, "one ready-time warning: {warnings:?}");
    assert!(
        !warnings[0].contains(&later) && !warnings[0].contains(LATER_FORM_HEALTH_STATUS),
        "the warning carries kinds and counts only: {warnings:?}"
    );
    again.stop();
    assert_eq!(
        std::fs::read(&file).expect("the pairing file"),
        written,
        "the start left the pairing file byte for byte"
    );
}

/// A candidate launch answers the same over the same state directory, and
/// saying it writes nothing to the two trust files: the pairing file and the
/// signing key are byte for byte what they were.
#[test]
fn a_candidate_launch_names_the_same_missing_trust_and_leaves_the_trust_files_as_they_were() {
    let home = ReadyReportHome::new();
    let state = home.root.path().join("state");
    home.boot("init-mt3-seat", 3, json!({}), false).stop();
    let (_readable, later) = write_paired_hosts_with_a_record_of_a_later_form(&state);
    let file = state.join(PAIRED_HOSTS_FILE);
    let key = state.join("peer_key.ed25519");
    let written = std::fs::read(&file).expect("the pairing file");
    let signing_key = std::fs::read(&key).expect("the signing key");

    let mut candidate = home.boot(
        "init-mt3-candidate",
        3,
        json!({ "mob_composition": { "authority": "candidate" } }),
        false,
    );
    let settled = candidate.settled.clone();
    let status = candidate.call("status", "meta/status", json!({}));
    candidate.stop();
    let file_kept = std::fs::read(&file).expect("the pairing file") == written;
    let key_kept = std::fs::read(&key).expect("the signing key") == signing_key;

    assert_eq!(
        missing_trust_kinds(&settled),
        [
            "runtime_host_pairings_unreadable",
            "runtime_host_pairing_unreadable"
        ],
        "a candidate's ready report names the file and the one record (the candidate left the \
         pairing file byte for byte: {file_kept}; the signing key: {key_kept}): {settled}"
    );
    assert_eq!(settled["missing_trust"][1]["host_key"], json!(later));
    assert_eq!(
        status["result"]["missing_trust"], settled["missing_trust"],
        "a candidate's meta/status says the same: {status}"
    );
    assert!(
        file_kept,
        "the candidate left the pairing file byte for byte"
    );
    assert!(key_kept, "the candidate left the signing key byte for byte");

    let production = home.boot("init-mt3-production", 3, json!({}), false);
    assert_eq!(
        production.settled["missing_trust"], settled["missing_trust"],
        "the production launch after it says the same: {}",
        production.settled
    );
    production.stop();
}

/// The kinds of the two entries that name what a later build wrote into the
/// file of paired runtime hosts: the file's own members beside its table of
/// hosts, and a record's.
const PAIRINGS_MEMBERS_UNKNOWN: &str = "runtime_host_pairings_members_unknown";
const PAIRING_MEMBERS_UNKNOWN: &str = "runtime_host_pairing_members_unknown";

/// Write a file of paired runtime hosts into `state` as a later build would
/// leave it: a member of its own beside its table of hosts, one record with
/// a member this build does not know, and one record this build wrote.
/// Answers the two host keys, the first record's first.
fn write_paired_hosts_with_members_of_a_later_build(state: &std::path::Path) -> (String, String) {
    let with_members = meerkat_meta::GatewayPeerKeys::ephemeral().pubkey_b64();
    let plain = meerkat_meta::GatewayPeerKeys::ephemeral().pubkey_b64();
    let mut hosts = serde_json::Map::new();
    hosts.insert(
        with_members.clone(),
        json!({
            "endpoint": "tcp://127.0.0.1:1",
            "host_label": "a host a later build paired",
            "paired_at_unix_secs": 1,
            "pairing_generation": 1,
            "a_member_of_a_later_form": { "anything": true },
        }),
    );
    hosts.insert(
        plain.clone(),
        json!({
            "endpoint": "tcp://127.0.0.1:2",
            "host_label": "a host this build reads",
            "paired_at_unix_secs": 2,
            "pairing_generation": 1,
        }),
    );
    std::fs::write(
        state.join(PAIRED_HOSTS_FILE),
        serde_json::to_vec_pretty(&json!({ "format_of_a_later_build": 2, "hosts": hosts }))
            .expect("encode the pairing file"),
    )
    .expect("write the pairing file");
    (with_members, plain)
}

/// A pairing record that holds a member this build does not know reads, as
/// before: its pairing is in force and the file is not refused. The start
/// now says what it holds and does not honour. The ready report and
/// `meta/status` name the file with the names of its own members beside its
/// table of hosts, and the record by its host key with the names of its
/// members, and never a value; the record this build wrote is not named.
/// The gateway warns once, with kinds and counts. The start is not refused,
/// its agents are restored, and the file is left as it was.
///
/// The same record without a member this build requires does not decode, as
/// before: the file is refused whole, and the record is named with the
/// decode's reason, which says the member it lacks.
#[test]
fn a_start_names_the_paired_host_whose_record_holds_members_this_build_does_not_know() {
    let home = ReadyReportHome::new();
    let state = home.root.path().join("state");
    home.boot("init-mt7-seat", 3, json!({}), false).stop();
    let (with_members, plain) = write_paired_hosts_with_members_of_a_later_build(&state);
    let file = state.join(PAIRED_HOSTS_FILE);
    let written = std::fs::read(&file).expect("the pairing file");

    let mut again = home.boot("init-mt7-again", 3, json!({}), false);
    let settled = again.settled.clone();
    assert_eq!(
        missing_trust_kinds(&settled),
        [PAIRINGS_MEMBERS_UNKNOWN, PAIRING_MEMBERS_UNKNOWN],
        "the ready report names the file and the one record: {settled}"
    );
    let whole = &settled["missing_trust"][0];
    assert_eq!(object_keys(whole), ["kind", "members", "path"], "{whole}");
    assert_eq!(whole["path"], json!(file.display().to_string()), "{whole}");
    assert_eq!(
        whole["members"],
        json!(["format_of_a_later_build"]),
        "{whole}"
    );
    let one = &settled["missing_trust"][1];
    assert_eq!(object_keys(one), ["host_key", "kind", "members"], "{one}");
    assert_eq!(one["host_key"], json!(with_members), "{one}");
    assert_eq!(one["members"], json!(["a_member_of_a_later_form"]), "{one}");
    assert!(
        !settled["missing_trust"].to_string().contains(&plain),
        "the record this build wrote is not named: {settled}"
    );
    assert!(
        !settled["missing_trust"].to_string().contains("anything"),
        "a member's value is not in the report: {settled}"
    );
    let status = again.call("status", "meta/status", json!({}));
    assert_eq!(
        status["result"]["missing_trust"], settled["missing_trust"],
        "meta/status says the same: {status}"
    );
    assert_eq!(
        members_listed_not_broken(&mut again),
        roster_identities(3)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        "the roster's members are restored and none is broken"
    );
    let warnings = again.stderr_lines_with(MISSING_TRUST_LOG_MESSAGE);
    assert_eq!(warnings.len(), 1, "one ready-time warning: {warnings:?}");
    assert!(
        !warnings[0].contains(&with_members) && !warnings[0].contains("a_member_of_a_later_form"),
        "the warning carries kinds and counts only: {warnings:?}"
    );
    again.stop();
    assert_eq!(
        std::fs::read(&file).expect("the pairing file"),
        written,
        "the start left the pairing file byte for byte"
    );

    // The same record without a member this build requires.
    let mut hosts = serde_json::Map::new();
    hosts.insert(
        with_members.clone(),
        json!({
            "endpoint": "tcp://127.0.0.1:1",
            "paired_at_unix_secs": 1,
            "pairing_generation": 1,
        }),
    );
    hosts.insert(
        plain,
        json!({
            "endpoint": "tcp://127.0.0.1:2",
            "host_label": "a host this build reads",
            "paired_at_unix_secs": 2,
            "pairing_generation": 1,
        }),
    );
    std::fs::write(
        &file,
        serde_json::to_vec_pretty(&json!({ "hosts": hosts })).expect("encode the pairing file"),
    )
    .expect("write the pairing file");
    let third = home.boot("init-mt7-required", 3, json!({}), false);
    assert_eq!(
        missing_trust_kinds(&third.settled),
        [
            "runtime_host_pairings_unreadable",
            "runtime_host_pairing_unreadable"
        ],
        "a record without a required member refuses the file whole: {}",
        third.settled
    );
    let one = &third.settled["missing_trust"][1];
    assert_eq!(one["host_key"], json!(with_members), "{one}");
    assert!(
        one["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("host_label")),
        "the record's entry names the member it lacks: {one}"
    );
    third.stop();
}

/// The gateway's ready-time warning when its store refused the list of the
/// recorded links to other gateways.
const LINKS_NOT_LISTED_LOG_MESSAGE: &str =
    "the recorded cross-gateway links could not be listed at ready";

/// The gateway's ready-time warning when its store refused documents of
/// that list.
const LINK_DOCUMENTS_NOT_READ_LOG_MESSAGE: &str =
    "recorded cross-gateway link documents could not be read at ready";

/// The start of the stored key of every document that records a link to
/// another gateway, in the gateway's metadata store.
const LINK_DOCUMENT_ROW_PREFIX: &str = "realm_document/cross_gateway_link/";

/// The gateway's metadata store under `state`: where it keeps the documents
/// that record its members' links to other gateways.
fn metadata_store_of(state: &std::path::Path) -> std::path::PathBuf {
    state.join("meta_metadata.sqlite3")
}

/// What follows [`LINK_DOCUMENT_ROW_PREFIX`] in the stored key of the
/// document that records the link of `member` of the ready-report mob to the
/// member `peer_name` of another gateway, as the gateway writes it.
fn link_document_key_rest(member: &str, peer_name: &str) -> String {
    format!(
        "{}:{READY_REPORT_MOB_ID}/{}:{member}/{peer_name}",
        READY_REPORT_MOB_ID.len(),
        member.len()
    )
}

/// Write one row under the link documents' prefix into the metadata store
/// under `state`, from outside the gateway: the bytes that follow the
/// prefix in its key, and its value as SQLite stores it. The store must be
/// one a launch left. A row the gateway's own writes cannot make (a value
/// that is not text, a key that is not UTF-8) is what a damaged file holds.
fn write_a_link_document_row(
    state: &std::path::Path,
    key_rest: &[u8],
    value: rusqlite::types::Value,
) {
    let store = rusqlite::Connection::open(metadata_store_of(state))
        .expect("the metadata store the first launch left");
    store
        .busy_timeout(Duration::from_secs(10))
        .expect("set a busy timeout");
    let written = store
        .execute(
            "INSERT INTO meta_metadata (mob_id, key, value) VALUES ('', CAST(?1 AS TEXT), ?2)",
            rusqlite::params![
                [LINK_DOCUMENT_ROW_PREFIX.as_bytes(), key_rest].concat(),
                value
            ],
        )
        .expect("write the link document's row");
    assert_eq!(written, 1, "one row written");
}

/// Every row under the link documents' prefix in the metadata store under
/// `state`, as SQLite stores it: the key's bytes and the value, in key
/// order.
fn link_document_rows(state: &std::path::Path) -> Vec<(Vec<u8>, rusqlite::types::Value)> {
    let store = rusqlite::Connection::open(metadata_store_of(state)).expect("the metadata store");
    store
        .busy_timeout(Duration::from_secs(10))
        .expect("set a busy timeout");
    let mut read = store
        .prepare(
            "SELECT CAST(key AS BLOB), value FROM meta_metadata
             WHERE mob_id = '' AND substr(CAST(key AS BLOB), 1, ?1) = ?2
             ORDER BY 1",
        )
        .expect("prepare the read of the link documents");
    read.query_map(
        rusqlite::params![
            LINK_DOCUMENT_ROW_PREFIX.len(),
            LINK_DOCUMENT_ROW_PREFIX.as_bytes()
        ],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .expect("read the link documents")
    .collect::<Result<Vec<_>, _>>()
    .expect("every row of a link document")
}

/// A document of a later form: one this build does not decode as a link.
fn a_link_document_of_a_later_form() -> rusqlite::types::Value {
    rusqlite::types::Value::Text(json!({ "v": 2, LATER_FORM_MEMBER: true }).to_string())
}

/// A start over a recorded link to another gateway that this build cannot
/// read keeps the document as it is and does not give its wake contact to
/// the mob, as before. Until now one warning said so, and it named the mob
/// and no link. The ready report and `meta/status` name the link by its
/// document's key, with the mob, the member and the peer the key holds. The
/// start is not refused, its agents are restored, and the document is left
/// byte for byte.
#[test]
fn a_start_names_the_recorded_link_this_build_cannot_read() {
    let home = ReadyReportHome::new();
    let state = home.root.path().join("state");
    home.boot("init-mt4-seat", 3, json!({}), false).stop();
    assert_eq!(
        link_document_rows(&state),
        Vec::new(),
        "a launch with no link to another gateway records none"
    );
    let member = roster_identities(3).remove(0);
    let peer_name = "another-mob/worker/remote";
    let key_rest = link_document_key_rest(&member, peer_name);
    write_a_link_document_row(
        &state,
        key_rest.as_bytes(),
        a_link_document_of_a_later_form(),
    );
    let written = link_document_rows(&state);
    assert_eq!(written.len(), 1, "the one document: {written:?}");

    let mut again = home.boot("init-mt4-again", 3, json!({}), false);
    let settled = again.settled.clone();
    assert_eq!(
        missing_trust_kinds(&settled),
        ["cross_gateway_link_unreadable"],
        "the ready report names the link this build cannot read: {settled}"
    );
    let entry = &settled["missing_trust"][0];
    assert_eq!(
        object_keys(entry),
        ["key", "kind", "member", "mob_id", "peer_name"],
        "{entry}"
    );
    assert_eq!(
        entry["key"],
        json!(format!("cross_gateway_link/{key_rest}")),
        "{entry}"
    );
    assert_eq!(entry["mob_id"], json!(READY_REPORT_MOB_ID), "{entry}");
    assert_eq!(entry["member"], json!(member), "{entry}");
    assert_eq!(entry["peer_name"], json!(peer_name), "{entry}");
    let mut settled_keys: Vec<&str> = HEALTHY_INIT_RESULT_KEYS.to_vec();
    settled_keys.extend(["init_id", "missing_trust", "outcome"]);
    settled_keys.sort_unstable();
    assert_eq!(
        object_keys(&settled),
        settled_keys,
        "every read of the links was answered, so the report says nothing of a read: {settled}"
    );
    let status = again.call("status", "meta/status", json!({}));
    assert_eq!(
        status["result"]["missing_trust"], settled["missing_trust"],
        "meta/status says the same: {status}"
    );
    assert!(
        status["result"].get("missing_trust_error").is_none(),
        "{status}"
    );
    // The health summary counts the entry, names nothing of it, and does
    // not read `degraded` for it: missing trust is a report.
    let health = health_summary(&settled);
    assert_eq!(
        health["missing_trust_count"], 1,
        "the health summary counts the one entry: {health}"
    );
    assert_eq!(
        health["status"], "ok",
        "the health summary's status is not changed for it: {health}"
    );
    assert!(
        !health.to_string().contains(peer_name) && !health.to_string().contains(&key_rest),
        "the health summary names nothing of the entry: {health}"
    );
    assert_eq!(
        members_listed_not_broken(&mut again),
        roster_identities(3)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        "the roster's members are restored and none is broken"
    );
    let warnings = again.stderr_lines_with(MISSING_TRUST_LOG_MESSAGE);
    assert_eq!(warnings.len(), 1, "one ready-time warning: {warnings:?}");
    assert!(
        warnings[0].contains("cross_gateway_link_unreadable")
            && !warnings[0].contains(&key_rest)
            && !warnings[0].contains(peer_name),
        "the warning carries kinds and counts only: {warnings:?}"
    );
    again.stop();
    assert_eq!(
        link_document_rows(&state),
        written,
        "the start left the document byte for byte"
    );
}

/// A start whose store refuses a read of the recorded links says that it
/// does not know, and never writes not known as none. A document whose own
/// read is refused leaves that link not known beside the links the other
/// documents established: `missing_trust_error` stands beside the entries.
/// A refused list leaves every link not known: `missing_trust_error` stands
/// alone. In both the start is not refused, the gateway warns once, and the
/// rows are left byte for byte. Shown with rows only a damaged file holds:
/// a document that is not text, then a key that is not UTF-8.
#[test]
fn a_start_whose_store_refuses_a_recorded_link_says_that_it_does_not_know() {
    let home = ReadyReportHome::new();
    let state = home.root.path().join("state");
    home.boot("init-mt5-seat", 3, json!({}), false).stop();
    let member = roster_identities(3).remove(0);
    let later = link_document_key_rest(&member, "another-mob/worker/later");
    write_a_link_document_row(&state, later.as_bytes(), a_link_document_of_a_later_form());
    let not_text = link_document_key_rest(&member, "another-mob/worker/not-text");
    write_a_link_document_row(
        &state,
        not_text.as_bytes(),
        rusqlite::types::Value::Blob(vec![0xff, 0xfe]),
    );
    let written = link_document_rows(&state);
    assert_eq!(written.len(), 2, "the two documents: {written:?}");

    let mut again = home.boot("init-mt5-document", 3, json!({}), false);
    let settled = again.settled.clone();
    assert_eq!(
        missing_trust_kinds(&settled),
        ["cross_gateway_link_unreadable"],
        "the document that was read is judged as before: {settled}"
    );
    assert_eq!(
        settled["missing_trust"][0]["key"],
        json!(format!("cross_gateway_link/{later}")),
        "{settled}"
    );
    let not_known = settled["missing_trust_error"]
        .as_str()
        .unwrap_or_else(|| panic!("the report says that a document was not read: {settled}"));
    assert!(
        not_known.contains("could not be read: 1"),
        "one document was not read: {not_known}"
    );
    assert!(
        !not_known.contains(&not_text),
        "the text carries the store's error, not the document's key: {not_known}"
    );
    let mut settled_keys: Vec<&str> = HEALTHY_INIT_RESULT_KEYS.to_vec();
    settled_keys.extend(["init_id", "missing_trust", "missing_trust_error", "outcome"]);
    settled_keys.sort_unstable();
    assert_eq!(object_keys(&settled), settled_keys, "{settled}");
    let status = again.call("status", "meta/status", json!({}));
    assert_eq!(
        status["result"]["missing_trust"], settled["missing_trust"],
        "meta/status says the same: {status}"
    );
    assert_eq!(
        status["result"]["missing_trust_error"], settled["missing_trust_error"],
        "meta/status says the same: {status}"
    );
    assert_eq!(
        members_listed_not_broken(&mut again),
        roster_identities(3)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        "the roster's members are restored and none is broken"
    );
    let warnings = again.stderr_lines_with(LINK_DOCUMENTS_NOT_READ_LOG_MESSAGE);
    assert_eq!(warnings.len(), 1, "one ready-time warning: {warnings:?}");
    again.stop();
    assert_eq!(
        link_document_rows(&state),
        written,
        "the start left the documents byte for byte"
    );

    write_a_link_document_row(
        &state,
        &[0xff, 0xfe],
        rusqlite::types::Value::Text("a document".to_string()),
    );
    let written = link_document_rows(&state);
    assert_eq!(written.len(), 3, "the three rows: {written:?}");

    let mut third = home.boot("init-mt5-list", 3, json!({}), false);
    let settled = third.settled.clone();
    assert!(
        settled.get("missing_trust").is_none(),
        "no document was read, so no link is named: {settled}"
    );
    assert!(
        settled["missing_trust_error"].is_string(),
        "the report says that the links were not read: {settled}"
    );
    let mut settled_keys: Vec<&str> = HEALTHY_INIT_RESULT_KEYS.to_vec();
    settled_keys.extend(["init_id", "missing_trust_error", "outcome"]);
    settled_keys.sort_unstable();
    assert_eq!(object_keys(&settled), settled_keys, "{settled}");
    let status = third.call("status", "meta/status", json!({}));
    assert!(
        status["result"].get("missing_trust").is_none(),
        "meta/status says the same: {status}"
    );
    assert_eq!(
        status["result"]["missing_trust_error"], settled["missing_trust_error"],
        "meta/status says the same: {status}"
    );
    assert_eq!(
        members_listed_not_broken(&mut third),
        roster_identities(3)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        "the roster's members are restored and none is broken"
    );
    let warnings = third.stderr_lines_with(LINKS_NOT_LISTED_LOG_MESSAGE);
    assert_eq!(warnings.len(), 1, "one ready-time warning: {warnings:?}");
    // The warning of entries is written before the one just read.
    let warnings_of_entries = third
        .gateway
        .stderr_lines
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .filter(|line| line.contains(MISSING_TRUST_LOG_MESSAGE))
        .count();
    assert_eq!(
        warnings_of_entries, 0,
        "a start that names no entry writes no warning of entries"
    );
    third.stop();
    assert_eq!(
        link_document_rows(&state),
        written,
        "the start left the rows byte for byte"
    );
}

/// A candidate launch over a recorded link this build cannot read reports
/// it as the authoritative launch does, in its ready report and in
/// `meta/status`, and saying it changes no link document: the rows are byte
/// for byte what they were. The production launch after it says the same.
#[test]
fn a_candidate_launch_names_the_recorded_link_it_cannot_read_and_changes_none() {
    let home = ReadyReportHome::new();
    let state = home.root.path().join("state");
    home.boot("init-mt6-seat", 3, json!({}), false).stop();
    let member = roster_identities(3).remove(0);
    let key_rest = link_document_key_rest(&member, "another-mob/worker/remote");
    write_a_link_document_row(
        &state,
        key_rest.as_bytes(),
        a_link_document_of_a_later_form(),
    );
    let written = link_document_rows(&state);
    assert_eq!(written.len(), 1, "the one document: {written:?}");

    let mut candidate = home.boot(
        "init-mt6-candidate",
        3,
        json!({ "mob_composition": { "authority": "candidate" } }),
        false,
    );
    let settled = candidate.settled.clone();
    let status = candidate.call("status", "meta/status", json!({}));
    candidate.stop();
    let rows_kept = link_document_rows(&state) == written;

    assert_eq!(
        missing_trust_kinds(&settled),
        ["cross_gateway_link_unreadable"],
        "a candidate's ready report names the link (the candidate left the link documents byte \
         for byte: {rows_kept}): {settled}"
    );
    assert_eq!(
        status["result"]["missing_trust"], settled["missing_trust"],
        "a candidate's meta/status says the same: {status}"
    );
    assert!(
        rows_kept,
        "the candidate left the link documents byte for byte"
    );

    let production = home.boot("init-mt6-production", 3, json!({}), false);
    assert_eq!(
        production.settled["missing_trust"], settled["missing_trust"],
        "the production launch after it says the same: {}",
        production.settled
    );
    production.stop();
}

#[test]
fn refusal_before_the_first_durable_phase_settles_failed_with_no_durable_effects() {
    let mut gateway = Gateway::spawn();
    // A top-level `http_listen` is refused after acceptance and before any
    // store opens.
    gateway.init(json!({
        "init_protocol": "accepted_then_settled", "init_id": "init-t2",
        "http_listen": "127.0.0.1:0",
    }));
    assert_eq!(gateway.next("accepted")["result"]["init_state"], "accepted");
    let seen = gateway.read_until("the failed settlement", |_| None, is_settled);
    let settled = &seen.last().unwrap()["params"];
    assert_eq!(settled["outcome"], "failed", "{settled}");
    assert_eq!(settled["code"], -32602);
    assert_eq!(settled["durable_effects"], "none");
    assert!(
        progress_phases(&seen).is_empty(),
        "no phase began: {seen:?}"
    );
    // A refused init is a failed gateway run: exit status 1.
    let status = gateway.wait_exit();
    assert_eq!(status.code(), Some(1), "refused init exit status: {status}");
}

#[test]
fn refusal_after_storage_began_settles_failed_with_possible_durable_effects() {
    let mut gateway = Gateway::spawn();
    gateway.init(json!({
        "init_protocol": "accepted_then_settled", "init_id": "init-t3",
        "has_roster_provider": true,
    }));
    assert_eq!(gateway.next("accepted")["result"]["init_state"], "accepted");
    // The identity roster callback fails at prepare, before the mob is
    // built and after storage ran.
    let seen = gateway.read_until("the failed settlement", |_| None, is_settled);
    let settled = &seen.last().unwrap()["params"];
    assert_eq!(settled["outcome"], "failed", "{settled}");
    assert_eq!(settled["durable_effects"], "possible");
    let phases = progress_phases(&seen);
    assert!(
        phases.contains(&"storage".to_string()) && phases.contains(&"prepare".to_string()),
        "{phases:?}"
    );
    // A refused init is a failed gateway run: exit status 1.
    let status = gateway.wait_exit();
    assert_eq!(status.code(), Some(1), "refused init exit status: {status}");
}

/// 0.9.4 removed SDK-hosted continuity. Each of its init params is refused by
/// name, alone or together and whatever its value, with INVALID_PARAMS that
/// names the removal and the migration guide, before any store opens: a host
/// built for the removed path never starts on a different storage shape.
#[test]
fn removed_sdk_hosted_continuity_init_params_are_refused_by_name() {
    let scratch = tempfile::tempdir().expect("scratch tempdir");
    let cases = [
        (
            json!({ "has_continuity_store": true }),
            vec!["has_continuity_store"],
        ),
        (
            json!({ "has_lease_provider": true }),
            vec!["has_lease_provider"],
        ),
        (
            json!({ "scratch_dir": scratch.path() }),
            vec!["scratch_dir"],
        ),
        (
            json!({ "has_continuity_store": false }),
            vec!["has_continuity_store"],
        ),
        (
            json!({
                "has_roster_provider": true,
                "has_continuity_store": true,
                "has_lease_provider": true,
                "scratch_dir": scratch.path(),
            }),
            vec!["has_continuity_store", "has_lease_provider", "scratch_dir"],
        ),
    ];
    for (mut params, named) in cases {
        params["init_protocol"] = json!("accepted_then_settled");
        params["init_id"] = json!("init-removed-continuity");
        let mut gateway = Gateway::spawn();
        gateway.init(params.clone());
        assert_eq!(gateway.next("accepted")["result"]["init_state"], "accepted");
        let seen = gateway.read_until("the failed settlement", |_| None, is_settled);
        let settled = &seen.last().unwrap()["params"];
        assert_eq!(settled["outcome"], "failed", "{params}: {settled}");
        assert_eq!(settled["code"], -32602, "{params}: {settled}");
        assert_eq!(settled["durable_effects"], "none", "{params}: {settled}");
        let message = settled["message"].as_str().unwrap_or_default();
        for key in named {
            assert!(message.contains(key), "{params}: {message}");
        }
        assert!(
            message.contains("removed in Meta 0.9.4"),
            "{params}: {message}"
        );
        assert!(
            message.contains("meta_gateway storage-migrate-native"),
            "{params}: {message}"
        );
        assert!(
            progress_phases(&seen).is_empty(),
            "no phase began: {seen:?}"
        );
        let status = gateway.wait_exit();
        assert_eq!(status.code(), Some(1), "refused init exit status: {status}");
    }
}

/// One Meta runtime per state directory: a second gateway on a directory a
/// running gateway holds refuses init typed (STORAGE_RESOLUTION, -32014)
/// before it opens any store, and the directory is free again once the
/// first gateway has exited.
#[test]
fn a_second_gateway_on_a_held_state_directory_is_refused_typed() {
    let ready = |gateway: &mut Gateway, waiting_for: &str| {
        assert_eq!(gateway.next("accepted")["result"]["init_state"], "accepted");
        let seen = gateway.read_until(waiting_for, |_| None, is_settled);
        let settled = seen.last().unwrap()["params"].clone();
        assert_eq!(settled["outcome"], "ready", "{settled}");
    };
    let mut first = Gateway::spawn();
    first.init(json!({ "init_protocol": "accepted_then_settled", "init_id": "init-first" }));
    ready(&mut first, "the first gateway's ready settlement");
    let state = first.state.path().to_path_buf();

    let mut second = Gateway::spawn();
    second.init_at(
        json!({ "init_protocol": "accepted_then_settled", "init_id": "init-second" }),
        &state,
    );
    assert_eq!(second.next("accepted")["result"]["init_state"], "accepted");
    let seen = second.read_until("the second gateway's settlement", |_| None, is_settled);
    let settled = &seen.last().unwrap()["params"];
    assert_eq!(settled["outcome"], "failed", "{settled}");
    assert_eq!(settled["code"], -32014, "{settled}");
    let message = settled["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(&format!(
            "state directory {} is in use by another Meta runtime",
            state.display()
        )),
        "{message}"
    );
    let status = second.wait_exit();
    assert_eq!(status.code(), Some(1), "refused init exit status: {status}");

    // The first gateway's exit releases the directory.
    first.send(json!({ "jsonrpc": "2.0", "id": "bye", "method": "meta/shutdown", "params": {} }));
    first.read_until("the shutdown answer", |_| None, |m| m["id"] == "bye");
    let status = first.wait_exit();
    assert!(status.success(), "first gateway exit status: {status}");

    let mut third = Gateway::spawn();
    third.init_at(
        json!({ "init_protocol": "accepted_then_settled", "init_id": "init-third" }),
        &state,
    );
    ready(&mut third, "the third gateway's ready settlement");
}

#[test]
fn refusal_before_acceptance_stays_the_plain_error_response() {
    let mut gateway = Gateway::spawn();
    gateway.send(json!({
        "jsonrpc": "2.0", "id": "init", "method": "meta/init",
        "params": {
            "init_protocol": "accepted_then_settled", "init_id": "init-t4",
            "mob_config": "this is [not valid toml",
        },
    }));
    let response = gateway.next("the init refusal");
    assert_eq!(response["id"], "init");
    assert_eq!(response["error"]["code"], -32602, "{response}");
    // A refused init is a failed gateway run: exit status 1.
    let status = gateway.wait_exit();
    assert_eq!(status.code(), Some(1), "refused init exit status: {status}");
}

#[test]
fn shutdown_during_init_settles_failed_after_cleanup_then_is_answered() {
    let mut gateway = Gateway::spawn();
    gateway.init(json!({
        "init_protocol": "accepted_then_settled", "init_id": "init-t5",
        "has_roster_provider": true,
    }));
    assert_eq!(gateway.next("accepted")["result"]["init_state"], "accepted");
    // With persistent state the gateway runs two roster callbacks: owner
    // publication (before prepare) and the boot roster (at prepare, before
    // the mob build; the identity bootstrap takes that roster). Answer the
    // first, hold the second, ask for shutdown, then answer it with an empty
    // roster: init builds the mob and stops at the next gateway boundary,
    // where a runtime exists to shut down.
    let mut seen = Vec::new();
    let mut roster_calls = 0;
    let pending_roster = loop {
        let message = gateway.next("the identity roster callback");
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_string);
        let id = message.get("id").cloned();
        seen.push(message);
        match (method.as_deref(), id) {
            (Some("callback/roster_provider/roster"), Some(id)) => {
                roster_calls += 1;
                if roster_calls == 2 {
                    break id;
                }
                gateway.send(json!({ "jsonrpc": "2.0", "id": id, "result": [] }));
            }
            (Some(method), Some(id)) => {
                gateway.send(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": method } }));
            }
            _ => {}
        }
    };
    let phases = progress_phases(&seen);
    assert!(
        phases.contains(&"prepare".to_string()),
        "held the post-prepare roster: {phases:?}"
    );
    gateway
        .send(json!({ "jsonrpc": "2.0", "id": "stop", "method": "meta/shutdown", "params": {} }));
    gateway.send(json!({ "jsonrpc": "2.0", "id": pending_roster, "result": [] }));
    let rest = gateway.read_until("the shutdown answer", |_| None, |m| m["id"] == "stop");
    seen.extend(rest);
    let settled_at = seen
        .iter()
        .position(is_settled)
        .expect("a settlement before the shutdown answer");
    let answered_at = seen.iter().position(|m| m["id"] == "stop").unwrap();
    assert!(
        settled_at < answered_at,
        "settled only after cleanup, before the answer"
    );
    let settled = &seen[settled_at]["params"];
    assert_eq!(settled["outcome"], "failed", "{settled}");
    assert_eq!(settled["data"]["reason"], "shutdown_requested");
    assert_eq!(settled["durable_effects"], "possible");
    let phases = progress_phases(&seen);
    // The mob was built before the next gateway boundary (the identity
    // bootstrap's start) saw the shutdown and ran cleanup.
    let roster = phases
        .iter()
        .position(|p| p == "roster")
        .expect("roster phase");
    let cleanup = phases
        .iter()
        .position(|p| p == "cleanup")
        .expect("cleanup phase");
    assert!(roster < cleanup, "{phases:?}");
    // The runtime was built; its durable child root is released with every
    // other phase settled.
    gateway_shutdown::assert_persistent_shutdown_completed(
        &seen[answered_at],
        "shutdown answered after init cleanup",
    );
    // A shutdown requested during init is an ordinary stop: exit 0.
    let status = gateway.wait_exit();
    assert!(
        status.success(),
        "shutdown-during-init exit status: {status}"
    );
}

#[test]
fn ordinary_request_during_init_is_refused_at_once_and_served_after_ready() {
    let mut gateway = Gateway::spawn();
    gateway.init(json!({
        "init_protocol": "accepted_then_settled", "init_id": "init-t6",
        "has_roster_provider": true,
    }));
    assert_eq!(gateway.next("accepted")["result"]["init_state"], "accepted");
    // While the identity roster callback is held (init cannot progress), an
    // ordinary request - what a reentrant provider callback would send - is
    // answered at once with the typed refusal instead of queueing behind init.
    let mut roster_calls = 0;
    let held = loop {
        let message = gateway.next("the identity roster callback");
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_string);
        let id = message.get("id").cloned();
        match (method.as_deref(), id) {
            (Some("callback/roster_provider/roster"), Some(id)) => {
                roster_calls += 1;
                if roster_calls == 2 {
                    break id;
                }
                gateway.send(json!({ "jsonrpc": "2.0", "id": id, "result": [] }));
            }
            (Some(method), Some(id)) => gateway.send(
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": method } }),
            ),
            _ => {}
        }
    };
    gateway.send(
        json!({ "jsonrpc": "2.0", "id": "reentrant", "method": "meta/status", "params": {} }),
    );
    let refusal = gateway.next("the init-in-progress refusal");
    assert_eq!(
        refusal["id"], "reentrant",
        "answered before the held callback: {refusal}"
    );
    assert_eq!(
        refusal["error"]["code"],
        meerkat_meta::INIT_IN_PROGRESS_CODE
    );
    assert_eq!(refusal["error"]["data"]["kind"], "init_in_progress");

    gateway.send(json!({ "jsonrpc": "2.0", "id": held, "result": [] }));
    let seen = gateway.read_until("the ready settlement", |_| None, is_settled);
    assert_eq!(seen.last().unwrap()["params"]["outcome"], "ready");
    gateway.send(json!({ "jsonrpc": "2.0", "id": "after", "method": "meta/status", "params": {} }));
    let served = gateway.read_until("the status answer", |_| None, |m| m["id"] == "after");
    let status = served.last().unwrap();
    assert!(
        status.get("result").is_some(),
        "served after init settled: {status}"
    );
}

// What a launch that names no mob shows from outside: the members of its
// init result, the files it leaves in a fresh state directory, the code and
// text of an init refusal at each stage, the order of listener bind,
// directory claim and first store open, and the shutdown answer with the
// release of the directory. A change to how the runtime is composed inside
// must leave every one of them as it is.

/// Every file and directory under `root`, as a path relative to it;
/// directories end in `/`. SQLite's `-wal` and `-shm` companions are left
/// out: whether one exists at a given moment is the SQLite library's choice.
fn tree(root: &std::path::Path) -> std::collections::BTreeSet<String> {
    fn walk(
        root: &std::path::Path,
        dir: &std::path::Path,
        out: &mut std::collections::BTreeSet<String>,
    ) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .expect("under root")
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                out.insert(format!("{relative}/"));
                walk(root, &path, out);
            } else if !relative.ends_with("-wal") && !relative.ends_with("-shm") {
                out.insert(relative);
            }
        }
    }
    let mut out = std::collections::BTreeSet::new();
    walk(root, root, &mut out);
    out
}

/// Ask a served gateway to shut down, check the answer is the completed
/// shutdown of a stock persistent gateway, and reap it.
fn shut_down(gateway: &mut Gateway) {
    gateway.send(json!({ "jsonrpc": "2.0", "id": "bye", "method": "meta/shutdown", "params": {} }));
    let tail = gateway.read_until("the shutdown answer", |_| None, |m| m["id"] == "bye");
    let answer = tail.last().unwrap();
    gateway_shutdown::assert_persistent_shutdown_completed(answer, "a stock persistent gateway");
    let mut members: Vec<&str> = answer["result"]
        .as_object()
        .expect("a shutdown result object")
        .keys()
        .map(String::as_str)
        .collect();
    members.sort_unstable();
    assert_eq!(
        members,
        ["runtime_cleanup_completed", "shutdown"],
        "{answer}"
    );
    let status = gateway.wait_exit();
    assert!(status.success(), "gateway exit status: {status}");
}

/// The init result of a fresh persistent launch has exactly these members,
/// and the ones a launch decides alone have these values.
#[test]
fn a_fresh_persistent_init_result_has_exactly_these_members() {
    let mut gateway = Gateway::spawn();
    gateway.init(json!({}));
    let response = gateway.next("the legacy init response");
    assert_eq!(response["id"], "init");
    let result = response["result"].as_object().expect("an init result");
    let mut members: Vec<&str> = result.keys().map(String::as_str).collect();
    members.sort_unstable();
    assert_eq!(
        members,
        [
            "contract_version",
            "control_listen_address",
            "http_base_url",
            "http_public_base_url",
            "identity_bootstrap",
            "loaded_modules",
            "member_restore",
            "runtime_fingerprint",
            "runtime_origin",
            "stdio_shutdown_handshake",
            "stdio_shutdown_horizon_ms",
        ],
        "{response}"
    );
    let result = &response["result"];
    assert!(
        result["http_base_url"]
            .as_str()
            .is_some_and(|url| url.starts_with("http://127.0.0.1:")),
        "{response}"
    );
    assert!(result["contract_version"].is_string(), "{response}");
    assert!(
        result["runtime_fingerprint"]
            .as_str()
            .is_some_and(|fingerprint| fingerprint.len() == 64
                && fingerprint.bytes().all(|byte| byte.is_ascii_hexdigit())),
        "{response}"
    );
    assert!(
        result["stdio_shutdown_horizon_ms"]
            .as_u64()
            .is_some_and(|horizon| horizon > 0),
        "{response}"
    );
    let decided_alone = json!({
        "control_listen_address": result["control_listen_address"],
        "http_public_base_url": result["http_public_base_url"],
        "identity_bootstrap": result["identity_bootstrap"],
        "loaded_modules": result["loaded_modules"],
        "member_restore": result["member_restore"],
        "runtime_origin": result["runtime_origin"],
        "stdio_shutdown_handshake": result["stdio_shutdown_handshake"],
    });
    assert_eq!(
        decided_alone,
        json!({
            "control_listen_address": null,
            "http_public_base_url": null,
            "identity_bootstrap": null,
            "loaded_modules": [],
            "member_restore": { "boot_set": "observed" },
            "runtime_origin": "workspace_config",
            "stdio_shutdown_handshake": true,
        }),
        "{response}"
    );
    shut_down(&mut gateway);
}

/// A fresh persistent launch that is served and then shut down leaves
/// exactly these files in its state directory.
#[test]
fn a_fresh_persistent_launch_leaves_exactly_these_files() {
    let mut gateway = Gateway::spawn();
    gateway.init(json!({}));
    let response = gateway.next("the legacy init response");
    assert!(
        response["result"]["http_base_url"].is_string(),
        "{response}"
    );
    let served = tree(gateway.state.path());
    shut_down(&mut gateway);
    let left = tree(gateway.state.path());
    let expected: std::collections::BTreeSet<String> = [
        "blobs/",
        "council.sqlite3",
        "council.sqlite3.mfence",
        "event_log.sqlite3",
        "event_log.sqlite3.composition.json",
        "event_log.sqlite3.incarnation-custody",
        "event_log.sqlite3.mfence",
        "meta-runtime.lock",
        "meta/",
        "meta/delivery/",
        "meta/delivery/cold-delivery.lock",
        "meta/jobs.sqlite3",
        "meta/jobs.sqlite3.mfence",
        "meta_console.sqlite3",
        "meta_console.sqlite3.mfence",
        "meta_metadata.sqlite3",
        "meta_metadata.sqlite3.mfence",
        "mobs/",
        "mobs/child-mobs.lock",
        "mobs/realm_profiles.db",
        "mobs/realm_profiles.db.mfence",
        "peer_key.ed25519",
        "runtime.sqlite",
        "runtime.sqlite.execution-custody",
        "runtime.sqlite.execution-custody-admission",
        "runtime.sqlite.mfence",
        "runtime.sqlite.mpresence",
        "schedule.sqlite",
        "schedule.sqlite.mfence",
        "workgraph.sqlite3",
        "workgraph.sqlite3.mfence",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    assert_eq!(served, expected, "while served");
    assert_eq!(left, expected, "after shutdown");
}

/// The answer to a refused `meta/init`: the settled failure of an opted-in
/// init, or the plain error response of one refused before acceptance.
fn init_refusal(gateway: &mut Gateway) -> (i64, String) {
    let first = gateway.next("the init answer");
    let refusal = if first.get("error").is_some() {
        first["error"].clone()
    } else {
        assert_eq!(first["result"]["init_state"], "accepted", "{first}");
        let seen = gateway.read_until("the init settlement", |_| None, is_settled);
        let settled = seen.last().unwrap()["params"].clone();
        assert_eq!(settled["outcome"], "failed", "{settled}");
        settled
    };
    (
        refusal["code"].as_i64().expect("a refusal code"),
        refusal["message"]
            .as_str()
            .expect("a refusal message")
            .to_string(),
    )
}

/// Each stage of init refuses with its own code and text: the option
/// parse, the mob definition, the listener bind, the directory claim and
/// the check of the launch mob's store.
#[test]
fn init_refusals_keep_their_code_and_text_at_each_stage() {
    let opted_in = || json!({ "init_protocol": "accepted_then_settled", "init_id": "init-guard" });

    // The option parse.
    let mut gateway = Gateway::spawn();
    let mut params = opted_in();
    params["runtime_options"] = json!({ "no_such_option": true, "nor_this_one": 1 });
    gateway.init(params);
    assert_eq!(
        init_refusal(&mut gateway),
        (
            -32602,
            "unsupported runtime_options fields: no_such_option, nor_this_one".to_string()
        )
    );
    assert_eq!(gateway.wait_exit().code(), Some(1));

    // The mob definition.
    let mut gateway = Gateway::spawn();
    let state = gateway.state.path().to_path_buf();
    gateway.send(json!({
        "jsonrpc": "2.0", "id": "init", "method": "meta/init",
        "params": {
            "init_protocol": "accepted_then_settled", "init_id": "init-guard",
            "mob_config": "this is [not valid toml",
            "persistent_state": state,
        },
    }));
    let (code, message) = init_refusal(&mut gateway);
    assert_eq!(code, -32602, "{message}");
    assert!(
        message.starts_with("Invalid mob_config TOML: "),
        "{message}"
    );
    assert_eq!(gateway.wait_exit().code(), Some(1));
    assert_eq!(tree(&state), Default::default(), "nothing was created");

    // The listener bind.
    let holder = std::net::TcpListener::bind("127.0.0.1:0").expect("hold a loopback port");
    let taken = holder.local_addr().expect("held address");
    let mut gateway = Gateway::spawn();
    let mut params = opted_in();
    params["runtime_options"] = json!({ "http_listen": taken.to_string() });
    gateway.init(params);
    let (code, message) = init_refusal(&mut gateway);
    assert_eq!(code, -32603, "{message}");
    assert!(
        message.starts_with(&format!("failed to bind HTTP listener {taken}: ")),
        "{message}"
    );
    assert_eq!(gateway.wait_exit().code(), Some(1));
    drop(holder);

    // The directory claim.
    let mut gateway = Gateway::spawn();
    let state = gateway.state.path().to_path_buf();
    let claim = meerkat_meta::state_dir_claim::StateDirClaim::acquire(&state).expect("claim");
    gateway.init(opted_in());
    assert_eq!(
        init_refusal(&mut gateway),
        (
            -32014,
            format!(
                "state directory {} is in use by another Meta runtime",
                state.display()
            )
        )
    );
    assert_eq!(gateway.wait_exit().code(), Some(1));
    drop(claim);

    // The launch mob's store: one this build cannot read refuses the launch
    // at the storage check, after the claim and before any store is created.
    let mut gateway = Gateway::spawn();
    let state = gateway.state.path().to_path_buf();
    let store = state.join("event_log.sqlite3");
    std::fs::write(&store, b"not a database").expect("plant a store");
    gateway.init(opted_in());
    assert_eq!(
        init_refusal(&mut gateway),
        (
            -32014,
            format!(
                "cannot check state directory {} before startup ({}): {} is not a mob store \
                 this build reads: the file is not a SQLite database",
                state.display(),
                store.display(),
                store.display()
            )
        )
    );
    assert_eq!(gateway.wait_exit().code(), Some(1));
    let left: Vec<String> = tree(&state).into_iter().collect();
    assert_eq!(left, ["event_log.sqlite3", "meta-runtime.lock"]);
}

/// The answer of the gateway's listener at `base_url` to one request with
/// the given method, path and header lines: its status code, its header
/// lines in their order, each name in lower case and each value as it was
/// sent, and its body. The two lines of the connection itself (`date` and
/// `connection`) are left out: they say nothing of the route's answer.
fn listener_answer(
    base_url: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> (u16, Vec<String>, String) {
    let authority = base_url
        .strip_prefix("http://")
        .unwrap_or_else(|| panic!("a plain http base url: {base_url}"))
        .trim_end_matches('/');
    let mut stream =
        std::net::TcpStream::connect(authority).expect("connect to the gateway's listener");
    stream
        .set_read_timeout(Some(BACKSTOP))
        .expect("set a read timeout");
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {authority}\r\n");
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("Connection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .expect("write the request");
    let mut answer = String::new();
    std::io::Read::read_to_string(&mut stream, &mut answer).expect("read the answer");
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("an http answer with a head and a body: {answer}"));
    let mut head_lines = head.lines();
    let code = head_lines
        .next()
        .and_then(|status| status.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("an http status line: {head}"));
    let header_lines = head_lines
        .map(|line| match line.split_once(':') {
            Some((name, value)) => format!("{}:{value}", name.to_ascii_lowercase()),
            None => line.to_string(),
        })
        .filter(|line| !line.starts_with("date:") && !line.starts_with("connection:"))
        .collect();
    (code, header_lines, body.to_string())
}

/// `runtime_options.console_allowed_origins` at the gateway's own listener.
/// A value outside the form of an origin refuses the launch at the option
/// parse, with its reason. A launch that lists an origin answers that
/// origin's preflight with the headers of the Console contract, and, with
/// no access control configured, refuses that origin's request before the
/// route runs (the route's own answer here is 401). A request with no
/// `Origin` and one from an origin that is not listed are answered as a
/// launch without the option answers them.
#[test]
fn a_launch_lists_the_origins_its_console_answers() {
    const LISTED: &str = "https://console.example.com";
    const EXPERIENCE: &str = "/console/experience";

    // The option parse.
    let mut gateway = Gateway::spawn();
    gateway.init(json!({
        "init_protocol": "accepted_then_settled",
        "init_id": "init-origins",
        "runtime_options": { "console_allowed_origins": ["https://console.example.com/"] },
    }));
    assert_eq!(
        init_refusal(&mut gateway),
        (
            -32602,
            "runtime_options.console_allowed_origins: `https://console.example.com/` carries a \
             path; an origin ends after its host and port, without a trailing slash"
                .to_string()
        )
    );
    assert_eq!(gateway.wait_exit().code(), Some(1));

    // A launch without the option: what its listener answers the three
    // requests below is what a launch with the option answers the ones no
    // listed origin sent.
    let mut plain = Gateway::spawn();
    plain.init(json!({}));
    let response = plain.next("the legacy init response");
    let plain_url = response["result"]["http_base_url"]
        .as_str()
        .unwrap_or_else(|| panic!("the init result names the listener: {response}"))
        .to_string();
    let plain_read = listener_answer(&plain_url, "GET", EXPERIENCE, &[]);
    let plain_listed = listener_answer(&plain_url, "GET", EXPERIENCE, &[("Origin", LISTED)]);
    let plain_preflight = listener_answer(
        &plain_url,
        "OPTIONS",
        EXPERIENCE,
        &[("Origin", LISTED), ("Access-Control-Request-Method", "GET")],
    );
    assert_eq!(
        plain_listed, plain_read,
        "a launch that lists no origin answers an origin as it answers none"
    );
    assert_ne!(
        plain_preflight.0, 204,
        "a launch that lists no origin answers no preflight: {plain_preflight:?}"
    );
    shut_down(&mut plain);

    // A launch that lists the origin.
    let mut gateway = Gateway::spawn();
    gateway.init(json!({
        "runtime_options": { "console_allowed_origins": [LISTED] },
    }));
    let response = gateway.next("the legacy init response");
    let base_url = response["result"]["http_base_url"]
        .as_str()
        .unwrap_or_else(|| panic!("the init result names the listener: {response}"))
        .to_string();

    // The preflight of an origin that is not listed is answered as on the
    // plain launch: the route serves no OPTIONS, and says which methods it
    // serves.
    let unlisted_preflight = listener_answer(
        &base_url,
        "OPTIONS",
        EXPERIENCE,
        &[
            ("Origin", "https://other.example.com"),
            ("Access-Control-Request-Method", "GET"),
        ],
    );
    assert_eq!(
        unlisted_preflight, plain_preflight,
        "the preflight of an origin that is not listed is answered as before"
    );

    // The preflight of the listed origin: 204, no body, and exactly the six
    // headers of the contract beside what the route answers every OPTIONS
    // request with. The length line of an empty body is not compared: a 204
    // carries none.
    let without_length = |lines: Vec<String>| -> Vec<String> {
        lines
            .into_iter()
            .filter(|line| !line.starts_with("content-length:"))
            .collect()
    };
    let (code, headers, body) = listener_answer(
        &base_url,
        "OPTIONS",
        EXPERIENCE,
        &[("Origin", LISTED), ("Access-Control-Request-Method", "GET")],
    );
    let mut headers = without_length(headers);
    headers.sort_unstable();
    let mut expected = vec![
        "access-control-allow-credentials: true".to_string(),
        "access-control-allow-headers: content-type, last-event-id".to_string(),
        "access-control-allow-methods: GET, POST".to_string(),
        format!("access-control-allow-origin: {LISTED}"),
        "access-control-max-age: 600".to_string(),
        "vary: Origin, Access-Control-Request-Method, Access-Control-Request-Headers".to_string(),
    ];
    expected.extend(without_length(unlisted_preflight.1));
    expected.sort_unstable();
    assert_eq!(
        (code, headers, body.as_str()),
        (204, expected, ""),
        "the preflight of a listed origin"
    );

    // This launch configures no access control: the listed origin's request
    // is refused before the route answers its own 401.
    let (code, headers, body) =
        listener_answer(&base_url, "GET", EXPERIENCE, &[("Origin", LISTED)]);
    let refusal: Value = serde_json::from_str(&body)
        .unwrap_or_else(|error| panic!("a JSON refusal ({error}): {body}"));
    assert_eq!(
        (
            code,
            refusal["error"].as_str(),
            refusal["reason"].as_str(),
            refusal["message"].is_string()
        ),
        (
            403,
            Some("remote_reach_refused"),
            Some("access_control_off"),
            true
        ),
        "{body}"
    );
    for readable in [
        format!("access-control-allow-origin: {LISTED}"),
        "access-control-allow-credentials: true".to_string(),
        "vary: Origin".to_string(),
    ] {
        assert!(headers.contains(&readable), "{readable}: {headers:?}");
    }

    // No origin, and an origin that is not listed: as on the plain launch.
    assert_eq!(
        listener_answer(&base_url, "GET", EXPERIENCE, &[]),
        plain_read,
        "a request with no Origin is answered as before"
    );
    assert_eq!(
        listener_answer(
            &base_url,
            "GET",
            EXPERIENCE,
            &[("Origin", "https://other.example.com")],
        ),
        plain_read,
        "an origin that is not listed is answered as a request with none"
    );
    shut_down(&mut gateway);
}

/// The `[[gateways]]` tables of the console configuration file
/// (`runtime_options.console_config_path`) at the gateway's own listener.
/// A list that names the gateway itself, here by the public base URL its
/// launch declares, refuses the launch once the listener is bound. A launch
/// whose file lists another gateway serves the list as the `gateways` key
/// of the experience document, and a launch whose file lists none serves no
/// such key.
#[test]
fn a_launch_serves_the_gateways_its_console_file_lists() {
    let files = tempfile::tempdir().expect("a directory for the console files");
    let console_file = |name: &str, text: &str| -> String {
        let path = files.path().join(name);
        std::fs::write(&path, text).expect("write a console file");
        path.to_str().expect("a UTF-8 path").to_string()
    };

    // The gateway's own origin in its list.
    let own = console_file(
        "own.toml",
        "[[gateways]]\nid = \"here\"\nname = \"This gateway\"\n\
         base_url = \"https://ops.example.com\"\n",
    );
    let mut gateway = Gateway::spawn();
    gateway.init(json!({
        "init_protocol": "accepted_then_settled",
        "init_id": "init-gateways",
        "runtime_options": {
            "console_config_path": own,
            "http_public_base_url": "https://ops.example.com",
        },
    }));
    assert_eq!(
        init_refusal(&mut gateway),
        (
            -32602,
            "runtime_options.console_config_path is invalid: gateway `here`: base_url \
             `https://ops.example.com` is this gateway's own origin; the list names the other \
             gateways its Console reads"
                .to_string()
        )
    );
    assert_eq!(gateway.wait_exit().code(), Some(1));

    // The experience of an open local console, read with no credential.
    let experience_of = |console_config_path: &str| -> Value {
        let mut gateway = Gateway::spawn();
        gateway.init(json!({
            "runtime_options": {
                "console_config_path": console_config_path,
                "console_require_app_auth": false,
            },
        }));
        let response = gateway.next("the legacy init response");
        let base_url = response["result"]["http_base_url"]
            .as_str()
            .unwrap_or_else(|| panic!("the init result names the listener: {response}"))
            .to_string();
        let (code, _, body) = listener_answer(&base_url, "GET", "/console/experience", &[]);
        assert_eq!(code, 200, "{console_config_path}: {body}");
        let experience = serde_json::from_str(&body)
            .unwrap_or_else(|error| panic!("a JSON experience ({error}): {body}"));
        shut_down(&mut gateway);
        experience
    };

    let listing = experience_of(&console_file(
        "listing.toml",
        "title = \"Ops\"\n\n[[gateways]]\nid = \"west\"\nname = \"West region\"\n\
         base_url = \"https://west.example.com\"\n",
    ));
    assert_eq!(
        listing["gateways"],
        json!([{
            "id": "west",
            "name": "West region",
            "base_url": "https://west.example.com",
        }])
    );

    let plain = experience_of(&console_file("plain.toml", "title = \"Ops\"\n"));
    assert_eq!(plain.get("gateways"), None, "a file that lists none");
}

/// A launch that declares a public base URL and lists that URL's origin. A
/// front serves the gateway's own page under the URL and hands the page's
/// requests on with the listener's own `Host`: they are the own page's,
/// answered as before, also while the gateway has no access control. The
/// page of another listed origin is refused.
#[test]
fn a_launch_that_lists_its_public_origin_still_serves_its_own_page() {
    const PUBLIC: &str = "https://ops.example.com";
    const LISTED: &str = "https://console.example.com";
    const EXPERIENCE: &str = "/console/experience";
    let mut gateway = Gateway::spawn();
    gateway.init(json!({
        "runtime_options": {
            "http_public_base_url": PUBLIC,
            "console_allowed_origins": [PUBLIC, LISTED],
            "console_require_app_auth": false,
        },
    }));
    let response = gateway.next("the legacy init response");
    let base_url = response["result"]["http_base_url"]
        .as_str()
        .unwrap_or_else(|| panic!("the init result names the listener: {response}"))
        .to_string();

    let (code, headers, body) =
        listener_answer(&base_url, "GET", EXPERIENCE, &[("Origin", PUBLIC)]);
    assert_eq!(code, 200, "the own page behind its front: {body}");
    assert!(
        headers
            .iter()
            .all(|line| !line.starts_with("access-control-")),
        "{headers:?}"
    );
    let experience: Value = serde_json::from_str(&body)
        .unwrap_or_else(|error| panic!("a JSON experience ({error}): {body}"));
    assert!(experience.is_object(), "{body}");

    let (code, _, body) = listener_answer(&base_url, "GET", EXPERIENCE, &[("Origin", LISTED)]);
    assert_eq!(code, 403, "another gateway's page: {body}");
    shut_down(&mut gateway);
}

/// Init binds its listener, then claims the state directory, then opens
/// its first store: a taken port refuses a launch on a held directory as a
/// bind failure, and a held directory refuses a launch before it creates
/// anything there.
#[test]
fn init_binds_its_listener_then_claims_the_directory_then_opens_stores() {
    let opted_in = || json!({ "init_protocol": "accepted_then_settled", "init_id": "init-order" });
    let state = tempfile::tempdir().expect("state tempdir");
    let claim = meerkat_meta::state_dir_claim::StateDirClaim::acquire(state.path()).expect("claim");
    let held = tree(state.path());
    assert_eq!(held.len(), 1, "the claim's own file: {held:?}");

    // Bind before claim.
    let holder = std::net::TcpListener::bind("127.0.0.1:0").expect("hold a loopback port");
    let taken = holder.local_addr().expect("held address");
    let mut gateway = Gateway::spawn();
    let mut params = opted_in();
    params["runtime_options"] = json!({ "http_listen": taken.to_string() });
    gateway.init_at(params, state.path());
    let (code, message) = init_refusal(&mut gateway);
    assert_eq!(code, -32603, "the bind refuses first: {message}");
    assert_eq!(gateway.wait_exit().code(), Some(1));
    drop(holder);
    assert_eq!(tree(state.path()), held);

    // Claim before the first store open.
    let mut gateway = Gateway::spawn();
    gateway.init_at(opted_in(), state.path());
    let (code, message) = init_refusal(&mut gateway);
    assert_eq!(code, -32014, "{message}");
    assert_eq!(gateway.wait_exit().code(), Some(1));
    assert_eq!(
        tree(state.path()),
        held,
        "a refused claim created nothing in the directory"
    );
    drop(claim);
}

/// The kind of the journal row a later build wrote: a word no released
/// build knows.
const JOURNAL_KIND_OF_A_LATER_BUILD: &str = "kind_this_build_does_not_know";

/// Append to the launch mob's store under `state` one row of a kind this
/// build does not know, as a later build's append leaves it: the envelope of
/// the journal's last event row with the kind replaced, at a cursor that
/// leaves a gap of four after the journal's next cursor, so that the row's
/// cursor is not its place in the journal. Answers that cursor.
fn append_a_journal_row_of_an_unknown_kind(state: &std::path::Path) -> i64 {
    let store = rusqlite::Connection::open(state.join("event_log.sqlite3"))
        .expect("the store the first launch left");
    let next_cursor: i64 = store
        .query_row(
            "SELECT value FROM mob_event_meta WHERE key = 'next_cursor'",
            [],
            |row| row.get(0),
        )
        .expect("the journal's next cursor");
    let (mob_id, bytes): (String, Vec<u8>) = store
        .query_row(
            "SELECT mob_id, event_json FROM mob_events
             WHERE json_extract(CAST(event_json AS TEXT), '$.event.kind.type') IS NOT NULL
             ORDER BY cursor DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("the journal's last event row");
    let cursor = next_cursor + 4;
    let mut row: Value = serde_json::from_slice(&bytes).expect("the stored row is JSON");
    row["event"]["cursor"] = Value::from(cursor);
    row["event"]["kind"] = json!({ "type": JOURNAL_KIND_OF_A_LATER_BUILD });
    let appended = store
        .execute(
            "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
            rusqlite::params![
                cursor,
                mob_id,
                serde_json::to_vec(&row).expect("encode the row")
            ],
        )
        .expect("append the row of the unknown kind");
    assert_eq!(appended, 1, "one row appended");
    store
        .execute(
            "UPDATE mob_event_meta SET value = ?1 WHERE key = 'next_cursor'",
            rusqlite::params![cursor + 1],
        )
        .expect("advance the journal's cursor");
    cursor
}

/// How many rows the journal of the launch mob's store under `state` holds
/// at `cursor`.
fn journal_rows_at(state: &std::path::Path, cursor: i64) -> i64 {
    rusqlite::Connection::open(state.join("event_log.sqlite3"))
        .expect("the launch mob's store")
        .query_row(
            "SELECT COUNT(*) FROM mob_events WHERE cursor = ?1",
            rusqlite::params![cursor],
            |row| row.get(0),
        )
        .expect("count the journal's rows at the cursor")
}

/// The refusal of a start over a journal whose row at `cursor` this build
/// cannot decode: the check of the state directory refuses, and its text is
/// the store's own, with the decode's words and the row's cursor last.
fn assert_refused_for_the_journal_row(
    launch: &str,
    code: i64,
    text: &str,
    state: &std::path::Path,
    cursor: i64,
) {
    assert_eq!(code, -32014, "{launch}: {text}");
    assert!(
        text.starts_with(&format!(
            "cannot check state directory {} before startup ({}): ",
            state.display(),
            state.join("event_log.sqlite3").display()
        )),
        "{launch}: the check of the state directory refuses the start: {text}"
    );
    assert!(
        text.contains(JOURNAL_KIND_OF_A_LATER_BUILD),
        "{launch}: the refusal carries the decode's own text: {text}"
    );
    assert!(
        text.ends_with(&format!("(journal row at cursor {cursor})")),
        "{launch}: the refusal ends with the row's cursor: {text}"
    );
}

/// A start over a launch mob's journal that holds a row this build cannot
/// decode is refused before the mob is resumed, by the check of the state
/// directory every persistent start makes, and the refusal carries the
/// store's own text, which ends with the row's cursor: the row is found
/// without reading the journal by hand. The gateway exits with status 1 and
/// the row is still in the journal. Twice: a plain launch, and a launch with
/// a roster provider.
#[test]
fn a_start_over_a_journal_row_this_build_cannot_decode_is_refused_with_the_rows_cursor() {
    // A plain launch.
    let mut first = Gateway::spawn();
    first.init(json!({}));
    let response = first.next("the legacy init response");
    assert!(
        response["result"]["http_base_url"].is_string(),
        "{response}"
    );
    let state = first.state.path().to_path_buf();
    shut_down(&mut first);
    let cursor = append_a_journal_row_of_an_unknown_kind(&state);

    let mut second = Gateway::spawn();
    second.init_at(
        json!({ "init_protocol": "accepted_then_settled", "init_id": "init-journal-row" }),
        &state,
    );
    let (code, text) = init_refusal(&mut second);
    assert_refused_for_the_journal_row("a plain launch", code, &text, &state, cursor);
    assert_eq!(second.wait_exit().code(), Some(1));
    assert_eq!(
        journal_rows_at(&state, cursor),
        1,
        "a plain launch: the refused start left the row in the journal"
    );

    // A launch with a roster provider.
    let mut first = Gateway::spawn();
    let state = first.state.path().to_path_buf();
    let settled = identity_first_init(&mut first, &state, "journal-row-roster-fresh");
    assert_identity_bootstrap_ready(&settled);
    shut_down_served(&mut first);
    let cursor = append_a_journal_row_of_an_unknown_kind(&state);

    let mut second = Gateway::spawn();
    second.send(json!({
        "jsonrpc": "2.0", "id": "init", "method": "meta/init",
        "params": {
            "init_protocol": "accepted_then_settled",
            "init_id": "journal-row-roster-again",
            "mob_config": IDENTITY_FIRST_MOB_CONFIG,
            "persistent_state": state,
            "has_roster_provider": true,
            "runtime_options": { "demo_llm": true },
        },
    }));
    let (code, text) = init_refusal(&mut second);
    assert_refused_for_the_journal_row("a roster launch", code, &text, &state, cursor);
    assert_eq!(second.wait_exit().code(), Some(1));
    assert_eq!(
        journal_rows_at(&state, cursor),
        1,
        "a roster launch: the refused start left the row in the journal"
    );
}

/// A served gateway holds its state directory; a clean shutdown answers
/// with the completed shutdown and nothing else, and once the gateway has
/// exited the directory is free.
#[test]
fn a_clean_shutdown_answers_completed_and_frees_the_state_directory() {
    let mut gateway = Gateway::spawn();
    gateway.init(json!({}));
    let response = gateway.next("the legacy init response");
    assert!(
        response["result"]["http_base_url"].is_string(),
        "{response}"
    );
    let state = gateway.state.path().to_path_buf();
    let refused = meerkat_meta::state_dir_claim::StateDirClaim::acquire(&state)
        .expect_err("a served gateway holds its state directory");
    assert_eq!(
        refused.to_string(),
        format!(
            "state directory {} is in use by another Meta runtime",
            state.display()
        )
    );
    shut_down(&mut gateway);
    meerkat_meta::state_dir_claim::StateDirClaim::acquire(&state)
        .expect("the directory is free after the gateway exits");
}

// Two more launch shapes, pinned from outside before the launch mob is
// built by the mob set like any other mob: a launch that brings no mob
// definition, and an identity-first launch over a fresh state directory and
// again over the state it left.

/// A launch that brings no mob definition serves the built-in mob: the same
/// init result members as a launch with a definition, the origin that says
/// no definition was given, a running mob, and the launch mob's store at its
/// fixed place.
#[test]
fn a_launch_without_a_mob_definition_serves_the_built_in_mob() {
    let mut gateway = Gateway::spawn();
    let state = gateway.state.path().to_path_buf();
    gateway.send(json!({
        "jsonrpc": "2.0", "id": "init", "method": "meta/init",
        "params": { "persistent_state": state },
    }));
    let response = gateway.next("the legacy init response");
    assert_eq!(response["id"], "init");
    let result = response["result"].as_object().expect("an init result");
    let mut members: Vec<&str> = result.keys().map(String::as_str).collect();
    members.sort_unstable();
    assert_eq!(
        members,
        [
            "contract_version",
            "control_listen_address",
            "http_base_url",
            "http_public_base_url",
            "identity_bootstrap",
            "loaded_modules",
            "member_restore",
            "runtime_fingerprint",
            "runtime_origin",
            "stdio_shutdown_handshake",
            "stdio_shutdown_horizon_ms",
        ],
        "{response}"
    );
    assert_eq!(
        response["result"]["runtime_origin"], "fallback_minimal",
        "{response}"
    );
    assert_eq!(
        response["result"]["identity_bootstrap"],
        Value::Null,
        "{response}"
    );

    gateway
        .send(json!({ "jsonrpc": "2.0", "id": "status", "method": "meta/status", "params": {} }));
    let seen = gateway.read_until("the status answer", |_| None, |m| m["id"] == "status");
    let status = seen.last().unwrap();
    assert_eq!(status["result"]["mob_state"], "Some(Running)", "{status}");

    let served = tree(&state);
    assert!(served.contains("event_log.sqlite3"), "{served:?}");
    assert!(served.contains("mobs/"), "{served:?}");
    shut_down(&mut gateway);
    assert_eq!(
        tree(&state),
        served,
        "a clean shutdown leaves the same files"
    );
}

/// The mob of the identity-first launch row: one profile whose members can
/// message their peers, which a member of a mob needs.
const IDENTITY_FIRST_MOB_CONFIG: &str = r#"
[mob]
id = "gateway-init-protocol-identity-first"

[profiles.default]
model = "gpt-5.5"
external_addressable = true

[profiles.default.tools]
comms = true
"#;

/// Launch an identity-first gateway over `state` with one identity on the
/// default profile, until its init settles. Returns the settlement.
fn identity_first_init(gateway: &mut Gateway, state: &std::path::Path, init_id: &str) -> Value {
    identity_first_init_with(
        gateway,
        state,
        init_id,
        json!([{ "identity": "keeper", "profile": "default" }]),
    )
}

/// [`identity_first_init`] with the roster its roster provider answers.
fn identity_first_init_with(
    gateway: &mut Gateway,
    state: &std::path::Path,
    init_id: &str,
    roster: Value,
) -> Value {
    gateway.send(json!({
        "jsonrpc": "2.0", "id": "init", "method": "meta/init",
        "params": {
            "init_protocol": "accepted_then_settled",
            "init_id": init_id,
            "mob_config": IDENTITY_FIRST_MOB_CONFIG,
            "persistent_state": state,
            "has_roster_provider": true,
            "runtime_options": { "demo_llm": true },
        },
    }));
    let accepted = gateway.next("the init acceptance");
    assert_eq!(accepted["result"]["init_state"], "accepted", "{accepted}");
    let seen = gateway.read_until(
        "the identity-first init settlement",
        |method| (method == "callback/roster_provider/roster").then(|| roster.clone()),
        is_settled,
    );
    seen.last().unwrap().clone()
}

/// The roster of the rollback row: its one identity runs turn by turn, so
/// that a send to it is a turn the gateway reports the end of.
fn turn_driven_roster() -> Value {
    json!([{
        "identity": "keeper", "profile": "default", "runtime_mode_override": "turn_driven"
    }])
}

/// Ask a served gateway to shut down and reap it, whatever its shutdown
/// answer carries beside the completed shutdown.
fn shut_down_served(gateway: &mut Gateway) {
    gateway.send(json!({ "jsonrpc": "2.0", "id": "bye", "method": "meta/shutdown", "params": {} }));
    let tail = gateway.read_until("the shutdown answer", |_| None, |m| m["id"] == "bye");
    let answer = tail.last().unwrap();
    assert_eq!(answer["result"]["shutdown"], true, "{answer}");
    let status = gateway.wait_exit();
    assert!(status.success(), "gateway exit status: {status}");
}

/// The identity bootstrap an identity-first init settled with: complete,
/// ready, the one identity of the roster reported and none broken.
fn assert_identity_bootstrap_ready(settled: &Value) {
    assert_eq!(settled["params"]["outcome"], "ready", "{settled}");
    let bootstrap = &settled["params"]["identity_bootstrap"];
    assert!(
        bootstrap.is_object(),
        "an identity-first launch reports its identity bootstrap: {settled}"
    );
    assert_eq!(bootstrap["complete"], true, "{settled}");
    assert_eq!(bootstrap["ready"], true, "{settled}");
    assert_eq!(bootstrap["counts"]["broken"], 0, "{settled}");
    assert!(bootstrap["identities"]["keeper"].is_object(), "{settled}");
}

/// An identity-first launch settles ready with its identity bootstrap
/// reported, over a fresh state directory and again over the state that
/// launch left: the second launch finds the launch mob stopped by the first
/// one's shutdown and runs it again.
#[test]
fn an_identity_first_launch_settles_ready_fresh_and_again_over_its_own_state() {
    let mut first = Gateway::spawn();
    let state = first.state.path().to_path_buf();
    let settled = identity_first_init(&mut first, &state, "identity-first-fresh");
    assert_identity_bootstrap_ready(&settled);
    assert_eq!(
        settled["params"]["runtime_origin"], "workspace_config",
        "{settled}"
    );
    shut_down_served(&mut first);

    let mut second = Gateway::spawn();
    let settled = identity_first_init(&mut second, &state, "identity-first-again");
    assert_identity_bootstrap_ready(&settled);
    second.send(json!({ "jsonrpc": "2.0", "id": "status", "method": "meta/status", "params": {} }));
    let seen = second.read_until(
        "the status answer",
        |method| {
            (method == "callback/roster_provider/roster")
                .then(|| json!([{ "identity": "keeper", "profile": "default" }]))
        },
        |m| m["id"] == "status",
    );
    let status = seen.last().unwrap();
    assert_eq!(status["result"]["mob_state"], "Some(Running)", "{status}");
    shut_down_served(&mut second);
}

/// An identity-first init over `state` that lists the profiles `names`
/// their own memory only, read to its settlement.
fn init_listing_own_memory_only(
    gateway: &mut Gateway,
    state: &std::path::Path,
    init_id: &str,
    names: Value,
) -> Value {
    gateway.send(json!({
        "jsonrpc": "2.0", "id": "init", "method": "meta/init",
        "params": {
            "init_protocol": "accepted_then_settled",
            "init_id": init_id,
            "mob_config": IDENTITY_FIRST_MOB_CONFIG,
            "persistent_state": state,
            "has_roster_provider": true,
            "runtime_options": {
                "demo_llm": true,
                "agent_memory": { "own_memory_only_profiles": names },
            },
        },
    }));
    let accepted = gateway.next("the init acceptance");
    assert_eq!(accepted["result"]["init_state"], "accepted", "{accepted}");
    let seen = gateway.read_until(
        "the init settlement",
        |method| {
            (method == "callback/roster_provider/roster")
                .then(|| json!([{ "identity": "keeper", "profile": "default" }]))
        },
        is_settled,
    );
    seen.last().unwrap().clone()
}

/// The profiles a launch lists their own memory only are profiles of its
/// launch mob. An init that lists a name the launch mob's definition does
/// not have is refused with the option's code and a text that names the
/// option, the name and the mob's profiles, and the gateway exits; an init
/// that lists a profile the definition has settles ready.
#[test]
fn an_init_that_lists_a_profile_its_own_memory_only_is_checked_against_the_launch_mob() {
    let mut refused = Gateway::spawn();
    let state = refused.state.path().to_path_buf();
    let settled = init_listing_own_memory_only(
        &mut refused,
        &state,
        "own-memory-only-unknown",
        json!(["visitor"]),
    );
    assert_eq!(settled["params"]["outcome"], "failed", "{settled}");
    assert_eq!(settled["params"]["code"], -32602, "{settled}");
    let message = settled["params"]["message"].as_str().unwrap_or_default();
    assert!(
        message.starts_with(
            "runtime_options.agent_memory.own_memory_only_profiles names \"visitor\", which is \
             no profile of the mob"
        ) && message.ends_with("(its profiles: default)"),
        "{message}"
    );
    assert_eq!(refused.wait_exit().code(), Some(1));

    let mut taken = Gateway::spawn();
    let state = taken.state.path().to_path_buf();
    let settled = init_listing_own_memory_only(
        &mut taken,
        &state,
        "own-memory-only-listed",
        json!(["default"]),
    );
    assert_identity_bootstrap_ready(&settled);
    shut_down_served(&mut taken);
}

/// A launch store that passes the check of the state directory before
/// startup and cannot then be opened refuses init with the storage code and
/// this text, which names the store. The store here is the one a first
/// launch left, made read-only: the check reads it, and opening it for the
/// launch's mob has to write. The row runs in every ordinary run. As root
/// the permission does not bind and the store opens all the same, so there
/// the row says that it was not exercised and asserts nothing.
#[cfg(unix)]
#[test]
fn a_launch_store_that_cannot_be_opened_refuses_init_with_its_code_and_text() {
    use std::os::unix::fs::PermissionsExt;
    let mut first = Gateway::spawn();
    first.init(json!({}));
    let response = first.next("the legacy init response");
    assert!(
        response["result"]["http_base_url"].is_string(),
        "{response}"
    );
    let state = first.state.path().to_path_buf();
    shut_down(&mut first);
    let store = state.join("event_log.sqlite3");
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o444))
        .expect("a read-only store");
    if std::fs::OpenOptions::new().write(true).open(&store).is_ok() {
        eprintln!("NOT EXERCISED: running as root");
        return;
    }

    let mut second = Gateway::spawn();
    second.init_at(
        json!({ "init_protocol": "accepted_then_settled", "init_id": "init-guard" }),
        &state,
    );
    assert_eq!(
        init_refusal(&mut second),
        (
            -32014,
            format!(
                "failed to open the persistent mob storage at {}: storage error: Internal \
                 error: attempt to write a readonly database (adopted identity declarations \
                 and mob events would not survive gateway restart)",
                store.display()
            )
        )
    );
    assert_eq!(second.wait_exit().code(), Some(1));
}

/// The environment variable that names the stdio gateway binary of the
/// published release a state directory is taken back to.
const ROLLBACK_GATEWAY: &str = "META_ROLLBACK_RPC_GATEWAY";

/// One tracked turn of the identity `keeper` on a served identity-first
/// gateway, sent and waited for to its end.
fn run_one_turn(gateway: &mut Gateway) {
    gateway.send(json!({
        "jsonrpc": "2.0", "id": "send", "method": "meta/send",
        "params": { "identity": "keeper", "content": "hello", "track_turn": true },
    }));
    let seen = gateway.read_until(
        "the answer to the send",
        |method| (method == "callback/roster_provider/roster").then(turn_driven_roster),
        |m| m["id"] == "send",
    );
    let sent = seen.last().unwrap();
    let ticket = sent["result"]["turn"]["ticket"]
        .as_str()
        .unwrap_or_else(|| panic!("a tracked send answers its turn's ticket: {sent}"))
        .to_string();
    gateway.send(json!({
        "jsonrpc": "2.0", "id": "wait", "method": "meta/wait_for_turn",
        "params": { "identity": "keeper", "ticket": ticket, "timeout_ms": 60_000 },
    }));
    let seen = gateway.read_until(
        "the end of the turn",
        |method| (method == "callback/roster_provider/roster").then(turn_driven_roster),
        |m| m["id"] == "wait",
    );
    let waited = seen.last().unwrap();
    assert!(waited.get("error").is_none(), "{waited}");
}

/// The way back to the published release. A state directory this gateway
/// wrote, with one identity served and one turn run to its end, is launched
/// again by the stdio gateway binary of the published release, named by
/// `META_ROLLBACK_RPC_GATEWAY`: its init settles ready with the identity
/// bootstrap complete, and its launch mob runs. The published binary is
/// built from its release tag outside this workspace, so the row is ignored
/// by default and reads as skipped; run it with the variable set and
/// `--run-ignored only`. Run without the variable it fails: it never passes
/// without having run the published binary.
#[test]
#[ignore = "needs META_ROLLBACK_RPC_GATEWAY: the path of the published release's rpc_gateway"]
fn a_published_gateway_serves_a_state_directory_this_gateway_wrote() {
    let published = std::env::var_os(ROLLBACK_GATEWAY).unwrap_or_else(|| {
        panic!(
            "{ROLLBACK_GATEWAY} is not set (the path of the published release's rpc_gateway \
             binary)"
        )
    });
    let mut first = Gateway::spawn();
    let state = first.state.path().to_path_buf();
    let settled =
        identity_first_init_with(&mut first, &state, "rollback-written", turn_driven_roster());
    assert_identity_bootstrap_ready(&settled);
    run_one_turn(&mut first);
    shut_down_served(&mut first);

    let mut second = Gateway::spawn_binary(std::path::Path::new(&published));
    let settled = identity_first_init_with(
        &mut second,
        &state,
        "rollback-published",
        turn_driven_roster(),
    );
    assert_identity_bootstrap_ready(&settled);
    second.send(json!({ "jsonrpc": "2.0", "id": "status", "method": "meta/status", "params": {} }));
    let seen = second.read_until(
        "the status answer of the published gateway",
        |method| (method == "callback/roster_provider/roster").then(turn_driven_roster),
        |m| m["id"] == "status",
    );
    let status = seen.last().unwrap();
    assert_eq!(status["result"]["mob_state"], "Some(Running)", "{status}");
    shut_down_served(&mut second);
}

/// Remove from the launch store under `state` the events that carry the
/// mob's definition, leaving a store that holds events and no definition.
fn remove_the_definition_events(state: &std::path::Path) {
    let store = rusqlite::Connection::open(state.join("event_log.sqlite3"))
        .expect("the store the first launch left");
    let kind = "json_extract(CAST(event_json AS TEXT), '$.event.kind.type')";
    let removed = store
        .execute(
            &format!(
                "DELETE FROM mob_events WHERE {kind} IN ('mob_created', 'mob_definition_updated')"
            ),
            [],
        )
        .expect("remove the events that carry the definition");
    assert!(removed >= 1, "the store held the mob's creation");
    let left: u32 = store
        .query_row("SELECT COUNT(*) FROM mob_events", [], |row| row.get(0))
        .expect("count the events left");
    assert!(left >= 1, "the store still holds events");
}

/// A launch store that holds events and no definition of the launch's mob
/// refuses init with the internal error code and this text, the text of
/// every release: the launch judges the resume from its own open of the
/// store before its mob set exists. The store here is the one a first
/// launch left, with the events that carry the mob's definition removed.
#[test]
fn a_launch_store_with_events_and_no_definition_refuses_init_with_its_code_and_text() {
    let mut first = Gateway::spawn();
    first.init(json!({}));
    let response = first.next("the legacy init response");
    assert!(
        response["result"]["http_base_url"].is_string(),
        "{response}"
    );
    let state = first.state.path().to_path_buf();
    shut_down(&mut first);
    remove_the_definition_events(&state);

    let mut second = Gateway::spawn();
    second.init_at(
        json!({ "init_protocol": "accepted_then_settled", "init_id": "init-guard" }),
        &state,
    );
    assert_eq!(
        init_refusal(&mut second),
        (
            -32603,
            "Runtime bootstrap failed: failed to bootstrap mob runtime: internal error: non-empty \
             mob storage has no canonical definition"
                .to_string()
        )
    );
    assert_eq!(second.wait_exit().code(), Some(1));
}

/// The same store under a launch with a roster provider, which judges the
/// resume from its own open before the bootstrap, where the launch above
/// judges at the start of the bootstrap: the same code and the same text,
/// and the roster provider is never asked.
#[test]
fn a_roster_launch_over_a_store_with_events_and_no_definition_refuses_init_with_its_code_and_text()
{
    let mut first = Gateway::spawn();
    let state = first.state.path().to_path_buf();
    let settled = identity_first_init(&mut first, &state, "roster-fresh");
    assert_identity_bootstrap_ready(&settled);
    shut_down_served(&mut first);
    remove_the_definition_events(&state);

    let mut second = Gateway::spawn();
    second.send(json!({
        "jsonrpc": "2.0", "id": "init", "method": "meta/init",
        "params": {
            "init_protocol": "accepted_then_settled",
            "init_id": "roster-guard",
            "mob_config": IDENTITY_FIRST_MOB_CONFIG,
            "persistent_state": state,
            "has_roster_provider": true,
            "runtime_options": { "demo_llm": true },
        },
    }));
    assert_eq!(
        init_refusal(&mut second),
        (
            -32603,
            "Runtime bootstrap failed: failed to bootstrap mob runtime: internal error: non-empty \
             mob storage has no canonical definition"
                .to_string()
        )
    );
    assert_eq!(second.wait_exit().code(), Some(1));
}
