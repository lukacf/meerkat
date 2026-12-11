#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    clippy::uninlined_format_args
)]

//! A mob's member hosts on the stdio gateway (`meta/mob_hosts/{list, bind,
//! revoke}`): each method is the verb of the mob's own handle, on a mob
//! that keeps running. The listing answers the hosts the mob tracks; a bind
//! takes the binding descriptor a member host wrote, and first gives a mob
//! that has none the owner of its placed members' operations; a revoke
//! takes the host's id. A candidate launch refuses the bind and the revoke
//! and still answers the listing. The descriptor's bootstrap token appears
//! only in the bind request: never in a response, an error, a log line or a
//! file of the state directory.
//!
//! Each case is a `rpc_gateway` process on a pipe, with an identity roster
//! the test answers as the SDK host. No case starts a member host: a bind
//! here names an address nothing listens on, which is the bind that fails
//! before anything is sent, and the mob keeps the host as `requested` until
//! a revoke clears it. The bind that completes needs a member host process
//! and is a row of the SDK suites.
//!
//! One row asks a bind of a mob that is not running: a second mob of the
//! host, created and stopped. The mob refuses it and records nothing.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

#[path = "support/gateway_bin.rs"]
mod gateway_bin;
#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

const IDENTITY: &str = "agent-a";
const MOB_CONFIG: &str = r#"
[mob]
id = "gateway-mob-hosts-test"

[profiles.worker]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
"#;
const LINE_WAIT: Duration = Duration::from_mins(3);
const EXIT_WAIT: Duration = Duration::from_mins(1);

/// The bootstrap token of the rows' descriptors: it must appear in no
/// response, no error, no log line and no file the gateway wrote.
const TOKEN: &str = "mob-host-bootstrap-token-5d0c8e17a2f4";

/// A well-formed Ed25519 public key (the first test vector of RFC 8032), as
/// a descriptor names a member host's identity. No row holds its secret
/// half: nothing here answers as that host.
const HOST_PUBLIC_KEY: &str = "ed25519:11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=";

const LIST: &str = "meta/mob_hosts/list";
const BIND: &str = "meta/mob_hosts/bind";
const REVOKE: &str = "meta/mob_hosts/revoke";

/// The gateway's read of the mob's journal.
const JOURNAL: &str = "meta/mob_events/query";

/// The kind of the journal event that records the owner of a mob's placed
/// members' operations, bound after the mob was created.
const OWNER_BOUND: &str = "mob_owner_bridge_session_bound";

/// The id of the second mob of the host that a row creates beside the launch
/// mob.
const SECOND_MOB: &str = "gateway-mob-hosts-second";

/// One `rpc_gateway` process on a pipe. Requests go to its stdin; a reader
/// thread hands every stdout line to the test, which keeps them all, and the
/// test answers the gateway's roster callback as the SDK host. The
/// gateway's stderr (its log) goes to a file.
struct Gateway {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    next_id: u64,
    stderr: PathBuf,
    stdout: Vec<String>,
}

impl Gateway {
    /// Start a gateway logging at `log_filter`, with its state and
    /// configuration homes under `scratch` (never the user's own).
    fn start(scratch: &Path, log_filter: &str) -> Self {
        let stderr = scratch.join(format!(
            "gateway-{}.stderr",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        // No provider key reaches the gateway, a placeholder included: the
        // rows run on the demo model, and no row asks a member for a turn.
        let mut command = gateway_bin::command("rpc_gateway", env!("CARGO_BIN_EXE_rpc_gateway"));
        for provider_key in [
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "XAI_API_KEY",
            "RKAT_OPENAI_API_KEY",
            "RKAT_ANTHROPIC_API_KEY",
            "RKAT_GEMINI_API_KEY",
        ] {
            command.env_remove(provider_key);
        }
        let mut child = command
            .arg("--persistent")
            .env("XDG_STATE_HOME", scratch.join("xdg-state"))
            .env("XDG_CONFIG_HOME", scratch.join("xdg-config"))
            .env("RUST_LOG", log_filter)
            .current_dir(scratch)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(
                File::create(&stderr).expect("gateway stderr file"),
            ))
            .spawn()
            .expect("spawn rpc_gateway");
        let stdin = child.stdin.take().expect("gateway stdin");
        let stdout = child.stdout.take().expect("gateway stdout");
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin: Some(stdin),
            lines,
            next_id: 0,
            stderr,
            stdout: Vec::new(),
        }
    }

