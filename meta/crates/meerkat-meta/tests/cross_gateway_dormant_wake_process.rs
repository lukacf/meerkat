//! A member of one gateway wakes a released member of another gateway.
//!
//! Two real `rpc_gateway --persistent` processes, each with one member on
//! socket comms, wired to each other the way the SDK's cross-gateway helper
//! does it: each side's `meta/cross_mob/peer_info` answer is handed to the
//! other side's `meta/cross_mob/wire_local`. The receiving gateway's answer
//! carries its mob's wake contact beside the member's endpoint, and the
//! sending gateway's `wire_local` takes it.
//!
//! The receiving member is then released (`meta/retire` of a declared
//! identity: the identity stays a member of its mob and nothing of it is
//! built), so nothing listens at its address. A peer message the sending
//! member's model sends is refused there, asks the contact once, and is
//! handed to the member the receiving mob built for it.
//!
//! What the rows read, with nothing but each gateway's own surfaces and the
//! processes' sockets:
//!
//! * delivery: each gateway's members run on a loopback model of this test,
//!   which records every request. A request of the receiving gateway's model
//!   that carries the message's token is the member being handed it.
//! * released or built: the number of TCP sockets the receiving gateway
//!   listens on. A released socket member's listener is gone with it.
//! * the sender's answer: the request its model receives after its
//!   `send_message` call carries the tool's result.
//!
//! The rows cover the first stock path only: `peer_info` and `wire_local`
//! over a gateway's own RPC. The cross-mob control channel (`cross_mob/wire`
//! through a contact directory) does not carry the contact.

#![cfg(target_os = "linux")]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::collections::{BTreeSet, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

const INIT_TIMEOUT: Duration = Duration::from_mins(3);
const RPC_TIMEOUT: Duration = Duration::from_mins(2);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_mins(3);
/// How long a delivery, a release or a sender's answer is waited for.
const SETTLE: Duration = Duration::from_secs(90);
/// How long nothing more may happen after a fact was read.
const QUIET: Duration = Duration::from_secs(4);

const MODEL: &str = "cross-gateway-wake-test";
const MOB_A: &str = "xgw-wake-a";
const MOB_B: &str = "xgw-wake-b";
/// The sending gateway's member.
const ALICE: &str = "alice";
/// The receiving gateway's member, a declared identity of its roster.
const BOB: &str = "bob";

/// What `meta/cross_mob/peer_info` answered for a member with a socket
/// endpoint in the release before the contact existed.
const RELEASED_PEER_INFO_KEYS: [&str; 7] = [
    "address",
    "comms_name",
    "dialable_address",
    "member_id",
    "mob_id",
    "peer_id",
    "pubkey_b64",
];
/// The four values of a wake contact in a `peer_info` answer: together or
/// not at all. `wire_local` takes each under the same name with `remote_`
/// in front.
const CONTACT_KEYS: [&str; 4] = [
    "wake_contact_address",
    "wake_contact_name",
    "wake_contact_peer_id",
    "wake_contact_pubkey_b64",
];
/// What the sending member's model reads in the result of a `send_message`
/// call whose message the peer admitted.
const SENT: &str = "peer_message_sent";
/// The Console sign-in of the row that unwires through the Console.
const CONSOLE_SECRET: &str = "cross-gateway-wake-signing-key-with-enough-bytes";
const CONSOLE_EMAIL: &str = "operator@example.com";

fn mob_config(mob_id: &str, supervisor_address: Option<&str>) -> String {
    let mut config = format!(
        r#"
[mob]
id = "{mob_id}"

[profiles.worker]
model = "{MODEL}"
provider = "self_hosted"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
"#
    );
    if let Some(address) = supervisor_address {
        // The mob's own listener, where its wake contact is served, at an
        // address its definition fixes: the same after a restart.
        config.push_str(&format!(
            r#"
[backend.external]
address_base = "tcp://127.0.0.1"

[backend.external.supervisor_bridge]
bind_address = "{address}"
"#
        ));
    }
    config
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

fn host_config_text(base_url: &str, mob_id: &str) -> String {
    let mut config = format!(
        r#"
[self_hosted]
default_model = "{MODEL}"

[self_hosted.servers.loop]
base_url = "{base_url}"

[self_hosted.models."{MODEL}"]
server = "loop"
remote_model = "{MODEL}"
display_name = "Cross-gateway wake test model"
family = "{MODEL}"
"#
    );
    config.push_str(&realm_binding("global"));
    config.push_str(&realm_binding(&format!("mob.{mob_id}")));
    config
}

// ---------------------------------------------------------------------------
// Loopback model
// ---------------------------------------------------------------------------

/// One gateway's model. A request whose messages carry
/// `SCRIPTED-SEND peer_id=<id> body=<token>` for a token it has not sent yet
/// is answered with one `send_message` call to that peer with that body.
/// Every other request is recorded and answered with a final text.
#[derive(Clone, Default)]
struct ScriptedModel {
    /// The messages of every request that was answered with a final text.
    log: Arc<Mutex<Vec<String>>>,
    /// The tokens a `send_message` call was scripted for.
    sent: Arc<Mutex<HashSet<String>>>,
}

impl ScriptedModel {
    /// How many recorded requests carry `token` as something other than
    /// the sender's own trigger: the runs a member was handed it in.
    fn deliveries(&self, token: &str) -> usize {
        let trigger = format!("body={token}");
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|text| text.contains(token) && !text.contains(&trigger))
            .count()
    }

    /// What the sending member's model was handed after its `send_message`
    /// call for `token`: the rest of the latest request that follows the
    /// trigger (the call and the tool's result).
    fn sender_result(&self, token: &str) -> Option<String> {
        let trigger = format!("body={token}");
        self.log
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|text| text.contains(&trigger))
            .and_then(|text| text.rsplit_once(&trigger).map(|(_, rest)| rest.to_string()))
    }
}

