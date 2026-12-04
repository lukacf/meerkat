//! TWO-PROCESS cross-mob round trip: the full-fidelity proof that two real
//! `rpc_gateway --persistent` OS processes can wire members over the
//! cross-mob control channel and deliver messages in both directions with
//! nothing shared but TCP sockets.
//!
//! Two children are spawned from the shipped binary (the
//! `identity_first_subprocess_reboot.rs` harness idiom), each with:
//!
//! * `--control-listen tcp://127.0.0.1:<port>` - the cross-mob control
//!   listener, with the port probed up front so BOTH contact directories
//!   can be written at init time (A needs B's address and B needs A's; an
//!   ephemeral `:0` bind on both sides would be circular). The init
//!   response's new `control_listen_address` field is asserted against the
//!   requested address.
//! * `runtime_options.member_comms_address = "127.0.0.1:0"` - every member
//!   binds its own signed envelope listener, so the descriptors installed
//!   by the wire are dialable across the process boundary.
//! * `runtime_options.contacts_toml` - the inline contact directory
//!   pointing at the OTHER process's control listener.
//! * `runtime_options.control_grants_toml` - a closed, member-scoped grant
//!   for the OTHER process's persisted gateway key.
//! * `runtime_options.demo_llm` - deterministic `TestClient`, no network.
//!
//! Proven across the process boundary:
//!
//! 1. `meta/cross_mob/wire` from A reaches B's control listener over real
//!    TCP, installs signed descriptors on BOTH sides (asserted via each
//!    gateway's own `meta/get_member` `wired_to` projection - the far
//!    side's row is the reverse leg).
//! 2. `meta/cross_mob/send` delivers A -> B and B -> A: each exact RPC
//!    receipt returns the receiving member's bridge session id from the
//!    OTHER process. Both contact entries pin the remote process's persisted
//!    Ed25519 key, so the response signature is the attribution proof. No
//!    event count, latest-event query, sleep, or filesystem polling is
//!    accepted as success authority.
//! 3. `meta/cross_mob/unwire` from A clears the peering on BOTH sides.
//!
//! # What is deliberately NOT here
//!
//! A member-driven signed PeerMessage between the two processes. Members
//! only emit peer messages from inside an agent turn (the comms `send`
//! tool); `demo_llm` makes no tool calls, and no RPC surface invokes a
//! member's session tools directly (`meta/call_tool` routes to modules).
//! Driving it would need a live LLM (the e2e-live lane) or a test-only
//! RPC. The signed envelope plane itself - real TCP dial, ingress trust
//! check against the wired descriptor, ack signed by the addressed
//! member's keypair - is already proven socket-for-socket by
//! `tests/cross_mob_control_round_trip.rs`; what THIS file adds is the
//! process boundary, which the control plane and both wire legs do cross.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use meerkat_meta::GatewayPeerKeys;
use serde_json::{Value, json};

#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

const INIT_TIMEOUT: Duration = Duration::from_mins(3);
const RPC_TIMEOUT: Duration = Duration::from_mins(1);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_mins(3);

const MOB_A: &str = r#"
[mob]
id = "two-proc-a"

[profiles.worker]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
"#;

const MOB_B: &str = r#"
[mob]
id = "two-proc-b"

[profiles.worker]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
"#;

const MARKER_A_TO_B: &str = "cross-mob-marker-alpha-to-bravo-7f3c";
const MARKER_B_TO_A: &str = "cross-mob-marker-bravo-to-alpha-2e91";

/// How many times the row is run before a taken control port is its failure.
const PORT_ATTEMPTS: usize = 3;

