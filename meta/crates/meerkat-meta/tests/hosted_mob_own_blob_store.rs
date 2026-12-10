//! A mob the host creates beside its launch mob keeps its blobs in a store
//! of its own, through the REAL stdio gateway.
//!
//! A persistent gateway is launched with a loopback chat-completions model
//! that keeps every request it is sent. Its host creates a second mob
//! through `meta/mobs/create` and one long-term agent in it through
//! `meta/identity/create`. The host then sends one turn with an image to
//! the second mob's agent and one turn with another image to the launch
//! mob's agent, through `meta/send`.
//!
//! The row reads the gateway's state directory. The launch's blob store
//! (`<state>/blobs`) holds the launch mob's image and nothing of the second
//! mob's: a reader of the launch's store that knows the second mob's
//! image's address (which is its content's) finds no blob there. The second
//! mob's image is in that mob's own store
//! (`<state>/hosted-mobs.d/<the mob's segment>/blobs`), which holds nothing
//! of the launch mob's. Each agent's model request carries its own image,
//! read back from the store it was written to.
//!
//! Every holder of the gateway's one store is on the way of these two
//! turns: the runtime machine's driver (it keeps the admitted input's
//! image), the session service (it keeps the transcript's) and the agent
//! (it reads the image back for the model).
//!
//! A second row destroys the second mob through `meta/mobs/destroy`: its
//! blob directory is gone when the destroy answered, and a mob created
//! under the id starts with none and reads no blob of the earlier mob's.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use meerkat_meta::MetaStorageLayout;
use serde_json::{Value, json};

#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

const LAUNCH_MOB: &str = "own-blobs-launch";
const SECOND_MOB: &str = "own-blobs-second";
const MODEL: &str = "own-blobs-model";
const PROFILE: &str = "worker";

/// The launch mob's one roster agent.
const OF_THE_LAUNCH_MOB: &str = "launch-clerk";
/// The second mob's agent.
const OF_THE_SECOND_MOB: &str = "second-clerk";

const TURN_OF_THE_LAUNCH_MOB: &str = "LAUNCH-TURN say what you see";
const TURN_OF_THE_SECOND_MOB: &str = "SECOND-TURN say what you see";
/// A turn of the launch mob's agent that names its own mob's image by its
/// address, and one that names the second mob's image by its address.
const TURN_BY_ITS_OWN_ADDRESS: &str = "OWN-ADDRESS-TURN say what you see";
const TURN_BY_THE_OTHER_ADDRESS: &str = "OTHER-ADDRESS-TURN say what you see";
/// The turns of the mob created under a destroyed mob's id: one with an
/// image of its own, and one that names the destroyed mob's image by its
/// address.
const TURN_OF_THE_LATER_MOB: &str = "LATER-TURN say what you see";
const TURN_BY_THE_EARLIER_ADDRESS: &str = "EARLIER-ADDRESS-TURN say what you see";

/// Two PNG files of one pixel each, base64: two contents, so two addresses.
const IMAGE_OF_THE_LAUNCH_MOB: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
const IMAGE_OF_THE_SECOND_MOB: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";

/// The directory, below a launch's state directory, that holds what each
/// mob its host creates beside the launch mob keeps for itself.
const HOSTED_MOBS_DIR: &str = "hosted-mobs.d";

/// Hang detectors, not latency bounds.
const INIT_WAIT: Duration = Duration::from_mins(3);
const ANSWER_WAIT: Duration = Duration::from_mins(2);
const EXIT_WAIT: Duration = Duration::from_mins(1);