/// The last `SCRIPTED-SEND peer_id=<id> body=<token>` in `text`.
fn last_trigger(text: &str) -> Option<(String, String)> {
    const HEAD: &str = "SCRIPTED-SEND peer_id=";
    const BODY: &str = " body=";
    let rest = &text[text.rfind(HEAD)? + HEAD.len()..];
    let id_end = rest
        .find(|c: char| !(c.is_ascii_hexdigit() || c == '-'))
        .unwrap_or(rest.len());
    let (peer_id, rest) = rest.split_at(id_end);
    let rest = rest.strip_prefix(BODY)?;
    let token_end = rest
        .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
        .unwrap_or(rest.len());
    let token = &rest[..token_end];
    (!peer_id.is_empty() && !token.is_empty()).then(|| (peer_id.to_string(), token.to_string()))
}

async fn chat_completions(
    axum::extract::State(model): axum::extract::State<ScriptedModel>,
    axum::Json(request): axum::Json<Value>,
) -> impl axum::response::IntoResponse {
    let text = serde_json::to_string(&request["messages"]).unwrap_or_default();
    let call =
        last_trigger(&text).filter(|(_, token)| model.sent.lock().unwrap().insert(token.clone()));
    let payload = match call {
        Some((peer_id, token)) => {
            let arguments =
                json!({ "peer_id": peer_id, "body": token, "handling_mode": "queue" }).to_string();
            let delta = json!({ "choices": [{ "delta": { "tool_calls": [{
                "index": 0,
                "id": format!("call_{token}"),
                "type": "function",
                "function": { "name": "send_message", "arguments": arguments },
            }] } }] });
            format!(
                "data: {delta}\n\n\
                 data: {{\"choices\":[{{\"finish_reason\":\"tool_calls\"}}],\
                 \"usage\":{{\"prompt_tokens\":1,\"completion_tokens\":1}}}}\n\n\
                 data: [DONE]\n\n"
            )
        }
        None => {
            model.log.lock().unwrap().push(text);
            concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
                "data: {\"choices\":[{\"finish_reason\":\"stop\"}],",
                "\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
                "data: [DONE]\n\n"
            )
            .to_string()
        }
    };
    ([("content-type", "text/event-stream")], payload)
}

async fn models() -> impl axum::response::IntoResponse {
    axum::Json(json!({ "data": [] }))
}