/// Two free loopback ports. Both probes are held until both ports are read,
/// so the two are never one port.
///
/// The ports are released before the gateways bind them (both directories
/// must be written before either child boots, so `:0` cannot be used here),
/// and any process of the host can take one in between: the second gateway's
/// port stays free for the whole boot of the first. A gateway whose port was
/// taken refuses its init with [`control_port_taken`], and
/// [`on_two_control_ports`] then runs the row again.
fn probe_two_ports() -> (u16, u16) {
    let first = std::net::TcpListener::bind("127.0.0.1:0").expect("probe port");
    let second = std::net::TcpListener::bind("127.0.0.1:0").expect("probe port");
    (
        first.local_addr().expect("probe addr").port(),
        second.local_addr().expect("probe addr").port(),
    )
}

/// What `meta/init` answers when another socket holds the address of the
/// gateway's control listener.
fn control_port_taken(control_listen: &str) -> String {
    format!(
        "--control-listen {control_listen}: cross-mob control listener error: \
         bind {control_listen}: Address already in use"
    )
}

/// A gateway found its control port taken: the init answer that says so. It
/// is the one outcome of the row that says nothing about the gateways.
#[derive(Debug)]
struct PortTaken(String);

/// Runs `row` on the control addresses of two free loopback ports.
///
/// A row that returns [`PortTaken`] is run again from the start, on two new
/// ports (and, in the row, on new state directories and keys), at most
/// [`PORT_ATTEMPTS`] times; nothing else is tried again. Each attempt that
/// found a port taken prints one line, so a row that passed after one
/// leaves a trace. Returns the init answers of those attempts.
fn on_two_control_ports(row: impl Fn(&str, &str) -> Result<(), PortTaken>) -> Vec<String> {
    let mut taken = Vec::new();
    while taken.len() < PORT_ATTEMPTS {
        let (port_a, port_b) = probe_two_ports();
        let control_a = format!("tcp://127.0.0.1:{port_a}");
        let control_b = format!("tcp://127.0.0.1:{port_b}");
        match row(&control_a, &control_b) {
            Ok(()) => return taken,
            Err(PortTaken(answer)) => {
                eprintln!(
                    "[{}] attempt {} of {PORT_ATTEMPTS} on {control_a} and {control_b}: a gateway \
                     found its control port in use, the row is run again: {answer}",
                    thread::current().name().unwrap_or("two-process row"),
                    taken.len() + 1
                );
                taken.push(answer);
            }
        }
    }
    panic!(
        "a gateway found its control port in use on each of {PORT_ATTEMPTS} attempts: {taken:#?}"
    );
}

struct Gateway {
    label: String,
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    stderr: Arc<Mutex<Vec<String>>>,
}

