//! The WorkGraph attention ledger's opt-in, on the shipped stdio gateway.
//!
//! Each case is the `rpc_gateway --persistent` binary over a state directory
//! of its own, driven over real stdio as an SDK drives it, and started more
//! than once on the same files where the case says so. The model is a
//! loopback chat-completions server run by this test (a self-hosted server
//! that needs no key): every request is answered "ok" and recorded.
//!
//! The host's opt-in is one key of the host configuration the gateway starts
//! from, `[tools] workgraph_attention_ledger_enabled`, off unless set. The
//! store file is read as an operator reads it: read-only, after the gateway
//! has stopped.
//!
//! CASE C, the opted-out host. A gateway whose host configuration does not
//! name the key runs its start-time recovery pass like every launch with a
//! state directory. For a binding that exists when the launch starts, that
//! pass asks the one turn-start entry, the lifecycle machine answers that
//! the host has not opted in, and nothing is handed over and nothing is
//! written. The goal status read then gives ONE answer about that binding
//! and that pass: the pass, by its own id, is complete, and its decision for
//! the binding is `opted_out`; beside it the machine's answer to the host's
//! switch at the read (`opted_out`) and what the store holds (`no_ledger`).
//! A binding the pass never asked about reads `not_asked` under the pass's
//! id, which is not that decision. The WorkGraph store file holds exactly
//! the objects and the schema record a store opened by
//! `SqliteWorkGraphStore::open` holds, nothing of the ledger, after each
//! launch, and the model is asked only for the member's own turn.
//!
//! THE OPTED-IN HOST. The other rows start the gateway from a host
//! configuration that sets the key and names a directory for the ledger's
//! continuity witness (`[tools] workgraph_attention_continuity_witness_dir`),
//! outside the state directory. They pin what an operator sees across
//! launches of one state directory: a goal the host makes and a host's write
//! each start the member's turn in the same launch; a turn owed at an
//! ordinary stop starts once at the next launch and its end is recorded; a
//! turn whose request was outstanding at a kill is not run again and its
//! start ends incomplete; a write that lands behind an outstanding start,
//! after the host ends by a kill or by an ordinary stop, gets its one turn
//! when a person signed in to the Console made it and starts nothing when
//! the stdio host made it, which names nobody (four rows);
//! a claim that moved under a started turn is not resubmitted; a store that
//! held goals before the host opted in has them closed; a state directory
//! put back from a copy and a missing witness each start nothing until the
//! restore is declared (`meta_gateway storage-declare-restore`), after
//! which the records wait for their reconciliation; a host that names no
//! witness directory, or one the store refuses, does not start, makes no
//! ledger and revives no member.

#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

#[path = "support/gateway_bin.rs"]
mod gateway_bin;
#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const MOB_ID: &str = "attention-ledger-opt-in";
const MODEL: &str = "attention-ledger-opt-in-test";
/// The member the case's goal is bound to.
const IDENTITY: &str = "clerk";
/// A second member. A target takes one active attention binding, so the
/// goal a row makes only to wait out a launch's pass is bound to this one.
const EARLIER: &str = "scout";
const OPT_IN_KEY: &str = "workgraph_attention_ledger_enabled";
/// The log filter of every gateway launch of this file: the gateway's own
/// default with `RUST_LOG` unset, less the idle memory return's target, which
/// no launch here turns on (`warn,meerkat_meta=info,rpc_gateway=info`), and
/// the facade's surface module at INFO. The pre-dispatch check of an
/// attention turn lives there, and the line it writes when a started turn
/// passes it is INFO, which the default keeps out as a dependency's. An
/// ambient `RUST_LOG` does not reach the launches.
const GATEWAY_LOG_FILTER: &str = "warn,meerkat_meta=info,rpc_gateway=info,meerkat::surface=info";
/// What the pre-dispatch check writes when a turn that carries a started
/// attention turn passes it on its first dispatch. The check is the only
/// place that writes it: a gateway log that holds it shows that an executor
/// which makes the check ran that start.
const PASSED_THE_CHECK_LINE: &str =
    "a started attention turn passed the pre-dispatch check on its first dispatch";
const WITNESS_KEY: &str = "workgraph_attention_continuity_witness_dir";
/// What the newest message of a request that starts an attention turn
/// begins with.
const NOTICE: &str = "Continue from the WorkGraph attention projection.";
/// How long a row waits for a record to reach a value, or for the model to
/// be asked.
const SETTLE_TIMEOUT: Duration = Duration::from_mins(2);
/// How long a row watches before it says that nothing was started.
const QUIET_WINDOW: Duration = Duration::from_secs(5);

const INIT_TIMEOUT: Duration = Duration::from_mins(3);
const RPC_TIMEOUT: Duration = Duration::from_mins(2);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_mins(2);
/// How long a row waits for a launch's start-time pass to complete.
const PASS_TIMEOUT: Duration = Duration::from_mins(2);
const EXIT_TIMEOUT: Duration = Duration::from_mins(1);

fn mob_config() -> String {
    format!(
        r#"
[mob]
id = "{MOB_ID}"

[profiles.clerk]
model = "{MODEL}"
provider = "self_hosted"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.clerk.tools]
comms = true
workgraph = true

[profiles.scout]
model = "{MODEL}"
provider = "self_hosted"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.scout.tools]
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

/// The host configuration: the loopback model for the gateway's realms,
/// followed by `more`.
fn host_config_text(base_url: &str, more: &str) -> String {
    let mut config = format!(
        r#"
[self_hosted]
default_model = "{MODEL}"

[self_hosted.servers.loop]
base_url = "{base_url}"

[self_hosted.models."{MODEL}"]
server = "loop"
remote_model = "{MODEL}"
display_name = "Attention ledger opt-in test model"
family = "{MODEL}"
"#
    );
    config.push_str(more);
    config.push_str(&realm_binding("global"));
    config.push_str(&realm_binding(&format!("mob.{MOB_ID}")));
    config
}

// ---------------------------------------------------------------------------
// Loopback model
// ---------------------------------------------------------------------------

type ModelLog = Arc<Mutex<Vec<Value>>>;

/// The loopback model's state: the requests it saw, and whether it holds
/// its answers. While it holds, a request is recorded and not answered, so
/// the turn that asked stays outstanding until the row releases the model.
#[derive(Clone, Default)]
struct ModelState {
    log: ModelLog,
    held: Arc<AtomicBool>,
}

async fn chat_completions(
    axum::extract::State(state): axum::extract::State<ModelState>,
    axum::Json(request): axum::Json<Value>,
) -> impl axum::response::IntoResponse {
    state.log.lock().unwrap().push(request);
    while state.held.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let usage = json!({ "prompt_tokens": 1, "completion_tokens": 1 });
    let chunks = [
        json!({ "choices": [{ "delta": { "content": "ok" } }] }),
        json!({ "choices": [{ "finish_reason": "stop" }], "usage": usage }),
    ];
    let mut payload = String::new();
    for chunk in chunks {
        payload.push_str(&format!("data: {chunk}\n\n"));
    }
    payload.push_str("data: [DONE]\n\n");
    ([("content-type", "text/event-stream")], payload)
}

async fn models() -> impl axum::response::IntoResponse {
    axum::Json(json!({ "data": [] }))
}

fn start_model(state: ModelState) -> String {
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
    format!("http://{address}")
}

// ---------------------------------------------------------------------------
// The directories of one case, kept across its launches
// ---------------------------------------------------------------------------

/// What every launch of one case shares: the state directory, the directory
/// of the host configuration (and of the launches' private state root), the
/// loopback model and its log.
struct Site {
    state: tempfile::TempDir,
    config_dir: tempfile::TempDir,
    /// A directory for the continuity witness, outside the state directory.
    /// A launch uses it only when its host configuration names it.
    witness: tempfile::TempDir,
    base_url: String,
    log: ModelLog,
    held: Arc<AtomicBool>,
}

impl Site {
    fn new() -> Self {
        let model = ModelState::default();
        Self {
            state: tempfile::tempdir().expect("state dir"),
            config_dir: tempfile::tempdir().expect("config dir"),
            witness: tempfile::tempdir().expect("witness dir"),
            base_url: start_model(model.clone()),
            log: model.log,
            held: model.held,
        }
    }

    /// The `[tools]` table of an opted-in host: the key on, and the witness
    /// directory when `witness` names one.
    fn opted_in(&self, witness: Option<&Path>) -> String {
        let mut keys = format!("\n[tools]\n{OPT_IN_KEY} = true\n");
        if let Some(directory) = witness {
            keys.push_str(&format!("{WITNESS_KEY} = \"{}\"\n", directory.display()));
        }
        keys
    }

    /// How many requests the model has seen.
    fn requests(&self) -> usize {
        self.log.lock().unwrap().len()
    }

    /// How many of them start an attention turn.
    fn notice_requests(&self) -> usize {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|request| {
                request["messages"]
                    .as_array()
                    .and_then(|messages| messages.last())
                    .is_some_and(|message| message["content"].to_string().contains(NOTICE))
            })
            .count()
    }

    /// What each request the model saw, from the `from`-th on, ASKS: the
    /// text of its messages after the model's last answer in it (what came
    /// before is the conversation's past, already answered). A turn's
    /// notice carries the description of the item as it stood when the turn
    /// was started, so a request is told apart by the description of the
    /// write it was started for; a request that asks for two turns at once
    /// holds both descriptions here.
    fn turns_asked_since(&self, from: usize) -> Vec<String> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .skip(from)
            .map(|request| {
                let messages = request["messages"].as_array().cloned().unwrap_or_default();
                let answered = messages
                    .iter()
                    .rposition(|message| message["role"] == json!("assistant"))
                    .map_or(0, |last| last + 1);
                messages[answered..]
                    .iter()
                    .map(|message| message["content"].to_string())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect()
    }

    /// How many requests the model saw, from the `from`-th on, hold
    /// `needle` anywhere, the conversation's past included.
    fn requests_holding(&self, from: usize, needle: &str) -> usize {
        self.log
            .lock()
            .unwrap()
            .iter()
            .skip(from)
            .filter(|request| request.to_string().contains(needle))
            .count()
    }

    /// From now on the model records a request and does not answer it.
    fn hold_the_model(&self) {
        self.held.store(true, Ordering::SeqCst);
    }

    /// The model answers what it held and everything after.
    fn release_the_model(&self) {
        self.held.store(false, Ordering::SeqCst);
    }

    /// Wait until the model has seen `count` requests.
    fn wait_for_requests(&self, count: usize) {
        let start = Instant::now();
        while self.requests() < count {
            assert!(
                start.elapsed() < SETTLE_TIMEOUT,
                "the model saw {} request(s), waited for {count}",
                self.requests()
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// The file names in the witness directory, sorted.
    fn witness_files(&self) -> Vec<String> {
        let mut names = std::fs::read_dir(self.witness.path())
            .expect("read the witness directory")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    /// The witness files in the witness directory (not their locks), each
    /// with its bytes.
    fn witness_bytes(&self) -> Vec<(String, Vec<u8>)> {
        self.witness_files()
            .into_iter()
            .filter(|name| name.ends_with(".witness"))
            .map(|name| {
                let bytes = std::fs::read(self.witness.path().join(&name)).expect("read a witness");
                (name, bytes)
            })
            .collect()
    }

    /// A copy of the whole state directory, as a backup takes it with no
    /// gateway running.
    fn copy_of_the_state(&self) -> tempfile::TempDir {
        let copy = tempfile::tempdir().expect("copy dir");
        copy_dir(self.state.path(), copy.path());
        copy
    }

    /// Put the state directory back from `copy`: everything in it is
    /// removed and the copy's files take its place. The witness directory
    /// is left as it is.
    fn put_the_state_back(&self, copy: &tempfile::TempDir) {
        for entry in std::fs::read_dir(self.state.path()).expect("read the state dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                std::fs::remove_dir_all(&path).expect("remove a directory of the state");
            } else {
                std::fs::remove_file(&path).expect("remove a file of the state");
            }
        }
        copy_dir(copy.path(), self.state.path());
    }

    /// Run `meta_gateway storage-declare-restore` on the state directory,
    /// with `--json`: its exit code and its report.
    fn declare_restore(&self, witness: Option<&Path>, apply: bool) -> (i32, Value) {
        let mut command = gateway_bin::command("meta_gateway", env!("CARGO_BIN_EXE_meta_gateway"));
        command
            .arg("storage-declare-restore")
            .arg("--state-dir")
            .arg(self.state.path())
            .arg("--json")
            .env_remove("RUST_LOG")
            .env("XDG_STATE_HOME", self.config_dir.path().join("xdg-state"));
        if let Some(directory) = witness {
            command.arg("--witness-dir").arg(directory);
        }
        if apply {
            command.arg("--apply");
        }
        let output = command
            .output()
            .expect("run meta_gateway storage-declare-restore");
        let report = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "the verb's report is JSON ({error}): {}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().expect("the verb exits"), report)
    }

    /// The gateway's WorkGraph store file.
    fn workgraph_store(&self) -> PathBuf {
        meerkat_meta::MetaStorageLayout::with_injected_roots(self.state.path().to_path_buf(), None)
            .state_dir()
            .join(meerkat_meta::workgraph_wiring::WORKGRAPH_STORE_FILE)
    }

    /// Write the host configuration of the next launch: the loopback model
    /// followed by `more`.
    fn write_host_config(&self, more: &str) -> PathBuf {
        let path = self.config_dir.path().join("config.toml");
        std::fs::write(&path, host_config_text(&self.base_url, more)).expect("write host config");
        path
    }
}

/// Copy the directory `from` into the existing directory `to`, whole.
fn copy_dir(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).expect("read a directory to copy") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            std::fs::create_dir(&target).expect("create a copied directory");
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy a file");
        }
    }
}