    fn send(&mut self, message: &Value) {
        let stdin = self.stdin.as_mut().expect("gateway stdin is open");
        writeln!(stdin, "{message}").expect("write");
        stdin.flush().expect("flush");
    }

    /// Send `method` and read stdout until its answer, answering the
    /// gateway's roster callback on the way.
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = format!("mob-hosts-{}", self.next_id);
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let line = self
                .lines
                .recv_timeout(LINE_WAIT)
                .unwrap_or_else(|_| panic!("no answer to {method}\n{}", self.log_tail()));
            self.stdout.push(line.clone());
            let Some(message) = line
                .find('{')
                .and_then(|start| serde_json::from_str::<Value>(line[start..].trim()).ok())
            else {
                continue;
            };
            if message.get("id") == Some(&json!(id)) && message.get("method").is_none() {
                return message;
            }
            if let (Some(callback), Some(callback_id)) = (
                message.get("method").and_then(Value::as_str),
                message.get("id").cloned(),
            ) {
                let reply = match callback {
                    "callback/roster_provider/roster" => json!({
                        "jsonrpc": "2.0",
                        "id": callback_id,
                        "result": [{"identity": IDENTITY, "profile": "worker"}],
                    }),
                    other => json!({
                        "jsonrpc": "2.0",
                        "id": callback_id,
                        "error": {"code": -32601, "message": format!("no handler for {other}")},
                    }),
                };
                self.send(&reply);
            }
        }
    }

    /// `meta/init` on `state` with the identity roster, a member built at
    /// the start (on the demo model, which no row asks for a turn), and
    /// `mob_composition` when the launch is a candidate.
    fn init(&mut self, state: &Path, candidate: bool) -> Value {
        let mut runtime_options = json!({
            "demo_llm": true,
            "identity_bootstrap_mode": {"mode": "eager_materialize"},
        });
        if candidate {
            runtime_options["mob_composition"] = json!({"authority": "candidate"});
        }
        let init = self.rpc(
            "meta/init",
            json!({
                "mob_config": MOB_CONFIG,
                "persistent_state": state,
                "has_roster_provider": true,
                "runtime_options": runtime_options,
            }),
        );
        assert!(init["error"].is_null(), "the gateway starts: {init:#}");
        init
    }

    /// The last lines of the gateway's log.
    fn log_tail(&self) -> String {
        let log = std::fs::read_to_string(&self.stderr).unwrap_or_default();
        let lines: Vec<&str> = log.lines().collect();
        let start = lines.len().saturating_sub(40);
        format!(
            "--- gateway log (last lines) ---\n{}",
            lines[start..].join("\n")
        )
    }

    /// Every stdout line read so far and the gateway's log.
    fn everything_it_wrote(&self) -> String {
        let log = std::fs::read_to_string(&self.stderr).expect("gateway log");
        format!("{}\n{log}", self.stdout.join("\n"))
    }

    /// The shutdown handshake, then EOF, then reaping: the process is gone
    /// and holds nothing of the state directory when this returns.
    fn shutdown_and_reap(mut self) {
        let response = self.rpc("meta/shutdown", json!({}));
        gateway_shutdown::assert_persistent_shutdown_completed(&response, "shutdown");
        drop(self.stdin.take());
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().expect("poll gateway exit") {
                assert!(status.success(), "rpc_gateway exited with {status}");
                return;
            }
            assert!(
                start.elapsed() < EXIT_WAIT,
                "rpc_gateway did not exit\n{}",
                self.log_tail()
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A loopback address nothing listens on: a port the kernel just gave out
/// and this process closed again.
fn closed_loopback_address() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free loopback port");
    let port = listener.local_addr().expect("its address").port();
    drop(listener);
    format!("tcp://127.0.0.1:{port}")
}

/// The binding descriptor of a member host at `address`, as the host writes
/// it, with [`TOKEN`] as its one-time bootstrap token.
fn descriptor(address: &str) -> Value {
    json!({
        "kind": "host",
        "address": address,
        "identity": {"kind": "ed25519_public_key", "public_key": HOST_PUBLIC_KEY},
        "bootstrap_token": TOKEN,
    })
}

/// The launch mob's definition under [`SECOND_MOB`]'s id.
fn second_mob_config() -> String {
    MOB_CONFIG.replace("gateway-mob-hosts-test", SECOND_MOB)
}

/// The hosts a listing answers.
fn hosts(gateway: &mut Gateway) -> Vec<Value> {
    let listed = gateway.rpc(LIST, json!({}));
    assert!(listed["error"].is_null(), "the listing answers: {listed:#}");
    listed["result"]["hosts"]
        .as_array()
        .unwrap_or_else(|| panic!("hosts: {listed:#}"))
        .clone()
}

/// The journal cursors of the mob's owner bindings: the events of kind
/// [`OWNER_BOUND`] in the whole of its journal, read from its start.
fn owner_bindings(gateway: &mut Gateway) -> Vec<u64> {
    let read = gateway.rpc(
        JOURNAL,
        json!({"event_types": [OWNER_BOUND], "after_seq": 0}),
    );
    assert!(
        read["error"].is_null(),
        "the journal read answers: {read:#}"
    );
    read["result"]["events"]
        .as_array()
        .unwrap_or_else(|| panic!("events: {read:#}"))
        .iter()
        .map(|event| {
            assert_eq!(event["kind"], json!(OWNER_BOUND), "{event:#}");
            event["cursor"]
                .as_u64()
                .unwrap_or_else(|| panic!("the event's cursor: {event:#}"))
        })
        .collect()
}

/// The number of owner bindings in the journal of the mob `mob_id`: the read
/// of [`owner_bindings`], of a mob the request names.
fn owner_bindings_of(gateway: &mut Gateway, mob_id: &str) -> usize {
    let read = gateway.rpc(
        JOURNAL,
        json!({"mob_id": mob_id, "event_types": [OWNER_BOUND], "after_seq": 0}),
    );
    assert!(
        read["error"].is_null(),
        "the journal read answers: {read:#}"
    );
    let events = read["result"]["events"]
        .as_array()
        .unwrap_or_else(|| panic!("events: {read:#}"));
    for event in events {
        assert_eq!(event["kind"], json!(OWNER_BOUND), "{event:#}");
    }
    events.len()
}

/// Have the roster's identity seated and its member built, so that the mob
/// holds a live member before a row acts on its hosts. The demo model
/// builds it; no row asks it for a turn.
fn build_the_member(gateway: &mut Gateway) {
    let ready = gateway.rpc(
        "meta/wait_identity_bootstrap",
        json!({"target": "materialized", "timeout_ms": 120_000}),
    );
    assert!(ready["error"].is_null(), "the roster pass ends: {ready:#}");
    let warmed = gateway.rpc("meta/identity/warm", json!({"identity": IDENTITY}));
    assert!(warmed["error"].is_null(), "the member is built: {warmed:#}");
}

/// What says that the mob and its member are the ones the launch started:
/// the mob's status, its member list, and the session, generation and
/// runtime id the identity is bound to.
fn mob_and_member(gateway: &mut Gateway) -> Value {
    let status = gateway.rpc("meta/status", json!({}));
    assert!(status["error"].is_null(), "{status:#}");
    let members = gateway.rpc("meta/list_members", json!({}));
    assert!(members["error"].is_null(), "{members:#}");
    let identity = gateway.rpc("meta/status_identity", json!({"identity": IDENTITY}));
    assert!(identity["error"].is_null(), "{identity:#}");
    assert!(
        identity["result"]["session_id"].is_string()
            && identity["result"]["agent_runtime_id"].is_string(),
        "the member is built and holds a session: {identity:#}"
    );
    json!({
        "mob_state": status["result"]["mob_state"],
        "members": members["result"],
        "session_id": identity["result"]["session_id"],
        "generation": identity["result"]["generation"],
        "agent_runtime_id": identity["result"]["agent_runtime_id"],
        "state": identity["result"]["state"],
    })
}

/// The files under `dir` whose bytes hold `needle`.
fn files_holding(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() {
                let bytes = std::fs::read(&path).unwrap_or_default();
                if bytes
                    .windows(needle.len())
                    .any(|window| window == needle.as_bytes())
                {
                    found.push(path);
                }
            }
        }
    }
    found
}