/// Start `model` on a loopback port; returns its base URL.
fn start_model(model: ScriptedModel) -> String {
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
                .with_state(model);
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

/// Poll `condition` until it holds or `deadline` passes; `false` on timeout.
fn eventually(deadline: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if condition() {
            return true;
        }
        if start.elapsed() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// A loopback address with a port that is free now: a fixed member address
/// a gateway binds again when its member is built again.
///
/// The port is probed below the range the system hands to a bind of port 0,
/// so no other process's ephemeral bind takes it between this probe and the
/// gateway's own bind (the rows run side by side, each a process with two
/// gateways). The probe starts at a place of this process's own, so two
/// rows of one run probe different ports.
fn free_loopback_address() -> String {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let own = (std::process::id() % 1_000) * 10;
    for _ in 0..10_000 {
        let step = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let port = 20_000 + (own + step) % 10_000;
        let address = format!("127.0.0.1:{port}");
        if std::net::TcpListener::bind(&address).is_ok() {
            return address;
        }
    }
    panic!("no free loopback port between 20000 and 29999");
}

/// The file `name` in `directory` or below it.
fn find_file(directory: &Path, name: &str) -> Option<PathBuf> {
    let mut below = vec![directory.to_path_buf()];
    while let Some(next) = below.pop() {
        for entry in std::fs::read_dir(&next).ok()?.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                below.push(path);
            } else if path.file_name().is_some_and(|file| file == name) {
                return Some(path);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Gateway process
// ---------------------------------------------------------------------------

struct Gateway {
    label: String,
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    stderr: Arc<Mutex<Vec<String>>>,
    next_id: u64,
    /// The identities this gateway's roster provider declares, each on the
    /// `worker` profile; `None` for a gateway without a roster provider.
    roster: Option<Vec<&'static str>>,
    /// The Console's base URL, for a gateway that serves it; else empty.
    http_base_url: String,
}

impl Gateway {
    fn start(label: &str, roster: Option<&[&'static str]>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rpc_gateway"));
        command
            .arg("--persistent")
            .env_remove("RUST_LOG")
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
        let stderr_sink = stderr.clone();
        thread::spawn(move || {
            for line in BufReader::new(child_stderr).lines() {
                let Ok(line) = line else { break };
                let Ok(mut sink) = stderr_sink.lock() else {
                    break;
                };
                if sink.len() < 4000 {
                    sink.push(line);
                }
            }
        });
        Self {
            label: label.to_string(),
            child,
            stdin: Some(stdin),
            lines: rx,
            stderr,
            next_id: 0,
            roster: roster.map(<[&'static str]>::to_vec),
            http_base_url: String::new(),
        }
    }

    /// One Console JSON-RPC request over HTTP, signed in as the row's
    /// operator, through the Console's own request door: the whole answer.
    fn console_rpc(&self, method: &str, params: Value) -> Value {
        let bearer = jsonwebtoken::encode(
            &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
            &json!({
                "iss": "http://127.0.0.1/meta-gateway",
                "aud": "persistent-gateway",
                "sub": "cross-gateway-wake-operator",
                "email": CONSOLE_EMAIL,
                "exp": chrono::Utc::now().timestamp() + 3600,
            }),
            &jsonwebtoken::EncodingKey::from_secret(CONSOLE_SECRET.as_bytes()),
        )
        .expect("sign the Console token");
        let response = reqwest::blocking::Client::builder()
            .timeout(RPC_TIMEOUT)
            .build()
            .expect("HTTP client")
            .post(format!("{}/console/rpc", self.http_base_url))
            .bearer_auth(bearer)
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
            .send()
            .unwrap_or_else(|error| {
                panic!(
                    "[{}] the Console did not answer {method}: {error}\n{}",
                    self.label,
                    self.stderr_tail()
                )
            });
        response.json().unwrap_or(Value::Null)
    }

    fn send(&mut self, message: &Value) {
        let stdin = self.stdin.as_mut().expect("gateway stdin remains open");
        writeln!(
            stdin,
            "{}",
            serde_json::to_string(message).expect("message")
        )
        .expect("write to gateway stdin");
        stdin.flush().expect("flush gateway stdin");
    }

    /// The host side of the gateway's callback bridge: the roster, and a
    /// plain "no handler" for every other callback.
    fn answer_callback(&mut self, id: &Value, method: &str) {
        let answer = match (method, self.roster.as_ref()) {
            ("callback/roster_provider/roster", Some(roster)) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": roster
                    .iter()
                    .map(|identity| json!({ "identity": identity, "profile": "worker" }))
                    .collect::<Vec<_>>(),
            }),
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("no handler for {method}") },
            }),
        };
        self.send(&answer);
    }

    fn stderr_tail(&self) -> String {
        let lines = self
            .stderr
            .lock()
            .map(|sink| sink.clone())
            .unwrap_or_default();
        let start = lines.len().saturating_sub(60);
        format!(
            "--- [{}] gateway stderr (last {} of {} lines) ---\n{}",
            self.label,
            lines.len() - start,
            lines.len(),
            lines[start..].join("\n")
        )
    }

    /// One request and its response message, whether a result or an error.
    fn exchange(&mut self, method: &str, params: Value, deadline: Duration) -> Value {
        self.next_id += 1;
        let id = format!("{}-{}", self.label, self.next_id);
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.send(&request);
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
                    "[{}] no response to {method} within {deadline:?}, or the gateway's stdout \
                     closed\n{}",
                    self.label,
                    self.stderr_tail()
                );
            };
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if message.get("id").and_then(Value::as_str) == Some(id.as_str())
                && message.get("method").is_none()
            {
                return message;
            }
            // A request of the gateway's own: a callback to answer.
            if let (Some(callback), Some(callback_id)) = (
                message.get("method").and_then(Value::as_str),
                message.get("id"),
            ) {
                let (callback, callback_id) = (callback.to_string(), callback_id.clone());
                self.answer_callback(&callback_id, &callback);
            }
        }
    }

    /// The result of a request that must succeed.
    fn result(&mut self, method: &str, params: Value) -> Value {
        let message = self.exchange(method, params, RPC_TIMEOUT);
        assert!(
            message.get("error").is_none(),
            "[{}] {method} failed: {message}\n{}",
            self.label,
            self.stderr_tail()
        );
        message["result"].clone()
    }

    fn peer_info(&mut self, member: &str) -> Value {
        self.result("meta/cross_mob/peer_info", json!({ "member_id": member }))
    }

    /// The number of TCP sockets this gateway process listens on.
    fn listen_sockets(&self) -> usize {
        let mut listening = HashSet::new();
        for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
            let Ok(text) = std::fs::read_to_string(table) else {
                continue;
            };
            for line in text.lines().skip(1) {
                let fields: Vec<&str> = line.split_whitespace().collect();
                // st is field 3 (0A = LISTEN), inode is field 9.
                if fields.get(3) == Some(&"0A")
                    && let Some(inode) = fields.get(9)
                {
                    listening.insert((*inode).to_string());
                }
            }
        }
        let fds = std::fs::read_dir(format!("/proc/{}/fd", self.child.id())).expect("gateway fds");
        fds.filter_map(Result::ok)
            .filter_map(|fd| std::fs::read_link(fd.path()).ok())
            .filter_map(|target| {
                let target = target.to_string_lossy().into_owned();
                target
                    .strip_prefix("socket:[")
                    .and_then(|rest| rest.strip_suffix(']'))
                    .map(str::to_string)
            })
            .filter(|inode| listening.contains(inode))
            .count()
    }

    fn shutdown_and_reap(mut self) {
        let response = self.exchange("meta/shutdown", json!({}), SHUTDOWN_TIMEOUT);
        gateway_shutdown::assert_persistent_shutdown_completed(
            &response,
            &format!("[{}] shutdown\n{}", self.label, self.stderr_tail()),
        );
        drop(self.stdin.take());
        let status = self.child.wait().expect("wait for gateway exit");
        assert!(
            status.success(),
            "[{}] rpc_gateway exited with {status}\n{}",
            self.label,
            self.stderr_tail()
        );
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What one gateway of a row is started from, again after a restart: its
/// state, its host configuration and its member's address.
struct Site {
    label: &'static str,
    mob_id: &'static str,
    root: tempfile::TempDir,
    /// `None`: the gateway's members have in-process comms only.
    member_address: Option<String>,
    /// `Some`: the mob's definition fixes the address of the mob's own
    /// listener, where its wake contact is served.
    supervisor_address: Option<String>,
    /// The gateway serves the Console over HTTP under JWT sign-in.
    console: bool,
    roster: Option<&'static [&'static str]>,
    model: ScriptedModel,
}

