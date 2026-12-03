#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

//! The console gateway composes the WorkGraph pursuit for its launch mob.
//!
//! The observable is the shipped `meta_gateway` binary over a state
//! directory of its own, started twice on the same files and driven over
//! its real HTTP console RPC. The first launch seats a member and binds a
//! goal to it; the second launch loads the mob, and the launch's pursuit
//! asks the WorkGraph's one start entry once about the member's binding.
//!
//! The host configuration does not name the opt-in key, so the lifecycle
//! machine answers "opted out": nothing is handed over, the WorkGraph file
//! gets no weighing ledger and the member takes no turn. No provider key is
//! in the gateway's environment; the member's model is a self-hosted server
//! on a loopback port this test listens on and never answers.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;

const MOB_ID: &str = "console-pursuit-host-start";
const MODEL: &str = "console-pursuit-host-start-model";
const MEMBER: &str = "pursuer";

const INIT_TIMEOUT: Duration = Duration::from_mins(3);
const EXIT_TIMEOUT: Duration = Duration::from_mins(1);
const PASS_TIMEOUT: Duration = Duration::from_mins(1);

/// Every provider key variable a gateway reads from its environment.
const PROVIDER_KEY_VARIABLES: [&str; 7] = [
    "RKAT_ANTHROPIC_API_KEY",
    "ANTHROPIC_API_KEY",
    "RKAT_OPENAI_API_KEY",
    "OPENAI_API_KEY",
    "RKAT_GEMINI_API_KEY",
    "GEMINI_API_KEY",
    "RKAT_SELF_HOSTED_API_KEY",
];

/// A loopback listener standing for the member's model: it counts the
/// connections made to it and answers none.
struct SilentModel {
    port: u16,
    connections: Arc<AtomicUsize>,
}

impl SilentModel {
    fn listen() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind the loopback model");
        let port = listener.local_addr().expect("loopback address").port();
        let connections = Arc::new(AtomicUsize::new(0));
        std::thread::spawn({
            let connections = Arc::clone(&connections);
            move || {
                let mut held = Vec::new();
                for socket in listener.incoming().flatten() {
                    connections.fetch_add(1, Ordering::SeqCst);
                    held.push(socket);
                }
            }
        });
        Self { port, connections }
    }
}

/// The workspace's `config/mob.toml`: one turn-driven profile on the
/// loopback model.
fn write_mob_toml(workspace: &Path) {
    let config = workspace.join("config");
    std::fs::create_dir_all(&config).expect("config dir");
    std::fs::write(
        config.join("mob.toml"),
        format!(
            "[mob]\nid = \"{MOB_ID}\"\n\n[profiles.default]\nmodel = \"{MODEL}\"\n\
             provider = \"self_hosted\"\nruntime_mode = \"turn_driven\"\n\
             peer_description = \"a member that pursues a goal\"\n\n\
             [profiles.default.tools]\ncomms = true\n"
        ),
    )
    .expect("mob.toml");
}

/// The host configuration: the loopback model for the gateway's realms, and
/// nothing of the attention ledger's opt-in.
fn write_host_config(workspace: &Path, port: u16) -> std::path::PathBuf {
    let mut host = format!(
        "[self_hosted]\ndefault_model = \"{MODEL}\"\n\n[self_hosted.servers.loop]\n\
         base_url = \"http://127.0.0.1:{port}\"\n\n[self_hosted.models.\"{MODEL}\"]\n\
         server = \"loop\"\nremote_model = \"{MODEL}\"\n\
         display_name = \"Console pursuit test model\"\nfamily = \"{MODEL}\"\n"
    );
    for realm in ["global".to_string(), format!("mob.{MOB_ID}")] {
        host.push_str(&format!(
            "\n[realm.\"{realm}\"]\ndefault_binding = \"loop\"\n\n\
             [realm.\"{realm}\".backend.loop]\nprovider = \"self_hosted\"\n\
             backend_kind = \"self_hosted\"\n\n[realm.\"{realm}\".auth.loop]\n\
             provider = \"self_hosted\"\nauth_method = \"none\"\n\
             source = {{ kind = \"platform_default\" }}\n\n\
             [realm.\"{realm}\".binding.loop]\nbackend_profile = \"loop\"\n\
             auth_profile = \"loop\"\ndefault_model = \"{MODEL}\"\n\
             provider_default = true\n"
        ));
    }
    let host_config = workspace.join("host-config.toml");
    std::fs::write(&host_config, host).expect("host config");
    host_config
}

/// One launch of the persistent console gateway. Hard-kill is only an
/// unwind guard: a launch ends through [`Gateway::stop`].
struct Gateway {
    child: Child,
    _stdin: ChildStdin,
    stderr: Option<std::thread::JoinHandle<Vec<u8>>>,
    http_base_url: String,
}