/// A mob no host was bound to lists no hosts, and the gateway advertises
/// the three methods.
#[test]
fn a_mob_without_hosts_lists_none() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::start(scratch.path(), "info");
    gateway.init(&scratch.path().join("state"), false);

    let listed = gateway.rpc(LIST, json!({}));
    assert!(listed["error"].is_null(), "{listed:#}");
    assert_eq!(listed["result"], json!({"hosts": []}), "{listed:#}");

    let capabilities = gateway.rpc("meta/capabilities", json!({}));
    let methods = capabilities["result"]["methods"]
        .as_array()
        .unwrap_or_else(|| panic!("methods: {capabilities:#}"));
    for method in [LIST, BIND, REVOKE] {
        assert!(
            methods.contains(&json!(method)),
            "{method} is advertised: {methods:?}"
        );
    }
}

/// A bind to a host that cannot be reached is refused with the mob's own
/// error and binds nothing: the listing then shows the host as `requested`,
/// with none of the facts a bind commits, and a revoke by the listed id
/// clears it. Through all of it the mob and its member are the ones the
/// launch started: nothing was recreated, retired or built again.
#[test]
fn a_bind_that_reaches_no_host_leaves_a_requested_host_that_a_revoke_clears() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::start(scratch.path(), "info");
    gateway.init(&scratch.path().join("state"), false);
    build_the_member(&mut gateway);
    let before = mob_and_member(&mut gateway);
    assert_eq!(hosts(&mut gateway), Vec::<Value>::new());

    let address = closed_loopback_address();
    let refused = gateway.rpc(BIND, json!({"descriptor": descriptor(&address)}));
    assert!(
        refused["result"].is_null() && refused["error"]["code"].is_i64(),
        "a bind that reaches no host is refused: {refused:#}"
    );
    assert_ne!(
        refused["error"]["code"],
        json!(-32601),
        "the gateway serves the method: {refused:#}"
    );
    assert!(
        !refused.to_string().contains(TOKEN),
        "the refusal holds no token: {refused:#}"
    );

    let listed = hosts(&mut gateway);
    assert_eq!(listed.len(), 1, "the mob tracks the host: {listed:?}");
    let host = &listed[0];
    assert_eq!(host["bind_phase"], json!("requested"), "{host:#}");
    for committed in ["endpoint", "authority_epoch", "capabilities"] {
        assert!(
            host.get(committed).is_none(),
            "a requested host has no {committed}: {host:#}"
        );
    }
    assert_eq!(host["materialized_member_count"], json!(0), "{host:#}");
    let host_id = host["host_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the host's id: {host:#}"))
        .to_string();
    // The mob's own answer for a host it could not reach, as Meerkat's RPC
    // gives it: the host-unavailable code, and the host named in the data.
    assert_eq!(refused["error"]["code"], json!(-32026), "{refused:#}");
    assert_eq!(
        refused["error"]["data"],
        json!({"host": host_id}),
        "{refused:#}"
    );
    assert_eq!(mob_and_member(&mut gateway), before);

    // Nothing is left unfinished: the same bind is refused the same way
    // again, and the mob still tracks one host.
    let again = gateway.rpc(BIND, json!({"descriptor": descriptor(&address)}));
    assert_eq!(again["error"]["code"], json!(-32026), "{again:#}");
    assert_eq!(
        again["error"]["data"],
        json!({"host": host_id}),
        "{again:#}"
    );
    assert_eq!(hosts(&mut gateway).len(), 1);
    assert_eq!(mob_and_member(&mut gateway), before);

    let revoked = gateway.rpc(REVOKE, json!({"host_id": host_id}));
    assert!(
        revoked["error"].is_null(),
        "the revoke answers: {revoked:#}"
    );
    assert_eq!(
        revoked["result"],
        json!({"host_id": host_id, "released_members": []}),
        "{revoked:#}"
    );
    assert_eq!(hosts(&mut gateway), Vec::<Value>::new());
    assert_eq!(mob_and_member(&mut gateway), before);
}