/// A mob of one profile on the loopback model, whose agents run turn by
/// turn.
fn mob_config(mob_id: &str) -> String {
    format!(
        r#"
[mob]
id = "{mob_id}"

[profiles.{PROFILE}]
model = "{MODEL}"
provider = "self_hosted"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.{PROFILE}.tools]
comms = true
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

/// The host's configuration: the loopback model, which takes images, bound
/// in the realm of each of the two mobs.
fn host_config_text(base_url: &str) -> String {
    let mut config = format!(
        r#"
[self_hosted]
default_model = "{MODEL}"

[self_hosted.servers.loop]
base_url = "{base_url}"

[self_hosted.models."{MODEL}"]
server = "loop"
remote_model = "{MODEL}"
display_name = "Own blob store test model"
family = "{MODEL}"
vision = true
"#
    );
    config.push_str(&realm_binding("global"));
    config.push_str(&realm_binding(&format!("mob.{LAUNCH_MOB}")));
    config.push_str(&realm_binding(&format!("mob.{SECOND_MOB}")));
    config
}

// ---------------------------------------------------------------------------
// Loopback model that keeps every request
// ---------------------------------------------------------------------------

/// A streamed answer that ends the turn.
const DONE_REPLY: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"done\"}}]}\n\n\
                          data: {\"choices\":[{\"finish_reason\":\"stop\"}],\
                          \"usage\":{\"prompt_tokens\":10,\"completion_tokens\":1}}\n\n\
                          data: [DONE]\n\n";

struct Model {
    base_url: String,
    requests: Arc<Mutex<Vec<Value>>>,
}

async fn chat_completions(
    axum::extract::State(requests): axum::extract::State<Arc<Mutex<Vec<Value>>>>,
    axum::Json(request): axum::Json<Value>,
) -> impl axum::response::IntoResponse {
    requests.lock().unwrap().push(request);
    ([("content-type", "text/event-stream")], DONE_REPLY)
}

async fn models() -> impl axum::response::IntoResponse {
    axum::Json(json!({ "data": [] }))
}

impl Model {
    fn start() -> Self {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let state = Arc::clone(&requests);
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
        }
    }

    /// Every request the model was sent that holds `turn_text`, each as one
    /// JSON text.
    fn requests_of(&self, turn_text: &str) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(Value::to_string)
            .filter(|request| request.contains(turn_text))
            .collect()
    }

    /// The first request the model was sent that holds `turn_text`, as one
    /// JSON text: the first model request of the turn with that text.
    fn first_request_of(&self, turn_text: &str) -> String {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .map(Value::to_string)
            .find(|request| request.contains(turn_text))
            .unwrap_or_else(|| {
                panic!(
                    "the model was sent no request that holds {turn_text:?}; it was sent {}",
                    requests.len()
                )
            })
    }
}

// ---------------------------------------------------------------------------
// Child gateway process
// ---------------------------------------------------------------------------

struct Gateway {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    stderr: Arc<Mutex<Vec<String>>>,
    next_id: u64,
}