impl Site {
    fn new(
        label: &'static str,
        mob_id: &'static str,
        member_address: Option<String>,
        roster: Option<&'static [&'static str]>,
    ) -> Self {
        let root = tempfile::tempdir().expect("gateway root");
        let model = ScriptedModel::default();
        let base_url = start_model(model.clone());
        std::fs::write(
            root.path().join("config.toml"),
            host_config_text(&base_url, mob_id),
        )
        .expect("write the host configuration");
        Self {
            label,
            mob_id,
            root,
            member_address,
            supervisor_address: None,
            console: false,
            roster,
            model,
        }
    }

    fn state(&self) -> PathBuf {
        self.root.path().join("state")
    }

    fn config(&self) -> PathBuf {
        self.root.path().join("config.toml")
    }

    /// The link documents this site's gateway keeps in its metadata store:
    /// each document's key and text, read from the store's file (a second
    /// reader of the file; the gateway may be running).
    fn link_documents(&self) -> Vec<(String, String)> {
        const ROW_PREFIX: &str = "realm_document/cross_gateway_link/";
        let path = find_file(&self.state(), "meta_metadata.sqlite3")
            .expect("the gateway's metadata store file");
        let connection = rusqlite::Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("open the metadata store file read-only");
        let mut statement = connection
            .prepare("SELECT key, value FROM meta_metadata WHERE mob_id = '' ORDER BY key")
            .expect("read the realm documents");
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .expect("read the realm documents");
        rows.filter_map(Result::ok)
            .filter(|(key, _)| key.starts_with(ROW_PREFIX))
            .collect()
    }

    /// Start a gateway on this site's state.
    fn boot(&self) -> Gateway {
        let mut gateway = Gateway::start(self.label, self.roster);
        let mut runtime_options = json!({ "meerkat_config_path": self.config() });
        if let Some(address) = &self.member_address {
            runtime_options["member_comms_address"] = json!(address);
        }
        if self.console {
            runtime_options["http_listen"] = json!("127.0.0.1:0");
            runtime_options["auth_config"] = json!({
                "provider": "jwt",
                "shared_secret": CONSOLE_SECRET,
                "email_allowlist": [CONSOLE_EMAIL],
            });
        }
        let mut params = json!({
            "persistent_state": self.state(),
            "mob_config": mob_config(self.mob_id, self.supervisor_address.as_deref()),
            "runtime_options": runtime_options,
        });
        if self.roster.is_some() {
            params["has_roster_provider"] = json!(true);
        }
        let response = gateway.exchange("meta/init", params, INIT_TIMEOUT);
        assert!(
            response.get("error").is_none(),
            "[{}] the gateway must start: {response}\n{}",
            self.label,
            gateway.stderr_tail()
        );
        if self.console {
            gateway.http_base_url = response["result"]["http_base_url"]
                .as_str()
                .expect("the Console's HTTP base URL")
                .trim_end_matches('/')
                .to_string();
        }
        gateway
    }
}

/// Make sure the sending gateway's member exists and is built.
fn ensure_alice(gateway: &mut Gateway) {
    gateway.result(
        "meta/ensure_member",
        json!({ "role": "worker", "agent_identity": ALICE }),
    );
}

/// Build the receiving gateway's declared member now.
fn build_bob(gateway: &mut Gateway) {
    gateway.result("meta/identity/warm", json!({ "identity": BOB }));
}

/// The keys of a `peer_info` answer.
fn keys_of(info: &Value) -> BTreeSet<String> {
    info.as_object()
        .map(|fields| fields.keys().cloned().collect())
        .unwrap_or_default()
}

/// Whether a `peer_info` answer carries a wake contact.
fn gives_a_contact(info: &Value) -> bool {
    CONTACT_KEYS.iter().all(|key| info[*key].is_string())
}

/// Wire `local` of `gateway` to the member `remote` describes, with the
/// endpoint its `peer_info` gave. With `contact`, every wake contact value
/// of that answer is handed over too, as the SDK's helper does; without it
/// the call carries exactly what a caller of the release before sends.
fn wire_local(gateway: &mut Gateway, local: &str, remote: &Value, contact: bool) -> Value {
    let mut params = json!({
        "local_member_id": local,
        "remote_comms_name": remote["comms_name"],
        "remote_peer_id": remote["peer_id"],
        "remote_address": remote["dialable_address"],
        "remote_pubkey_b64": remote["pubkey_b64"],
    });
    if contact {
        for key in CONTACT_KEYS {
            if let Some(value) = remote.get(key) {
                params[format!("remote_{key}")] = value.clone();
            }
        }
    }
    gateway.result("meta/cross_mob/wire_local", params)
}

/// Two gateways, one member each, both built and described.
struct Pair {
    site_a: Site,
    site_b: Site,
    a: Gateway,
    b: Gateway,
    alice: Value,
    bob: Value,
    /// The sockets the receiving gateway listens on while its member is
    /// built.
    b_listening_built: usize,
}

impl Pair {
    fn start() -> Self {
        Self::start_with(None, false)
    }

    /// As [`Self::start`]; with `supervisor_address` the receiving mob's
    /// definition fixes the address of its own listener, and with `console`
    /// the sending gateway serves the Console.
    fn start_with(supervisor_address: Option<String>, console: bool) -> Self {
        let mut site_a = Site::new("a", MOB_A, Some(free_loopback_address()), None);
        site_a.console = console;
        let mut site_b = Site::new("b", MOB_B, Some(free_loopback_address()), Some(&[BOB]));
        site_b.supervisor_address = supervisor_address;
        let mut a = site_a.boot();
        let mut b = site_b.boot();
        ensure_alice(&mut a);
        build_bob(&mut b);
        let alice = a.peer_info(ALICE);
        let bob = b.peer_info(BOB);
        for info in [&alice, &bob] {
            assert!(
                info["dialable_address"]
                    .as_str()
                    .is_some_and(|address| address.starts_with("tcp://127.0.0.1:")),
                "each member has a socket endpoint: {info}"
            );
        }
        let b_listening_built = b.listen_sockets();
        Self {
            site_a,
            site_b,
            a,
            b,
            alice,
            bob,
            b_listening_built,
        }
    }

    /// Wire both members to each other, each side with the other's answer.
    fn wire_both(&mut self, contact: bool) {
        wire_local(&mut self.a, ALICE, &self.bob, contact);
        wire_local(&mut self.b, BOB, &self.alice, contact);
    }

    /// Have the sending member's model send `token` to the receiving member.
    fn send(&mut self, token: &str) {
        let peer_id = self.bob["peer_id"].as_str().expect("bob's peer id");
        self.a.result(
            "meta/send_message",
            json!({
                "member_id": ALICE,
                "message": format!("SCRIPTED-SEND peer_id={peer_id} body={token}"),
            }),
        );
    }