/// A mob the gateway created for itself has no owner of its placed members'
/// operations, and a member is placed only in a mob that has one. The first
/// bind gives the mob that owner, before the bind itself and whatever the
/// bind then answers (here the refusal of a host that cannot be reached),
/// and the mob's journal records it once. A bind whose params do not read
/// asks nothing of the mob. A second bind, and a bind by a gateway started
/// again on the same state, find the owner the journal holds and write
/// nothing.
#[test]
fn the_first_bind_gives_the_mob_its_owner_once_and_a_restart_keeps_it() {
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");
    let mut gateway = Gateway::start(scratch.path(), "info");
    gateway.init(&state, false);
    assert_eq!(
        owner_bindings(&mut gateway),
        Vec::<u64>::new(),
        "the launch binds no owner"
    );

    let malformed = gateway.rpc(BIND, json!({"descriptor": TOKEN}));
    assert_eq!(malformed["error"]["code"], json!(-32602), "{malformed:#}");
    let address = closed_loopback_address();
    let no_key = gateway.rpc(
        BIND,
        json!({"descriptor": {
            "kind": "host",
            "address": address,
            "identity": {"kind": "ed25519_public_key", "public_key": "ed25519:AAAA"},
            "bootstrap_token": TOKEN,
        }}),
    );
    assert!(no_key["error"]["code"].is_i64(), "{no_key:#}");
    assert_eq!(
        owner_bindings(&mut gateway),
        Vec::<u64>::new(),
        "a bind refused before the mob is asked binds no owner"
    );

    let refused = gateway.rpc(BIND, json!({"descriptor": descriptor(&address)}));
    assert_eq!(refused["error"]["code"], json!(-32026), "{refused:#}");
    let bound = owner_bindings(&mut gateway);
    assert_eq!(
        bound.len(),
        1,
        "the first bind recorded the mob's owner: {bound:?}"
    );

    let again = gateway.rpc(BIND, json!({"descriptor": descriptor(&address)}));
    assert_eq!(again["error"]["code"], json!(-32026), "{again:#}");
    assert_eq!(
        owner_bindings(&mut gateway),
        bound,
        "a second bind finds the owner"
    );

    // The requested host is cleared, so that the bind after the restart is
    // a first bind of the host again, to an address closed just before it.
    let host_id = refused["error"]["data"]["host"]
        .as_str()
        .unwrap_or_else(|| panic!("the host's id: {refused:#}"))
        .to_string();
    let revoked = gateway.rpc(REVOKE, json!({"host_id": host_id}));
    assert!(revoked["error"].is_null(), "{revoked:#}");
    gateway.shutdown_and_reap();

    let mut restarted = Gateway::start(scratch.path(), "info");
    restarted.init(&state, false);
    assert_eq!(
        owner_bindings(&mut restarted),
        bound,
        "the journal kept the owner"
    );
    let after_restart = restarted.rpc(
        BIND,
        json!({"descriptor": descriptor(&closed_loopback_address())}),
    );
    assert_eq!(
        after_restart["error"]["code"],
        json!(-32026),
        "{after_restart:#}"
    );
    assert_eq!(
        owner_bindings(&mut restarted),
        bound,
        "the mob started again has the owner its journal holds"
    );
}