impl Gateway {
    fn spawn(scratch: &Path) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rpc_gateway"));
        command
            .arg("--persistent")
            .current_dir(scratch)
            .env("XDG_STATE_HOME", scratch.join("xdg-state"))
            .env("XDG_CONFIG_HOME", scratch.join("xdg-config"))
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
            "RKAT_SELF_HOSTED_API_KEY",
        ] {
            command.env_remove(name);
        }
        let mut child = command.spawn().expect("spawn rpc_gateway --persistent");
        let stdin = child.stdin.take().expect("gateway stdin");
        let stdout = child.stdout.take().expect("gateway stdout");
        let child_stderr = child.stderr.take().expect("gateway stderr");
        let (tx, lines) = mpsc::channel();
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
                if sink.len() < 20_000 {
                    sink.push(line);
                }
            }
        });
        Self {
            child,
            stdin: Some(stdin),
            lines,
            stderr,
            next_id: 0,
        }
    }

    /// A gateway launched on `state` with the loopback model of
    /// `host_config` and an identity policy that lets its host create
    /// agents.
    fn launched(scratch: &Path, state: &Path, host_config: &Path) -> Self {
        let mut gateway = Self::spawn(scratch);
        let launched = gateway.answer_to(
            "meta/init",
            json!({
                "persistent_state": state,
                "mob_config": mob_config(LAUNCH_MOB),
                "has_roster_provider": true,
                "runtime_options": {
                    "meerkat_config_path": host_config,
                    "identity_creation": {
                        "enabled": true,
                        "approval": {
                            "rules": [{ "change": ["create"], "outcome": { "kind": "allow" } }]
                        }
                    },
                }
            }),
            INIT_WAIT,
        );
        assert!(
            launched.get("error").is_none(),
            "the launch is accepted: {launched}\n{}",
            gateway.stderr_tail()
        );
        gateway
    }

    fn send(&mut self, message: &Value) {
        let stdin = self.stdin.as_mut().expect("gateway stdin remains open");
        writeln!(stdin, "{message}").expect("write");
        stdin.flush().expect("flush");
    }

    fn stderr_tail(&self) -> String {
        let Ok(sink) = self.stderr.lock() else {
            return "[stderr unavailable]".to_string();
        };
        let start = sink.len().saturating_sub(80);
        format!("--- gateway stderr ---\n{}", sink[start..].join("\n"))
    }

    /// The gateway's request to its host is answered as the SDK host of
    /// the row answers: the launch mob's roster is one agent, and the host
    /// has no other provider.
    fn answer_callback(&mut self, message: &Value) {
        let (Some(asked), Some(id)) = (
            message.get("method").and_then(Value::as_str),
            message.get("id").cloned(),
        ) else {
            return;
        };
        let answer = match asked {
            "callback/roster_provider/roster" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": [{
                    "identity": OF_THE_LAUNCH_MOB,
                    "profile": PROFILE,
                    "addressability": "addressable",
                    "display_name": null,
                    "labels": {},
                    "context": null,
                    "additional_instructions": []
                }],
            }),
            other => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("no handler for {other}") },
            }),
        };
        self.send(&answer);
    }

    /// One request and its answer, error or not.
    fn answer_to(&mut self, method: &str, params: Value, wait: Duration) -> Value {
        self.next_id += 1;
        let id = format!("r{}", self.next_id);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let start = Instant::now();
        loop {
            let remaining = wait.saturating_sub(start.elapsed());
            let line = self.lines.recv_timeout(remaining).unwrap_or_else(|_| {
                panic!(
                    "no answer to {method} within {wait:?}\n{}",
                    self.stderr_tail()
                )
            });
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if message["id"] == json!(id) && message.get("method").is_none() {
                return message;
            }
            self.answer_callback(&message);
        }
    }

    /// The result of a request that must succeed.
    fn result(&mut self, method: &str, params: Value) -> Value {
        let answer = self.answer_to(method, params, ANSWER_WAIT);
        assert!(
            answer.get("error").is_none(),
            "{method} succeeds: {answer}\n{}",
            self.stderr_tail()
        );
        answer["result"].clone()
    }

    /// One tracked turn of the agent `name` of the mob `mob` (the launch
    /// mob when none is named) with the text `text` and the image `image`,
    /// waited until it completes.
    fn image_turn(&mut self, mob: Option<&str>, name: &str, text: &str, image: &str) {
        let mut send = json!({
            "identity": name,
            "content": [
                { "type": "text", "text": text },
                { "type": "image", "media_type": "image/png", "source": "inline", "data": image },
            ],
            "track_turn": true,
        });
        let mut wait = json!({ "identity": name, "timeout_ms": 90_000 });
        if let Some(mob) = mob {
            send["mob_id"] = json!(mob);
            wait["mob_id"] = json!(mob);
        }
        let sent = self.result("meta/send", send);
        let ticket = sent["turn"]["ticket"]
            .as_str()
            .unwrap_or_else(|| panic!("an untracked turn: {sent}"))
            .to_string();
        wait["ticket"] = json!(ticket);
        let waited = self.result("meta/wait_for_turn", wait);
        assert_eq!(
            waited["state"],
            json!("completed"),
            "the turn {text:?} of {name} completes: {waited}\n{}",
            self.stderr_tail()
        );
    }

    /// One tracked turn of the agent `name` of the mob `mob` (the launch
    /// mob when none is named) with the text `text` and a reference to the
    /// blob at `address`, waited until it ends: what the send or the wait
    /// answered, as one text.
    fn reference_turn(
        &mut self,
        mob: Option<&str>,
        name: &str,
        text: &str,
        address: &str,
    ) -> String {
        let mut send = json!({
            "identity": name,
            "content": [
                { "type": "text", "text": text },
                {
                    "type": "image",
                    "media_type": "image/png",
                    "source": "blob",
                    "blob_id": address,
                },
            ],
            "track_turn": true,
        });
        let mut wait = json!({ "identity": name, "timeout_ms": 90_000 });
        if let Some(mob) = mob {
            send["mob_id"] = json!(mob);
            wait["mob_id"] = json!(mob);
        }
        let sent = self.answer_to("meta/send", send, ANSWER_WAIT);
        let Some(ticket) = sent["result"]["turn"]["ticket"].as_str() else {
            return format!("the send answered {sent}");
        };
        wait["ticket"] = json!(ticket);
        let waited = self.answer_to("meta/wait_for_turn", wait, ANSWER_WAIT);
        match waited["result"]["state"].as_str() {
            Some(state) => state.to_string(),
            None => format!("the wait answered {waited}"),
        }
    }

    /// The shutdown handshake, which must complete its cleanup, then the
    /// exit: no process holds the state directory afterwards.
    fn shut_down(mut self, context: &str) {
        let shutdown = self.answer_to("meta/shutdown", json!({}), INIT_WAIT);
        gateway_shutdown::assert_persistent_shutdown_completed(
            &shutdown,
            &format!("{context}\n{}", self.stderr_tail()),
        );
        drop(self.stdin.take());
        let start = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("poll gateway exit") {
                break status;
            }
            assert!(
                start.elapsed() < EXIT_WAIT,
                "{context}: the gateway did not exit within {EXIT_WAIT:?}\n{}",
                self.stderr_tail()
            );
            while let Ok(line) = self.lines.try_recv() {
                if let Ok(message) = serde_json::from_str::<Value>(line.trim()) {
                    self.answer_callback(&message);
                }
            }
            thread::sleep(Duration::from_millis(25));
        };
        assert!(
            status.success(),
            "{context}: exit status {status}\n{}",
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

// ---------------------------------------------------------------------------
// The stores, read on disk
// ---------------------------------------------------------------------------

/// The address of the image `image`: its content's.
fn address_of(image: &str) -> meerkat_core::BlobId {
    meerkat_core::blob::content_blob_id("image/png", image)
}

/// The file a blob store rooted at `root` keeps the bytes of the image
/// `image` in: its address is its content's, so it is known without the
/// store.
fn object_of(root: &Path, image: &str) -> PathBuf {
    let address = address_of(image);
    let key = address
        .as_str()
        .strip_prefix("sha256:")
        .expect("a content address");
    root.join("objects").join(format!("{key}.bin"))
}

/// Every file below `root`, as paths relative to it (none when `root` does
/// not exist).
fn files_below(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if let Ok(relative) = path.strip_prefix(root) {
                found.push(relative.display().to_string());
            }
        }
    }
    found.sort();
    found
}