impl Gateway {
    fn start(label: &str, control_listen: &str) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rpc_gateway"));
        command
            .arg("--persistent")
            .arg("--control-listen")
            .arg(control_listen)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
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
                if sink.len() < 500 {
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
        }
    }

    fn send(&mut self, value: &Value) {
        let stdin = self.stdin.as_mut().expect("gateway stdin remains open");
        writeln!(
            stdin,
            "{}",
            serde_json::to_string(value).expect("serialize request")
        )
        .expect("write request to gateway stdin");
        stdin.flush().expect("flush gateway stdin");
    }

    fn close_stdin(&mut self) {
        drop(self.stdin.take());
    }

    fn stderr_tail(&self) -> String {
        let Ok(sink) = self.stderr.lock() else {
            return "[gateway stderr unavailable: poisoned lock]".to_string();
        };
        let start = sink.len().saturating_sub(40);
        format!(
            "--- [{}] gateway stderr (last {} of {} lines) ---\n{}",
            self.label,
            sink.len() - start,
            sink.len(),
            sink[start..].join("\n")
        )
    }

    /// Send one request and return its response, which must not be an error.
    fn call(&mut self, id: &str, method: &str, params: Value, deadline: Duration) -> Value {
        let message = self.exchange(id, method, params, deadline);
        assert!(
            message.get("error").is_none(),
            "[{}] {method} failed: {message}\n{}",
            self.label,
            self.stderr_tail()
        );
        message
    }

    /// Send one request and return its response message, whether a result
    /// or an error. This harness declares no host providers, so any
    /// `callback/*` arriving is a composition bug the test must fail on, not
    /// stub around.
    fn exchange(&mut self, id: &str, method: &str, params: Value, deadline: Duration) -> Value {
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }));
        let start = Instant::now();
        loop {
            let Some(remaining) = deadline.checked_sub(start.elapsed()) else {
                panic!(
                    "[{}] no response to {method} within {:?}\n{}",
                    self.label,
                    deadline,
                    self.stderr_tail()
                );
            };
            let Ok(line) = self.lines.recv_timeout(remaining) else {
                panic!(
                    "[{}] gateway stdout closed while waiting for {method}\n{}",
                    self.label,
                    self.stderr_tail()
                );
            };
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if let Some(callback) = message.get("method").and_then(Value::as_str) {
                assert!(
                    !callback.starts_with("callback/"),
                    "[{}] unexpected host callback {callback}: this harness declares no \
                     providers, so a stub answer would invalidate the run",
                    self.label
                );
                continue; // notification
            }
            if message.get("id").and_then(Value::as_str) == Some(id) {
                return message;
            }
        }
    }

    fn shutdown_and_reap(&mut self) {
        let response = self.call("shutdown", "meta/shutdown", json!({}), SHUTDOWN_TIMEOUT);
        // A persistent stock gateway stands its durable child mobs down and
        // releases their root: cleanup is complete.
        gateway_shutdown::assert_persistent_shutdown_completed(
            &response,
            &format!("[{}] shutdown\n{}", self.label, self.stderr_tail()),
        );
        self.close_stdin();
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

/// Boot one gateway: spawn with `--control-listen`, init with the inline
/// contact directory pointing at the peer, and assert the init response
/// reports the requested control address back.
///
/// The control listener is bound in `meta/init`. An init refused because
/// another socket holds `control_listen` is [`PortTaken`]; every other init
/// error fails the row, as it always did.
fn boot(
    label: &str,
    state: &Path,
    mob_config: &str,
    control_listen: &str,
    contacts_toml: &str,
    control_grants_toml: &str,
    record_member_events: bool,
) -> Result<Gateway, PortTaken> {
    let mut options = json!({
        "demo_llm": true,
        "member_comms_address": "127.0.0.1:0",
        "contacts_toml": contacts_toml,
        "control_grants_toml": control_grants_toml,
    });
    if record_member_events {
        options["event_log"] = json!({"storage": "memory"});
    }
    let mut gateway = Gateway::start(label, control_listen);
    let response = gateway.exchange(
        "init",
        "meta/init",
        json!({
            "persistent_state": state,
            "mob_config": mob_config,
            "runtime_options": options
        }),
        INIT_TIMEOUT,
    );
    if let Some(error) = response.get("error") {
        let answer = error["message"].as_str().unwrap_or_default();
        if answer.contains(&control_port_taken(control_listen)) {
            return Err(PortTaken(answer.to_string()));
        }
        panic!(
            "[{label}] meta/init failed: {response}\n{}",
            gateway.stderr_tail()
        );
    }
    assert_eq!(
        response["result"]["control_listen_address"],
        json!(control_listen),
        "[{label}] init response must report the bound control-listener address: {response}"
    );
    Ok(gateway)
}

fn spawn_member(gateway: &mut Gateway, member: &str) {
    let response = gateway.call(
        "spawn",
        "meta/spawn_member",
        json!({ "profile": "worker", "meerkat_id": member }),
        RPC_TIMEOUT,
    );
    assert_eq!(
        response["result"]["accepted"],
        json!(true),
        "[{}] spawn_member {member} not accepted: {response}",
        gateway.label
    );
}

fn wired_to(gateway: &mut Gateway, member: &str) -> Vec<String> {
    let response = gateway.call(
        "get-member",
        "meta/get_member",
        json!({ "member_id": member }),
        RPC_TIMEOUT,
    );
    response["result"]["wired_to"]
        .as_array()
        .map(|peers| {
            peers
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Read the receiver's post-admission notice, not the sender's RPC result.
/// The event log is filled asynchronously, so wait for the row itself.
fn bob_report_after(receiver: &mut Gateway, after_seq: Option<u64>) -> (u64, String, Value) {
    let mut params = json!({"event_types": ["cross_mob_report_received"], "limit": 2});
    if let Some(seq) = after_seq {
        params["after_seq"] = json!(seq);
    }
    let deadline = Instant::now() + RPC_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "[B] no report receipt for bob after {after_seq:?}"
        );
        let answer = receiver.call(
            "read-bob-report",
            "meta/query_events",
            params.clone(),
            remaining,
        );
        let rows = answer["result"]
            .as_array()
            .expect("B has a queryable event log");
        if let Some(row) = rows.first() {
            assert_eq!(rows.len(), 1, "one receipt for this send");
            let seq = row["seq"].as_u64().expect("receipt has a sequence number");
            assert!(after_seq.is_none_or(|previous| seq > previous));
            let event = &row["event"];
            assert_eq!(event["kind"], "agent");
            assert_eq!(event["event_type"], "cross_mob_report_received");
            let member = event["agent_id"].as_str().expect("receipt has a member");
            assert_eq!(row["member_id"], member);
            let (alias, generation) = member
                .rsplit_once(':')
                .expect("member alias and generation");
            assert_eq!(alias, "bob");
            assert!(
                generation.parse::<u64>().is_ok(),
                "invalid member generation"
            );
            return (seq, member.to_owned(), event["payload"].clone());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn two_process_cross_mob_wire_and_delivery_round_trip() {
    on_two_control_ports(round_trip);
}

/// The fixture's own answer to a taken port, on the real gateways: the
/// first attempt's second control port is held here before its gateway
/// binds it, as another process of the host can hold it. That gateway's
/// init must give the answer [`control_port_taken`] pins, and the whole
/// round trip must then pass on two other ports.
#[test]
fn a_control_port_taken_before_its_gateway_binds_it_is_tried_again_on_other_ports() {
    let held: Mutex<Vec<(String, Option<std::net::TcpListener>)>> = Mutex::new(Vec::new());
    let taken = on_two_control_ports(|control_a, control_b| {
        {
            let mut held = held.lock().expect("held ports");
            if held.is_empty() {
                let address = control_b
                    .strip_prefix("tcp://")
                    .expect("a tcp control address");
                // A bind refused here means another process already took
                // the port, which holds it just as well.
                let holder = std::net::TcpListener::bind(address).ok();
                held.push((control_b.to_string(), holder));
            }
        }
        round_trip(control_a, control_b)
    });
    let held = held.into_inner().expect("held ports");
    let (held_address, _holder) = held.first().expect("the first attempt's port was held");
    let first = taken
        .first()
        .expect("the attempt whose port was held must report its port taken");
    assert!(
        first.contains(&control_port_taken(held_address)),
        "the first attempt's answer names the held address {held_address}: {first}"
    );
}

/// The row on two control addresses: every assertion of the two-process
/// round trip, on fresh state directories and gateway keys.
fn round_trip(control_a: &str, control_b: &str) -> Result<(), PortTaken> {
    let state_a = tempfile::tempdir().expect("state dir a");
    let state_b = tempfile::tempdir().expect("state dir b");
    let keys_a = GatewayPeerKeys::load_or_create(state_a.path()).expect("gateway A keys");
    let keys_b = GatewayPeerKeys::load_or_create(state_b.path()).expect("gateway B keys");
    let contacts_a = format!(
        "[mobs]\n\"two-proc-b\" = {{ transport = \"{control_b}\", pubkey = \"{}\" }}\n",
        keys_b.pubkey_b64()
    );
    let contacts_b = format!(
        "[mobs]\n\"two-proc-a\" = {{ transport = \"{control_a}\", pubkey = \"{}\" }}\n",
        keys_a.pubkey_b64()
    );
    let grants_a = format!(
        "[control_grants.gateway-b]\npubkey = \"{}\"\nverbs = [\"lookup_member\", \"wire\", \"unwire\", \"inject\"]\nmembers = [\"alice\"]\n",
        keys_b.pubkey_b64()
    );
    let grants_b = format!(
        "[control_grants.gateway-a]\npubkey = \"{}\"\nverbs = [\"lookup_member\", \"wire\", \"unwire\", \"inject\"]\nmembers = [\"bob\"]\n",
        keys_a.pubkey_b64()
    );

    let mut gateway_a = boot(
        "A",
        state_a.path(),
        MOB_A,
        control_a,
        &contacts_a,
        &grants_a,
        false,
    )?;
    let mut gateway_b = boot(
        "B",
        state_b.path(),
        MOB_B,
        control_b,
        &contacts_b,
        &grants_b,
        true,
    )?;

    spawn_member(&mut gateway_a, "alice");
    spawn_member(&mut gateway_b, "bob");

    // Wire across the process boundary: A's runtime talks to B's control
    // listener over real TCP (LookupMember for bob's facts, then the Wire
    // request carrying alice's member address + pubkey).
    let response = gateway_a.call(
        "wire",
        "meta/cross_mob/wire",
        json!({
            "local_member_id": "alice",
            "remote_member_id": "bob",
            "remote_mob_id": "two-proc-b",
        }),
        RPC_TIMEOUT,
    );
    assert_eq!(response["result"]["accepted"], json!(true));

    // Both rosters project the peering - B's row is the reverse leg,
    // installed by a request that crossed the process boundary.
    let alice_peers = wired_to(&mut gateway_a, "alice");
    assert!(
        alice_peers.iter().any(|peer| peer.contains("bob")),
        "[A] alice must be wired to bob, got {alice_peers:?}"
    );
    let bob_peers = wired_to(&mut gateway_b, "bob");
    assert!(
        bob_peers.iter().any(|peer| peer.contains("alice")),
        "[B] bob must be wired to alice (reverse leg across processes), got {bob_peers:?}"
    );

    // Delivery A -> B: the response's session id is minted in B's process.
    let response = gateway_a.call(
        "send-a-to-b",
        "meta/cross_mob/send",
        json!({
            "from_member_id": "alice",
            "remote_member_id": "bob",
            "remote_mob_id": "two-proc-b",
            "content": MARKER_A_TO_B,
        }),
        RPC_TIMEOUT,
    );
    assert!(
        response["result"]["session_id"].is_string(),
        "[A] signed cross_mob/send receipt has no remote session id: {response}"
    );

    let source = json!({"kind": "mob"});
    let (plain_seq, receiving_member, plain_payload) = bob_report_after(&mut gateway_b, None);
    assert_eq!(
        plain_payload,
        json!({"type": "cross_mob_report_received", "source": source})
    );

    let sender_report = json!({
        "status": "blocked",
        "links": [{"kind": "issue", "id": "fixture-3", "url": "https://example.invalid/3"}],
        "evidence_refs": [{"kind": "artifact", "id": "fixture-7"}]
    });
    let sent = gateway_a.call(
        "send-tagged-a-to-b",
        "meta/cross_mob/send",
        json!({
            "from_member_id": "alice", "remote_member_id": "bob", "remote_mob_id": "two-proc-b",
            "content": {"kind": "report", "content": "Ordinary prose says completed.", "sender_report": sender_report}
        }),
        RPC_TIMEOUT,
    );
    assert_eq!(
        sent["result"]["accepted"], true,
        "[A] structured send was not accepted"
    );
    let (_, member, tagged_payload) = bob_report_after(&mut gateway_b, Some(plain_seq));
    assert_eq!(
        member, receiving_member,
        "both receipts belong to the same member incarnation"
    );
    assert_eq!(
        tagged_payload,
        json!({
            "type": "cross_mob_report_received", "source": source, "sender_report": sender_report
        }),
        "[B] the host source and sender fields must survive the signed hop separately"
    );

    // Delivery B -> A, over B's own contact directory and A's listener.
    let response = gateway_b.call(
        "send-b-to-a",
        "meta/cross_mob/send",
        json!({
            "from_member_id": "bob",
            "remote_member_id": "alice",
            "remote_mob_id": "two-proc-a",
            "content": MARKER_B_TO_A,
        }),
        RPC_TIMEOUT,
    );
    assert!(
        response["result"]["session_id"].is_string(),
        "[B] signed cross_mob/send receipt has no remote session id: {response}"
    );

    // Unwire across the boundary and confirm both projections drop it.
    let response = gateway_a.call(
        "unwire",
        "meta/cross_mob/unwire",
        json!({
            "local_member_id": "alice",
            "remote_member_id": "bob",
            "remote_mob_id": "two-proc-b",
        }),
        RPC_TIMEOUT,
    );
    assert_eq!(response["result"]["accepted"], json!(true));
    let alice_peers = wired_to(&mut gateway_a, "alice");
    assert!(
        !alice_peers.iter().any(|peer| peer.contains("bob")),
        "[A] alice must no longer be wired to bob after unwire, got {alice_peers:?}"
    );
    let bob_peers = wired_to(&mut gateway_b, "bob");
    assert!(
        !bob_peers.iter().any(|peer| peer.contains("alice")),
        "[B] bob must no longer be wired to alice after remote unwire, got {bob_peers:?}"
    );

    // Each process returns its exact shutdown terminal before stdin closes;
    // process exit is then awaited directly rather than inferred by polling.
    gateway_a.shutdown_and_reap();
    gateway_b.shutdown_and_reap();
    Ok(())
}

/// The most bytes one request to another gateway's control listener takes.
const CONTROL_FRAME_BYTES: u64 = 64 * 1024;

/// A `meta/cross_mob/send` whose content does not fit one request to the
/// other gateway is refused as too large, with the limit and the request's
/// size, and the same door still carries a content that fits.
#[test]
fn a_cross_mob_send_over_one_control_request_is_refused_as_too_large() {
    on_two_control_ports(send_over_one_control_request);
}

fn send_over_one_control_request(control_a: &str, control_b: &str) -> Result<(), PortTaken> {
    let state_a = tempfile::tempdir().expect("state dir a");
    let state_b = tempfile::tempdir().expect("state dir b");
    let keys_a = GatewayPeerKeys::load_or_create(state_a.path()).expect("gateway A keys");
    let keys_b = GatewayPeerKeys::load_or_create(state_b.path()).expect("gateway B keys");
    let contacts_a = format!(
        "[mobs]\n\"two-proc-b\" = {{ transport = \"{control_b}\", pubkey = \"{}\" }}\n",
        keys_b.pubkey_b64()
    );
    let contacts_b = format!(
        "[mobs]\n\"two-proc-a\" = {{ transport = \"{control_a}\", pubkey = \"{}\" }}\n",
        keys_a.pubkey_b64()
    );
    let grants_a = format!(
        "[control_grants.gateway-b]\npubkey = \"{}\"\nverbs = [\"lookup_member\", \"inject\"]\nmembers = [\"alice\"]\n",
        keys_b.pubkey_b64()
    );
    let grants_b = format!(
        "[control_grants.gateway-a]\npubkey = \"{}\"\nverbs = [\"lookup_member\", \"inject\"]\nmembers = [\"bob\"]\n",
        keys_a.pubkey_b64()
    );
    let mut gateway_a = boot(
        "A",
        state_a.path(),
        MOB_A,
        control_a,
        &contacts_a,
        &grants_a,
        false,
    )?;
    let mut gateway_b = boot(
        "B",
        state_b.path(),
        MOB_B,
        control_b,
        &contacts_b,
        &grants_b,
        false,
    )?;
    spawn_member(&mut gateway_a, "alice");
    spawn_member(&mut gateway_b, "bob");
    // The answer is read whether it is a result or an error: the row judges
    // the refusal itself.
    let send = |gateway: &mut Gateway, label: &str, remote_member: &str, content: String| {
        gateway.exchange(
            label,
            "meta/cross_mob/send",
            json!({
                "from_member_id": "alice",
                "remote_member_id": remote_member,
                "remote_mob_id": "two-proc-b",
                "content": content,
            }),
            RPC_TIMEOUT,
        )
    };

    let over = usize::try_from(CONTROL_FRAME_BYTES).expect("a frame's size") + 1024;
    let response = send(
        &mut gateway_a,
        "send-over-one-request",
        "bob",
        "a".repeat(over),
    );

    let error = &response["error"];
    assert!(
        response["result"].is_null() && error.is_object(),
        "[A] a content over one control request is refused"
    );
    assert_eq!(
        (error["code"].as_i64(), error["data"]["kind"].as_str()),
        (Some(-32602), Some("request_too_large")),
        "[A] the refusal is typed: code {} data {} message {}",
        error["code"],
        error["data"],
        error["message"]
    );
    assert_eq!(
        error["data"]["limit_bytes"].as_u64(),
        Some(CONTROL_FRAME_BYTES)
    );
    assert!(
        error["data"]["actual_bytes"]
            .as_u64()
            .is_some_and(|actual| actual > CONTROL_FRAME_BYTES),
        "[A] the refusal carries the request's size: {}",
        error["data"]
    );
    // The refusal says nothing of the other mob that the caller did not
    // send: its data is the kind and the two sizes, and its message does not
    // name where the other gateway listens.
    assert_eq!(
        error["data"].as_object().map(serde_json::Map::len),
        Some(3),
        "[A] the refusal's data is the kind and the two sizes: {}",
        error["data"]
    );
    let message = error["message"].as_str().expect("the refusal's message");
    let listener_b = control_b
        .rsplit('/')
        .next()
        .expect("the listener's address");
    assert!(
        !message.contains(listener_b),
        "[A] the refusal does not name the other gateway's listener: {message}"
    );

    // The size is judged before the other gateway is asked anything, so the
    // refusal is the same for a member that gateway does not hold: a content
    // over the limit tells the caller nothing about who is there. The two
    // refusals are compared without the request's own size, which a
    // request's signature stamp may move by a byte.
    let absent = send(
        &mut gateway_a,
        "send-over-one-request-to-an-absent-member",
        "zed",
        "a".repeat(over),
    );
    let without_its_size = |error: &Value| {
        let actual = error["data"]["actual_bytes"]
            .as_u64()
            .expect("the refusal carries the request's size")
            .to_string();
        (
            error["code"].as_i64(),
            error["data"]["kind"].as_str().map(str::to_string),
            error["data"]["limit_bytes"].as_u64(),
            error["data"].as_object().map(serde_json::Map::len),
            error["message"]
                .as_str()
                .expect("the refusal's message")
                .replace(&actual, "<size>"),
        )
    };
    assert_eq!(
        without_its_size(&absent["error"]),
        without_its_size(&response["error"]),
        "[A] a member the other gateway does not hold is answered as one it holds"
    );

    let response = send(
        &mut gateway_a,
        "send-that-fits",
        "bob",
        MARKER_A_TO_B.to_string(),
    );
    assert!(
        response["result"]["session_id"].is_string(),
        "[A] the door still carries a content that fits: {response}"
    );

    gateway_a.shutdown_and_reap();
    gateway_b.shutdown_and_reap();
    Ok(())
}