/// The descriptor's bootstrap token is in nothing the gateway answered,
/// logged or stored: not for a bind that reached no host, and not for a
/// bind whose params do not read, which is refused without a word of them.
/// The gateway logs at `debug` here.
#[test]
fn the_bootstrap_token_is_in_no_answer_log_line_or_file() {
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");
    let mut gateway = Gateway::start(scratch.path(), "debug");
    gateway.init(&state, false);

    let address = closed_loopback_address();
    let refused = gateway.rpc(BIND, json!({"descriptor": descriptor(&address)}));
    assert!(refused["error"]["code"].is_i64(), "{refused:#}");

    for params in [
        // A member the request does not have, and the token as a kind the
        // descriptor does not have.
        json!({"descriptor": descriptor(&address), "note": TOKEN}),
        json!({"descriptor": {
            "kind": TOKEN,
            "address": address,
            "identity": {"kind": "ed25519_public_key", "public_key": HOST_PUBLIC_KEY},
            "bootstrap_token": TOKEN,
        }}),
        json!({"descriptor": TOKEN}),
    ] {
        let malformed = gateway.rpc(BIND, params);
        assert_eq!(malformed["error"]["code"], json!(-32602), "{malformed:#}");
        assert!(
            malformed["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("expected {descriptor}")),
            "the refusal says what a bind takes: {malformed:#}"
        );
    }

    // A descriptor whose identity is no key is the mob's own error for it.
    let no_key = gateway.rpc(
        BIND,
        json!({"descriptor": {
            "kind": "host",
            "address": address,
            "identity": {"kind": "ed25519_public_key", "public_key": "ed25519:AAAA"},
            "bootstrap_token": TOKEN,
        }}),
    );
    assert!(no_key["error"]["code"].is_i64(), "{no_key:#}");

    let listed = hosts(&mut gateway);
    assert_eq!(listed.len(), 1, "{listed:?}");
    let host_id = listed[0]["host_id"].as_str().expect("host id").to_string();
    // The revoke's answer and what the gateway logs for it are searched with
    // the rest; that the revoke clears the host is asserted last, so that
    // the search is made whatever the revoke answers.
    let revoked = gateway.rpc(REVOKE, json!({"host_id": host_id}));

    let written = gateway.everything_it_wrote();
    assert!(
        !written.contains(TOKEN),
        "an answer or a log line holds the token"
    );
    gateway.shutdown_and_reap();
    let holding = files_holding(scratch.path(), TOKEN);
    assert!(holding.is_empty(), "files that hold the token: {holding:?}");
    assert!(revoked["error"].is_null(), "{revoked:#}");
}

/// A candidate launch refuses the bind and the revoke with the gateway's
/// candidate refusal, before the descriptor is read, and still answers the
/// listing. The launch that speaks for the composition, on the same state,
/// serves all three.
#[test]
fn a_candidate_launch_refuses_a_bind_and_a_revoke_and_answers_the_listing() {
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");

    let mut authoritative = Gateway::start(scratch.path(), "info");
    authoritative.init(&state, false);
    assert_eq!(hosts(&mut authoritative), Vec::<Value>::new());
    authoritative.shutdown_and_reap();

    let mut candidate = Gateway::start(scratch.path(), "info");
    candidate.init(&state, true);
    let address = closed_loopback_address();
    for (method, params) in [
        (BIND, json!({"descriptor": descriptor(&address)})),
        // Refused before its params are read.
        (BIND, json!({})),
        (REVOKE, json!({"host_id": "a-host"})),
    ] {
        let refused = candidate.rpc(method, params);
        assert_eq!(
            refused["error"]["code"],
            json!(-32047),
            "{method}: {refused:#}"
        );
        assert_eq!(
            refused["error"]["data"],
            json!({"kind": "candidate_launch"}),
            "{method}: {refused:#}"
        );
        assert!(!refused.to_string().contains(TOKEN), "{refused:#}");
    }
    assert_eq!(hosts(&mut candidate), Vec::<Value>::new());
}

/// A revoke of a host the mob does not track, and a listing or a revoke
/// with params it does not take, are refused; none of them changes what the
/// mob tracks.
#[test]
fn a_revoke_of_no_host_and_params_no_method_takes_are_refused() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::start(scratch.path(), "info");
    gateway.init(&scratch.path().join("state"), false);

    let unknown = gateway.rpc(REVOKE, json!({"host_id": "no-such-host"}));
    assert!(
        unknown["result"].is_null() && unknown["error"]["code"].is_i64(),
        "a host the mob does not track is not revoked: {unknown:#}"
    );
    assert_ne!(unknown["error"]["code"], json!(-32601), "{unknown:#}");

    for (method, params) in [
        (LIST, json!({"host_id": "a-host"})),
        (REVOKE, json!({})),
        (REVOKE, json!({"host_id": "a-host", "force": true})),
    ] {
        let refused = gateway.rpc(method, params);
        assert_eq!(
            refused["error"]["code"],
            json!(-32602),
            "{method}: {refused:#}"
        );
    }
    assert_eq!(hosts(&mut gateway), Vec::<Value>::new());
}