/// Every object of a store file and every row of its schema record, read
/// read-only.
fn file_schema(path: &Path) -> (Vec<String>, Vec<String>) {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open the store file read-only");
    let rows = |sql: &str| -> Vec<String> {
        let mut statement = conn.prepare(sql).expect("prepare");
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("rows")
    };
    (
        rows(
            "SELECT type || ' ' || name || ' ' || COALESCE(sql, '') FROM sqlite_master \
             ORDER BY type, name",
        ),
        rows("SELECT domain || ' ' || version FROM meerkat_schema ORDER BY domain"),
    )
}

/// The objects of a store file that belong to the attention weighing
/// ledger, by name.
fn ledger_objects(path: &Path) -> Vec<String> {
    file_schema(path)
        .0
        .into_iter()
        .filter(|object| object.contains("workgraph_attention_weighing"))
        .collect()
}

/// The first `limit` characters of `text`.
fn clip(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// The scalar members of `value` whose name says something of a state, a
/// reason, an attempt or an end, as `path=value`, at most sixty of them.
fn scalar_facts(value: &Value, path: &str, out: &mut Vec<String>) {
    match value {
        Value::Object(members) => {
            for (name, inner) in members {
                let inner_path = if path.is_empty() {
                    name.clone()
                } else {
                    format!("{path}.{name}")
                };
                scalar_facts(inner, &inner_path, out);
            }
        }
        Value::Array(items) => {
            for (index, inner) in items.iter().enumerate().take(4) {
                scalar_facts(inner, &format!("{path}[{index}]"), out);
            }
        }
        Value::Null => {}
        scalar => {
            let name = path.rsplit('.').next().unwrap_or(path).to_ascii_lowercase();
            let telling = [
                "phase", "state", "status", "reason", "attempt", "terminal", "outcome", "run_id",
                "kind", "abandon",
            ];
            if out.len() < 60 && telling.iter().any(|word| name.contains(word)) {
                out.push(format!("{path}={}", clip(&scalar.to_string(), 90)));
            }
        }
    }
}

/// Every SQLite file under `dir`, by walking it.
fn sqlite_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            sqlite_files(&path, out);
        } else if path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension == "sqlite" || extension == "sqlite3")
        {
            out.push(path);
        }
    }
}

/// What the runtime store's file under `state` holds for each runtime and
/// each of its inputs: the telling scalar members of the stored state. A
/// direct, read-only read of the file beside the running gateway; a file
/// or a row that cannot be read is said so.
fn runtime_store_facts(state: &Path) -> Vec<String> {
    let mut files = Vec::new();
    sqlite_files(state, &mut files);
    let mut facts = Vec::new();
    for file in files {
        let Ok(conn) = rusqlite::Connection::open_with_flags(
            &file,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        ) else {
            continue;
        };
        for (table, key, column) in [
            ("runtime_states", "runtime_id", "runtime_state_json"),
            (
                "runtime_input_states",
                "runtime_id || ' input ' || input_id",
                "state_json",
            ),
        ] {
            let sql = format!("SELECT {key}, CAST({column} AS BLOB) FROM {table}");
            let Ok(mut statement) = conn.prepare(&sql) else {
                continue;
            };
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
            });
            let rows = match rows {
                Ok(rows) => rows,
                Err(error) => {
                    facts.push(format!("{table}: not read: {error}"));
                    continue;
                }
            };
            for row in rows {
                match row {
                    Ok((key, bytes)) => {
                        let mut telling = Vec::new();
                        match serde_json::from_slice::<Value>(&bytes) {
                            Ok(stored) => scalar_facts(&stored, "", &mut telling),
                            Err(error) => telling.push(format!("not JSON: {error}")),
                        }
                        facts.push(format!("{table} {key}: {}", telling.join(", ")));
                    }
                    Err(error) => facts.push(format!("{table}: a row was not read: {error}")),
                }
            }
        }
    }
    if facts.is_empty() {
        facts.push("no runtime store rows were found under the state directory".to_string());
    }
    facts
}

/// One goal status read of a binding: the binding the answer names, and
/// its four attention members.
struct AttentionRead {
    binding_id: Value,
    start_pass: Value,
    turn_starts: Value,
    weighing: Value,
    continuity: Value,
}

impl AttentionRead {
    /// The decision of the launch's pass for the binding, by kind.
    fn decision(&self) -> &str {
        self.start_pass["decision"]["kind"]
            .as_str()
            .unwrap_or_else(|| panic!("a complete pass names a decision: {}", self.start_pass))
    }
}

// ---------------------------------------------------------------------------
// Child gateway process
// ---------------------------------------------------------------------------

struct Gateway {
    label: String,
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    stderr: Arc<Mutex<Vec<String>>>,
    next_id: u64,
    /// Where the launch serves the Console, when it was launched with a
    /// [`Door`].
    http_base_url: Option<String>,
}

/// The address the Console's operator signs in with: the access
/// configuration's one admin.
const OPERATOR: &str = "operator@example.test";
/// A person who can sign in and whom the access configuration gives only
/// the view of agents.
const BYSTANDER: &str = "bystander@example.test";
/// The issuer and the audience the gateway's JWT sign-in expects.
const ISSUER: &str = "http://127.0.0.1/meta-gateway";
const AUDIENCE: &str = "persistent-gateway";

/// A Console door of a row's own: what a launch is given to serve the
/// Console over HTTP on a loopback port under JWT sign-in, with access
/// control on. The signing secret is made here from the system's random
/// source, is kept in memory and is never printed; it reaches the gateway
/// in its `meta/init` request, over the pipe.
struct Door {
    secret: String,
    access: PathBuf,
}

impl Door {
    fn new(site: &Site) -> Self {
        use base64::Engine as _;
        use ring::rand::SecureRandom as _;
        let mut bytes = [0_u8; 48];
        ring::rand::SystemRandom::new()
            .fill(&mut bytes)
            .expect("random bytes for the signing secret");
        let access = site.config_dir.path().join("access.toml");
        std::fs::write(
            &access,
            format!(
                "enabled = true\nadmins = [\"{OPERATOR}\"]\n\n[[rules]]\nid = \"everyone-views\"\n\
                 actions = [\"agent.view\"]\n"
            ),
        )
        .expect("write the access configuration");
        Self {
            secret: base64::engine::general_purpose::STANDARD.encode(bytes),
            access,
        }
    }

    /// A sign-in token of the person at `address`, good for an hour.
    fn token(&self, address: &str) -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_secs();
        jsonwebtoken::encode(
            &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
            &json!({
                "iss": ISSUER,
                "aud": AUDIENCE,
                "sub": address,
                "email": address,
                "exp": now + 3600,
            }),
            &jsonwebtoken::EncodingKey::from_secret(self.secret.as_bytes()),
        )
        .expect("sign the Console token")
    }
}

impl Gateway {
    /// One launch of the stdio gateway over the site's state directory,
    /// started from the host configuration at `host_config`, with two
    /// members, `clerk` and `scout`, whose profiles switch on comms and the
    /// WorkGraph tools. The answer to its `meta/init` is returned as it
    /// came: a launch may be refused.
    fn launch(label: &str, site: &Site, host_config: &Path) -> (Self, Value) {
        Self::launch_with(label, site, host_config, None)
    }