impl Gateway {
    fn start(workspace: &Path, store: &Path, host_config: &Path) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_meta_gateway"));
        command
            .current_dir(workspace)
            .env("XDG_STATE_HOME", workspace.join("xdg-state"))
            .env("RUST_LOG", "info")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in PROVIDER_KEY_VARIABLES {
            command.env_remove(name);
        }
        let mut child = command.spawn().expect("spawn the console gateway");
        let mut stdin = child.stdin.take().expect("gateway stdin");
        let stdout = child.stdout.take().expect("gateway stdout");
        let mut stderr = child.stderr.take().expect("gateway stderr");
        let stderr = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stderr.read_to_end(&mut bytes);
            bytes
        });
        writeln!(
            stdin,
            "{}",
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "meta/init",
                "params": {
                    "workspace_root": workspace,
                    "store_path": store,
                    "persistent_sessions": true,
                    "meerkat_config_path": host_config,
                }
            })
        )
        .expect("write the init");
        stdin.flush().expect("flush the init");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = tx.send(line);
        });
        let mut gateway = Self {
            child,
            _stdin: stdin,
            stderr: Some(stderr),
            http_base_url: String::new(),
        };
        let line = rx
            .recv_timeout(INIT_TIMEOUT)
            .expect("the console gateway answers its init");
        let response: Value = serde_json::from_str(&line).expect("the init answer is JSON");
        assert!(
            response.get("error").is_none(),
            "the init failed: {response}"
        );
        gateway.http_base_url = response["result"]["http_base_url"]
            .as_str()
            .expect("the HTTP base URL")
            .to_owned();
        gateway
    }

    /// One console RPC over HTTP: its result.
    fn rpc(&self, method: &str, params: Value) -> Value {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_mins(1))
            .build()
            .expect("HTTP client");
        let response: Value = client
            .post(format!("{}/console/rpc", self.http_base_url))
            .json(&json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params}))
            .send()
            .expect("HTTP RPC")
            .error_for_status()
            .expect("HTTP RPC status")
            .json()
            .expect("HTTP RPC JSON");
        assert!(
            response.get("error").is_none(),
            "{method} failed: {response}"
        );
        response["result"].clone()
    }

    fn goal_status(&self, binding_id: &str) -> Value {
        self.rpc(
            "meta/workgraph/goal/status",
            json!({ "binding_id": binding_id }),
        )
    }

    /// The goal status once the launch's start-time pass is complete.
    fn goal_status_after_the_pass(&self, binding_id: &str) -> Value {
        let deadline = Instant::now() + PASS_TIMEOUT;
        loop {
            let status = self.goal_status(binding_id);
            if status["attention_start_pass"]["pass"] == "complete" {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "the launch's start-time pass did not complete: {}",
                status["attention_start_pass"]
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// End the launch with SIGTERM and wait for its clean exit.
    fn stop(mut self) {
        assert!(
            Command::new("kill")
                .args(["-TERM", &self.child.id().to_string()])
                .status()
                .expect("signal the gateway")
                .success()
        );
        let deadline = Instant::now() + EXIT_TIMEOUT;
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("gateway exit status") {
                break status;
            }
            assert!(Instant::now() < deadline, "graceful shutdown timed out");
            std::thread::sleep(Duration::from_millis(20));
        };
        let bytes = self
            .stderr
            .take()
            .expect("stderr thread")
            .join()
            .expect("stderr drain");
        assert!(
            status.success(),
            "gateway exit {status}: {}",
            String::from_utf8_lossy(&bytes)
        );
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if std::thread::panicking()
            && let Some(stderr) = self.stderr.take()
            && let Ok(bytes) = stderr.join()
        {
            eprintln!(
                "console gateway stderr: {}",
                String::from_utf8_lossy(&bytes)
            );
        }
    }
}

#[test]
fn the_console_gateway_asks_once_at_a_host_start_and_is_answered_opted_out() {
    let workspace = TempDir::new().expect("workspace");
    let store = workspace.path().join("store");
    let model = SilentModel::listen();
    write_mob_toml(workspace.path());
    let host_config = write_host_config(workspace.path(), model.port);

    // The first launch creates the mob, seats the member and binds a goal
    // to it. Its own pass was made when the mob was created, before the
    // member was seated: the goal reads it as a pass that did not ask
    // about it.
    let first = Gateway::start(workspace.path(), &store, &host_config);
    first.rpc(
        "meta/ensure_member",
        json!({
            "role": "default", "agent_identity": MEMBER, "plane": "worker",
            "runtime_mode": "turn_driven"
        }),
    );
    let goal = first.rpc(
        "meta/workgraph/goal/create",
        json!({
            "title": "a goal the member pursues",
            "target": { "kind": "identity", "identity": MEMBER },
        }),
    );
    let binding_id = goal["attention"]["binding_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the goal has a binding: {goal}"))
        .to_string();
    let created = first.goal_status_after_the_pass(&binding_id);
    assert_eq!(
        created["attention_start_pass"]["decision"],
        json!({ "kind": "not_asked" }),
        "the first launch's pass ran before the goal existed: {created}"
    );
    let first_pass = created["attention_start_pass"]["pass_id"].clone();
    first.stop();

    // The second launch loads the mob: its host start.
    let second = Gateway::start(workspace.path(), &store, &host_config);
    let status = second.goal_status_after_the_pass(&binding_id);
    assert_ne!(
        status["attention_start_pass"]["pass_id"], first_pass,
        "each launch makes a pass of its own: {status}"
    );
    assert_eq!(
        status["attention_start_pass"]["decision"],
        json!({ "kind": "opted_out" }),
        "the machine's answer for a host that did not opt in: {status}"
    );
    // Nothing was written and nothing was started.
    assert_eq!(
        status["attention_weighing"],
        json!({ "ledger": "no_ledger" }),
        "an opted-out host start creates no weighing ledger: {status}"
    );
    assert_eq!(status["attention_turn_starts"], json!("opted_out"));
    assert_eq!(
        model.connections.load(Ordering::SeqCst),
        0,
        "no member took a turn"
    );
    second.stop();
}