/// A mob that is not running takes no new bind. A second mob of the host is
/// created and stopped; a bind that names it is refused with the mob's own
/// answer for a command a stopped mob does not take, as Meerkat's RPC gives
/// it: invalid params, no data, and a message that names the transition and
/// nothing of the mob's state machine, of the host's address or of the
/// token. Nothing of the bind is recorded: the mob lists no host, so there is
/// nothing for a revoke to clear, and the mob, which has no owner of its
/// placed members' operations, is given none. Once the mob is resumed the
/// same request is taken as a bind: it gives the mob its owner, nothing
/// listens at its address, so it is refused as a host that cannot be
/// reached, and the mob then tracks the host as `requested`. The launch
/// mob's hosts are untouched.
#[test]
fn a_bind_asked_of_a_stopped_mob_is_refused_and_records_no_host() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::start(scratch.path(), "info");
    gateway.init(&scratch.path().join("state"), false);

    let created = gateway.rpc(
        "meta/mobs/create",
        json!({"mob_config": second_mob_config()}),
    );
    assert!(
        created["error"].is_null(),
        "the second mob is created: {created:#}"
    );
    let stopped = gateway.rpc(
        "meta/mobs/lifecycle",
        json!({"mob_id": SECOND_MOB, "action": "stop"}),
    );
    assert_eq!(
        stopped["result"]["mob"]["state"],
        json!("stopped"),
        "the second mob is stopped: {stopped:#}"
    );

    let address = closed_loopback_address();
    let bind = json!({"mob_id": SECOND_MOB, "descriptor": descriptor(&address)});
    let refused = gateway.rpc(BIND, bind.clone());
    assert_eq!(refused["error"]["code"], json!(-32602), "{refused:#}");
    assert_eq!(
        refused["error"]["message"],
        json!("invalid state transition: Stopped -> Running"),
        "the mob's answer for a command a stopped mob does not take: {refused:#}"
    );
    assert!(
        refused["error"]["data"].is_null(),
        "the refusal carries no data: {refused:#}"
    );
    let text = refused.to_string();
    assert!(
        !text.contains("DSL authority") && !text.contains(&address) && !text.contains(TOKEN),
        "nothing of the state machine, the address or the token: {refused:#}"
    );
    let listed = gateway.rpc(LIST, json!({"mob_id": SECOND_MOB}));
    assert_eq!(
        listed["result"],
        json!({"hosts": []}),
        "nothing of the bind is recorded, so no revoke is owed: {listed:#}"
    );
    assert_eq!(
        owner_bindings_of(&mut gateway, SECOND_MOB),
        0,
        "a mob that is not running is given no owner"
    );

    // The same request is taken as a bind once the mob runs: it gives the
    // mob its owner, nothing listens at its address, so it is refused as a
    // host that cannot be reached, and the mob tracks the host as
    // `requested`.
    let resumed = gateway.rpc(
        "meta/mobs/lifecycle",
        json!({"mob_id": SECOND_MOB, "action": "resume"}),
    );
    assert_eq!(
        resumed["result"]["mob"]["state"],
        json!("running"),
        "the second mob runs again: {resumed:#}"
    );
    let unreachable = gateway.rpc(BIND, bind);
    assert_eq!(
        unreachable["error"]["code"],
        json!(-32026),
        "a bind that reaches no host is refused as that: {unreachable:#}"
    );
    assert_eq!(
        owner_bindings_of(&mut gateway, SECOND_MOB),
        1,
        "the running mob's first bind gave it its owner: the read sees one"
    );
    let answer = gateway.rpc(LIST, json!({"mob_id": SECOND_MOB}));
    let tracked = answer["result"]["hosts"]
        .as_array()
        .unwrap_or_else(|| panic!("hosts: {answer:#}"));
    assert_eq!(
        tracked.len(),
        1,
        "the running mob tracks the host: {answer:#}"
    );
    assert_eq!(tracked[0]["bind_phase"], json!("requested"), "{answer:#}");

    assert_eq!(
        hosts(&mut gateway),
        Vec::<Value>::new(),
        "the launch mob's hosts are untouched"
    );
}