/// A host creates a second mob beside its launch mob through the gateway,
/// and an agent in it. An agent of each mob takes one turn with an image of
/// its own. The launch's blob store holds the launch mob's image and no
/// object of the second mob's image's address; the second mob's own store,
/// a directory of that mob's below the state directory, holds the second
/// mob's image and no object of the launch mob's. Each agent's model request
/// carries its own image.
#[test]
fn a_mob_created_beside_the_launch_mob_keeps_its_images_out_of_the_launchs_blob_store_through_a_real_gateway()
 {
    let model = Model::start();
    let scratch = tempfile::tempdir().expect("scratch tempdir");
    let state = scratch.path().join("state");
    let host_config = scratch.path().join("host-config.toml");
    std::fs::write(&host_config, host_config_text(&model.base_url)).expect("write host config");
    let layout = MetaStorageLayout::with_injected_roots(state.clone(), None);
    let of_the_launch = layout.blob_root();
    let of_the_second_mob = state.join(HOSTED_MOBS_DIR).join(SECOND_MOB).join("blobs");

    let mut gateway = Gateway::launched(scratch.path(), &state, &host_config);
    let created = gateway.result(
        "meta/mobs/create",
        json!({ "mob_config": mob_config(SECOND_MOB) }),
    );
    assert_eq!(created["mob"]["mob_id"], json!(SECOND_MOB), "{created}");
    let agent = gateway.result(
        "meta/identity/create",
        json!({
            "mob_id": SECOND_MOB,
            "request_id": "create-second-clerk",
            "agents": [{ "name": OF_THE_SECOND_MOB, "profile": PROFILE }],
        }),
    );
    assert_eq!(
        agent["outcome"],
        json!("done"),
        "the host creates the second mob's agent: {agent}"
    );
    assert!(
        !of_the_second_mob.exists(),
        "a mob that stored no blob has no blob directory: {}",
        of_the_second_mob.display()
    );

    gateway.image_turn(
        Some(SECOND_MOB),
        OF_THE_SECOND_MOB,
        TURN_OF_THE_SECOND_MOB,
        IMAGE_OF_THE_SECOND_MOB,
    );
    gateway.image_turn(
        None,
        OF_THE_LAUNCH_MOB,
        TURN_OF_THE_LAUNCH_MOB,
        IMAGE_OF_THE_LAUNCH_MOB,
    );
    // A blob is read by its address, and an address is its content's. The
    // launch mob's agent is sent a reference to its own mob's image: the
    // turn completes, and the model is sent the image again. Then it is
    // sent a reference to the second mob's image: its session reads its
    // own mob's store, where that address names nothing.
    let by_its_own_address = gateway.reference_turn(
        None,
        OF_THE_LAUNCH_MOB,
        TURN_BY_ITS_OWN_ADDRESS,
        address_of(IMAGE_OF_THE_LAUNCH_MOB).as_str(),
    );
    let by_the_other_address = gateway.reference_turn(
        None,
        OF_THE_LAUNCH_MOB,
        TURN_BY_THE_OTHER_ADDRESS,
        address_of(IMAGE_OF_THE_SECOND_MOB).as_str(),
    );
    gateway.shut_down("the launch in which an agent of each mob took a turn with an image");

    assert_eq!(
        by_its_own_address, "completed",
        "a reference to an image of the agent's own mob is read"
    );
    let of_its_own_address = model.first_request_of(TURN_BY_ITS_OWN_ADDRESS);
    assert!(
        of_its_own_address.matches(IMAGE_OF_THE_LAUNCH_MOB).count() >= 2,
        "the model is sent the launch mob's image again, for the reference: once from the \
         first turn, once for the reference"
    );
    assert_ne!(
        by_the_other_address, "completed",
        "a reference to another mob's image names nothing in the agent's own mob's store"
    );
    for request in model.requests_of(TURN_BY_THE_OTHER_ADDRESS) {
        assert!(
            !request.contains(IMAGE_OF_THE_SECOND_MOB),
            "the launch mob's agent's model request carries nothing of the second mob's \
             image, though the request named its address ({by_the_other_address})"
        );
    }

    let in_the_launch_store = files_below(&of_the_launch);
    let in_the_second_mobs_store = files_below(&of_the_second_mob);
    let what_is_stored = format!(
        "the launch's store ({}): {in_the_launch_store:?}\nthe second mob's store ({}): \
         {in_the_second_mobs_store:?}",
        of_the_launch.display(),
        of_the_second_mob.display()
    );
    assert!(
        object_of(&of_the_second_mob, IMAGE_OF_THE_SECOND_MOB).is_file(),
        "the second mob's image is in that mob's own store\n{what_is_stored}"
    );
    assert!(
        !object_of(&of_the_launch, IMAGE_OF_THE_SECOND_MOB).exists(),
        "the launch's store holds no object of the second mob's image's address\n{what_is_stored}"
    );
    assert!(
        object_of(&of_the_launch, IMAGE_OF_THE_LAUNCH_MOB).is_file(),
        "the launch mob's image is in the launch's store, as before\n{what_is_stored}"
    );
    assert!(
        !object_of(&of_the_second_mob, IMAGE_OF_THE_LAUNCH_MOB).exists(),
        "the second mob's store holds no object of the launch mob's image's address\n\
         {what_is_stored}"
    );

    let of_the_second_mobs_turn = model.first_request_of(TURN_OF_THE_SECOND_MOB);
    assert!(
        of_the_second_mobs_turn.contains(IMAGE_OF_THE_SECOND_MOB),
        "the second mob's agent's model request carries its image, read back from its mob's \
         store"
    );
    assert!(
        !of_the_second_mobs_turn.contains(IMAGE_OF_THE_LAUNCH_MOB),
        "the second mob's agent's model request carries nothing of the launch mob's image"
    );
    let of_the_launch_mobs_turn = model.first_request_of(TURN_OF_THE_LAUNCH_MOB);
    assert!(
        of_the_launch_mobs_turn.contains(IMAGE_OF_THE_LAUNCH_MOB),
        "the launch mob's agent's model request carries its image"
    );
}