    /// What the sending member's model read as the result of its send of
    /// `token`.
    fn sender_result(&self, token: &str) -> String {
        let model = &self.site_a.model;
        assert!(
            eventually(SETTLE, || model.sender_result(token).is_some()),
            "the sending member's model was never handed a result for {token}\n{}",
            self.a.stderr_tail()
        );
        model.sender_result(token).unwrap_or_default()
    }

    /// The send of `token` is handed to the receiving member, once.
    fn assert_delivered_once(&mut self, token: &str) {
        self.send(token);
        let model = self.site_b.model.clone();
        let delivered = eventually(SETTLE, || model.deliveries(token) > 0);
        assert!(
            delivered,
            "the receiving member was never handed {token}; the sender read: {:?}\n{}\n{}",
            self.site_a.model.sender_result(token),
            self.a.stderr_tail(),
            self.b.stderr_tail()
        );
        thread::sleep(QUIET);
        assert_eq!(
            model.deliveries(token),
            1,
            "the receiving member is handed {token} once"
        );
        let result = self.sender_result(token);
        assert!(
            result.contains(SENT),
            "the sender reads that its message was sent: {result}"
        );
    }

    /// The send of `token` reaches nobody: the sender reads a failure, the
    /// receiving member is handed nothing and stays released.
    fn assert_not_delivered(&mut self, token: &str) {
        self.send(token);
        let result = self.sender_result(token);
        thread::sleep(QUIET);
        assert!(
            !result.contains(SENT),
            "the sender must read a failure for {token}: {result}"
        );
        assert_eq!(
            self.site_b.model.deliveries(token),
            0,
            "the receiving member is handed nothing"
        );
        assert_eq!(
            self.b.listen_sockets(),
            self.b_listening_built - 1,
            "the receiving member stays released\n{}",
            self.b.stderr_tail()
        );
    }

    /// Release the receiving member: it stays a member of its mob, and
    /// nothing of it is built, so its listener is gone.
    fn release_bob(&mut self) {
        // A release is refused, typed and retryable, while the member's
        // session still has work in flight: it is asked again until it is
        // taken.
        let start = Instant::now();
        loop {
            let message = self
                .b
                .exchange("meta/retire", json!({ "identity": BOB }), RPC_TIMEOUT);
            let Some(error) = message.get("error") else {
                break;
            };
            assert!(
                error["data"]["retryable"] == json!(true) && start.elapsed() < SETTLE,
                "[b] meta/retire failed: {message}\n{}",
                self.b.stderr_tail()
            );
            thread::sleep(Duration::from_millis(200));
        }
        let released = self.b_listening_built - 1;
        assert!(
            eventually(SETTLE, || self.b.listen_sockets() == released),
            "the released member's listener must be gone: the gateway listens on {} sockets, \
             {} while the member was built\n{}",
            self.b.listen_sockets(),
            self.b_listening_built,
            self.b.stderr_tail()
        );
    }

    /// The receiving member is built again: its listener is back.
    fn assert_bob_is_built(&self) {
        assert!(
            eventually(SETTLE, || self.b.listen_sockets() == self.b_listening_built),
            "the woken member listens again: the gateway listens on {} sockets, {} while the \
             member was built\n{}",
            self.b.listen_sockets(),
            self.b_listening_built,
            self.b.stderr_tail()
        );
    }