    /// [`Self::launch`]; with `door` the launch also serves the Console
    /// over HTTP on a loopback port of its own, under the door's sign-in
    /// and access configuration.
    fn launch_with(
        label: &str,
        site: &Site,
        host_config: &Path,
        door: Option<&Door>,
    ) -> (Self, Value) {
        let mut command = gateway_bin::command("rpc_gateway", env!("CARGO_BIN_EXE_rpc_gateway"));
        command
            .arg("--persistent")
            .current_dir(site.config_dir.path())
            .env("RUST_LOG", GATEWAY_LOG_FILTER)
            // A state root of the case's own: the default one is shared by
            // every gateway process of the user.
            .env("XDG_STATE_HOME", site.config_dir.path().join("xdg-state"))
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
                if sink.len() < 4_000 {
                    sink.push(line);
                }
            }
        });
        let mut gateway = Self {
            label: label.to_string(),
            child,
            stdin: Some(stdin),
            lines: rx,
            stderr,
            next_id: 0,
            http_base_url: None,
        };
        let mut runtime_options = json!({
            "meerkat_config_path": host_config,
            "identity_bootstrap_mode": { "mode": "eager_materialize" }
        });
        if let Some(door) = door {
            runtime_options["http_listen"] = json!("127.0.0.1:0");
            runtime_options["auth_config"] = json!({
                "provider": "jwt",
                "shared_secret": door.secret,
                "email_allowlist": [OPERATOR, BYSTANDER]
            });
            runtime_options["access_config_path"] = json!(door.access);
        }
        let response = gateway.request(
            "meta/init",
            json!({
                "persistent_state": site.state.path(),
                "mob_config": mob_config(),
                "has_roster_provider": true,
                "runtime_options": runtime_options
            }),
            INIT_TIMEOUT,
        );
        gateway.http_base_url = response["result"]["http_base_url"]
            .as_str()
            .map(|url| url.trim_end_matches('/').to_string());
        (gateway, response)
    }

    /// [`Self::launch`], for a launch that starts.
    fn boot(label: &str, site: &Site, host_config: &Path) -> Self {
        Self::boot_with(label, site, host_config, None)
    }

    /// [`Self::launch_with`], for a launch that starts.
    fn boot_with(label: &str, site: &Site, host_config: &Path, door: Option<&Door>) -> Self {
        let (gateway, response) = Self::launch_with(label, site, host_config, door);
        assert!(
            response.get("error").is_none(),
            "[{label}] init failed: {response}\n{}",
            gateway.stderr_tail()
        );
        assert!(
            door.is_none() || gateway.http_base_url.is_some(),
            "[{label}] a launch that was given a door serves the Console: {response}"
        );
        gateway
    }

    /// One Console JSON-RPC request through the Console's own request door
    /// (`/console/rpc`), as the person at `signed_in` (with no token when
    /// it is `None`): the HTTP status and the response body.
    fn console_rpc(
        &self,
        door: &Door,
        signed_in: Option<&str>,
        method: &str,
        params: Value,
    ) -> (u16, Value) {
        let base = self
            .http_base_url
            .as_deref()
            .unwrap_or_else(|| panic!("[{}] the launch serves no Console", self.label));
        let mut request = reqwest::blocking::Client::builder()
            .timeout(RPC_TIMEOUT)
            .build()
            .expect("HTTP client")
            .post(format!("{base}/console/rpc"))
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }));
        if let Some(address) = signed_in {
            request = request.bearer_auth(door.token(address));
        }
        let response = request.send().unwrap_or_else(|error| {
            panic!(
                "[{}] the Console did not answer {method}: {error}\n{}",
                self.label,
                self.stderr_tail()
            )
        });
        let status = response.status().as_u16();
        (status, response.json().unwrap_or(Value::Null))
    }

    /// The operator's revision of the item through the Console door: its
    /// description is written. The write is accepted, or the row fails.
    fn console_revise(&mut self, door: &Door, item_id: &Value, description: &str) -> Value {
        let item = self.call("meta/workgraph/get", json!({ "id": item_id }));
        let (status, answer) = self.console_rpc(
            door,
            Some(OPERATOR),
            "meta/workgraph/update",
            json!({
                "id": item_id,
                "expected_revision": item["item"]["revision"],
                "description": description
            }),
        );
        assert!(
            answer.get("error").is_none() && answer["result"]["item"].is_object(),
            "[{}] the operator's write through the Console door was not accepted: \
             HTTP {status} {answer}\n{}",
            self.label,
            self.stderr_tail()
        );
        answer["result"]["item"].clone()
    }

    /// Whether a line the gateway wrote to its log holds `needle` (of the
    /// first 4000 lines, which is what this harness keeps).
    fn stderr_holds(&self, needle: &str) -> bool {
        self.stderr
            .lock()
            .map(|sink| sink.iter().any(|line| line.contains(needle)))
            .unwrap_or(false)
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

    fn request(&mut self, method: &str, params: Value, deadline: Duration) -> Value {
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
                let member = |identity: &str| {
                    json!({
                        "identity": identity,
                        "profile": identity,
                        "addressability": "addressable",
                        "display_name": null,
                        "labels": {},
                        "context": null,
                        "additional_instructions": []
                    })
                };
                self.send(&json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": [member(IDENTITY), member(EARLIER)]
                }));
            }
            other if other.starts_with("callback/") => panic!(
                "[{}] unexpected host callback {other}: this harness provides only a roster",
                self.label
            ),
            _ => {}
        }
    }

    /// One turn of the member on `content`, to its end.
    fn member_turn(&mut self, content: &str) {
        let sent = self.call(
            "meta/send",
            json!({ "identity": IDENTITY, "content": content, "track_turn": true }),
        );
        let ticket = sent["turn"]["ticket"]
            .as_str()
            .unwrap_or_else(|| panic!("[{}] the send tracks its turn: {sent}", self.label))
            .to_string();
        let waited = self.call(
            "meta/wait_for_turn",
            json!({ "identity": IDENTITY, "ticket": ticket, "timeout_ms": 90_000 }),
        );
        assert_eq!(
            waited["state"],
            "completed",
            "[{}] the member's turn ends: {waited}\n{}",
            self.label,
            self.stderr_tail()
        );
    }

    /// A goal whose attention binding targets the member `identity`,
    /// claimed for that member: the goal's item after the claim and the
    /// binding's id.
    fn claimed_goal(&mut self, identity: &str, title: &str) -> (Value, String) {
        let goal = self.call(
            "meta/workgraph/goal/create",
            json!({ "title": title, "target": { "kind": "identity", "identity": identity } }),
        );
        assert_eq!(
            goal["attention"]["status"]["state"],
            json!("active"),
            "[{}] the goal's binding is active: {goal}",
            self.label
        );
        let binding_id = goal["attention"]["binding_id"]
            .as_str()
            .unwrap_or_else(|| panic!("[{}] the goal has a binding: {goal}", self.label))
            .to_string();
        let owner_key = goal["attention"]["target"]["owner_key"].clone();
        let claimed = self.call(
            "meta/workgraph/claim",
            json!({
                "id": goal["item"]["id"],
                "expected_revision": goal["item"]["revision"],
                "owner": { "key": owner_key },
            }),
        );
        assert_eq!(
            claimed["item"]["claim"]["owner"]["key"], goal["attention"]["target"]["owner_key"],
            "[{}] the item is claimed for the binding's target: {claimed}",
            self.label
        );
        (claimed["item"].clone(), binding_id)
    }

    /// What the goal status read answers about the binding's attention
    /// turns, three members of one answer: where the host's newest
    /// start-time pass stands for the binding and what it decided
    /// (`attention_start_pass`), the machine's answer to the host's switch at
    /// the read (`attention_turn_starts`) and what the ledger holds
    /// (`attention_weighing`), each whole.
    fn attention_read(&mut self, binding_id: &str) -> AttentionRead {
        let status = self.call(
            "meta/workgraph/goal/status",
            json!({ "binding_id": binding_id }),
        );
        for member in [
            "attention_start_pass",
            "attention_turn_starts",
            "attention_weighing",
            "attention_continuity",
        ] {
            assert!(
                status.get(member).is_some(),
                "[{}] the goal status read answers `{member}`: {status}",
                self.label
            );
        }
        AttentionRead {
            binding_id: status["attention"]["binding_id"].clone(),
            start_pass: status["attention_start_pass"].clone(),
            turn_starts: status["attention_turn_starts"].clone(),
            weighing: status["attention_weighing"].clone(),
            continuity: status["attention_continuity"].clone(),
        }
    }

    /// The lines of the gateway's log (of the first 4000, which is what this
    /// harness keeps) that hold one of `needles`.
    fn stderr_lines_holding(&self, needles: &[&str]) -> Vec<String> {
        self.stderr.lock().map_or_else(
            |_| Vec::new(),
            |sink| {
                sink.iter()
                    .filter(|line| needles.iter().any(|needle| line.contains(needle)))
                    .cloned()
                    .collect()
            },
        )
    }

    /// Prints, and asserts nothing of, what is known of the first member's
    /// run and inputs `when`: the gateway's own member reads as they answer
    /// (an error is printed as it came), the lines of its log about a
    /// continued, refused or abandoned run, and what the runtime store's
    /// file holds for each input.
    fn print_run_facts(&mut self, site: &Site, scene: &str, when: &str) {
        for method in [
            "meta/member_status",
            "meta/member_health",
            "meta/get_member",
        ] {
            let answer = self.request(method, json!({ "member_id": IDENTITY }), RPC_TIMEOUT);
            let shown = answer.get("result").unwrap_or(&answer);
            println!(
                "{scene} [{when}] {method} = {}",
                clip(&shown.to_string(), 1_600)
            );
        }
        let log = self.stderr_lines_holding(&[
            "attention turn",
            "not on a first dispatch",
            "resum",
            "abandon",
            "stage attempt",
            "ended incomplete",
            "run's end",
            "defer",
        ]);
        println!(
            "{scene} [{when}] gateway log lines about the run = {}",
            log.len()
        );
        for line in log.iter().take(40) {
            println!("{scene} [{when}] gateway log: {}", clip(line, 420));
        }
        for fact in runtime_store_facts(site.state.path()) {
            println!("{scene} [{when}] runtime store file: {fact}");
        }
    }

    /// How this launch's start left the attention ledger, as
    /// `meta/capabilities` reports it (`workgraph_attention_ledger_start`).
    fn ledger_start(&mut self) -> Value {
        self.call("meta/capabilities", json!({}))["workgraph_attention_ledger_start"].clone()
    }

    /// The read of the binding once `settled` holds for it; `what` says
    /// what the row waits for.
    fn attention_read_until(
        &mut self,
        binding_id: &str,
        what: &str,
        settled: impl Fn(&AttentionRead) -> bool,
    ) -> AttentionRead {
        let start = Instant::now();
        loop {
            let read = self.attention_read(binding_id);
            if settled(&read) {
                return read;
            }
            assert!(
                start.elapsed() < SETTLE_TIMEOUT,
                "[{}] waited {SETTLE_TIMEOUT:?} for {what}: {} {}\n{}",
                self.label,
                read.weighing,
                read.continuity,
                self.stderr_tail()
            );
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// Whether `settled` comes to hold for the binding's read within
    /// `limit`: a wait that does not fail the row, for a row that prints
    /// every reading before its first assertion.
    fn attention_settles_within(
        &mut self,
        binding_id: &str,
        limit: Duration,
        settled: impl Fn(&AttentionRead) -> bool,
    ) -> bool {
        let start = Instant::now();
        loop {
            if settled(&self.attention_read(binding_id)) {
                return true;
            }
            if start.elapsed() >= limit {
                return false;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// The fixture of an opted-in row: a goal the host makes for the first
    /// member, and its claim for that member with a stated lease. Each owes
    /// the member a turn, which starts at once: the helper waits for both
    /// to end (two starts, two ends, two requests from the notice) and
    /// returns the claimed item and the binding.
    fn settled_goal(&mut self, site: &Site, title: &str) -> (Value, String) {
        let goal = self.call(
            "meta/workgraph/goal/create",
            json!({ "title": title, "target": { "kind": "identity", "identity": IDENTITY } }),
        );
        let binding_id = goal["attention"]["binding_id"]
            .as_str()
            .unwrap_or_else(|| panic!("[{}] the goal has a binding: {goal}", self.label))
            .to_string();
        self.attention_read_until(&binding_id, "the creation's turn end", |read| {
            read.weighing["record"] == json!("weighed") && read.weighing["starts"] == json!(1)
        });
        let claimed = self.call(
            "meta/workgraph/claim",
            json!({
                "id": goal["item"]["id"],
                "expected_revision": goal["item"]["revision"],
                "owner": { "key": goal["attention"]["target"]["owner_key"] },
                "lease_seconds": 3600,
            }),
        );
        let settled = self.attention_read_until(&binding_id, "the claim's turn end", |read| {
            read.weighing["record"] == json!("weighed")
                && read.weighing["starts"] == json!(2)
                && read.weighing["item_revision"] == claimed["item"]["revision"]
        });
        assert_eq!(
            settled.weighing["verdict"],
            json!("up_to_date"),
            "[{}] {}",
            self.label,
            settled.weighing
        );
        assert_eq!(
            site.notice_requests(),
            2,
            "[{}] one turn for the creation and one for the claim",
            self.label
        );
        (claimed["item"].clone(), binding_id)
    }

    /// The model holds from now on; one host revision of the item; the turn
    /// it owes is started (the binding's count of starts is `starts`) and
    /// its request waits at the model. Returns the revised item.
    fn held_write(&mut self, site: &Site, item_id: &Value, binding_id: &str, starts: u64) -> Value {
        self.held_write_of(
            site,
            item_id,
            binding_id,
            starts,
            "the write whose turn is held",
        )
    }

    /// [`Self::held_write`], the write giving the item `description`.
    fn held_write_of(
        &mut self,
        site: &Site,
        item_id: &Value,
        binding_id: &str,
        starts: u64,
        description: &str,
    ) -> Value {
        let before = site.requests();
        site.hold_the_model();
        let written = self.revise(item_id, description);
        self.attention_read_until(binding_id, "the write's turn start", |read| {
            read.weighing["record"] == json!("started")
                && read.weighing["starts"] == json!(starts)
                && read.weighing["item_revision"] == written["revision"]
        });
        site.wait_for_requests(before + 1);
        written
    }

    /// A host's revision of the item: its description is written.
    fn revise(&mut self, item_id: &Value, description: &str) -> Value {
        let item = self.call("meta/workgraph/get", json!({ "id": item_id }));
        let revised = self.call(
            "meta/workgraph/update",
            json!({
                "id": item_id,
                "expected_revision": item["item"]["revision"],
                "description": description
            }),
        );
        revised["item"].clone()
    }

    /// The process is killed: no shutdown is asked, nothing is flushed.
    fn kill(mut self) {
        self.child.kill().expect("kill the gateway process");
        self.child.wait().expect("reap the killed gateway process");
    }

    /// The read of the binding once this launch's start-time pass is
    /// complete. The pass runs in a task of its own after the launch
    /// answered its init, so the read is asked until it says so; a pass that
    /// is still running reads `in_progress` and names no decision.
    fn attention_read_after_the_pass(&mut self, binding_id: &str) -> AttentionRead {
        let start = Instant::now();
        loop {
            let read = self.attention_read(binding_id);
            match read.start_pass["pass"].as_str() {
                Some("complete") => return read,
                Some("in_progress" | "not_run") => {
                    assert!(
                        read.start_pass.get("decision").is_none(),
                        "[{}] a pass that is not complete names no decision: {}",
                        self.label,
                        read.start_pass
                    );
                }
                _ => panic!(
                    "[{}] the gateway reports no start-time pass: {}\n{}",
                    self.label,
                    read.start_pass,
                    self.stderr_tail()
                ),
            }
            assert!(
                start.elapsed() < PASS_TIMEOUT,
                "[{}] the start-time pass did not complete within {PASS_TIMEOUT:?}: {}\n{}",
                self.label,
                read.start_pass,
                self.stderr_tail()
            );
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// The binding's read once the witness has settled: the read is asked
    /// again while its continuity says that an announcement of the witness
    /// is outstanding at the ledger's own epoch. That is the moment between
    /// an act's announcement and its count on a healthy host: the witness
    /// then names nothing, and the reading means "not settled yet". The
    /// wait is on the read's own answer and is bounded: when the bound ends
    /// it fails with the last reading, so a witness that stays unsettled
    /// after the act returned fails the row. The first reading that says
    /// anything else is returned as it is for the caller to judge; the same
    /// verdict at another epoch than the ledger's is such a reading and is
    /// never waited out.
    fn attention_read_once_the_witness_settled(&mut self, binding_id: &str) -> AttentionRead {
        let start = Instant::now();
        loop {
            let read = self.attention_read(binding_id);
            let continuity = &read.continuity;
            let not_settled_yet = continuity["verdict"] == json!("announcement_outstanding")
                && continuity["witness"]["epoch"] == continuity["ledger_epoch"];
            if !not_settled_yet {
                return read;
            }
            assert!(
                start.elapsed() < SETTLE_TIMEOUT,
                "[{}] the witness did not settle within {SETTLE_TIMEOUT:?}: {continuity}\n{}",
                self.label,
                self.stderr_tail()
            );
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// The read of the binding once this launch's start-time pass is
    /// complete and the witness has settled what the launch did since: the
    /// pass's answer of the first, the rest of the second.
    fn attention_read_after_the_pass_once_settled(&mut self, binding_id: &str) -> AttentionRead {
        let after_the_pass = self.attention_read_after_the_pass(binding_id);
        let settled = self.attention_read_once_the_witness_settled(binding_id);
        AttentionRead {
            start_pass: after_the_pass.start_pass,
            ..settled
        }
    }

    fn wait_for_exit(&mut self, deadline: Duration) -> ExitStatus {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().expect("poll gateway exit") {
                return status;
            }
            if start.elapsed() >= deadline {
                let tail = self.stderr_tail();
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!(
                    "[{}] gateway did not exit within {deadline:?}\n{tail}",
                    self.label
                );
            }
            // Keep the stdout pipe drained while the gateway shuts down.
            while self.lines.try_recv().is_ok() {}
            thread::sleep(Duration::from_millis(25));
        }
    }

    /// An ordinary stop: the gateway is asked to shut down, completes it,
    /// and exits with success.
    fn stop(mut self) {
        let response = self.request("meta/shutdown", json!({}), SHUTDOWN_TIMEOUT);
        gateway_shutdown::assert_persistent_shutdown_completed(
            &response,
            &format!("[{}] shutdown\n{}", self.label, self.stderr_tail()),
        );
        drop(self.stdin.take());
        let status = self.wait_for_exit(EXIT_TIMEOUT);
        assert!(
            status.success(),
            "[{}] gateway exited with {status}\n{}",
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

/// What `SqliteWorkGraphStore::open` leaves in a new file, by this build:
/// the store file of a host that never heard of the ledger.
fn plain_store_schema() -> (Vec<String>, Vec<String>) {
    let dir = tempfile::tempdir().expect("plain store dir");
    let path = dir.path().join("workgraph.sqlite3");
    meerkat::SqliteWorkGraphStore::open(&path).expect("open a plain store");
    file_schema(&path)
}

/// CASE C. The stock stdio gateway, started from a host configuration that
/// does not name the key, on a state directory that holds a claimed item
/// with an active attention binding from an earlier launch. The launch's
/// start-time pass asks about that binding and the machine answers that the
/// host has not opted in. The read names the binding, the pass by its own
/// id, that the pass is complete, and the pass's decision for the binding:
/// `opted_out`. It is not an empty answer: the same read on the launch that
/// created the binding, whose pass had ended before the binding existed,
/// says `not_asked` under that launch's pass id. Nothing is handed over (the
/// model is asked only for the member's own turn) and the store file is a
/// plain store's, with no object of the ledger, after each launch.
#[test]
fn an_opted_out_gateways_start_pass_decides_opted_out_for_the_binding_it_asked_about() {
    let site = Site::new();
    let plain = plain_store_schema();
    assert!(
        plain
            .0
            .iter()
            .all(|object| !object.contains("workgraph_attention_weighing")),
        "a plain store holds nothing of the ledger: {:?}",
        plain.0
    );
    let store = site.workgraph_store();

    // First launch, the key absent: it makes the fixture. Its pass ran at
    // its start, when the store held no binding. An earlier goal is read
    // until that pass is complete, so the case's goal is certainly created
    // after it.
    let host_config = site.write_host_config("");
    let mut gateway = Gateway::boot("first", &site, &host_config);
    let (_, earlier_binding_id) =
        gateway.claimed_goal(EARLIER, "made while the first pass may still run");
    let earlier = gateway.attention_read_after_the_pass(&earlier_binding_id);
    let first_pass_id = earlier.start_pass["pass_id"].clone();
    assert!(first_pass_id.is_string(), "{}", earlier.start_pass);
    let (item, binding_id) = gateway.claimed_goal(IDENTITY, "the opted-out host keeps this");
    assert_eq!(item["status"], json!("in_progress"), "{item}");
    gateway.member_turn("are you there?");
    let requests_after_the_turn = site.log.lock().unwrap().len();
    assert!(
        requests_after_the_turn >= 1,
        "the member's turn asked the model"
    );
    let first = gateway.attention_read_after_the_pass(&binding_id);
    println!(
        "CASE C [launch 1, key absent] binding {} attention_start_pass = {}",
        first.binding_id, first.start_pass
    );
    assert_eq!(first.binding_id, json!(binding_id));
    assert_eq!(
        first.start_pass["pass_id"], first_pass_id,
        "the first launch ran one pass"
    );
    assert_eq!(
        first.start_pass["decision"],
        json!({ "kind": "not_asked" }),
        "the first launch's pass ended before the binding existed: it did not ask"
    );
    gateway.stop();
    assert_eq!(file_schema(&store), plain);

    // Second launch on the same files, the key absent: THE CASE. The
    // binding exists when the launch starts, so its pass asks about it.
    let mut gateway = Gateway::boot("second", &site, &host_config);
    let read = gateway.attention_read_after_the_pass(&binding_id);
    println!(
        "CASE C [launch 2, key absent] meta/workgraph/goal/status binding {}",
        read.binding_id
    );
    println!(
        "CASE C [launch 2, key absent]   attention_start_pass = {}",
        read.start_pass
    );
    println!(
        "CASE C [launch 2, key absent]   attention_turn_starts = {}, attention_weighing = {}",
        read.turn_starts, read.weighing
    );
    assert_eq!(
        read.binding_id,
        json!(binding_id),
        "the answer is about the binding that was asked for"
    );
    assert_eq!(read.start_pass["pass"], json!("complete"));
    assert_eq!(
        read.start_pass["decision"],
        json!({ "kind": "opted_out" }),
        "the pass asked about the binding and the machine answered opted out"
    );
    let pass_id = read.start_pass["pass_id"].clone();
    assert!(pass_id.is_string(), "{}", read.start_pass);
    assert_ne!(
        pass_id, first_pass_id,
        "the decision is this launch's pass's, not an earlier pass's"
    );
    for member in ["started_at", "ended_at"] {
        assert!(
            read.start_pass.get(member).is_some(),
            "a complete pass says when it began and ended: {}",
            read.start_pass
        );
    }
    assert_eq!(
        read.turn_starts,
        json!("opted_out"),
        "the machine's answer to the host's switch at the read"
    );
    assert_eq!(
        read.weighing,
        json!({ "ledger": "no_ledger" }),
        "the store has no ledger"
    );
    // The same read again names the same pass and the same decision.
    let again = gateway.attention_read(&binding_id);
    assert_eq!(again.start_pass, read.start_pass);
    let listed = gateway.call("meta/workgraph/attention/list", json!({}));
    assert!(
        listed.to_string().contains(&binding_id),
        "the binding is listed as before: {listed}"
    );
    gateway.stop();

    let requests = site.log.lock().unwrap().len();
    println!(
        "CASE C [after launch 2] model requests = {requests} (after the member's own turn in \
         launch 1: {requests_after_the_turn}), ledger objects in {} = {:?}",
        store.file_name().unwrap().to_string_lossy(),
        ledger_objects(&store)
    );
    println!(
        "CASE C [after launch 2] schema record = {:?}; objects and schema record equal to a \
         plain store's = {}",
        file_schema(&store).1,
        file_schema(&store) == plain
    );
    assert_eq!(
        requests, requests_after_the_turn,
        "nothing was handed over: the model was asked only for the member's own turn"
    );
    assert_eq!(ledger_objects(&store), Vec::<String>::new());
    assert_eq!(
        file_schema(&store),
        plain,
        "the store file holds what a plain store holds"
    );

    // Third launch, the key named and `false`: the same decision, by a pass
    // of its own.
    let host_config = site.write_host_config(&format!("\n[tools]\n{OPT_IN_KEY} = false\n"));
    let mut gateway = Gateway::boot("third", &site, &host_config);
    let explicit = gateway.attention_read_after_the_pass(&binding_id);
    println!(
        "CASE C [launch 3, key = false] binding {} attention_start_pass = {}, \
         attention_turn_starts = {}, attention_weighing = {}",
        explicit.binding_id, explicit.start_pass, explicit.turn_starts, explicit.weighing
    );
    assert_eq!(
        explicit.start_pass["decision"],
        json!({ "kind": "opted_out" })
    );
    assert_ne!(explicit.start_pass["pass_id"], pass_id);
    assert_eq!(explicit.turn_starts, json!("opted_out"));
    assert_eq!(explicit.weighing, json!({ "ledger": "no_ledger" }));
    gateway.stop();
    assert_eq!(site.log.lock().unwrap().len(), requests_after_the_turn);
    assert_eq!(ledger_objects(&store), Vec::<String>::new());
    assert_eq!(file_schema(&store), plain);
}

/// The record of `read` is weighed at `item_revision` with `starts` starts.
fn weighed_at(read: &AttentionRead, item_revision: &Value, starts: u64) -> bool {
    read.weighing["record"] == json!("weighed")
        && read.weighing["item_revision"] == *item_revision
        && read.weighing["starts"] == json!(starts)
}

/// The ledger's and the witness's counts of `read` are `starts` and
/// `resolutions`, and the witness carries the ledger.
fn assert_carried(read: &AttentionRead, starts: u64, resolutions: u64) {
    let continuity = &read.continuity;
    assert_eq!(continuity["verdict"], json!("carried"), "{continuity}");
    assert_eq!(continuity["enrolled"], json!(true), "{continuity}");
    assert_eq!(
        continuity["witness"]["witness"],
        json!("held"),
        "{continuity}"
    );
    assert_eq!(
        continuity["witness"]["names_ledger"],
        json!(true),
        "{continuity}"
    );
    for (member, count) in [("starts", starts), ("resolutions", resolutions)] {
        assert_eq!(
            continuity[format!("ledger_{member}")],
            json!(count),
            "the ledger's {member}: {continuity}"
        );
        assert_eq!(
            continuity["witness"][member],
            json!(count),
            "the witness's {member}: {continuity}"
        );
    }
}

/// WHAT A HOST'S OWN WRITES DO, THE ORDINARY RESTART, AND A WRITE MADE WITH
/// THE KEY OFF. An opted-in gateway with a witness directory. A goal the
/// host makes for an idle member owes that member its first turn: the turn
/// starts in the same launch and its end is recorded; the claim and a
/// host's revision of the item each start one more. A restart then finds
/// nothing owed and asks the model nothing. The item is then written while
/// the host runs with the key off: such a host holds no witness, so the
/// store is written past the ledger. The next opted-in launch starts
/// nothing for that write: its pass names the store written past the
/// ledger, its start reports attention turns closed for the same reason,
/// the read's continuity verdict says so while the witness still names the
/// ledger, and the model is asked nothing, at that launch and at the one
/// after. A declared restore opens such a ledger (the rows of a state
/// directory put back and of a missing witness below); a turn owed at an
/// ordinary stop of a host that stays opted in is the write-behind rows'
/// case.
#[test]
fn a_write_made_with_the_key_off_closes_attention_turns_at_the_next_opted_in_launch() {
    let site = Site::new();
    let witness = site.witness.path().to_path_buf();
    let on = site.opted_in(Some(&witness));
    let host_config = site.write_host_config(&on);

    let mut gateway = Gateway::boot("first", &site, &host_config);
    assert!(
        site.witness_files()
            .iter()
            .any(|name| name.ends_with(".witness")),
        "the first start enrolled the witness: {:?}",
        site.witness_files()
    );
    let (item, binding_id) = gateway.settled_goal(&site, "an owed turn across a restart");
    let revised = gateway.revise(&item["id"], "written in the first launch");
    let third = gateway.attention_read_until(&binding_id, "the write's turn end", |read| {
        weighed_at(read, &revised["revision"], 3)
    });
    assert_carried(&third, 3, 3);
    assert_eq!(
        site.notice_requests(),
        3,
        "one turn for each of the host's writes"
    );
    assert!(
        gateway.stderr_holds(PASSED_THE_CHECK_LINE),
        "the turns of the first launch ran through an executor that makes the pre-dispatch \
         check: its line for a started turn that passes is in the gateway's log\n{}",
        gateway.stderr_tail()
    );
    gateway.stop();

    // A restart with nothing owed.
    let mut gateway = Gateway::boot("second", &site, &host_config);
    let quiet = gateway.attention_read_after_the_pass(&binding_id);
    assert_eq!(quiet.decision(), "up_to_date", "{}", quiet.start_pass);
    gateway.stop();
    assert_eq!(
        site.notice_requests(),
        3,
        "a restart with nothing owed starts nothing"
    );

    // The item is written while the host runs with the key off: the turn is
    // owed and nothing starts.
    let off = site.write_host_config(&format!(
        "\n[tools]\n{OPT_IN_KEY} = false\n{WITNESS_KEY} = \"{}\"\n",
        witness.display()
    ));
    let mut gateway = Gateway::boot("key off", &site, &off);
    let opted_out = gateway.attention_read_after_the_pass(&binding_id);
    assert_eq!(
        opted_out.decision(),
        "opted_out",
        "{}",
        opted_out.start_pass
    );
    let owed_revision = gateway.revise(&item["id"], "written while the key is off");
    thread::sleep(QUIET_WINDOW);
    let owed = gateway.attention_read(&binding_id);
    assert_eq!(owed.weighing["verdict"], json!("owed"), "{}", owed.weighing);
    assert_eq!(owed.weighing["starts"], json!(3), "{}", owed.weighing);
    gateway.stop();
    assert_eq!(
        site.notice_requests(),
        3,
        "nothing starts while the key is off"
    );

    // The key on again. The host that ran with the key off held no witness,
    // so its write is written past the ledger: nothing starts for it.
    let host_config = site.write_host_config(&on);
    let mut gateway = Gateway::boot("key on again", &site, &host_config);
    let closed = gateway.attention_read_after_the_pass(&binding_id);
    let start = gateway.ledger_start();
    println!(
        "KEY ON AGAIN (item at revision {}) attention_start_pass = {}, attention_weighing = {}, \
         attention_continuity = {}, start = {start}",
        owed_revision["revision"], closed.start_pass, closed.weighing, closed.continuity
    );
    assert_eq!(
        closed.start_pass["decision"],
        json!({ "kind": "store_written_past_the_ledger" }),
        "the write made with the key off is written past the ledger: the pass starts nothing"
    );
    assert_eq!(
        start,
        turns_closed("store_written_past_the_ledger"),
        "the launch reports attention turns closed, with the same reason"
    );
    assert_eq!(
        closed.continuity["verdict"],
        json!("store_written_past"),
        "{}",
        closed.continuity
    );
    assert_eq!(
        closed.continuity["witness"]["names_ledger"],
        json!(true),
        "the witness still names the ledger: {}",
        closed.continuity
    );
    thread::sleep(QUIET_WINDOW);
    gateway.stop();
    assert_eq!(
        site.notice_requests(),
        3,
        "nothing starts over a store written past the ledger"
    );

    // The launch after reads the same: only a declared restore opens it.
    let mut gateway = Gateway::boot("after", &site, &host_config);
    let after = gateway.attention_read_after_the_pass(&binding_id);
    assert_eq!(
        after.decision(),
        "store_written_past_the_ledger",
        "{}",
        after.start_pass
    );
    gateway.stop();
    assert_eq!(site.notice_requests(), 3, "nothing more was started");
}

/// A TURN OUTSTANDING AT A KILL IS NOT RUN AGAIN, AND ITS START ENDS
/// INCOMPLETE. A host's write starts a turn and the model holds its
/// request; the gateway is killed. The next launch's pass answers "already
/// started" for that start and records no second one. The killed run's
/// input was staged before, so it is not run again: the model sees no
/// further request. Once the runtime's record of that input says it ended,
/// the start is recorded as ended incomplete under the same count: three
/// starts and three resolutions, the record "ended incomplete" at the held
/// write's revision, no receipt of a reconciliation. Nothing starts for the
/// binding at that launch or at the one after, whose pass answers "ended
/// incomplete".
///
/// A request for the old turn sent again after a restart is a replay, and a
/// replay is not sent. Before the ended-incomplete form was in
/// the tree this row pinned the start as staying "started" with two
/// resolutions; before the caller's take-up change, four requests for three
/// starts.
#[test]
fn a_turn_outstanding_at_a_kill_is_not_run_again_and_its_start_ends_incomplete() {
    let site = Site::new();
    let host_config = site.write_host_config(&site.opted_in(Some(site.witness.path())));

    let mut gateway = Gateway::boot("first", &site, &host_config);
    let (item, binding_id) = gateway.settled_goal(&site, "outstanding at a kill");
    let written = gateway.held_write(&site, &item["id"], &binding_id, 3);
    assert_eq!(site.notice_requests(), 3);
    gateway.kill();
    site.release_the_model();
    assert_eq!(site.requests(), 3, "the third request was held at the kill");

    let mut gateway = Gateway::boot("second", &site, &host_config);
    let after = gateway.attention_read_after_the_pass(&binding_id);
    println!(
        "KILL WHILE OUTSTANDING attention_start_pass = {}",
        after.start_pass
    );
    let later = gateway.attention_read_until(&binding_id, "the old start's end", |read| {
        read.weighing["record"] == json!("ended_incomplete")
    });
    thread::sleep(QUIET_WINDOW);
    println!(
        "KILL WHILE OUTSTANDING attention_weighing = {}, attention_continuity = {}, requests \
         after the kill = {}",
        later.weighing,
        later.continuity,
        site.requests() - 3
    );
    assert_eq!(
        after.start_pass["decision"],
        json!({ "kind": "already_started", "starts": 3 }),
        "no second start for a start that is outstanding"
    );
    assert_eq!(
        site.requests(),
        3,
        "the old turn's request is not sent again\n{}",
        gateway.stderr_tail()
    );
    assert_eq!(
        later.weighing["record"],
        json!("ended_incomplete"),
        "{}",
        later.weighing
    );
    assert_eq!(
        later.weighing["verdict"],
        json!("ended_incomplete"),
        "{}",
        later.weighing
    );
    assert_eq!(later.weighing["starts"], json!(3), "{}", later.weighing);
    assert_eq!(
        later.weighing["incomplete_end_starts"],
        json!(3),
        "the end names the start that ended: {}",
        later.weighing
    );
    assert_eq!(later.weighing["item_revision"], written["revision"]);
    assert_eq!(later.weighing["reconciliations"], json!([]));
    assert_carried(&later, 3, 3);
    assert!(
        gateway.stderr_holds("a turn that carries a started attention turn"),
        "the refusal of the staged-before turn is said in the log\n{}",
        gateway.stderr_tail()
    );
    assert!(
        !gateway.stderr_holds("holds no continuity witness"),
        "nothing asked the ledger on a handle that holds no witness\n{}",
        gateway.stderr_tail()
    );
    gateway.stop();

    let mut gateway = Gateway::boot("third", &site, &host_config);
    let still = gateway.attention_read_after_the_pass(&binding_id);
    println!(
        "KILL WHILE OUTSTANDING, THE LAUNCH AFTER attention_start_pass = {}, \
         attention_weighing = {}",
        still.start_pass, still.weighing
    );
    assert_eq!(
        still.decision(),
        "ended_incomplete",
        "nothing starts after the incomplete end: {}",
        still.start_pass
    );
    assert_eq!(
        still.weighing["record"],
        json!("ended_incomplete"),
        "{}",
        still.weighing
    );
    assert_carried(&still, 3, 3);
    gateway.stop();
    assert_eq!(site.requests(), 3, "nothing was asked at either launch");
}

/// A CLAIM THAT MOVED UNDER A STARTED TURN. A host's write starts a turn
/// under the first member's claim and the model holds its request. While it
/// is held a host releases the claim and claims the item for the second
/// member; the gateway is killed. The next launch answers "claim lost":
/// nothing is handed over again, no second start is recorded, the killed
/// run is not replayed (the model sees no further request), and the item's
/// claim is the second member's.
///
/// The old start stays recorded: the killed run's input was staged before,
/// so it is not run again and nothing is written for it. The record still
/// reads "started" under the old claim, with three starts and two
/// resolutions.
///
/// A start whose request reached the model is settled by how its run
/// ended, never by the claim and never by a withdrawal. A withdrawal says
/// the attempt started nothing, which is false after a staged request, and
/// a record that read "never weighed" would owe the same turn again when
/// the claim comes back. "started" is the true reading only while no end is
/// recorded for the run, which is the case here.
#[test]
fn a_claim_that_moved_under_a_started_turn_is_not_resubmitted_after_a_kill() {
    let site = Site::new();
    let host_config = site.write_host_config(&site.opted_in(Some(site.witness.path())));

    let mut gateway = Gateway::boot("first", &site, &host_config);
    let (item, binding_id) = gateway.settled_goal(&site, "the claim moves");
    let written = gateway.held_write(&site, &item["id"], &binding_id, 3);
    let released = gateway.call(
        "meta/workgraph/release",
        json!({ "id": item["id"], "expected_revision": written["revision"] }),
    );
    assert_eq!(released["item"]["claim"], Value::Null, "{released}");
    let other_key = json!({ "id": format!("mob/{MOB_ID}/agent/{EARLIER}"), "kind": "agent" });
    let reclaimed = gateway.call(
        "meta/workgraph/claim",
        json!({
            "id": item["id"],
            "expected_revision": released["item"]["revision"],
            "owner": { "key": other_key },
            "lease_seconds": 3600,
        }),
    );
    assert_eq!(reclaimed["item"]["claim"]["owner"]["key"], other_key);
    let moved = gateway.attention_read(&binding_id);
    assert_eq!(
        moved.weighing["record"],
        json!("started"),
        "{}",
        moved.weighing
    );
    assert_eq!(
        moved.weighing["verdict"],
        json!("claim_lost"),
        "{}",
        moved.weighing
    );
    gateway.kill();
    site.release_the_model();
    assert_eq!(site.requests(), 3, "the third request was held at the kill");

    let mut gateway = Gateway::boot("second", &site, &host_config);
    let after = gateway.attention_read_after_the_pass(&binding_id);
    println!(
        "CLAIM MOVED attention_start_pass = {}, attention_weighing = {}",
        after.start_pass, after.weighing
    );
    assert_eq!(after.decision(), "claim_lost", "{}", after.start_pass);
    thread::sleep(QUIET_WINDOW);
    let later = gateway.attention_read(&binding_id);
    println!(
        "CLAIM MOVED the old start after the kill: attention_weighing = {}, \
         attention_continuity = {}",
        later.weighing, later.continuity
    );
    assert_eq!(
        later.weighing["record"],
        json!("started"),
        "the start stays recorded: {}",
        later.weighing
    );
    assert_eq!(later.weighing["starts"], json!(3));
    assert_eq!(later.weighing["item_revision"], written["revision"]);
    assert_eq!(later.weighing["verdict"], json!("claim_lost"));
    assert_eq!(later.weighing["reconciliations"], json!([]));
    assert_carried(&later, 3, 2);
    assert!(
        gateway.stderr_holds("a turn that carries a started attention turn"),
        "the refusal of the staged-before turn is said in the log\n{}",
        gateway.stderr_tail()
    );
    assert!(
        !gateway.stderr_holds("holds no continuity witness"),
        "nothing asked the ledger on a handle that holds no witness\n{}",
        gateway.stderr_tail()
    );
    let now = gateway.call("meta/workgraph/get", json!({ "id": item["id"] }));
    assert_eq!(
        now["item"]["claim"]["owner"]["key"], other_key,
        "the claim is the second member's: {now}"
    );
    gateway.stop();
    assert_eq!(
        site.requests(),
        3,
        "nothing was resubmitted and the killed run was not replayed"
    );
}

/// OPTING IN CLOSES WHAT THE STORE ALREADY HELD. A goal made and claimed
/// while the key was off has no ledger. At the first opted-in start the
/// adoption records it unresolved: the pass answers "unresolved" for it at
/// that launch and at the next, and no turn starts for it. A goal the host
/// makes after opting in is not affected: it gets its first turn at once.
#[test]
fn opting_in_closes_the_goals_the_store_already_held() {
    let site = Site::new();
    let off = site.write_host_config("");
    let mut gateway = Gateway::boot("off", &site, &off);
    assert_eq!(gateway.ledger_start(), not_opted_in());
    let (_, older) = gateway.claimed_goal(IDENTITY, "made before the host opted in");
    let before = gateway.attention_read(&older);
    assert_eq!(before.turn_starts, json!("opted_out"));
    assert_eq!(before.weighing, json!({ "ledger": "no_ledger" }));
    gateway.stop();
    assert!(
        site.witness_files().is_empty(),
        "{:?}",
        site.witness_files()
    );
    assert_eq!(site.requests(), 0);

    let on = site.write_host_config(&site.opted_in(Some(site.witness.path())));
    let mut gateway = Gateway::boot("on", &site, &on);
    assert_eq!(
        gateway.ledger_start(),
        taken(),
        "the ledger is made at this start and carried: only the older goal is closed"
    );
    let closed = gateway.attention_read_after_the_pass(&older);
    println!(
        "UPGRADE [first opted-in launch] attention_start_pass = {}, attention_weighing = {}",
        closed.start_pass, closed.weighing
    );
    assert_eq!(closed.decision(), "unresolved", "{}", closed.start_pass);
    assert_eq!(
        closed.weighing["record"],
        json!("unresolved"),
        "{}",
        closed.weighing
    );
    assert_carried(&closed, 0, 0);
    let newer = gateway.call(
        "meta/workgraph/goal/create",
        json!({
            "title": "made after the host opted in",
            "target": { "kind": "identity", "identity": EARLIER }
        }),
    );
    let newer_binding = newer["attention"]["binding_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the goal has a binding: {newer}"))
        .to_string();
    let first_turn =
        gateway.attention_read_until(&newer_binding, "the newer goal's turn", |read| {
            weighed_at(read, &newer["item"]["revision"], 1)
        });
    assert_carried(&first_turn, 1, 1);
    gateway.stop();
    assert_eq!(
        site.notice_requests(),
        1,
        "one turn, for the goal made under the ledger"
    );

    let mut gateway = Gateway::boot("on again", &site, &on);
    assert_eq!(gateway.ledger_start(), taken());
    let still = gateway.attention_read_after_the_pass(&older);
    assert_eq!(still.decision(), "unresolved", "{}", still.start_pass);
    let settled = gateway.attention_read(&newer_binding);
    assert_eq!(settled.decision(), "up_to_date", "{}", settled.start_pass);
    gateway.stop();
    assert_eq!(
        site.notice_requests(),
        1,
        "nothing starts for a goal older than the ledger"
    );
}

/// A STATE DIRECTORY PUT BACK. The state directory is copied with no
/// gateway running, a launch then starts a turn and records its end, and
/// the copy is put back while the witness directory is left as it is. The
/// next launch finds a ledger its witness does not carry: the pass answers
/// "continuity not carried" and nothing starts, not for a new write either.
/// The declared restore is refused while that gateway runs. After a stop a
/// dry run declares nothing; an apply run with the witness directory raises
/// the epoch and seats the witness; the launch after it reads the record as
/// untrusted (it waits for its reconciliation) with continuity carried, and
/// still nothing starts.
#[test]
fn a_state_directory_put_back_starts_nothing_until_the_restore_is_declared() {
    let site = Site::new();
    let host_config = site.write_host_config(&site.opted_in(Some(site.witness.path())));

    let mut gateway = Gateway::boot("first", &site, &host_config);
    let (item, binding_id) = gateway.settled_goal(&site, "put back from a copy");
    gateway.stop();
    let copy = site.copy_of_the_state();

    let mut gateway = Gateway::boot("second", &site, &host_config);
    let quiet = gateway.attention_read_after_the_pass(&binding_id);
    assert_eq!(quiet.decision(), "up_to_date", "{}", quiet.start_pass);
    let written = gateway.revise(&item["id"], "written after the copy was taken");
    gateway.attention_read_until(&binding_id, "the write's turn end", |read| {
        weighed_at(read, &written["revision"], 3)
    });
    gateway.stop();
    assert_eq!(site.notice_requests(), 3);

    site.put_the_state_back(&copy);
    let mut gateway = Gateway::boot("third", &site, &host_config);
    assert_eq!(
        gateway.ledger_start(),
        turns_closed("continuity_not_carried"),
        "the start says the state was put back, before the pass is read"
    );
    let rolled_back = gateway.attention_read_after_the_pass(&binding_id);
    println!(
        "STATE PUT BACK attention_start_pass = {}, attention_continuity = {}",
        rolled_back.start_pass, rolled_back.continuity
    );
    assert_eq!(
        rolled_back.decision(),
        "continuity_not_carried",
        "{}",
        rolled_back.start_pass
    );
    assert_eq!(rolled_back.continuity["verdict"], json!("not_carried"));
    gateway.revise(&item["id"], "written on the state that was put back");
    thread::sleep(QUIET_WINDOW);
    let (code, refused) = site.declare_restore(Some(site.witness.path()), true);
    assert_eq!(code, 1, "{refused}");
    assert_eq!(refused["outcome"]["kind"], json!("refused"), "{refused}");
    assert!(
        refused["outcome"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("a runtime is using the state directory")),
        "{refused}"
    );
    gateway.stop();
    assert_eq!(
        site.notice_requests(),
        3,
        "nothing starts on a ledger put back"
    );

    let (code, dry) = site.declare_restore(Some(site.witness.path()), false);
    assert_eq!(
        (code, &dry["outcome"]["kind"]),
        (0, &json!("would_declare")),
        "{dry}"
    );
    let (code, declared) = site.declare_restore(Some(site.witness.path()), true);
    println!("STATE PUT BACK [declared restore] {}", declared["outcome"]);
    assert_eq!(code, 0, "{declared}");
    assert_eq!(declared["outcome"]["kind"], json!("declared"), "{declared}");
    assert_eq!(
        declared["outcome"]["witness"],
        json!("seated"),
        "{declared}"
    );
    let epoch = declared["outcome"]["epoch"].clone();
    assert!(epoch.as_u64().is_some_and(|epoch| epoch >= 2), "{declared}");

    let mut gateway = Gateway::boot("fourth", &site, &host_config);
    assert_eq!(
        gateway.ledger_start(),
        taken(),
        "the start after the declared restore, before the record is read"
    );
    let after = gateway.attention_read_after_the_pass_once_settled(&binding_id);
    println!(
        "STATE PUT BACK [after the declaration] attention_start_pass = {}, attention_weighing = {}",
        after.start_pass, after.weighing
    );
    assert_eq!(after.decision(), "untrusted", "{}", after.start_pass);
    assert_eq!(
        after.weighing["verdict"],
        json!("untrusted"),
        "{}",
        after.weighing
    );
    assert_eq!(
        after.continuity["verdict"],
        json!("carried"),
        "{}",
        after.continuity
    );
    assert_eq!(
        after.continuity["ledger_epoch"], epoch,
        "{}",
        after.continuity
    );
    gateway.stop();
    assert_eq!(
        site.notice_requests(),
        3,
        "a declared restore starts nothing: the record waits for its reconciliation"
    );
}

/// A MISSING WITNESS. The witness file is removed between two launches. The
/// next launch's pass answers "continuity not carried", and a host's write
/// starts nothing. A declared restore that names no witness directory
/// raises the epoch and seats nothing, so the launch after it reads the
/// same; one that names the directory writes the witness anew, and the
/// launch after it reads continuity carried and the record untrusted. No
/// turn starts after the witness went missing.
#[test]
fn a_missing_witness_starts_nothing_until_the_restore_is_declared_with_its_directory() {
    let site = Site::new();
    let host_config = site.write_host_config(&site.opted_in(Some(site.witness.path())));

    let mut gateway = Gateway::boot("first", &site, &host_config);
    let (item, binding_id) = gateway.settled_goal(&site, "the witness goes missing");
    gateway.stop();
    assert_eq!(site.notice_requests(), 2);
    for name in site.witness_files() {
        if name.ends_with(".witness") {
            std::fs::remove_file(site.witness.path().join(name)).expect("remove the witness");
        }
    }

    let mut gateway = Gateway::boot("second", &site, &host_config);
    assert_eq!(
        gateway.ledger_start(),
        turns_closed("continuity_not_carried")
    );
    let missing = gateway.attention_read_after_the_pass(&binding_id);
    assert_eq!(
        missing.decision(),
        "continuity_not_carried",
        "{}",
        missing.start_pass
    );
    gateway.revise(&item["id"], "written with the witness missing");
    thread::sleep(QUIET_WINDOW);
    gateway.stop();
    assert_eq!(
        site.notice_requests(),
        2,
        "a write starts nothing without the witness"
    );

    let (code, bare) = site.declare_restore(None, true);
    assert_eq!(code, 0, "{bare}");
    assert_eq!(bare["outcome"]["witness"], json!("not_given"), "{bare}");
    let mut gateway = Gateway::boot("third", &site, &host_config);
    assert_eq!(
        gateway.ledger_start(),
        turns_closed("continuity_not_carried"),
        "a declaration with no witness directory seats nothing"
    );
    let unseated = gateway.attention_read_after_the_pass(&binding_id);
    assert_eq!(
        unseated.decision(),
        "continuity_not_carried",
        "a declaration with no witness directory seats nothing: {}",
        unseated.start_pass
    );
    gateway.stop();

    let (code, seated) = site.declare_restore(Some(site.witness.path()), true);
    assert_eq!(code, 0, "{seated}");
    assert_eq!(seated["outcome"]["witness"], json!("seated"), "{seated}");
    assert!(
        site.witness_files()
            .iter()
            .any(|name| name.ends_with(".witness")),
        "the declaration wrote the witness anew: {:?}",
        site.witness_files()
    );
    let mut gateway = Gateway::boot("fourth", &site, &host_config);
    assert_eq!(gateway.ledger_start(), taken());
    let after = gateway.attention_read_after_the_pass_once_settled(&binding_id);
    assert_eq!(after.decision(), "untrusted", "{}", after.start_pass);
    assert_eq!(
        after.continuity["verdict"],
        json!("carried"),
        "{}",
        after.continuity
    );
    gateway.stop();
    assert_eq!(
        site.notice_requests(),
        2,
        "no turn after the witness went missing"
    );
}

/// What the launch's error says of an opted-in host whose store was given
/// no witness (it named no directory).
const NO_WITNESS_GIVEN: &str = "was given no continuity witness";

/// The error of a launch that was refused; the row fails when it started.
fn refused(gateway: &Gateway, answer: &Value) -> String {
    answer
        .get("error")
        .unwrap_or_else(|| {
            panic!(
                "[{}] the launch is refused: {answer}\n{}",
                gateway.label,
                gateway.stderr_tail()
            )
        })
        .to_string()
}

/// A WITNESS THAT IS NOT HELD FAILS THE LAUNCH BEFORE ANY MEMBER IS
/// REVIVED. An opted-in host that names no witness directory, or one the
/// store refuses, does not start: `meta/init` answers an error that says
/// which, with the store's reason. On a new state directory nothing of the
/// ledger is made (no ledger is made closed) and nothing is written into
/// a refused directory.
/// On a state directory a kill left with a member's run to take
/// up, the refused launch revives no member: the model sees no request, the
/// log has no line of a handle that holds no witness, and the witness file
/// is as it was. The same state then starts with the directory it had, and
/// once the launch has taken up the end of the run the kill left, its
/// witness carries its ledger with level counts: three starts, three
/// resolutions.
#[test]
fn a_launch_whose_named_witness_cannot_be_held_fails_before_any_member_is_revived() {
    // A new state directory: no directory named, then a directory inside it.
    let site = Site::new();
    let inside = site.state.path().join("witness-inside");
    std::fs::create_dir(&inside).expect("a directory inside the state dir");
    for (label, directory, reason) in [
        ("refused: no directory is named", None, NO_WITNESS_GIVEN),
        (
            "refused: the directory is inside the state dir",
            Some(inside.as_path()),
            "inside the restored root",
        ),
    ] {
        let host_config = site.write_host_config(&site.opted_in(directory));
        let (gateway, answer) = Gateway::launch(label, &site, &host_config);
        let error = refused(&gateway, &answer);
        println!("REFUSED WITNESS, NEW STATE [{label}] init error = {error}");
        assert!(error.contains(reason), "[{label}] {error}");
        drop(gateway);
        let store = site.workgraph_store();
        assert!(
            !store.exists() || ledger_objects(&store).is_empty(),
            "[{label}] no ledger was made without its witness"
        );
    }
    assert_eq!(
        std::fs::read_dir(&inside).expect("read").count(),
        0,
        "nothing was written into the refused directory"
    );
    assert!(
        site.witness_files().is_empty(),
        "{:?}",
        site.witness_files()
    );
    assert_eq!(site.requests(), 0, "no member took a turn");

    // A state directory a kill left with a run to take up.
    let site = Site::new();
    let good = site.write_host_config(&site.opted_in(Some(site.witness.path())));
    let mut gateway = Gateway::boot("first", &site, &good);
    let (item, binding_id) = gateway.settled_goal(&site, "a run to take up");
    gateway.held_write(&site, &item["id"], &binding_id, 3);
    gateway.kill();
    site.release_the_model();
    assert_eq!(site.requests(), 3, "the third request was held at the kill");
    let witness = site.witness_bytes();
    assert_eq!(
        witness.len(),
        1,
        "one witness file: {:?}",
        site.witness_files()
    );

    let inside = site.state.path().join("witness-inside");
    std::fs::create_dir(&inside).expect("a directory inside the state dir");
    let not_there = site.config_dir.path().join("witness-not-mounted");
    for (label, directory, reason) in [
        ("refused: no directory is named", None, NO_WITNESS_GIVEN),
        (
            "refused: the directory is not there",
            Some(not_there.as_path()),
            "cannot be resolved",
        ),
        (
            "refused: the directory is inside the state dir",
            Some(inside.as_path()),
            "inside the restored root",
        ),
    ] {
        let host_config = site.write_host_config(&site.opted_in(directory));
        let (gateway, answer) = Gateway::launch(label, &site, &host_config);
        let error = refused(&gateway, &answer);
        println!("REFUSED WITNESS, A RUN TO TAKE UP [{label}] init error = {error}");
        assert!(error.contains(reason), "[{label}] {error}");
        thread::sleep(QUIET_WINDOW);
        assert_eq!(
            site.requests(),
            3,
            "[{label}] the refused launch revived no member: the model saw no request\n{}",
            gateway.stderr_tail()
        );
        assert!(
            !gateway.stderr_holds("holds no continuity witness"),
            "[{label}] nothing asked the ledger on a handle with no witness\n{}",
            gateway.stderr_tail()
        );
        drop(gateway);
        assert_eq!(
            site.witness_bytes(),
            witness,
            "[{label}] the witness is as it was"
        );
    }
    assert!(!not_there.exists(), "the directory was not created");
    assert_eq!(
        std::fs::read_dir(&inside).expect("read").count(),
        0,
        "nothing was written into the refused directory"
    );

    // The same state, with the directory it had. (The host configuration
    // is one file, written anew for each launch.)
    let good = site.write_host_config(&site.opted_in(Some(site.witness.path())));
    let mut gateway = Gateway::boot("the directory it had", &site, &good);
    let at_the_pass = gateway.attention_read_after_the_pass(&binding_id);
    println!(
        "REFUSED WITNESS, THEN ITS DIRECTORY attention_start_pass = {}, attention_continuity = {}",
        at_the_pass.start_pass, at_the_pass.continuity
    );
    // After its pass the launch takes up the end of the run the kill left:
    // the record ends incomplete, which is one more resolution of the
    // ledger, announced by the witness, committed, then counted. A read
    // between the announcement and the count says "not settled yet", so
    // the row waits for the record's end and then for the read's own
    // settled answer, and judges that one.
    gateway.attention_read_until(&binding_id, "the end of the run the kill left", |read| {
        read.weighing["record"] == json!("ended_incomplete")
    });
    let after = gateway.attention_read_once_the_witness_settled(&binding_id);
    println!(
        "REFUSED WITNESS, THEN ITS DIRECTORY once settled: attention_continuity = {}",
        after.continuity
    );
    assert_carried(&after, 3, 3);
    assert!(
        !gateway.stderr_holds("holds no continuity witness"),
        "the launch held its witness before it loaded its mob\n{}",
        gateway.stderr_tail()
    );
    gateway.kill();
}

/// What `meta/capabilities` reports of a start (`workgraph_attention_ledger_start`):
/// the host did not opt in.
fn not_opted_in() -> Value {
    json!({ "outcome": "not_opted_in" })
}

/// The host opted in, its witness is held and carries the ledger.
fn taken() -> Value {
    json!({ "outcome": "taken" })
}

/// The host opted in and goes on with attention turns closed, for `reason`.
fn turns_closed(reason: &str) -> Value {
    json!({ "outcome": "taken_attention_turns_closed", "reason": reason })
}

/// WHAT THE GATEWAY SAYS OF ITS START: NOT OPTED IN. `meta/capabilities`
/// reports how the launch's start left the attention ledger, as
/// `workgraph_attention_ledger_start`, tagged by `outcome` and set once at
/// the start. A host whose configuration does not set the key, and one
/// that sets it to false, report "not opted in"; the answer does not change
/// when the host writes goals; and the store holds nothing of a ledger.
#[test]
fn a_gateway_whose_host_did_not_opt_in_reports_its_start_as_not_opted_in() {
    let site = Site::new();
    let absent = site.write_host_config("");
    let mut gateway = Gateway::boot("key absent", &site, &absent);
    assert_eq!(gateway.ledger_start(), not_opted_in());
    gateway.claimed_goal(IDENTITY, "made by a host that did not opt in");
    assert_eq!(
        gateway.ledger_start(),
        not_opted_in(),
        "the answer is the start's own"
    );
    gateway.stop();

    let off = site.write_host_config(&format!("\n[tools]\n{OPT_IN_KEY} = false\n"));
    let mut gateway = Gateway::boot("key false", &site, &off);
    assert_eq!(gateway.ledger_start(), not_opted_in());
    gateway.stop();
    assert_eq!(
        ledger_objects(&site.workgraph_store()),
        Vec::<String>::new(),
        "no start of a host that did not opt in made anything of a ledger"
    );
    assert!(
        site.witness_files().is_empty(),
        "{:?}",
        site.witness_files()
    );
}

/// WHAT THE GATEWAY SAYS OF ITS START: TAKEN. An opted-in host whose
/// witness is held and carries the ledger reports "taken": at the start
/// that makes the ledger, after turns ran (the answer is the start's own),
/// and at the next start, which only reads.
#[test]
fn an_opted_in_gateway_reports_its_start_as_taken() {
    let site = Site::new();
    let on = site.write_host_config(&site.opted_in(Some(site.witness.path())));
    let mut gateway = Gateway::boot("the start that makes the ledger", &site, &on);
    assert_eq!(gateway.ledger_start(), taken());
    let (_, binding_id) = gateway.settled_goal(&site, "a goal, so that the ledger holds records");
    assert_eq!(
        gateway.ledger_start(),
        taken(),
        "the answer is the start's own and does not change"
    );
    gateway.stop();

    let mut gateway = Gateway::boot("the next start", &site, &on);
    assert_eq!(gateway.ledger_start(), taken());
    let quiet = gateway.attention_read_after_the_pass(&binding_id);
    assert_eq!(quiet.decision(), "up_to_date", "{}", quiet.start_pass);
    gateway.stop();
    assert_eq!(
        site.notice_requests(),
        2,
        "a start that only reads starts no turn"
    );
}

/// WHAT THE GATEWAY SAYS OF ITS START: CLOSED, WITH ITS REASON. An opted-in
/// host that goes on with attention turns closed reports "taken, attention
/// turns closed" and the ledger's own reason, and each of the three reasons
/// is reached on the real gateway: the witness file is gone (continuity not
/// carried; a declared restore with the directory opens it, and the start
/// after reads "taken"); the ledger's head is lost (the row is removed from
/// the stopped host's file, as a damaged file has it: the head is made
/// anew, closed, over the rows of the earlier ledger); and at the start
/// after that the ledger exists closed. Every reading is printed before the
/// first assertion. (A launch that is refused reports nothing: it does not
/// exist, and its `meta/init` error is the refusal; the rows of the refused
/// witness read that.)
#[test]
fn a_gateway_that_starts_with_attention_turns_closed_reports_the_reason() {
    let site = Site::new();
    let on = site.write_host_config(&site.opted_in(Some(site.witness.path())));
    let mut gateway = Gateway::boot("first", &site, &on);
    let first = gateway.ledger_start();
    gateway.settled_goal(&site, "a goal, so that the ledger holds records");
    gateway.stop();

    // The witness file is gone.
    for name in site.witness_files() {
        if name.ends_with(".witness") {
            std::fs::remove_file(site.witness.path().join(name)).expect("remove the witness");
        }
    }
    let mut gateway = Gateway::boot("the witness file is gone", &site, &on);
    let witness_gone = gateway.ledger_start();
    gateway.stop();
    let (declared_code, declared) = site.declare_restore(Some(site.witness.path()), true);
    let mut gateway = Gateway::boot("after the declared restore", &site, &on);
    let after_the_declaration = gateway.ledger_start();
    gateway.stop();

    // The ledger's head is lost.
    let removed = rusqlite::Connection::open(site.workgraph_store())
        .expect("open the stopped host's store file")
        .execute("DELETE FROM workgraph_attention_weighing_head", [])
        .expect("remove the ledger's head");
    let mut gateway = Gateway::boot("the head is lost", &site, &on);
    let head_lost = gateway.ledger_start();
    gateway.stop();
    let mut gateway = Gateway::boot("the start after", &site, &on);
    let exists_closed = gateway.ledger_start();
    gateway.stop();

    println!("START ANSWER [first] {first}");
    println!("START ANSWER [the witness file is gone] {witness_gone}");
    println!(
        "START ANSWER [declared restore] exit {declared_code} {}",
        declared["outcome"]
    );
    println!("START ANSWER [after the declared restore] {after_the_declaration}");
    println!("START ANSWER [the head is lost, {removed} row removed] {head_lost}");
    println!("START ANSWER [the start after] {exists_closed}");
    assert_eq!(first, taken());
    assert_eq!(witness_gone, turns_closed("continuity_not_carried"));
    assert_eq!(declared_code, 0, "{declared}");
    assert_eq!(after_the_declaration, taken());
    assert_eq!(removed, 1, "the head was one row");
    assert_eq!(
        head_lost,
        turns_closed("ledger_created_closed_over_earlier_rows")
    );
    assert_eq!(exists_closed, turns_closed("ledger_exists_closed"));
}

/// How the first launch of the rows below ends.
#[derive(Clone, Copy)]
enum HostEnd {
    /// The gateway is asked to shut down, completes it and exits.
    OrdinaryStop,
    /// The process is killed.
    Kill,
}

/// Who makes the later write of the rows below.
#[derive(Clone, Copy)]
enum LaterWriter {
    /// The stdio host, as every other write of this file: it names no
    /// person.
    HostOverStdio,
    /// A person signed in to the Console, through its request door.
    OperatorThroughConsole,
}

/// The description the write whose turn the model holds gives the item.
const HELD_MARKER: &str = "MARKER-HELD the write whose turn is outstanding";
/// The description of the write behind the outstanding start.
const LATER_MARKER: &str = "MARKER-LATER the write behind the outstanding start";
/// The description of the write after the restart.
const FURTHER_MARKER: &str = "MARKER-FURTHER a write after the restart";

/// Which write each request asks a turn for, by the markers in what it
/// asks (`Site::turns_asked_since`). A request that asks for the old turn
/// reads "old", also when it asks for another write with it ("old+later").
fn writes_asked_for(turns: &[String]) -> Vec<String> {
    turns
        .iter()
        .map(|turn| {
            let asked = [
                (HELD_MARKER, "old"),
                (LATER_MARKER, "later"),
                (FURTHER_MARKER, "further"),
            ]
            .into_iter()
            .filter(|(marker, _)| turn.contains(marker))
            .map(|(_, write)| write)
            .collect::<Vec<_>>();
            if asked.is_empty() {
                "other".to_string()
            } else {
                asked.join("+")
            }
        })
        .collect()
}

/// A WRITE BEHIND AN OUTSTANDING START, THEN THE HOST ENDS: the scene of the
/// four rows below, which differ in how the first launch ends and in who
/// makes the later write.
///
/// A host's write starts a turn and the model holds its request (the OLD
/// turn); the item is written again, which is owed behind the outstanding
/// start (the LATER write: by the stdio host, which names no person, or by
/// a person signed in to the Console, through its request door); the first
/// launch ends. Each write
/// gives the item a description that is a marker of its own, and a turn's
/// request carries the description of the item it was started for, so every
/// request the model sees is told apart by the markers in what it asks: its
/// messages after the model's last answer in it.
///
/// At the next launch the old start ends incomplete: its request was staged
/// and what its run did is not known. A request for the old turn sent again
/// after a restart is a replay, so in every row:
///
/// (i)   the old turn's request is NOT sent again: no request after the
///       restart asks for the old turn, alone or beside another write
///       (whether the old notice stands anywhere in a later request, as
///       the conversation's past, is printed and not asserted);
/// (ii)  no second start is recorded for the old attempt.
///
/// What the later write then owes depends on who made it. After an
/// incomplete end the ledger opens a record only for a write by a named
/// writer other than the binding's own target.
///
/// THE STDIO HOST'S ROWS. The host's stdin door authenticates nobody, so
/// the later write is nobody's by name, and (iii) it starts nothing: no
/// request is made after the restart, and the record stays ended
/// incomplete at three starts, marked by no name, until a named write or
/// an operator's acknowledgment of the end. The rows end there.
///
/// THE OPERATOR'S ROWS. The later write is made by a person signed in to
/// the Console (JWT sign-in, access control on, the person its admin),
/// through `/console/rpc`. The store marks it on the started record in the
/// write's own transaction, so the mark is there after a kill as after an
/// ordinary stop, and once the old start has ended incomplete:
///
/// (iii) exactly one request is made for the later write, told by its own
///       marker, and that turn's end is recorded: four starts, not five;
/// (iv)  the member still takes turns: a further write by the operator gets
///       exactly one. The marker of the incomplete end still stands then,
///       so only a named write owes a turn, and the operator's is one.
///
/// And of all four: no line of the launch's log says a store handle holds
/// no continuity witness (the launch holds its witness before it loads its
/// mob, so a run the load revives asks a handle that holds it).
///
/// The rows also print, at the next launch and at the end of the wait and
/// without asserting any of it, what the gateway's own reads give for the
/// member whose turn was outstanding (`meta/member_status`,
/// `meta/member_health`, `meta/get_member`), the lines of the gateway's
/// log about a continued or refused run, and what the runtime store's file
/// holds for each of the member's inputs (a direct read of the file, not a
/// read of the gateway). Every reading is printed before the first
/// assertion, so a red run shows all of them.
fn a_write_behind_an_outstanding_start(end: HostEnd, writer: LaterWriter) {
    let scene = match (writer, end) {
        (LaterWriter::HostOverStdio, HostEnd::OrdinaryStop) => {
            "WRITE BEHIND A START, ORDINARY STOP"
        }
        (LaterWriter::HostOverStdio, HostEnd::Kill) => "WRITE BEHIND A START, KILL",
        (LaterWriter::OperatorThroughConsole, HostEnd::OrdinaryStop) => {
            "OPERATOR'S WRITE BEHIND A START, ORDINARY STOP"
        }
        (LaterWriter::OperatorThroughConsole, HostEnd::Kill) => {
            "OPERATOR'S WRITE BEHIND A START, KILL"
        }
    };
    let site = Site::new();
    let host_config = site.write_host_config(&site.opted_in(Some(site.witness.path())));
    let door = match writer {
        LaterWriter::HostOverStdio => None,
        LaterWriter::OperatorThroughConsole => Some(Door::new(&site)),
    };

    let mut gateway = Gateway::boot_with("first", &site, &host_config, door.as_ref());
    assert_eq!(gateway.ledger_start(), taken());
    let (item, binding_id) = gateway.settled_goal(&site, "a write behind an outstanding start");
    let held = gateway.held_write_of(&site, &item["id"], &binding_id, 3, HELD_MARKER);
    let later = match &door {
        None => gateway.revise(&item["id"], LATER_MARKER),
        Some(door) => {
            let who = gateway.console_rpc(door, Some(OPERATOR), "meta/console/whoami", json!({}));
            println!(
                "{scene} the Console's whoami of the later writer = {}",
                who.1
            );
            gateway.console_revise(door, &item["id"], LATER_MARKER)
        }
    };
    println!(
        "{scene} the later write landed: revision {} over the held write's {}",
        later["revision"], held["revision"]
    );
    let behind = gateway.attention_read(&binding_id);
    assert_eq!(
        behind.weighing["record"],
        json!("started"),
        "{}",
        behind.weighing
    );
    assert_eq!(behind.weighing["starts"], json!(3), "{}", behind.weighing);
    assert_eq!(behind.weighing["item_revision"], held["revision"]);
    // The premise of the markers: the request the model holds is the old
    // turn's, and names its write.
    let first_launch = site.turns_asked_since(0);
    assert_eq!(first_launch.len(), 3, "the third request is held");
    assert_eq!(
        writes_asked_for(&first_launch[2..]),
        ["old"],
        "the held request carries the old turn's marker: {}",
        first_launch[2]
    );
    let first_log = Arc::clone(&gateway.stderr);
    match end {
        HostEnd::OrdinaryStop => gateway.stop(),
        HostEnd::Kill => gateway.kill(),
    }
    site.release_the_model();
    // Printed, never asserted: how the first launch's own log ends, and what
    // the runtime store's file holds while no gateway runs.
    thread::sleep(Duration::from_millis(300));
    if let Ok(lines) = first_log.lock() {
        let from = lines.len().saturating_sub(40);
        println!(
            "{scene} [the first launch's end] its log holds {} lines; the last {}:",
            lines.len(),
            lines.len() - from
        );
        for line in &lines[from..] {
            println!(
                "{scene} [the first launch's end] gateway log: {}",
                clip(line, 420)
            );
        }
    }
    for fact in runtime_store_facts(site.state.path()) {
        println!("{scene} [between the launches] runtime store file: {fact}");
    }
    let at_the_end = site.requests();
    assert_eq!(
        at_the_end, 3,
        "the third request was held when the host ended"
    );

    let mut gateway = Gateway::boot_with("second", &site, &host_config, door.as_ref());
    let start = gateway.ledger_start();
    println!("{scene} workgraph_attention_ledger_start = {start}");
    assert_eq!(start, taken(), "the second launch's start");
    let after = gateway.attention_read_after_the_pass(&binding_id);
    gateway.print_run_facts(&site, scene, "at the next launch");
    println!("{scene} attention_start_pass = {}", after.start_pass);

    let Some(door) = door.as_ref() else {
        // THE STDIO HOST NAMES NOBODY. The old start ends incomplete at the
        // next launch, and a write nobody is named for owes nothing after
        // an incomplete end: no request is made, the record stays ended
        // incomplete at three starts with no mark, until a named write or
        // an operator's acknowledgment.
        let ended = gateway.attention_read_until(&binding_id, "the old start's end", |read| {
            read.weighing["record"] == json!("ended_incomplete")
        });
        println!(
            "{scene} the old start ended: attention_weighing = {}",
            ended.weighing
        );
        thread::sleep(QUIET_WINDOW);
        gateway.print_run_facts(&site, scene, "at the end of the wait");
        let asked = writes_asked_for(&site.turns_asked_since(at_the_end));
        let last = gateway.attention_read(&binding_id);
        println!(
            "{scene} requests after the restart, by the write each asks a turn for = {asked:?}"
        );
        println!("{scene} attention_weighing = {}", last.weighing);
        println!("{scene} attention_continuity = {}", last.continuity);
        assert!(
            !gateway.stderr_holds("holds no continuity witness"),
            "nothing asked the ledger on a handle that holds no witness\n{}",
            gateway.stderr_tail()
        );
        assert_eq!(
            asked,
            Vec::<String>::new(),
            "(i) and (iii) no request after the restart: not the old turn's, and none for a \
             write nobody is named for"
        );
        assert_eq!(
            (
                &last.weighing["record"],
                &last.weighing["starts"],
                &last.weighing["incomplete_end_starts"],
            ),
            (&json!("ended_incomplete"), &json!(3), &json!(3)),
            "(ii) the old start ended incomplete and no other start is recorded: {}",
            last.weighing
        );
        assert_eq!(
            (
                &last.weighing["marked_item_revision"],
                &last.weighing["marked_by"],
            ),
            (&json!(0), &json!({ "writer": "not_marked" })),
            "the write nobody is named for is marked by no name: {}",
            last.weighing
        );
        assert_eq!(
            last.weighing["verdict"],
            json!("ended_incomplete"),
            "{}",
            last.weighing
        );
        gateway.stop();
        return;
    };

    // THE OPERATOR IS NAMED. Its write was marked on the started record in
    // the write's own transaction, so the mark is there after a kill as
    // after a stop: once the old start has ended incomplete, the marked
    // write owes its one turn.
    let later_ended = gateway.attention_settles_within(&binding_id, SETTLE_TIMEOUT, |read| {
        weighed_at(read, &later["revision"], 4)
    });
    thread::sleep(QUIET_WINDOW);
    gateway.print_run_facts(&site, scene, "at the end of the wait");
    let asked = writes_asked_for(&site.turns_asked_since(at_the_end));
    let old_notice_anywhere = site.requests_holding(at_the_end, HELD_MARKER);
    let last = gateway.attention_read(&binding_id);
    let no_witness_line = gateway.stderr_holds("holds no continuity witness");
    println!("{scene} requests after the restart, by the write each asks a turn for = {asked:?}");
    println!(
        "{scene} requests after the restart that hold the old notice anywhere = \
         {old_notice_anywhere}"
    );
    println!("{scene} the later write's turn ended within {SETTLE_TIMEOUT:?} = {later_ended}");
    println!("{scene} attention_weighing = {}", last.weighing);
    println!("{scene} attention_continuity = {}", last.continuity);
    println!("{scene} a log line of a handle that holds no witness = {no_witness_line}");

    assert!(
        !no_witness_line,
        "nothing asked the ledger on a handle that holds no witness\n{}",
        gateway.stderr_tail()
    );
    assert!(
        !asked.iter().any(|write| write.contains("old")),
        "(i) the old turn's request is not sent again after the restart: {asked:?}"
    );
    let starts = last.weighing["starts"].as_u64();
    assert!(
        starts == Some(3)
            || (starts == Some(4) && last.weighing["item_revision"] == later["revision"]),
        "(ii) no second start is recorded for the old attempt: {}",
        last.weighing
    );
    assert!(
        later_ended,
        "(iii) the later write's turn ends, four starts in all: {}\n{}",
        last.weighing,
        gateway.stderr_tail()
    );
    assert_eq!(
        last.weighing["verdict"],
        json!("up_to_date"),
        "{}",
        last.weighing
    );
    assert_eq!(
        asked,
        ["later"],
        "(iii) exactly one request after the restart, the later write's"
    );

    // (iv) The member still takes turns: a further write by the operator
    // gets its one. The marker of the incomplete end still stands, so only
    // a named write owes a turn; the operator's is one.
    let before = site.requests();
    let further = gateway.console_revise(door, &item["id"], FURTHER_MARKER);
    let fifth = gateway.attention_read_until(&binding_id, "the further write's turn end", |read| {
        weighed_at(read, &further["revision"], 5)
    });
    println!(
        "{scene} after a further write: attention_weighing = {}, attention_continuity = {}",
        fifth.weighing, fifth.continuity
    );
    assert_eq!(
        writes_asked_for(&site.turns_asked_since(before)),
        ["further"],
        "(iv) one turn for the operator's further write"
    );
    gateway.stop();
}

/// The scene above with the later write made by the stdio host, the first
/// launch ended by an ordinary stop.
#[test]
fn a_write_nobody_is_named_for_behind_an_outstanding_start_starts_nothing_after_an_ordinary_stop() {
    a_write_behind_an_outstanding_start(HostEnd::OrdinaryStop, LaterWriter::HostOverStdio);
}

/// The scene above with the later write made by the stdio host, the first
/// launch ended by a kill.
#[test]
fn a_write_nobody_is_named_for_behind_an_outstanding_start_starts_nothing_after_a_kill() {
    a_write_behind_an_outstanding_start(HostEnd::Kill, LaterWriter::HostOverStdio);
}

/// The scene above with the later write made by a person signed in to the
/// Console, the first launch ended by an ordinary stop.
#[test]
fn an_operators_write_behind_an_outstanding_start_gets_its_turn_once_after_an_ordinary_stop() {
    a_write_behind_an_outstanding_start(HostEnd::OrdinaryStop, LaterWriter::OperatorThroughConsole);
}

/// The scene above with the later write made by a person signed in to the
/// Console, the first launch ended by a kill.
#[test]
fn an_operators_write_behind_an_outstanding_start_gets_its_turn_once_after_a_kill() {
    a_write_behind_an_outstanding_start(HostEnd::Kill, LaterWriter::OperatorThroughConsole);
}

/// The description the operator's write gives the item in the row below.
const OPERATOR_MARKER: &str = "MARKER-OPERATOR a write through the Console door";

/// THE CONSOLE DOOR, BY ITSELF. An opted-in gateway serves the Console
/// over HTTP under JWT sign-in, with access control on and one person its
/// admin. That person writes a settled goal's item through `/console/rpc`:
/// the write is accepted and lands, and it gets exactly one turn, whose
/// request carries the write's own marker; the record then reads up to
/// date with three starts and three ends. A caller with no token, and a
/// person who signed in and whom the access configuration gives only the
/// view of agents, are refused the same write, and nothing of theirs
/// lands or starts a turn. The stdio host's own write still gets its turn
/// beside the door.
#[test]
fn a_signed_in_operators_write_through_the_console_door_gets_its_one_turn() {
    let site = Site::new();
    let host_config = site.write_host_config(&site.opted_in(Some(site.witness.path())));
    let door = Door::new(&site);
    let mut gateway = Gateway::boot_with("door", &site, &host_config, Some(&door));
    assert_eq!(gateway.ledger_start(), taken());
    let (item, binding_id) = gateway.settled_goal(&site, "written through the Console door");

    // Who is refused: no token, and a signed-in person with no grant.
    let now = gateway.call("meta/workgraph/get", json!({ "id": item["id"] }));
    let attempt = json!({
        "id": item["id"],
        "expected_revision": now["item"]["revision"],
        "description": "a write that is refused"
    });
    let unsigned = gateway.console_rpc(&door, None, "meta/workgraph/update", attempt.clone());
    let ungranted = gateway.console_rpc(&door, Some(BYSTANDER), "meta/workgraph/update", attempt);
    println!(
        "CONSOLE DOOR a write with no token = HTTP {} {}",
        unsigned.0, unsigned.1
    );
    println!(
        "CONSOLE DOOR a write by a signed-in person with no grant = HTTP {} {}",
        ungranted.0, ungranted.1
    );
    for (who, answer) in [("no token", &unsigned), ("no grant", &ungranted)] {
        assert!(
            answer.1.get("result").is_none(),
            "[{who}] the write is refused: HTTP {} {}",
            answer.0,
            answer.1
        );
    }
    thread::sleep(QUIET_WINDOW);
    let untouched = gateway.call("meta/workgraph/get", json!({ "id": item["id"] }));
    assert_eq!(
        untouched["item"]["revision"], now["item"]["revision"],
        "a refused write does not land: {untouched}"
    );
    assert_eq!(site.notice_requests(), 2, "a refused write starts no turn");

    // The operator.
    let who = gateway.console_rpc(&door, Some(OPERATOR), "meta/console/whoami", json!({}));
    println!(
        "CONSOLE DOOR whoami of the operator = HTTP {} {}",
        who.0, who.1
    );
    let before = site.requests();
    let written = gateway.console_revise(&door, &item["id"], OPERATOR_MARKER);
    assert_eq!(written["description"], json!(OPERATOR_MARKER), "{written}");
    let ended =
        gateway.attention_read_until(&binding_id, "the operator's write's turn end", |read| {
            weighed_at(read, &written["revision"], 3)
        });
    println!(
        "CONSOLE DOOR after the operator's write: attention_weighing = {}, attention_continuity = {}",
        ended.weighing, ended.continuity
    );
    assert_eq!(
        ended.weighing["verdict"],
        json!("up_to_date"),
        "{}",
        ended.weighing
    );
    assert_carried(&ended, 3, 3);
    let (http_status, answer) = gateway.console_rpc(
        &door,
        Some(OPERATOR),
        "meta/workgraph/goal/status",
        json!({ "binding_id": binding_id }),
    );
    assert_eq!(http_status, 200);
    let continuity = &answer["result"]["attention_continuity"];
    assert_eq!(continuity["verdict"], json!("carried"));
    assert_eq!(continuity["ledger_epoch"], ended.continuity["ledger_epoch"]);
    assert_eq!(continuity["witness"]["names_ledger"], json!(true));
    for key in ["ledger_starts", "ledger_resolutions"] {
        assert!(continuity.get(key).is_none(), "Console returned {key}");
    }
    for key in ["starts", "resolutions"] {
        assert!(
            continuity["witness"].get(key).is_none(),
            "Console returned witness {key}"
        );
    }
    assert_eq!(
        answer["result"]["attention_weighing"]["starts"],
        json!(3),
        "the binding's own count is unchanged"
    );
    thread::sleep(QUIET_WINDOW);
    assert_eq!(
        site.requests(),
        before + 1,
        "exactly one request for the operator's write"
    );
    assert_eq!(
        site.turns_asked_since(before)
            .iter()
            .filter(|turn| turn.contains(OPERATOR_MARKER))
            .count(),
        1,
        "and it asks a turn for that write"
    );

    // The stdio host's write beside the door.
    let further = gateway.revise(&item["id"], FURTHER_MARKER);
    let fourth = gateway.attention_read_until(&binding_id, "the host's write's turn end", |read| {
        weighed_at(read, &further["revision"], 4)
    });
    assert_carried(&fourth, 4, 4);
    gateway.stop();
}

/// THE RECEIPT'S TIME IS THE HOST'S CLOCK READING. A goal the store held
/// before the host opted in is recorded "unresolved" at the first opted-in
/// start, and opens only by an operator's reconciliation. An access admin
/// signed in to the Console reconciles that one record through
/// `/console/rpc` (`meta/workgraph/attention/reconcile`): the statement
/// names what the admin read (the binding's revision, the item's revision,
/// the record's start count) and a reason. The goal status read then shows
/// the receipt: the admin as its principal (the signed-in person, never a
/// parameter), the reason, the value the record was reconciled from, and
/// the time of the act (`at`), which lies between the row's own clock
/// readings before and after the request. A second read answers the same
/// instant, and so does the next launch. A signed-in person who is no
/// access admin is refused the same statement and leaves no receipt.
#[test]
fn a_reconciliation_through_the_console_door_keeps_the_time_of_its_act() {
    let site = Site::new();
    let off = site.write_host_config("");
    let mut gateway = Gateway::boot("off", &site, &off);
    let (_, older) = gateway.claimed_goal(IDENTITY, "made before the host opted in");
    gateway.stop();

    let door = Door::new(&site);
    let on = site.write_host_config(&site.opted_in(Some(site.witness.path())));
    let mut gateway = Gateway::boot_with("on", &site, &on, Some(&door));
    assert_eq!(gateway.ledger_start(), taken());
    let closed = gateway.attention_read_after_the_pass(&older);
    assert_eq!(closed.decision(), "unresolved", "{}", closed.start_pass);
    assert_eq!(
        closed.weighing["reconciliations"],
        json!([]),
        "{}",
        closed.weighing
    );

    let status = gateway.call("meta/workgraph/goal/status", json!({ "binding_id": older }));
    let statement = json!({
        "binding_id": older,
        "expected_revision": status["attention"]["machine_state"]["revision"],
        "item_revision": status["item"]["revision"],
        "starts": status["attention_weighing"]["starts"],
        "reason": "adopted after the host opted in"
    });
    let refused = gateway.console_rpc(
        &door,
        Some(BYSTANDER),
        "meta/workgraph/attention/reconcile",
        statement.clone(),
    );
    println!(
        "RECEIPT TIME a person who is no access admin = HTTP {} {}",
        refused.0, refused.1
    );
    assert!(refused.1.get("result").is_none(), "{}", refused.1);
    let untouched = gateway.attention_read(&older);
    assert_eq!(
        untouched.weighing["reconciliations"],
        json!([]),
        "a refused statement leaves no receipt: {}",
        untouched.weighing
    );

    let before = chrono::Utc::now();
    let reconciled = gateway.console_rpc(
        &door,
        Some(OPERATOR),
        "meta/workgraph/attention/reconcile",
        statement,
    );
    let after = chrono::Utc::now();
    println!(
        "RECEIPT TIME the admin's reconciliation = HTTP {} {}",
        reconciled.0, reconciled.1
    );
    assert!(
        reconciled.1["result"]["reconciled"].is_object(),
        "the admin's reconciliation is taken: HTTP {} {}\n{}",
        reconciled.0,
        reconciled.1,
        gateway.stderr_tail()
    );

    let read = gateway.attention_read(&older);
    println!("RECEIPT TIME attention_weighing = {}", read.weighing);
    let receipts = read.weighing["reconciliations"]
        .as_array()
        .unwrap_or_else(|| panic!("the read lists the receipts: {}", read.weighing))
        .clone();
    assert_eq!(receipts.len(), 1, "one act, one receipt: {}", read.weighing);
    let receipt = &receipts[0];
    assert!(
        receipt["principal"]
            .as_str()
            .is_some_and(|principal| principal.contains(OPERATOR)),
        "the receipt names the signed-in admin: {receipt}"
    );
    assert_eq!(
        receipt["reason"],
        json!("adopted after the host opted in"),
        "{receipt}"
    );
    assert_eq!(receipt["reconciled_from"], json!("unresolved"), "{receipt}");
    let at = receipt["at"]
        .as_str()
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .unwrap_or_else(|| panic!("the receipt's time is an RFC 3339 instant: {receipt}"))
        .with_timezone(&chrono::Utc);
    println!("RECEIPT TIME before = {before:?}, at = {at:?}, after = {after:?}");
    assert!(
        before <= at && at <= after,
        "the receipt's time is the host's clock reading at the act: \
         {before:?} <= {at:?} <= {after:?}"
    );
    let again = gateway.attention_read(&older);
    assert_eq!(
        again.weighing["reconciliations"], read.weighing["reconciliations"],
        "a second read answers the same receipt"
    );
    gateway.stop();

    let mut gateway = Gateway::boot_with("on again", &site, &on, Some(&door));
    let later = gateway.attention_read_after_the_pass(&older);
    assert_eq!(
        later.weighing["reconciliations"], read.weighing["reconciliations"],
        "the next launch reads the same receipt, its time included: {}",
        later.weighing
    );
    gateway.stop();
    assert_eq!(
        site.notice_requests(),
        0,
        "a reconciliation starts no turn: the record stands at the item's revision"
    );
}