/// The host creates the second mob and its agent on `gateway`.
fn create_the_second_mob_and_its_agent(gateway: &mut Gateway, request_id: &str) {
    let created = gateway.result(
        "meta/mobs/create",
        json!({ "mob_config": mob_config(SECOND_MOB) }),
    );
    assert_eq!(created["mob"]["mob_id"], json!(SECOND_MOB), "{created}");
    let agent = gateway.result(
        "meta/identity/create",
        json!({
            "mob_id": SECOND_MOB,
            "request_id": request_id,
            "agents": [{ "name": OF_THE_SECOND_MOB, "profile": PROFILE }],
        }),
    );
    assert_eq!(
        agent["outcome"],
        json!("done"),
        "the host creates the second mob's agent: {agent}"
    );
}

/// A host creates a second mob, whose agent takes a turn with an image, and
/// destroys the mob through `meta/mobs/destroy`, asked once. Three
/// observations of the gateway's state directory and of its model:
/// 1. after the destroy answered and BEFORE any create under the id, the
///    mob's blob directory is gone;
/// 2. a mob then created under the same id, with an agent of its own, has no
///    blob directory until it stores a blob, and after its agent's turn with
///    another image its store holds that image and no object of the earlier
///    mob's image's address;
/// 3. the later mob's agent, sent a reference to the earlier mob's image by
///    its address, is sent nothing of that image.
#[test]
fn a_destroy_through_a_real_gateway_removes_the_mobs_blob_directory_and_a_mob_created_under_its_id_starts_with_none()
 {
    let model = Model::start();
    let scratch = tempfile::tempdir().expect("scratch tempdir");
    let state = scratch.path().join("state");
    let host_config = scratch.path().join("host-config.toml");
    std::fs::write(&host_config, host_config_text(&model.base_url)).expect("write host config");
    let of_the_second_mob = state.join(HOSTED_MOBS_DIR).join(SECOND_MOB).join("blobs");

    let mut gateway = Gateway::launched(scratch.path(), &state, &host_config);
    create_the_second_mob_and_its_agent(&mut gateway, "create-second-clerk");
    gateway.image_turn(
        Some(SECOND_MOB),
        OF_THE_SECOND_MOB,
        TURN_OF_THE_SECOND_MOB,
        IMAGE_OF_THE_SECOND_MOB,
    );
    assert!(
        object_of(&of_the_second_mob, IMAGE_OF_THE_SECOND_MOB).is_file(),
        "the second mob's image is in that mob's own store before the destroy: {:?}",
        files_below(&of_the_second_mob)
    );

    // The destroy, asked once: its first answer is the report.
    let destroyed = gateway.result("meta/mobs/destroy", json!({ "mob_id": SECOND_MOB }));
    assert!(
        destroyed["destroy_report"].is_object(),
        "the destroy answers its report: {destroyed}"
    );

    // OBSERVATION 1: after the destroy and before any create under the id.
    assert!(
        !of_the_second_mob.exists(),
        "a destroyed mob's blob directory is gone when the destroy answered: {:?}\n{}",
        files_below(&of_the_second_mob),
        gateway.stderr_tail()
    );

    // OBSERVATION 2: a mob created under the id starts with no blob.
    create_the_second_mob_and_its_agent(&mut gateway, "create-later-clerk");
    assert!(
        !of_the_second_mob.exists(),
        "a mob created under a destroyed mob's id has no blob directory until it stores a blob"
    );
    gateway.image_turn(
        Some(SECOND_MOB),
        OF_THE_SECOND_MOB,
        TURN_OF_THE_LATER_MOB,
        IMAGE_OF_THE_LAUNCH_MOB,
    );
    let in_the_later_mobs_store = files_below(&of_the_second_mob);
    assert!(
        object_of(&of_the_second_mob, IMAGE_OF_THE_LAUNCH_MOB).is_file(),
        "the later mob's image is in the store of the mob of that id: \
         {in_the_later_mobs_store:?}"
    );
    assert!(
        !object_of(&of_the_second_mob, IMAGE_OF_THE_SECOND_MOB).exists(),
        "the later mob's store holds no object of the earlier mob's image's address: \
         {in_the_later_mobs_store:?}"
    );

    // OBSERVATION 3: the earlier mob's image, named by its address.
    let by_the_earlier_address = gateway.reference_turn(
        Some(SECOND_MOB),
        OF_THE_SECOND_MOB,
        TURN_BY_THE_EARLIER_ADDRESS,
        address_of(IMAGE_OF_THE_SECOND_MOB).as_str(),
    );
    gateway.shut_down("the launch in which a mob was destroyed and one created under its id");

    assert_ne!(
        by_the_earlier_address, "completed",
        "a reference to the destroyed mob's image names nothing in the later mob's store"
    );
    for request in model.requests_of(TURN_BY_THE_EARLIER_ADDRESS) {
        assert!(
            !request.contains(IMAGE_OF_THE_SECOND_MOB),
            "the later mob's agent's model request carries nothing of the destroyed mob's \
             image, though the request named its address ({by_the_earlier_address})"
        );
    }
    let of_the_later_mobs_turn = model.first_request_of(TURN_OF_THE_LATER_MOB);
    assert!(
        of_the_later_mobs_turn.contains(IMAGE_OF_THE_LAUNCH_MOB),
        "the later mob's agent's model request carries its own image"
    );
    assert!(
        !of_the_later_mobs_turn.contains(IMAGE_OF_THE_SECOND_MOB),
        "the later mob's agent's model request carries nothing of the destroyed mob's image"
    );
}