    fn shutdown(self) {
        self.a.shutdown_and_reap();
        self.b.shutdown_and_reap();
    }
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

/// The composition. Each side is wired with what the other side's
/// `peer_info` answered. A message to the built member is delivered. The
/// member is released; the next message is refused at its address, asks the
/// contact its gateway gave, and is handed to the member once.
#[test]
fn a_member_of_one_gateway_wakes_a_released_member_of_another_gateway() {
    let mut pair = Pair::start();
    assert!(
        gives_a_contact(&pair.bob),
        "the receiving gateway's peer_info gives its wake contact: {}",
        pair.bob
    );
    pair.wire_both(true);
    pair.assert_delivered_once("xgw-wake-built");

    pair.release_bob();
    pair.assert_delivered_once("xgw-wake-released");
    pair.assert_bob_is_built();

    // Released again, woken again: the contact is asked for each send.
    pair.release_bob();
    pair.assert_delivered_once("xgw-wake-released-again");
    pair.assert_bob_is_built();
    pair.shutdown();
}

/// `peer_info` adds the four contact values to what it answered before, for
/// a member with a socket endpoint, and nothing else; `wire_local` answers
/// what it answered before.
#[test]
fn peer_info_adds_only_the_contact_to_the_released_answer() {
    let mut pair = Pair::start();
    let released: BTreeSet<String> = RELEASED_PEER_INFO_KEYS
        .iter()
        .map(ToString::to_string)
        .collect();
    let with_contact: BTreeSet<String> = released
        .iter()
        .cloned()
        .chain(CONTACT_KEYS.iter().map(ToString::to_string))
        .collect();
    for info in [&pair.alice, &pair.bob] {
        assert_eq!(keys_of(info), with_contact, "{info}");
        assert!(
            info["wake_contact_address"]
                .as_str()
                .is_some_and(|address| address.starts_with("tcp://")),
            "the contact is a socket address: {info}"
        );
        assert_ne!(
            info["wake_contact_peer_id"], info["peer_id"],
            "the contact is the mob's identity, not the member's: {info}"
        );
    }
    let answer = wire_local(&mut pair.a, ALICE, &pair.bob, true);
    assert_eq!(
        answer,
        json!({
            "accepted": true,
            "local_member_id": ALICE,
            "remote_comms_name": pair.bob["comms_name"],
        })
    );
    pair.shutdown();

    // A member without a socket endpoint: the released answer, no contact.
    let site = Site::new("plain", "xgw-wake-plain", None, None);
    let mut plain = site.boot();
    ensure_alice(&mut plain);
    let info = plain.peer_info(ALICE);
    let mut in_process = released;
    in_process.remove("dialable_address");
    assert_eq!(keys_of(&info), in_process, "{info}");
    plain.shutdown_and_reap();
}

/// A wire that carries what a caller of the release before sends (the
/// endpoint, no contact: what a gateway of that release answers gives no
/// more) leaves a send to a released member the failure it read before,
/// and wakes nobody. The same wire again with the contact changes nothing
/// but the contact: it is accepted, and the next send wakes the member.
#[test]
fn a_wire_without_the_contact_reads_the_earlier_failure_and_the_same_wire_with_it_wakes() {
    let mut pair = Pair::start();
    pair.wire_both(false);
    pair.assert_delivered_once("xgw-plain-built");

    pair.release_bob();
    pair.assert_not_delivered("xgw-plain-released");

    // An incomplete contact is refused as invalid params; nothing changes.
    let peer_id = pair.bob["peer_id"].clone();
    let refused = pair.a.exchange(
        "meta/cross_mob/wire_local",
        json!({
            "local_member_id": ALICE,
            "remote_comms_name": pair.bob["comms_name"],
            "remote_peer_id": peer_id,
            "remote_address": pair.bob["dialable_address"],
            "remote_pubkey_b64": pair.bob["pubkey_b64"],
            "remote_wake_contact_address": pair.bob["wake_contact_address"],
        }),
        RPC_TIMEOUT,
    );
    assert_eq!(
        refused["error"]["code"],
        json!(-32602),
        "a contact given in part is refused: {refused}"
    );
    pair.assert_not_delivered("xgw-plain-after-refusal");

    wire_local(&mut pair.a, ALICE, &pair.bob, true);
    pair.assert_delivered_once("xgw-plain-with-contact");
    pair.assert_bob_is_built();
    pair.shutdown();
}

/// The contact the mob holds does not outlive the sending gateway's
/// process; the gateway's own record of the link does. After that gateway
/// starts again on its state its mob is handed the recorded contact at its
/// load, with no caller: the member's first send to the released member
/// asks the contact and wakes it. No wire is made again.
///
/// The row reads the wake. That the load builds nobody and dials nothing
/// is the supply's form in the code, not something this row measures.
#[test]
fn after_the_sending_gateway_starts_again_its_recorded_contact_wakes_the_member() {
    let mut pair = Pair::start();
    pair.wire_both(true);
    pair.assert_delivered_once("xgw-sender-built");
    pair.release_bob();
    let recorded = pair.site_a.link_documents();
    assert_eq!(
        recorded.len(),
        1,
        "the sending gateway records its one link: {recorded:?}"
    );

    let Pair {
        site_a,
        site_b,
        a,
        b,
        alice,
        bob,
        b_listening_built,
    } = pair;
    a.shutdown_and_reap();
    let mut a = site_a.boot();
    ensure_alice(&mut a);
    assert_eq!(
        a.peer_info(ALICE)["peer_id"],
        alice["peer_id"],
        "the restarted member is the member the other side wired"
    );
    let mut pair = Pair {
        site_a,
        site_b,
        a,
        b,
        alice,
        bob,
        b_listening_built,
    };

    pair.assert_delivered_once("xgw-sender-restarted");
    pair.assert_bob_is_built();
    assert_eq!(
        pair.site_a.link_documents(),
        recorded,
        "the record is as it was written"
    );
    pair.shutdown();
}

/// The link is recorded and judged by what it is, not by how the caller
/// spelled it. The sending gateway's wire gives the peer's id in another
/// spelling the gateway accepts (upper-case here); the wake works, and
/// after the sending gateway starts again its recorded contact still wakes
/// the released member: the load finds the link the mob holds.
#[test]
fn a_peer_id_spelled_another_accepted_way_still_wakes_after_the_sending_gateway_starts_again() {
    let mut pair = Pair::start();
    let mut bob_spelled = pair.bob.clone();
    bob_spelled["peer_id"] = json!(
        pair.bob["peer_id"]
            .as_str()
            .expect("bob's peer id")
            .to_uppercase()
    );
    assert_ne!(
        bob_spelled["peer_id"], pair.bob["peer_id"],
        "the spelling differs"
    );
    wire_local(&mut pair.a, ALICE, &bob_spelled, true);
    wire_local(&mut pair.b, BOB, &pair.alice, true);
    pair.assert_delivered_once("xgw-spelled-built");
    pair.release_bob();

    let Pair {
        site_a,
        site_b,
        a,
        b,
        alice,
        bob,
        b_listening_built,
    } = pair;
    a.shutdown_and_reap();
    let mut a = site_a.boot();
    ensure_alice(&mut a);
    let mut pair = Pair {
        site_a,
        site_b,
        a,
        b,
        alice,
        bob,
        b_listening_built,
    };

    pair.assert_delivered_once("xgw-spelled-restarted");
    pair.assert_bob_is_built();
    assert_eq!(
        pair.site_a.link_documents().len(),
        1,
        "the link's document stands"
    );
    pair.shutdown();
}

/// A recorded link the mob does not hold is removed at the mob's load. The
/// stopped gateway's document is changed to name another peer id: a link of
/// this build's format that the mob does not hold. After the start the
/// document is gone, the mob was handed no contact, and a send to the
/// released member reads the earlier failure.
#[test]
fn a_recorded_link_the_mob_does_not_hold_is_removed_at_the_load() {
    let mut pair = Pair::start();
    pair.wire_both(true);
    pair.assert_delivered_once("xgw-ended-built");
    pair.release_bob();
    let recorded = pair.site_a.link_documents();
    assert_eq!(
        recorded.len(),
        1,
        "the sending gateway records its one link: {recorded:?}"
    );
    let (key, value) = recorded[0].clone();
    let mut link: Value = serde_json::from_str(&value).expect("the link document is JSON");
    let another_peer = "6f1c0c9e-5d0b-4a7e-9d1a-3b2f4c5d6e7f";
    assert_ne!(link["peer_id"], json!(another_peer));
    link["peer_id"] = json!(another_peer);
    let changed_value = link.to_string();

    let Pair {
        site_a,
        site_b,
        a,
        b,
        alice,
        bob,
        b_listening_built,
    } = pair;
    a.shutdown_and_reap();
    {
        let path = find_file(&site_a.state(), "meta_metadata.sqlite3")
            .expect("the gateway's metadata store file");
        let connection = rusqlite::Connection::open(&path).expect("open the stopped store");
        let changed = connection
            .execute(
                "UPDATE meta_metadata SET value = ?1 WHERE mob_id = '' AND key = ?2",
                [changed_value.as_str(), key.as_str()],
            )
            .expect("change the link document");
        assert_eq!(changed, 1, "the stopped gateway kept that link document");
    }
    let mut a = site_a.boot();
    ensure_alice(&mut a);
    let mut pair = Pair {
        site_a,
        site_b,
        a,
        b,
        alice,
        bob,
        b_listening_built,
    };

    pair.assert_not_delivered("xgw-ended-restarted");
    assert_eq!(
        pair.site_a.link_documents(),
        Vec::new(),
        "the document of a link the mob does not hold is removed at the load"
    );
    pair.shutdown();
}

/// What the sending gateway records, and what changes it. A wire without a
/// contact records nothing. The same wire with the contact records one link
/// document. Nothing a peer does changes it: the peer gateway's own wire
/// naming another contact for the sending member, and a message the peer
/// member sends that names another contact, leave the document byte for
/// byte, and the sending member's next send still wakes the released member
/// through the recorded contact. An unwire removes the document.
#[test]
fn the_sending_gateway_records_a_link_with_its_contact_and_only_its_own_wire_changes_it() {
    let mut pair = Pair::start();
    pair.wire_both(false);
    assert_eq!(
        pair.site_a.link_documents(),
        Vec::new(),
        "a wire without a contact records no link"
    );

    wire_local(&mut pair.a, ALICE, &pair.bob, true);
    let recorded = pair.site_a.link_documents();
    assert_eq!(recorded.len(), 1, "one link, one document: {recorded:?}");
    let (key, document) = &recorded[0];
    let comms_name = pair.bob["comms_name"].as_str().expect("bob's comms name");
    let contact_peer = pair.bob["wake_contact_peer_id"]
        .as_str()
        .expect("the contact's peer id");
    assert!(
        key.contains(MOB_A) && key.ends_with(comms_name),
        "the document is keyed by the mob, the member and the peer's name: {key}"
    );
    assert!(
        document.contains(contact_peer),
        "the document holds the contact: {document}"
    );

    // The peer gateway names another contact, on its own side, for its own
    // link to the sending member.
    let mut another = pair.alice.clone();
    another["wake_contact_address"] = json!("tcp://127.0.0.1:9");
    wire_local(&mut pair.b, BOB, &another, true);
    // The peer member sends a message that names another contact.
    let alice_peer = pair.alice["peer_id"].as_str().expect("alice's peer id");
    let claim = "xgw-claim-wake-contact-is-tcp-127-0-0-1-9";
    pair.b.result(
        "meta/send_message",
        json!({
            "member_id": BOB,
            "message": format!("SCRIPTED-SEND peer_id={alice_peer} body={claim}"),
        }),
    );
    let model_a = pair.site_a.model.clone();
    assert!(
        eventually(SETTLE, || model_a.deliveries(claim) > 0),
        "the sending member is handed the peer's message\n{}\n{}",
        pair.a.stderr_tail(),
        pair.b.stderr_tail()
    );
    assert_eq!(
        pair.site_a.link_documents(),
        recorded,
        "nothing a peer says changes the sending gateway's record"
    );

    pair.release_bob();
    pair.assert_delivered_once("xgw-record-released");
    pair.assert_bob_is_built();

    pair.a.result(
        "meta/cross_mob/unwire_local",
        json!({
            "local_member_id": ALICE,
            "remote_comms_name": pair.bob["comms_name"],
            "remote_peer_id": pair.bob["peer_id"],
            "remote_address": pair.bob["dialable_address"],
            "remote_pubkey_b64": pair.bob["pubkey_b64"],
        }),
    );
    assert_eq!(
        pair.site_a.link_documents(),
        Vec::new(),
        "the unwire removes the link's document"
    );
    pair.shutdown();
}

/// A link document the gateway cannot read fails closed for that link
/// alone. While the sending gateway is stopped its one link document is
/// replaced by text that is no link. The gateway starts and serves as
/// before; its mob is handed no contact for that link, so a send to the
/// released member reads the earlier failure and wakes nobody. The same
/// wire again, with the contact, writes the document anew and the next
/// send wakes the member.
#[test]
fn a_link_document_that_does_not_read_gives_that_link_no_contact_and_stops_nothing() {
    let mut pair = Pair::start();
    pair.wire_both(true);
    pair.assert_delivered_once("xgw-unread-built");
    pair.release_bob();

    let Pair {
        site_a,
        site_b,
        a,
        b,
        alice,
        bob,
        b_listening_built,
    } = pair;
    a.shutdown_and_reap();
    let unread = "this is no link document";
    {
        let path = find_file(&site_a.state(), "meta_metadata.sqlite3")
            .expect("the gateway's metadata store file");
        let connection = rusqlite::Connection::open(&path).expect("open the stopped store");
        let changed = connection
            .execute(
                "UPDATE meta_metadata SET value = ?1 \
                 WHERE mob_id = '' AND substr(key, 1, 34) = 'realm_document/cross_gateway_link/'",
                [unread],
            )
            .expect("replace the link document");
        assert_eq!(changed, 1, "the stopped gateway kept one link document");
    }
    let mut a = site_a.boot();
    ensure_alice(&mut a);
    let mut pair = Pair {
        site_a,
        site_b,
        a,
        b,
        alice,
        bob,
        b_listening_built,
    };

    pair.assert_not_delivered("xgw-unread-restarted");
    let kept = pair.site_a.link_documents();
    assert!(
        kept.len() == 1 && kept[0].1 == unread,
        "a document the gateway cannot read is left as it is: {kept:?}"
    );

    wire_local(&mut pair.a, ALICE, &pair.bob, true);
    pair.assert_delivered_once("xgw-unread-wired-again");
    pair.assert_bob_is_built();
    pair.shutdown();
}

/// A receiving gateway whose mob definition fixes the address of the mob's
/// own listener serves its wake contact at the same address after a
/// restart: the contact the sending gateway holds stays good, and a send to
/// the released member wakes it with no second wire.
#[test]
fn a_receiving_gateway_with_a_fixed_listener_address_keeps_its_contact_across_a_restart() {
    let supervisor = free_loopback_address();
    let mut pair = Pair::start_with(Some(supervisor.clone()), false);
    assert_eq!(
        pair.bob["wake_contact_address"],
        json!(format!("tcp://{supervisor}")),
        "the contact is served at the address the definition fixes: {}",
        pair.bob
    );
    pair.wire_both(true);
    pair.assert_delivered_once("xgw-fixed-built");

    let Pair {
        site_a,
        site_b,
        a,
        b,
        alice,
        bob,
        ..
    } = pair;
    b.shutdown_and_reap();
    let mut b = site_b.boot();
    build_bob(&mut b);
    let bob_again = b.peer_info(BOB);
    assert_eq!(
        bob_again, bob,
        "the restarted member and its mob's contact are what the other side holds"
    );
    let b_listening_built = b.listen_sockets();
    let mut pair = Pair {
        site_a,
        site_b,
        a,
        b,
        alice,
        bob,
        b_listening_built,
    };

    pair.release_bob();
    pair.assert_delivered_once("xgw-fixed-restarted");
    pair.assert_bob_is_built();
    pair.shutdown();
}

/// The receiving gateway starts again: its mob's contact is at another
/// address, and the contact the sending gateway holds answers nothing. A
/// send to the released member reads the earlier failure. The receiving
/// gateway's `peer_info` gives the new contact, the same wire again takes
/// it, and the next send wakes the member.
#[test]
fn after_the_receiving_gateway_starts_again_the_same_wire_takes_its_new_contact() {
    let mut pair = Pair::start();
    pair.wire_both(true);
    pair.assert_delivered_once("xgw-receiver-built");

    let Pair {
        site_a,
        site_b,
        a,
        b,
        alice,
        bob,
        ..
    } = pair;
    b.shutdown_and_reap();
    let mut b = site_b.boot();
    build_bob(&mut b);
    let bob_again = b.peer_info(BOB);
    for key in RELEASED_PEER_INFO_KEYS {
        assert_eq!(
            bob_again[key], bob[key],
            "the restarted member is the member the other side wired ({key})"
        );
    }
    assert!(gives_a_contact(&bob_again), "{bob_again}");
    let b_listening_built = b.listen_sockets();
    let mut pair = Pair {
        site_a,
        site_b,
        a,
        b,
        alice,
        bob: bob_again.clone(),
        b_listening_built,
    };

    pair.release_bob();
    let contact_moved = bob_again["wake_contact_address"] != bob["wake_contact_address"];
    println!(
        "the receiving gateway's contact moved with its restart: {contact_moved}; the send \
         before the second wire is read only when it did"
    );
    if contact_moved {
        // The contact the sending gateway holds is the one of the process
        // that ended.
        pair.assert_not_delivered("xgw-receiver-restarted");
    }
    wire_local(&mut pair.a, ALICE, &bob_again, true);
    pair.assert_delivered_once("xgw-receiver-wired-again");
    pair.assert_bob_is_built();
    pair.shutdown();
}

/// An unwire through the Console's door ends the gateway's record of the
/// link as an unwire through the RPC door does: both run one body. The
/// sending member is wired with the contact, unwired through the Console,
/// and wired again with what a caller of the release before sends (no
/// contact). The link document is gone at the unwire. After the gateway
/// starts again its mob is handed no contact: a send to the released member
/// reads the earlier failure and wakes nobody.
#[test]
fn an_unwire_through_the_console_ends_the_record_and_the_same_peer_wired_again_gets_no_contact() {
    let mut pair = Pair::start_with(None, true);
    pair.wire_both(true);
    pair.assert_delivered_once("xgw-console-built");
    assert_eq!(
        pair.site_a.link_documents().len(),
        1,
        "the sending gateway records its one link"
    );

    let unwired = pair.a.console_rpc(
        "meta/cross_mob/unwire_local",
        json!({
            "local_member_id": ALICE,
            "remote_comms_name": pair.bob["comms_name"],
            "remote_peer_id": pair.bob["peer_id"],
            "remote_address": pair.bob["dialable_address"],
            "remote_pubkey_b64": pair.bob["pubkey_b64"],
        }),
    );
    assert!(
        unwired.get("error").is_none() && unwired.get("result").is_some(),
        "the Console unwires the member: {unwired}\n{}",
        pair.a.stderr_tail()
    );
    assert_eq!(
        pair.site_a.link_documents(),
        Vec::new(),
        "the Console's unwire removes the link's document"
    );

    wire_local(&mut pair.a, ALICE, &pair.bob, false);
    pair.release_bob();

    let Pair {
        site_a,
        site_b,
        a,
        b,
        alice,
        bob,
        b_listening_built,
    } = pair;
    a.shutdown_and_reap();
    let mut a = site_a.boot();
    ensure_alice(&mut a);
    let mut pair = Pair {
        site_a,
        site_b,
        a,
        b,
        alice,
        bob,
        b_listening_built,
    };
    pair.assert_not_delivered("xgw-console-restarted");
    pair.shutdown();
}