// ---------------------------------------------------------------------------
// Every gateway launch composes the stores
// ---------------------------------------------------------------------------

/// The rows above run the stdio gateway. The HTTP gateway composes the same
/// set: each launch of each gateway binary makes the host's blob stores
/// over its launch store, takes that set's Core face as its Core blob store
/// and gives the set to its launch's spec. A launch that kept a plain store
/// would keep every mob's blobs in it.
#[test]
fn every_launch_of_both_gateways_composes_the_hosts_blob_stores() {
    for source in ["src/rpc_gateway.rs", "src/bin/meta_gateway.rs"] {
        let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(source))
            .unwrap_or_else(|error| panic!("read {source}: {error}"));
        let made = text.matches("HostBlobStores::over_directory(").count()
            + text.matches("HostBlobStores::in_memory(").count();
        let faces = text
            .matches("let blob_store: Arc<dyn meerkat_core::BlobStore> = host_blob_stores.core();")
            .count();
        let given = text
            .matches("spec = spec.with_host_blob_stores(host_blob_stores);")
            .count();
        assert_eq!(
            (made, faces, given),
            (2, 2, 2),
            "{source}: its persistent and its in-memory launch each make the stores, take \
             their Core face as the launch's blob store and give the stores to the spec"
        );
    }
}
